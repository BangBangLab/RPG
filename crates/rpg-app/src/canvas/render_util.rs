//! Shared rotated texture drawing, thumbnail helper, and WCAG-compliant render error placeholder.

use super::CanvasContext;
use super::layout::page_rect_to_screen_rot;
use super::render::RenderEnv;
use crate::tab::DocumentTab;
use crate::theme::CanvasPalette;
use eframe::egui::{self, Color32, FontId, Painter, Pos2, Rect, Stroke, StrokeKind, Vec2};
use egui_phosphor::regular as ph;
use rpg_model::{DocRevision, PageIndex, PageMetrics, PixelRect, Rotation, TextSource};
use rpg_pdf::PdfDocument;
use rpg_render::{RenderPriority, RenderRequest, TileKey};
use std::sync::Arc;

/// Geometry specification for drawing or enqueuing one page thumbnail.
#[derive(Clone, Copy)]
pub(crate) struct ThumbnailSpec {
    pub page: PageIndex,
    pub revision: DocRevision,
    pub rect: Rect,
    pub max_side_px: f32,
    pub extra_rotation: Rotation,
}

/// Shared thumbnail lookup/upload/enqueue helper used by both Sidebar and Page Organizer.
pub(crate) fn draw_or_enqueue_thumbnail(
    ui: &egui::Ui,
    painter: &Painter,
    doc: &Arc<PdfDocument>,
    spec: ThumbnailSpec,
    env: &mut RenderEnv<'_>,
) {
    let Ok(pm) = doc.page_metrics(spec.page) else {
        return;
    };
    let thumb_scale = spec.max_side_px / pm.width_pt.max(pm.height_pt).max(1.0);
    let key = TileKey {
        doc_id: doc.doc_id(),
        revision: spec.revision,
        page: spec.page,
        scale_milli: TileKey::quantize_scale(thumb_scale),
        tile_x: 0,
        tile_y: 0,
        tile_size: 0,
        theme: env.render_theme,
        include_annotations: true,
    };

    if draw_cached_or_upload(ui, painter, &key, spec.rect, spec.extra_rotation, env) {
        return;
    }
    if env.scheduler.is_failed(&key) {
        paint_page_error_placeholder(painter, spec.rect, env);
        return;
    }
    env.scheduler.enqueue(RenderRequest {
        doc: Arc::clone(doc),
        key,
        pixel_rect: PixelRect {
            x: 0,
            y: 0,
            width: (pm.width_pt * thumb_scale).round().max(1.0) as u32,
            height: (pm.height_pt * thumb_scale).round().max(1.0) as u32,
        },
        priority: RenderPriority::Thumbnail,
        generation: 0,
    });
}

pub(super) fn draw_cached_or_upload(
    ui: &egui::Ui,
    painter: &Painter,
    key: &TileKey,
    dest: Rect,
    rot: Rotation,
    env: &mut RenderEnv<'_>,
) -> bool {
    if let Some(tex) = env.textures.get(key) {
        draw_rotated_image(painter, tex.id(), dest, rot);
        return true;
    }
    if let Some(bmp) = env.scheduler.cache().get(key) {
        env.textures.upload(ui.ctx(), &bmp);
        if let Some(tex) = env.textures.get(key) {
            draw_rotated_image(painter, tex.id(), dest, rot);
            return true;
        }
    }
    false
}

pub(super) fn draw_rotated_image(
    painter: &Painter,
    tex_id: egui::TextureId,
    rect: Rect,
    rot: Rotation,
) {
    if rot == Rotation::Deg0 {
        painter.image(
            tex_id,
            rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
        return;
    }
    let uvs = match rot {
        Rotation::Deg0 => [
            Pos2::new(0.0, 0.0),
            Pos2::new(1.0, 0.0),
            Pos2::new(1.0, 1.0),
            Pos2::new(0.0, 1.0),
        ],
        Rotation::Deg90 => [
            Pos2::new(0.0, 1.0),
            Pos2::new(0.0, 0.0),
            Pos2::new(1.0, 0.0),
            Pos2::new(1.0, 1.0),
        ],
        Rotation::Deg180 => [
            Pos2::new(1.0, 1.0),
            Pos2::new(0.0, 1.0),
            Pos2::new(0.0, 0.0),
            Pos2::new(1.0, 0.0),
        ],
        Rotation::Deg270 => [
            Pos2::new(1.0, 0.0),
            Pos2::new(1.0, 1.0),
            Pos2::new(0.0, 1.0),
            Pos2::new(0.0, 0.0),
        ],
    };
    let mut mesh = egui::Mesh::with_texture(tex_id);
    let pts = [
        rect.left_top(),
        rect.right_top(),
        rect.right_bottom(),
        rect.left_bottom(),
    ];
    for (pos, uv) in pts.into_iter().zip(uvs) {
        mesh.vertices.push(egui::epaint::Vertex {
            pos,
            uv,
            color: Color32::WHITE,
        });
    }
    mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    painter.add(egui::Shape::mesh(mesh));
}

/// Paint a clipped, WCAG >= 5.6:1 contrast alert pill for failed page/thumbnail tiles.
pub(crate) fn paint_page_error_placeholder(painter: &Painter, rect: Rect, env: &RenderEnv<'_>) {
    let p = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    let compact = rect.width() < 160.0;
    let label = if compact {
        format!(
            "{} {}",
            ph::WARNING_CIRCLE,
            env.locale.pick("渲染失败", "Render failed")
        )
    } else {
        format!(
            "{} {}",
            ph::WARNING_CIRCLE,
            env.locale
                .pick("此页面部分内容渲染失败", "Page content failed to render")
        )
    };
    let cp = CanvasPalette::for_render_theme(env.render_theme);
    let (bg, fg, border) = (cp.error_bg, cp.error_fg, cp.error_border);
    let font_size = if compact { 10.5 } else { 12.5 };
    let pad = if compact {
        Vec2::new(6.0, 4.0)
    } else {
        Vec2::new(12.0, 7.0)
    };
    let max_text_w = (rect.width() - pad.x * 2.0 - 8.0).max(28.0);
    let galley = p.layout(label, FontId::proportional(font_size), fg, max_text_w);
    let pill_size = galley.size() + pad * 2.0;
    let pill_rect = Rect::from_center_size(rect.center(), pill_size).intersect(rect.shrink(2.0));
    p.rect_filled(pill_rect, 6u8, bg);
    p.rect_stroke(pill_rect, 6u8, Stroke::new(1.0, border), StrokeKind::Inside);
    let text_pos = Pos2::new(
        pill_rect.center().x - galley.size().x * 0.5,
        pill_rect.center().y - galley.size().y * 0.5,
    );
    p.galley(text_pos, galley, fg);
}

/// Paint search highlights (active + passive) and active text selection rects for `page`.
pub(super) fn paint_search_and_selection(
    painter: &Painter,
    tab: &DocumentTab,
    page: PageIndex,
    pm: PageMetrics,
    screen_rect: Rect,
    render_theme: rpg_render::RenderTheme,
    quick_bar_anchor: &mut Option<Pos2>,
) {
    let cp = CanvasPalette::for_render_theme(render_theme);
    let rot = tab.layout.view_rotation;
    let start_idx = tab.search.hits.partition_point(|h| h.page < page);
    for (offset, hit) in tab.search.hits[start_idx..].iter().enumerate() {
        if hit.page != page {
            break;
        }
        let is_active = start_idx + offset == tab.search.active_hit;
        let color = if is_active { cp.found_active } else { cp.found };
        for r in &hit.rects {
            let sr = page_rect_to_screen_rot(
                *r,
                pm.width_pt,
                pm.height_pt,
                screen_rect,
                tab.layout.zoom,
                rot,
            );
            painter.rect_filled(sr, 2u8, color);
            if is_active {
                painter.rect_stroke(
                    sr,
                    2u8,
                    Stroke::new(1.5, cp.found_active_stroke),
                    StrokeKind::Outside,
                );
            }
        }
    }
    if let Some(sel) = &tab.selection {
        for r in sel.rects_for_page(page) {
            let sr = page_rect_to_screen_rot(
                *r,
                pm.width_pt,
                pm.height_pt,
                screen_rect,
                tab.layout.zoom,
                rot,
            );
            painter.rect_filled(sr, 2u8, cp.selection);
            if quick_bar_anchor.is_none() {
                *quick_bar_anchor = Some(Pos2::new(sr.center().x, sr.min.y));
            }
        }
    }
}

/// Trigger auto-OCR on likely scanned pages and optionally draw OCR bounding overlay boxes.
pub(super) fn handle_page_ocr_overlay(
    painter: &Painter,
    tab: &mut DocumentTab,
    page: PageIndex,
    pm: PageMetrics,
    screen_rect: Rect,
    ctx_in: &CanvasContext<'_>,
) {
    let Some(layer) = tab.page_text(page) else {
        return;
    };
    if ctx_in.auto_ocr
        && layer.is_likely_scanned()
        && !tab.ocr_requested.contains(&page)
        && !tab.ocr_completed.contains(&page)
        && !tab.ocr_failed.contains_key(&page)
    {
        tab.ocr_requested.insert(page);
        ctx_in.ocr_scheduler.enqueue(&tab.doc, page, true);
    }
    if ctx_in.show_ocr_overlay && layer.source == TextSource::Ocr {
        let rot = tab.layout.view_rotation;
        for line in &layer.lines {
            let sr = page_rect_to_screen_rot(
                line.rect,
                pm.width_pt,
                pm.height_pt,
                screen_rect,
                tab.layout.zoom,
                rot,
            );
            let stroke_col = if line.confidence.unwrap_or(1.0) >= 0.75 {
                ctx_in.env.palette.ocr_box_ok
            } else {
                ctx_in.env.palette.ocr_box_low
            };
            painter.rect_stroke(sr, 1u8, Stroke::new(1.2, stroke_col), StrokeKind::Outside);
        }
    }
}
