//! Diff report exporters: JSON, Markdown (escaped), and interactive HTML5 with embedded heatmaps.

use crate::error::DiffError;
use crate::visual_diff::render_visual_diff_heatmap;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use image::codecs::png::PngEncoder;
use image::{ColorType, ImageEncoder};
use rpg_io::atomic_write;
use rpg_model::{DiffReport, JobToken, PageDiff, PageDiffStatus, ResourceLimits};
use rpg_pdf::PdfDocument;
use std::fmt::Write as _;
use std::path::Path;

pub(crate) const MAX_EMBEDDED_HEATMAPS: usize = 25;

/// Optional document handles and raster parameters used to embed visual diff heatmaps in HTML/PDF reports.
pub struct ReportRenderContext<'a> {
    /// Base document (Document A) for rendering modified-page heatmaps.
    pub doc_a: Option<&'a PdfDocument>,
    /// Revised document (Document B) for rendering modified-page heatmaps.
    pub doc_b: Option<&'a PdfDocument>,
    /// Rasterization DPI for embedded heatmaps (default `120.0`).
    pub dpi: f32,
    /// Per-channel RGB diff threshold (`0..=255`, default `18`).
    pub pixel_threshold: u8,
    /// Resource limits applied during rasterization.
    pub limits: ResourceLimits,
    /// Cooperative cancellation token checked between rendered heatmaps.
    pub token: JobToken,
}

impl Default for ReportRenderContext<'_> {
    fn default() -> Self {
        Self {
            doc_a: None,
            doc_b: None,
            dpi: 120.0,
            pixel_threshold: 18,
            limits: ResourceLimits::default(),
            token: JobToken::new(),
        }
    }
}

/// Write a structured JSON diff report atomically to `output`.
pub fn write_diff_report_json(report: &DiffReport, output: &Path) -> Result<(), DiffError> {
    let bytes = serde_json::to_vec_pretty(report)
        .map_err(|e| DiffError::Report(format!("JSON serialization failed: {e}")))?;
    atomic_write(output, None, |w| {
        w.write_all(&bytes)?;
        Ok(())
    })?;
    Ok(())
}

/// Write a GitHub-flavored Markdown diff summary atomically to `output` (all dynamic text escaped).
pub fn write_diff_report_markdown(report: &DiffReport, output: &Path) -> Result<(), DiffError> {
    let mut md = String::with_capacity(4096);
    let _ = writeln!(md, "# PDF Comparison Report\n");
    let _ = writeln!(
        md,
        "- **Document A (Base)**: `{}` ({} pages)",
        escape_md_code(&report.doc_a_label),
        report.doc_a_pages
    );
    let _ = writeln!(
        md,
        "- **Document B (Target)**: `{}` ({} pages)",
        escape_md_code(&report.doc_b_label),
        report.doc_b_pages
    );
    let _ = writeln!(
        md,
        "- **Summary**: {} identical, {} modified, {} added, {} removed | {} text hunks | {} visual regions",
        report.summary.identical_pages,
        report.summary.modified_pages,
        report.summary.added_pages,
        report.summary.removed_pages,
        report.summary.total_text_hunks,
        report.summary.total_visual_regions
    );
    if let Some(sim) = report.summary.overall_visual_similarity {
        let _ = writeln!(md, "- **Overall Visual Similarity**: **{sim:.2}%**");
    }
    md.push('\n');

    if !report.metadata_diffs.is_empty() {
        md.push_str(
            "## Metadata & Structure Changes\n\n| Field | Document A | Document B |\n|---|---|---|\n",
        );
        for m in &report.metadata_diffs {
            let _ = writeln!(
                md,
                "| {} | {} | {} |",
                escape_md_cell(&m.field),
                escape_md_cell(&m.value_a),
                escape_md_cell(&m.value_b)
            );
        }
        md.push('\n');
    }

    md.push_str("## Page-by-Page Changes\n\n");
    let changed: Vec<&PageDiff> = report
        .pages
        .iter()
        .filter(|p| p.status != PageDiffStatus::Identical)
        .collect();
    if changed.is_empty() {
        md.push_str("_No differences detected across any pages._\n");
    } else {
        for p in changed {
            let _ = writeln!(md, "### {} ({:?})\n", format_slot_label(p), p.status);
            if let Some(sim) = p.visual_similarity {
                let _ = writeln!(
                    md,
                    "- Visual similarity: **{sim:.2}%** ({} diff regions)",
                    p.visual_regions.len()
                );
            }
            for h in &p.text_hunks {
                if !h.deleted_text.is_empty() {
                    let _ = writeln!(md, "- `-` ~~{}~~", escape_md_inline(&h.deleted_text));
                }
                if !h.inserted_text.is_empty() {
                    let _ = writeln!(md, "- `+` **{}**", escape_md_inline(&h.inserted_text));
                }
            }
            md.push('\n');
        }
    }

    atomic_write(output, None, |w| {
        w.write_all(md.as_bytes())?;
        Ok(())
    })?;
    Ok(())
}

/// Write a self-contained HTML5 diff report (strictly XSS-escaped, with embedded PNG visual heatmaps).
#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
pub fn write_diff_report_html(
    report: &DiffReport,
    ctx: &ReportRenderContext<'_>,
    output: &Path,
) -> Result<(), DiffError> {
    ctx.token.check()?;
    let mut html = String::with_capacity(16 * 1024);
    html.push_str(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <title>RPG PDF Comparison Report</title><style>\
         body{font-family:system-ui,-apple-system,sans-serif;background:#f8fafc;color:#0f172a;margin:0;padding:24px;line-height:1.5}\
         .wrap{max-width:1180px;margin:0 auto}h1{margin:0 0 8px;font-size:24px}\
         .meta{color:#475569;font-size:13px;margin-bottom:16px}\
         .kpis{display:flex;gap:12px;flex-wrap:wrap;margin-bottom:20px}\
         .kpi{background:#fff;border:1px solid #e2e8f0;border-radius:10px;padding:12px 16px;min-width:130px}\
         .kpi b{display:block;font-size:20px;color:#0f172a}.kpi span{font-size:12px;color:#64748b}\
         .card{background:#fff;border:1px solid #e2e8f0;border-radius:12px;padding:16px 20px;margin-bottom:16px}\
         .badge{display:inline-block;padding:2px 8px;border-radius:999px;font-size:12px;font-weight:600}\
         .b-mod{background:#fef3c7;color:#92400e}.b-add{background:#dcfce7;color:#166534}\
         .b-rem{background:#fee2e2;color:#991b1b}.b-id{background:#e2e8f0;color:#334155}\
         table{width:100%;border-collapse:collapse;font-size:13px}\
         th,td{border-bottom:1px solid #e2e8f0;padding:8px;text-align:left}th{background:#f1f5f9;color:#334155}\
         .hunk{background:#f8fafc;border-left:3px solid #2563eb;padding:8px 12px;margin:8px 0;border-radius:6px;font-size:13px}\
         del{background:#fee2e2;color:#991b1b;padding:1px 4px;border-radius:3px}\
         ins{background:#dcfce7;color:#166534;padding:1px 4px;border-radius:3px;text-decoration:none}\
         .heatmap{max-width:100%;border:1px solid #cbd5e1;border-radius:8px;margin-top:10px}\
         </style></head><body><div class=\"wrap\"><h1>RPG PDF Comparison Report</h1>",
    );

    let _ = write!(
        html,
        "<div class=\"meta\"><b>Base (A):</b> {} ({} pages) &nbsp;|&nbsp; <b>Target (B):</b> {} ({} pages)</div>",
        escape_html(&report.doc_a_label),
        report.doc_a_pages,
        escape_html(&report.doc_b_label),
        report.doc_b_pages
    );

    let sim_str = report
        .summary
        .overall_visual_similarity
        .map_or_else(|| "N/A".to_owned(), |s| format!("{s:.2}%"));
    let _ = write!(
        html,
        "<div class=\"kpis\">\
         <div class=\"kpi\"><b>{}</b><span>Modified Pages</span></div>\
         <div class=\"kpi\"><b>+{} / -{}</b><span>Added / Removed</span></div>\
         <div class=\"kpi\"><b>{}</b><span>Text Hunks</span></div>\
         <div class=\"kpi\"><b>{}</b><span>Visual Regions</span></div>\
         <div class=\"kpi\"><b>{}</b><span>Visual Similarity</span></div>\
         </div>",
        report.summary.modified_pages,
        report.summary.added_pages,
        report.summary.removed_pages,
        report.summary.total_text_hunks,
        report.summary.total_visual_regions,
        escape_html(&sim_str),
    );

    if !report.metadata_diffs.is_empty() {
        html.push_str("<div class=\"card\"><h2>Metadata &amp; Structure Changes</h2><table><tr><th>Field</th><th>Document A</th><th>Document B</th></tr>");
        for m in &report.metadata_diffs {
            let _ = write!(
                html,
                "<tr><td>{}</td><td>{}</td><td>{}</td></tr>",
                escape_html(&m.field),
                escape_html(&m.value_a),
                escape_html(&m.value_b)
            );
        }
        html.push_str("</table></div>");
    }

    let mut embedded_count = 0usize;
    for p in &report.pages {
        ctx.token.check()?;
        if p.status == PageDiffStatus::Identical {
            continue;
        }
        let (cls, status_lbl) = match p.status {
            PageDiffStatus::Modified => ("b-mod", "Modified"),
            PageDiffStatus::AddedInB => ("b-add", "Added in B"),
            PageDiffStatus::RemovedFromA => ("b-rem", "Removed from A"),
            PageDiffStatus::Identical => ("b-id", "Identical"),
        };
        let _ = write!(
            html,
            "<div class=\"card\"><h3>{} <span class=\"badge {cls}\">{status_lbl}</span></h3>",
            escape_html(&format_slot_label(p))
        );
        if let Some(sim) = p.visual_similarity {
            let _ = write!(
                html,
                "<div class=\"meta\">Visual similarity: <b>{sim:.2}%</b> ({} visual regions)</div>",
                p.visual_regions.len()
            );
        }
        for h in &p.text_hunks {
            html.push_str("<div class=\"hunk\">");
            if !h.context_before.is_empty() {
                let _ = write!(
                    html,
                    "<span style=\"color:#64748b\">...{} </span>",
                    escape_html(&h.context_before)
                );
            }
            if !h.deleted_text.is_empty() {
                let _ = write!(html, "<del>{}</del> ", escape_html(&h.deleted_text));
            }
            if !h.inserted_text.is_empty() {
                let _ = write!(html, "<ins>{}</ins>", escape_html(&h.inserted_text));
            }
            html.push_str("</div>");
        }

        if embedded_count < MAX_EMBEDDED_HEATMAPS
            && let (Some(da), Some(db), Some(pa), Some(pb)) =
                (ctx.doc_a, ctx.doc_b, p.page_a, p.page_b)
            && let Ok(hm) = render_visual_diff_heatmap(
                da,
                pa,
                db,
                pb,
                ctx.dpi,
                ctx.pixel_threshold,
                &ctx.limits,
            )
            && let Ok(png) = encode_rgba_png(&hm.rgba, hm.width, hm.height)
        {
            embedded_count += 1;
            let b64 = BASE64.encode(&png);
            let _ = write!(
                html,
                "<img class=\"heatmap\" alt=\"Visual diff heatmap\" src=\"data:image/png;base64,{b64}\">"
            );
        }

        html.push_str("</div>");
    }

    if !report.summary.has_differences {
        html.push_str("<div class=\"card\"><b>No differences detected.</b> Documents A and B are identical.</div>");
    }
    html.push_str("</div></body></html>");

    atomic_write(output, None, |w| {
        w.write_all(html.as_bytes())?;
        Ok(())
    })?;
    Ok(())
}

pub(crate) fn format_slot_label(p: &PageDiff) -> String {
    match (p.page_a, p.page_b) {
        (Some(a), Some(b)) => format!("Page A{} <-> Page B{}", a.to_number(), b.to_number()),
        (Some(a), None) => format!("Page A{} (Removed)", a.to_number()),
        (None, Some(b)) => format!("Page B{} (Added)", b.to_number()),
        (None, None) => format!("Slot #{}", p.pair_index + 1),
    }
}

pub(crate) fn encode_rgba_png(rgba: &[u8], w: u32, h: u32) -> Result<Vec<u8>, DiffError> {
    let mut buf = Vec::new();
    let enc = PngEncoder::new(&mut buf);
    enc.write_image(rgba, w, h, ColorType::Rgba8.into())
        .map_err(|e| DiffError::Report(format!("PNG encode failed: {e}")))?;
    Ok(buf)
}

fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

fn escape_md_code(s: &str) -> String {
    s.replace(['`', '\r', '\n'], " ")
}

fn escape_md_inline(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\r' | '\n' => out.push(' '),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\\' | '*' | '_' | '~' | '`' | '|' => {
                out.push('\\');
                out.push(ch);
            }
            c => out.push(c),
        }
    }
    out
}

fn escape_md_cell(s: &str) -> String {
    escape_md_inline(s)
}
