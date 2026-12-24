//! Annotated Diff PDF report writer via `krilla 0.8.2` with dual-font fallback and sanitization.

use crate::error::DiffError;
use crate::report::{
    MAX_EMBEDDED_HEATMAPS, ReportRenderContext, encode_rgba_png, format_slot_label,
};
use crate::visual_diff::render_visual_diff_heatmap;
use krilla::Document;
use krilla::color::rgb;
use krilla::geom::{PathBuilder, Point, Rect, Size, Transform};
use krilla::image::Image;
use krilla::metadata::Metadata;
use krilla::page::PageSettings;
use krilla::paint::Fill;
use krilla::text::{Font, TextDirection};
use rpg_io::{FontRole, atomic_write, shared_font_face};
use rpg_model::{DiffReport, PageDiffStatus};
use std::path::Path;
use std::sync::Arc;

struct ReportFonts {
    latin: Font,
    cjk: Option<Font>,
}

impl ReportFonts {
    fn load() -> Result<Self, DiffError> {
        let (latin_data, latin_idx) = shared_font_face(FontRole::LatinRegular)
            .or_else(|| shared_font_face(FontRole::CjkRegular))
            .ok_or_else(|| {
                DiffError::Report("no TrueType font available for Diff PDF export".into())
            })?;
        let latin = Font::new(Arc::clone(latin_data).into(), latin_idx)
            .ok_or_else(|| DiffError::Report("failed to load Latin font for Diff PDF".into()))?;
        let cjk = shared_font_face(FontRole::CjkRegular)
            .and_then(|(d, idx)| Font::new(Arc::clone(d).into(), idx));
        Ok(Self { latin, cjk })
    }

    fn pick_font(&self, text: &str) -> Font {
        if let Some(cjk) = &self.cjk
            && !text.is_ascii()
        {
            return cjk.clone();
        }
        self.latin.clone()
    }
}

/// Write an Annotated Diff PDF report via `krilla` (summary cover + modified page heatmaps).
#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
pub fn write_diff_report_pdf(
    report: &DiffReport,
    ctx: &ReportRenderContext<'_>,
    output: &Path,
) -> Result<(), DiffError> {
    ctx.token.check()?;
    let fonts = ReportFonts::load()?;
    let mut doc = Document::new();
    doc.set_metadata(
        Metadata::new()
            .title("RPG PDF Comparison Report".to_owned())
            .producer("RPG (Rust PDF Glyph)".to_owned()),
    );

    let settings = PageSettings::from_wh(595.28, 841.89)
        .ok_or_else(|| DiffError::Report("invalid A4 page settings".into()))?;

    // Page 1: Executive summary + metadata diff digest.
    let mut cover = doc.start_page_with(settings.clone());
    let mut surf = cover.surface();
    draw_banner(&mut surf, 595.28, 72.0, [24, 90, 219]);
    draw_text_line(
        &mut surf,
        &fonts,
        40.0,
        44.0,
        18.0,
        [255, 255, 255],
        "RPG PDF Comparison Report",
    );

    let mut y = 104.0f32;
    draw_text_line(
        &mut surf,
        &fonts,
        40.0,
        y,
        10.5,
        [15, 23, 42],
        &truncate_safe(
            &format!(
                "Base (A): {} ({} pages)",
                report.doc_a_label, report.doc_a_pages
            ),
            88,
        ),
    );
    y += 18.0;
    draw_text_line(
        &mut surf,
        &fonts,
        40.0,
        y,
        10.5,
        [15, 23, 42],
        &truncate_safe(
            &format!(
                "Target (B): {} ({} pages)",
                report.doc_b_label, report.doc_b_pages
            ),
            88,
        ),
    );
    y += 22.0;
    draw_text_line(
        &mut surf,
        &fonts,
        40.0,
        y,
        10.5,
        [30, 64, 175],
        &format!(
            "Summary: {} identical | {} modified | +{} added | -{} removed | {} text hunks",
            report.summary.identical_pages,
            report.summary.modified_pages,
            report.summary.added_pages,
            report.summary.removed_pages,
            report.summary.total_text_hunks
        ),
    );
    y += 26.0;

    if !report.metadata_diffs.is_empty() {
        draw_text_line(
            &mut surf,
            &fonts,
            40.0,
            y,
            12.0,
            [15, 23, 42],
            "Metadata & Structure Changes:",
        );
        y += 18.0;
        for m in report.metadata_diffs.iter().take(16) {
            let line = truncate_safe(
                &format!("- {}: {} -> {}", m.field, m.value_a, m.value_b),
                88,
            );
            draw_text_line(&mut surf, &fonts, 48.0, y, 9.5, [51, 65, 85], &line);
            y += 15.0;
        }
        y += 10.0;
    }

    draw_text_line(
        &mut surf,
        &fonts,
        40.0,
        y,
        12.0,
        [15, 23, 42],
        "Changed Pages Digest:",
    );
    y += 18.0;
    for p in report
        .pages
        .iter()
        .filter(|p| p.status != PageDiffStatus::Identical)
        .take(24)
    {
        if y > 790.0 {
            break;
        }
        let sim_txt = p
            .visual_similarity
            .map_or_else(String::new, |s| format!(" | Visual {s:.1}%"));
        let line = truncate_safe(
            &format!(
                "- {} [{:?}] - {} text hunks, {} visual regions{sim_txt}",
                format_slot_label(p),
                p.status,
                p.text_hunks.len(),
                p.visual_regions.len()
            ),
            92,
        );
        draw_text_line(&mut surf, &fonts, 48.0, y, 9.5, [30, 41, 59], &line);
        y += 15.0;
    }
    surf.finish();
    cover.finish();

    let mut rendered = 0usize;
    for p in &report.pages {
        ctx.token.check()?;
        if p.status == PageDiffStatus::Identical || rendered >= MAX_EMBEDDED_HEATMAPS {
            continue;
        }
        rendered += 1;
        let mut page = doc.start_page_with(settings.clone());
        let mut s = page.surface();
        draw_text_line(
            &mut s,
            &fonts,
            40.0,
            42.0,
            13.0,
            [15, 23, 42],
            &truncate_safe(&format!("{} - {:?}", format_slot_label(p), p.status), 82),
        );

        let mut cursor_y = 62.0f32;
        if let (Some(da), Some(db), Some(pa), Some(pb)) = (ctx.doc_a, ctx.doc_b, p.page_a, p.page_b)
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
            && let Ok(img) = Image::from_png(png.into(), false)
        {
            let scale = (515.0 / hm.width.max(1) as f32).min(520.0 / hm.height.max(1) as f32);
            let dw = (hm.width as f32 * scale).max(1.0);
            let dh = (hm.height as f32 * scale).max(1.0);
            if let Some(sz) = Size::from_wh(dw, dh) {
                s.push_transform(&Transform::from_translate(40.0, cursor_y));
                s.draw_image(img, sz);
                s.pop();
                cursor_y += dh + 18.0;
            }
        }

        for h in p.text_hunks.iter().take(10) {
            if cursor_y > 800.0 {
                break;
            }
            if !h.deleted_text.is_empty() {
                let txt = truncate_safe(&format!("- {}", h.deleted_text), 92);
                draw_text_line(&mut s, &fonts, 40.0, cursor_y, 9.0, [185, 28, 28], &txt);
                cursor_y += 13.0;
            }
            if !h.inserted_text.is_empty() && cursor_y <= 800.0 {
                let txt = truncate_safe(&format!("+ {}", h.inserted_text), 92);
                draw_text_line(&mut s, &fonts, 40.0, cursor_y, 9.0, [21, 128, 61], &txt);
                cursor_y += 13.0;
            }
        }
        s.finish();
        page.finish();
    }

    let bytes = doc
        .finish()
        .map_err(|e| DiffError::Report(format!("Diff PDF serialization failed: {e:?}")))?;
    atomic_write(output, None, |w| {
        w.write_all(&bytes)?;
        Ok(())
    })?;
    Ok(())
}

fn truncate_safe(s: &str, max: usize) -> String {
    let clean: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if clean.chars().count() <= max {
        clean
    } else {
        let mut t: String = clean.chars().take(max.saturating_sub(3)).collect();
        t.push_str("...");
        t
    }
}

fn draw_banner(surface: &mut krilla::surface::Surface<'_>, w: f32, h: f32, [r, g, b]: [u8; 3]) {
    if let Some(rect) = Rect::from_xywh(0.0, 0.0, w, h) {
        let mut pb = PathBuilder::new();
        pb.push_rect(rect);
        if let Some(path) = pb.finish() {
            surface.set_stroke(None);
            surface.set_fill(Some(Fill {
                paint: rgb::Color::new(r, g, b).into(),
                ..Default::default()
            }));
            surface.draw_path(&path);
        }
    }
}

fn draw_text_line(
    surface: &mut krilla::surface::Surface<'_>,
    fonts: &ReportFonts,
    x: f32,
    y: f32,
    size: f32,
    [r, g, b]: [u8; 3],
    text: &str,
) {
    surface.set_stroke(None);
    surface.set_fill(Some(Fill {
        paint: rgb::Color::new(r, g, b).into(),
        ..Default::default()
    }));
    surface.draw_text(
        Point::from_xy(x, y),
        fonts.pick_font(text),
        size,
        text,
        false,
        TextDirection::Auto,
    );
}
