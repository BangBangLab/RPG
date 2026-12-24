//! Thumbnail rendering helper for [`super::organizer`] covering source PDF pages,
//! blank pages, inserted image pages (keyed by stable `Arc` pointer), and imported
//! external PDF pages rendered live from their `PdfDocument` handle.

use crate::canvas::render::{RenderEnv, ThumbnailSpec, draw_or_enqueue_thumbnail};
use crate::tab::DocumentTab;
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Stroke, StrokeKind, Vec2};
use rpg_model::{PagePlanEntry, Rotation};
use std::sync::Arc;

/// Render the centered page thumbnail inside one Organizer card slot.
pub(super) fn paint_entry_thumbnail(
    ui: &egui::Ui,
    tab: &DocumentTab,
    entry: &PagePlanEntry,
    thumb_rect: Rect,
    env: &mut RenderEnv<'_>,
) {
    let painter = ui.painter();
    let palette = env.palette;
    let locale = env.locale;
    match entry {
        PagePlanEntry::Source {
            source_page,
            extra_rotation,
            ..
        } => {
            if let Ok(pm) = tab.doc.page_metrics(*source_page) {
                let (w_pt, h_pt) = match extra_rotation {
                    Rotation::Deg90 | Rotation::Deg270 => (pm.height_pt, pm.width_pt),
                    _ => (pm.width_pt, pm.height_pt),
                };
                let s =
                    (thumb_rect.width() / w_pt.max(1.0)).min(thumb_rect.height() / h_pt.max(1.0));
                let draw_rect =
                    Rect::from_center_size(thumb_rect.center(), Vec2::new(w_pt * s, h_pt * s));
                painter.rect_filled(draw_rect, 2u8, Color32::WHITE);
                draw_or_enqueue_thumbnail(
                    ui,
                    painter,
                    &tab.doc,
                    ThumbnailSpec {
                        page: *source_page,
                        rect: draw_rect,
                        max_side_px: 200.0,
                        extra_rotation: *extra_rotation,
                    },
                    env,
                );
                painter.rect_stroke(
                    draw_rect,
                    2u8,
                    Stroke::new(1.0, palette.border),
                    StrokeKind::Outside,
                );
            }
        }
        PagePlanEntry::Blank {
            width_pt,
            height_pt,
        } => {
            let s = (thumb_rect.width() / width_pt.max(1.0))
                .min(thumb_rect.height() / height_pt.max(1.0));
            let draw_rect =
                Rect::from_center_size(thumb_rect.center(), Vec2::new(width_pt * s, height_pt * s));
            painter.rect_filled(draw_rect, 2u8, Color32::WHITE);
            painter.rect_stroke(
                draw_rect,
                2u8,
                Stroke::new(1.2, palette.accent),
                StrokeKind::Inside,
            );
            painter.text(
                draw_rect.center(),
                Align2::CENTER_CENTER,
                locale.pick("空白页", "Blank Page"),
                FontId::proportional(13.0),
                palette.text_muted,
            );
        }
        PagePlanEntry::InsertedImage {
            width_pt,
            height_pt,
            image_bytes,
        } => {
            let s = (thumb_rect.width() / width_pt.max(1.0))
                .min(thumb_rect.height() / height_pt.max(1.0));
            let draw_rect =
                Rect::from_center_size(thumb_rect.center(), Vec2::new(width_pt * s, height_pt * s));
            painter.rect_filled(draw_rect, 2u8, Color32::WHITE);
            let stable_key = Arc::as_ptr(image_bytes) as *const () as usize;
            if let Some(tex) = tab.inserted_img_textures.get(&stable_key) {
                painter.image(
                    tex.id(),
                    draw_rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            } else {
                painter.text(
                    draw_rect.center(),
                    Align2::CENTER_CENTER,
                    locale.pick("图片页", "Image Page"),
                    FontId::proportional(13.0),
                    Color32::from_rgb(217, 119, 6),
                );
            }
            painter.rect_stroke(
                draw_rect,
                2u8,
                Stroke::new(1.2, Color32::from_rgb(217, 119, 6)),
                StrokeKind::Outside,
            );
        }
        PagePlanEntry::ExternalPdfPage {
            source_path,
            source_page,
            width_pt,
            height_pt,
            extra_rotation,
            ..
        } => {
            let (w_pt, h_pt) = match extra_rotation {
                Rotation::Deg90 | Rotation::Deg270 => (*height_pt, *width_pt),
                _ => (*width_pt, *height_pt),
            };
            let s = (thumb_rect.width() / w_pt.max(1.0)).min(thumb_rect.height() / h_pt.max(1.0));
            let draw_rect =
                Rect::from_center_size(thumb_rect.center(), Vec2::new(w_pt * s, h_pt * s));
            painter.rect_filled(draw_rect, 2u8, Color32::WHITE);
            if let Some(ext_doc) = tab.ext_pdf_docs.get(source_path) {
                draw_or_enqueue_thumbnail(
                    ui,
                    painter,
                    ext_doc,
                    ThumbnailSpec {
                        page: *source_page,
                        rect: draw_rect,
                        max_side_px: 200.0,
                        extra_rotation: *extra_rotation,
                    },
                    env,
                );
            } else {
                painter.text(
                    draw_rect.center(),
                    Align2::CENTER_CENTER,
                    format!(
                        "{} P.{}",
                        locale.pick("外部 PDF", "Ext PDF"),
                        source_page.to_number()
                    ),
                    FontId::proportional(12.5),
                    Color32::from_rgb(13, 148, 136),
                );
            }
            painter.rect_stroke(
                draw_rect,
                2u8,
                Stroke::new(1.5, Color32::from_rgb(13, 148, 136)),
                StrokeKind::Outside,
            );
        }
    }
}
