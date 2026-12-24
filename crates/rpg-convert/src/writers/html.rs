//! Self-contained semantic HTML5 writer with embedded CSS and data-URI images.

use crate::error::ConvertError;
use crate::ir::{ColumnAlign, DocumentIr, IrAsset, IrBlock, IrInline, IrTable};
use crate::writers::{ExportFormat, ExportReport, escape_xml, is_safe_url};
use base64::Engine as _;
use rpg_io::atomic_write;
use rpg_model::JobToken;
use std::path::Path;

const HTML_CSS: &str = r#"
:root { color-scheme: light; }
body { font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "Noto Sans CJK SC", sans-serif; line-height: 1.65; color: #1c222b; background: #f4f6f9; margin: 0; padding: 32px 16px; }
main { max-width: 840px; margin: 0 auto; background: #fff; padding: 48px 56px; border-radius: 8px; box-shadow: 0 2px 12px rgba(0,0,0,0.06); }
h1, h2, h3, h4, h5, h6 { color: #111827; line-height: 1.3; margin-top: 1.5em; }
h1 { font-size: 1.85em; border-bottom: 1px solid #e5e7eb; padding-bottom: 0.3em; }
p { margin: 0.8em 0; }
pre { background: #f6f8fa; padding: 14px 16px; border-radius: 6px; overflow-x: auto; border: 1px solid #e5e7eb; }
code { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; font-size: 0.92em; background: #f3f4f6; padding: 0.12em 0.35em; border-radius: 4px; }
pre code { background: transparent; padding: 0; }
blockquote { margin: 1em 0; padding: 0.5em 1em; border-left: 4px solid #3b82f6; background: #f8fafc; color: #374151; }
table { border-collapse: collapse; width: 100%; margin: 1.2em 0; font-size: 0.95em; }
th, td { border: 1px solid #d1d5db; padding: 8px 12px; text-align: left; }
th { background: #f3f4f6; font-weight: 600; }
figure { margin: 1.2em 0; text-align: center; }
figure img { max-width: 100%; height: auto; border-radius: 4px; }
hr { border: none; border-top: 1px solid #d1d5db; margin: 1.8em 0; }
hr.page-break { border-top: 1px dashed #cbd5e1; page-break-after: always; }
a { color: #2563eb; text-decoration: none; }
a:hover { text-decoration: underline; }
"#;

/// Render `ir` into a standalone HTML5 file written atomically to `output`.
pub(crate) fn write_html(
    ir: &DocumentIr,
    output: &Path,
    token: &JobToken,
) -> Result<ExportReport, ConvertError> {
    token.check()?;
    let html = render_html_string(ir);
    atomic_write(output, None, |w| {
        w.write_all(html.as_bytes())?;
        Ok(())
    })?;
    Ok(ExportReport {
        format: ExportFormat::Html,
        primary_output: output.to_path_buf(),
        files_written: vec![output.to_path_buf()],
        pages_processed: ir.meta.source_pages,
        tables_exported: ir.collect_tables().len(),
        total_bytes: html.len() as u64,
    })
}

/// Render `ir` into a complete HTML5 document string.
#[must_use]
pub fn render_html_string(ir: &DocumentIr) -> String {
    let title = ir.meta.title.as_deref().unwrap_or("Exported Document");
    let mut out = String::with_capacity(2048);
    out.push_str("<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n");
    out.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    out.push_str("<title>");
    out.push_str(&escape_xml(title));
    out.push_str("</title>\n<style>");
    out.push_str(HTML_CSS);
    out.push_str("</style>\n</head>\n<body>\n<main>\n");
    for block in &ir.blocks {
        write_block(&mut out, block, &ir.assets);
    }
    out.push_str("</main>\n</body>\n</html>\n");
    out
}

#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
fn write_block(out: &mut String, block: &IrBlock, assets: &[IrAsset]) {
    match block {
        IrBlock::Heading { level, inlines } => {
            let lvl = (*level).clamp(1, 6);
            out.push_str(&format!("<h{lvl}>"));
            write_inlines(out, inlines);
            out.push_str(&format!("</h{lvl}>\n"));
        }
        IrBlock::Paragraph(inlines) => {
            out.push_str("<p>");
            write_inlines(out, inlines);
            out.push_str("</p>\n");
        }
        IrBlock::List {
            ordered,
            start,
            items,
        } => {
            if *ordered {
                if *start != 1 {
                    out.push_str(&format!("<ol start=\"{start}\">\n"));
                } else {
                    out.push_str("<ol>\n");
                }
            } else {
                out.push_str("<ul>\n");
            }
            for item in items {
                out.push_str("<li>");
                if item.len() == 1
                    && let IrBlock::Paragraph(inlines) = &item[0]
                {
                    write_inlines(out, inlines);
                } else {
                    for child in item {
                        write_block(out, child, assets);
                    }
                }
                out.push_str("</li>\n");
            }
            out.push_str(if *ordered { "</ol>\n" } else { "</ul>\n" });
        }
        IrBlock::CodeBlock { lang, code } => {
            out.push_str("<pre><code");
            if let Some(l) = lang
                && !l.trim().is_empty()
            {
                out.push_str(" class=\"language-");
                out.push_str(&escape_xml(l.trim()));
                out.push('"');
            }
            out.push('>');
            out.push_str(&escape_xml(code));
            out.push_str("</code></pre>\n");
        }
        IrBlock::BlockQuote(children) => {
            out.push_str("<blockquote>\n");
            for child in children {
                write_block(out, child, assets);
            }
            out.push_str("</blockquote>\n");
        }
        IrBlock::Table(table) => write_table(out, table),
        IrBlock::Image {
            asset_idx,
            alt,
            width_pt,
        } => {
            if let Some(asset) = assets.get(*asset_idx) {
                let mime = match asset.mime.as_str() {
                    "image/jpeg" | "image/webp" | "image/png" => asset.mime.as_str(),
                    // Skip raw untrusted SVG data-URIs in HTML export (never mislabel as PNG).
                    _ => {
                        if !alt.is_empty() {
                            out.push_str("<figure><figcaption>");
                            out.push_str(&escape_xml(alt));
                            out.push_str("</figcaption></figure>\n");
                        }
                        return;
                    }
                };
                let b64 = base64::engine::general_purpose::STANDARD.encode(&asset.bytes);
                out.push_str("<figure><img src=\"data:");
                out.push_str(mime);
                out.push_str(";base64,");
                out.push_str(&b64);
                out.push_str("\" alt=\"");
                out.push_str(&escape_xml(alt));
                out.push('"');
                if let Some(w) = width_pt {
                    out.push_str(&format!(
                        " style=\"max-width:{:.0}pt\"",
                        w.clamp(32.0, 800.0)
                    ));
                }
                out.push_str("></figure>\n");
            }
        }
        IrBlock::Rule => out.push_str("<hr>\n"),
        IrBlock::PageBreak => out.push_str("<hr class=\"page-break\">\n"),
    }
}

fn write_table(out: &mut String, table: &IrTable) {
    let cols = table.col_count();
    if cols == 0 {
        return;
    }
    out.push_str("<table>\n");
    if !table.headers.is_empty() {
        out.push_str("<thead><tr>");
        for c in 0..cols {
            let align = align_attr(table.alignments.get(c).copied().unwrap_or_default());
            out.push_str(&format!("<th{align}>"));
            if let Some(cell) = table.headers.get(c) {
                write_inlines(out, cell);
            }
            out.push_str("</th>");
        }
        out.push_str("</tr></thead>\n");
    }
    out.push_str("<tbody>\n");
    for row in &table.rows {
        out.push_str("<tr>");
        for c in 0..cols {
            let align = align_attr(table.alignments.get(c).copied().unwrap_or_default());
            out.push_str(&format!("<td{align}>"));
            if let Some(cell) = row.get(c) {
                write_inlines(out, cell);
            }
            out.push_str("</td>");
        }
        out.push_str("</tr>\n");
    }
    out.push_str("</tbody>\n</table>\n");
}

fn align_attr(align: ColumnAlign) -> &'static str {
    match align {
        ColumnAlign::Left => "",
        ColumnAlign::Center => " style=\"text-align:center\"",
        ColumnAlign::Right => " style=\"text-align:right\"",
    }
}

fn write_inlines(out: &mut String, inlines: &[IrInline]) {
    for run in inlines {
        if run.text == "\n" {
            out.push_str("<br>");
            continue;
        }
        let has_link = run.link.as_deref().is_some_and(is_safe_url);
        if has_link && let Some(url) = &run.link {
            out.push_str("<a href=\"");
            out.push_str(&escape_xml(url.trim()));
            out.push_str("\" rel=\"noopener noreferrer\">");
        }
        if let Some([r, g, b]) = run.color_rgb {
            out.push_str(&format!("<span style=\"color:#{r:02x}{g:02x}{b:02x}\">"));
        }
        if run.code {
            out.push_str("<code>");
        }
        if run.strike {
            out.push_str("<del>");
        }
        if run.bold {
            out.push_str("<strong>");
        }
        if run.italic {
            out.push_str("<em>");
        }
        for (li, piece) in run.text.split('\n').enumerate() {
            if li > 0 {
                out.push_str("<br>");
            }
            out.push_str(&escape_xml(piece));
        }
        if run.italic {
            out.push_str("</em>");
        }
        if run.bold {
            out.push_str("</strong>");
        }
        if run.strike {
            out.push_str("</del>");
        }
        if run.code {
            out.push_str("</code>");
        }
        if run.color_rgb.is_some() {
            out.push_str("</span>");
        }
        if has_link {
            out.push_str("</a>");
        }
    }
}
