//! Off-thread local PDF background color sampler for WYSIWYG canvas masking.
//!
//! Strictly ZERO synchronous `hayro` rasterization on the UI thread: background
//! `edit_inspect_worker` renders ONE low-res un-filtered (`RenderTheme::Normal`)
//! page bitmap per inspected page and extracts each native block's median border
//! sRGB color into `DocumentTab::edit_backdrop_cache` (bounded LRU). At paint time,
//! [`resolve_block_mask_color`] performs an O(1) LRU lookup and applies the active
//! [`RenderTheme`] transform so edits on colored banners mask seamlessly without
//! blocking the 60fps UI loop. Strictly preview-only (never saved).

use crate::tab::DocumentTab;
use crate::theme::{CanvasPalette, apply_render_theme_srgb};
use eframe::egui::Color32;
use rpg_model::{ContentEditId, EditableTextBlock, PageIndex, PageRect, ResourceLimits};
use rpg_pdf::PdfDocument;
use rpg_render::{RenderTheme, rasterize_page};

/// O(1) UI-thread lookup resolving the canvas preview mask fill behind a modified/deleted
/// native text block (never performs synchronous PDF rasterization in `frame()`).
pub(crate) fn resolve_block_mask_color(
    tab: &mut DocumentTab,
    id: ContentEditId,
    render_theme: RenderTheme,
) -> Color32 {
    if let Some(Some(rgb)) = tab.edit_backdrop_cache.get(&id).copied() {
        return apply_render_theme_srgb(rgb[0], rgb[1], rgb[2], render_theme);
    }
    CanvasPalette::for_render_theme(render_theme).paper_bg
}

/// Off-thread worker helper: rasterizes `page` ONCE at compact low resolution
/// (`<= 512px` longest side) under `RenderTheme::Normal` and samples each native
/// block's median perimeter sRGB color.
pub(crate) fn sample_page_block_backdrops(
    doc: &PdfDocument,
    page: PageIndex,
    blocks: &[EditableTextBlock],
) -> Vec<(ContentEditId, Option<[u8; 3]>)> {
    if blocks.is_empty() {
        return Vec::new();
    }
    let Ok(pm) = doc.page_metrics(page) else {
        return blocks.iter().map(|b| (b.id, None)).collect();
    };
    let longest = pm.width_pt.max(pm.height_pt).max(1.0);
    let scale = (440.0 / longest).clamp(0.15, 0.65);
    let Ok(bmp) = rasterize_page(
        doc,
        page,
        scale,
        RenderTheme::Normal,
        false,
        &ResourceLimits::default(),
    ) else {
        return blocks.iter().map(|b| (b.id, None)).collect();
    };
    let rgb = bmp.to_rgb8();
    let w = bmp.width as usize;
    let h = bmp.height as usize;
    if w < 4 || h < 4 || rgb.len() < w * h * 3 {
        return blocks.iter().map(|b| (b.id, None)).collect();
    }

    blocks
        .iter()
        .map(|b| {
            let sample = b
                .orig_rect
                .and_then(|r| sample_rect_perimeter(&rgb, w, h, scale, r));
            (b.id, sample)
        })
        .collect()
}

fn sample_rect_perimeter(
    rgb: &[u8],
    w: usize,
    h: usize,
    scale: f32,
    rect: PageRect,
) -> Option<[u8; 3]> {
    let pad = 3.0f32;
    let x0 = ((rect.x0 - pad) * scale).floor().max(0.0) as usize;
    let y0 = ((rect.y0 - pad) * scale).floor().max(0.0) as usize;
    let x1 = (((rect.x1 + pad) * scale).ceil().max(1.0) as usize).min(w - 1);
    let y1 = (((rect.y1 + pad) * scale).ceil().max(1.0) as usize).min(h - 1);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }

    let mut rs = Vec::with_capacity(((x1 - x0) + (y1 - y0)) * 2 + 4);
    let mut gs = Vec::with_capacity(rs.capacity());
    let mut bs = Vec::with_capacity(rs.capacity());
    let mut push_px = |x: usize, y: usize| {
        let base = (y * w + x) * 3;
        if base + 2 < rgb.len() {
            rs.push(rgb[base]);
            gs.push(rgb[base + 1]);
            bs.push(rgb[base + 2]);
        }
    };
    let step_x = ((x1 - x0) / 32).max(1);
    let step_y = ((y1 - y0) / 16).max(1);
    for x in (x0..=x1).step_by(step_x) {
        push_px(x, y0);
        push_px(x, y1);
    }
    for y in (y0..=y1).step_by(step_y) {
        push_px(x0, y);
        push_px(x1, y);
    }
    if rs.is_empty() {
        return None;
    }
    rs.sort_unstable();
    gs.sort_unstable();
    bs.sort_unstable();
    let mid = rs.len() / 2;
    Some([rs[mid], gs[mid], bs[mid]])
}
