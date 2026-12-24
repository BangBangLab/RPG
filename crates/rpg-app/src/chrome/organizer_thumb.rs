//! Thumbnail rendering helper for [`super::organizer`] covering source PDF pages,
//! blank pages, inserted image pages (keyed by bounded content-hash LRU), and imported
//! external PDF pages rendered live from their `PdfDocument` handle.
//!
//! All overlays and fallback labels drawn directly on PDF paper strictly use
//! paper-keyed [`CanvasPalette`] tokens (`DESIGN_SYSTEM.md` §2.1b).

use crate::canvas::render::{RenderEnv, ThumbnailSpec, draw_or_enqueue_thumbnail};
use crate::commands::Cmd;
use crate::i18n::Locale;
use crate::tab::DocumentTab;
use crate::theme::CanvasPalette;
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Stroke, StrokeKind, Vec2};
use egui_phosphor::regular as ph;
use rpg_model::{DocRevision, PagePlanEntry, PageTransform, PdfRect, Rotation};
use std::sync::Arc;

#[derive(Clone, Copy)]
pub(super) struct CardSlot {
    pub idx: usize,
    pub total: usize,
    pub size: Vec2,
    pub can_assemble: bool,
    pub encrypted: bool,
}

fn fit_thumb_rect(slot: Rect, w_pt: f32, h_pt: f32) -> Rect {
    let s = (slot.width() / w_pt.max(1.0)).min(slot.height() / h_pt.max(1.0));
    Rect::from_center_size(slot.center(), Vec2::new(w_pt * s, h_pt * s))
}

/// Render the centered page thumbnail inside one slot using paper-keyed canvas tokens.
pub(super) fn paint_entry_thumbnail(
    ui: &egui::Ui,
    tab: &mut DocumentTab,
    entry: &PagePlanEntry,
    thumb_rect: Rect,
    env: &mut RenderEnv<'_>,
) -> Option<Rect> {
    let cp = CanvasPalette::for_render_theme(env.render_theme);
    match entry {
        PagePlanEntry::Source {
            source_page,
            extra_rotation,
            crop_override,
        } => paint_source_thumb(
            ui,
            tab,
            *source_page,
            *extra_rotation,
            *crop_override,
            thumb_rect,
            cp,
            env,
        ),
        PagePlanEntry::Blank {
            width_pt,
            height_pt,
        } => paint_blank_thumb(ui, *width_pt, *height_pt, thumb_rect, cp, env),
        PagePlanEntry::InsertedImage {
            width_pt,
            height_pt,
            image_bytes,
        } => paint_image_thumb(
            ui,
            tab,
            (*width_pt, *height_pt),
            image_bytes,
            thumb_rect,
            cp,
            env,
        ),
        PagePlanEntry::ExternalPdfPage {
            source_path,
            source_page,
            width_pt,
            height_pt,
            extra_rotation,
            crop_override,
        } => paint_external_thumb(
            ui,
            tab,
            (source_path, *source_page, *extra_rotation, *crop_override),
            (*width_pt, *height_pt),
            thumb_rect,
            cp,
            env,
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_source_thumb(
    ui: &egui::Ui,
    tab: &DocumentTab,
    source_page: rpg_model::PageIndex,
    extra_rotation: Rotation,
    crop_override: Option<PdfRect>,
    thumb_rect: Rect,
    cp: CanvasPalette,
    env: &mut RenderEnv<'_>,
) -> Option<Rect> {
    let Ok(pm) = tab.doc.page_metrics(source_page) else {
        return None;
    };
    let (w_pt, h_pt) = match extra_rotation {
        Rotation::Deg90 | Rotation::Deg270 => (pm.height_pt, pm.width_pt),
        _ => (pm.width_pt, pm.height_pt),
    };
    let draw_rect = fit_thumb_rect(thumb_rect, w_pt, h_pt);
    let painter = ui.painter();
    painter.rect_filled(draw_rect, 2u8, cp.paper_bg);
    draw_or_enqueue_thumbnail(
        ui,
        painter,
        &tab.doc,
        ThumbnailSpec {
            page: source_page,
            revision: tab.revision(),
            rect: draw_rect,
            max_side_px: 200.0,
            extra_rotation,
        },
        env,
    );
    if let Some(crop) = crop_override {
        let total_rot = Rotation::from_pdf_degrees(
            i32::from(pm.rotation.degrees()) + i32::from(extra_rotation.degrees()),
        );
        paint_crop_inset_indicator(
            painter,
            draw_rect,
            pm.crop_box,
            total_rot,
            crop,
            cp.canvas_accent,
        );
    }
    painter.rect_stroke(
        draw_rect,
        2u8,
        Stroke::new(1.0, env.palette.border),
        StrokeKind::Outside,
    );
    Some(draw_rect)
}

fn paint_blank_thumb(
    ui: &egui::Ui,
    width_pt: f32,
    height_pt: f32,
    thumb_rect: Rect,
    cp: CanvasPalette,
    env: &RenderEnv<'_>,
) -> Option<Rect> {
    let draw_rect = fit_thumb_rect(thumb_rect, width_pt, height_pt);
    let painter = ui.painter();
    painter.rect_filled(draw_rect, 2u8, cp.paper_bg);
    painter.rect_stroke(
        draw_rect,
        2u8,
        Stroke::new(1.2, cp.canvas_accent),
        StrokeKind::Inside,
    );
    painter.text(
        draw_rect.center(),
        Align2::CENTER_CENTER,
        env.locale.pick("空白页", "Blank Page"),
        FontId::proportional(13.0),
        cp.form_text_ink,
    );
    Some(draw_rect)
}

fn paint_image_thumb(
    ui: &egui::Ui,
    tab: &mut DocumentTab,
    size_pt: (f32, f32),
    image_bytes: &Arc<[u8]>,
    thumb_rect: Rect,
    cp: CanvasPalette,
    env: &RenderEnv<'_>,
) -> Option<Rect> {
    let draw_rect = fit_thumb_rect(thumb_rect, size_pt.0, size_pt.1);
    let painter = ui.painter();
    painter.rect_filled(draw_rect, 2u8, cp.paper_bg);
    if let Some(tex) = tab.get_org_image_texture(image_bytes) {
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
            env.locale.pick("图片页", "Image Page"),
            FontId::proportional(13.0),
            cp.form_text_ink,
        );
    }
    painter.rect_stroke(
        draw_rect,
        2u8,
        Stroke::new(1.2, env.palette.warn),
        StrokeKind::Outside,
    );
    Some(draw_rect)
}

fn paint_external_thumb(
    ui: &egui::Ui,
    tab: &DocumentTab,
    (source_path, source_page, extra_rotation, crop_override): (
        &std::path::Path,
        rpg_model::PageIndex,
        Rotation,
        Option<PdfRect>,
    ),
    size_pt: (f32, f32),
    thumb_rect: Rect,
    cp: CanvasPalette,
    env: &mut RenderEnv<'_>,
) -> Option<Rect> {
    let (w_pt, h_pt) = match extra_rotation {
        Rotation::Deg90 | Rotation::Deg270 => (size_pt.1, size_pt.0),
        _ => size_pt,
    };
    let draw_rect = fit_thumb_rect(thumb_rect, w_pt, h_pt);
    let painter = ui.painter();
    painter.rect_filled(draw_rect, 2u8, cp.paper_bg);
    if let Some(ext_doc) = tab.ext_pdf_docs.get(source_path) {
        draw_or_enqueue_thumbnail(
            ui,
            painter,
            ext_doc,
            ThumbnailSpec {
                page: source_page,
                revision: DocRevision(0),
                rect: draw_rect,
                max_side_px: 200.0,
                extra_rotation,
            },
            env,
        );
        if let Some(crop) = crop_override
            && let Ok(pm) = ext_doc.page_metrics(source_page)
        {
            let total_rot = Rotation::from_pdf_degrees(
                i32::from(pm.rotation.degrees()) + i32::from(extra_rotation.degrees()),
            );
            paint_crop_inset_indicator(
                painter,
                draw_rect,
                pm.crop_box,
                total_rot,
                crop,
                cp.canvas_accent,
            );
        }
    } else {
        painter.text(
            draw_rect.center(),
            Align2::CENTER_CENTER,
            format!(
                "{} P.{}",
                env.locale.pick("外部 PDF", "Ext PDF"),
                source_page.to_number()
            ),
            FontId::proportional(12.5),
            cp.edit_image_active,
        );
    }
    painter.rect_stroke(
        draw_rect,
        2u8,
        Stroke::new(1.5, env.palette.ok),
        StrokeKind::Outside,
    );
    Some(draw_rect)
}

fn paint_crop_inset_indicator(
    painter: &egui::Painter,
    draw_rect: Rect,
    base_box: PdfRect,
    total_rot: Rotation,
    crop: PdfRect,
    accent: Color32,
) {
    let tf = PageTransform::new(base_box, total_rot);
    let (dw, dh) = tf.display_size();
    let pr = tf.pdf_rect_to_page(crop);
    let fx0 = (pr.x0 / dw.max(1.0)).clamp(0.0, 0.95);
    let fx1 = (pr.x1 / dw.max(1.0)).clamp(fx0 + 0.05, 1.0);
    let fy0 = (pr.y0 / dh.max(1.0)).clamp(0.0, 0.95);
    let fy1 = (pr.y1 / dh.max(1.0)).clamp(fy0 + 0.05, 1.0);
    let inset = Rect::from_min_max(
        Pos2::new(
            draw_rect.left() + draw_rect.width() * fx0,
            draw_rect.top() + draw_rect.height() * fy0,
        ),
        Pos2::new(
            draw_rect.left() + draw_rect.width() * fx1,
            draw_rect.top() + draw_rect.height() * fy1,
        ),
    );
    painter.rect_stroke(inset, 1u8, Stroke::new(1.5, accent), StrokeKind::Inside);
}

pub(super) fn card_caption(
    idx: usize,
    entry: &PagePlanEntry,
    locale: Locale,
) -> (String, Option<String>) {
    match entry {
        PagePlanEntry::Source {
            source_page,
            extra_rotation,
            crop_override,
        } => {
            let badge = format_page_mods(*extra_rotation, crop_override.is_some());
            let cap = match locale {
                Locale::ZhCn => format!("第 {} 页 · P.{}", idx + 1, source_page.to_number()),
                Locale::En => format!("#{} · P.{}", idx + 1, source_page.to_number()),
            };
            (cap, badge)
        }
        PagePlanEntry::Blank { .. } => (
            match locale {
                Locale::ZhCn => format!("第 {} 页 · 空白页", idx + 1),
                Locale::En => format!("#{} · Blank", idx + 1),
            },
            None,
        ),
        PagePlanEntry::InsertedImage { .. } => (
            match locale {
                Locale::ZhCn => format!("第 {} 页 · 图片页", idx + 1),
                Locale::En => format!("#{} · Image", idx + 1),
            },
            None,
        ),
        PagePlanEntry::ExternalPdfPage {
            source_page,
            extra_rotation,
            crop_override,
            ..
        } => {
            let badge = format_page_mods(*extra_rotation, crop_override.is_some());
            let cap = match locale {
                Locale::ZhCn => format!("第 {} 页 · 外P.{}", idx + 1, source_page.to_number()),
                Locale::En => format!("#{} · Ext P.{}", idx + 1, source_page.to_number()),
            };
            (cap, badge)
        }
    }
}

fn format_page_mods(extra_rotation: Rotation, cropped: bool) -> Option<String> {
    match (extra_rotation != Rotation::Deg0, cropped) {
        (true, true) => Some(format!("+{}° {}", extra_rotation.degrees(), ph::CROP)),
        (true, false) => Some(format!("+{}°", extra_rotation.degrees())),
        (false, true) => Some(ph::CROP.to_owned()),
        (false, false) => None,
    }
}

pub(super) fn show_card_action_buttons(
    ui: &mut egui::Ui,
    slot: CardSlot,
    entry: &PagePlanEntry,
    locale: Locale,
) -> Option<Cmd> {
    let mut cmd = None;
    let rotatable = slot.can_assemble
        && matches!(
            entry,
            PagePlanEntry::Source { .. } | PagePlanEntry::ExternalPdfPage { .. }
        );
    let struct_ok = slot.can_assemble && !slot.encrypted;
    let locked_tip = locale.pick(
        "受限或加密文档需先解锁后才能调整页面结构",
        "Unlock encrypted or restricted PDF to modify pages",
    );
    let rot_dis_tip = if !slot.can_assemble {
        locked_tip
    } else {
        locale.pick(
            "空白页与图片页暂不支持旋转",
            "Blank and image pages cannot be rotated",
        )
    };
    let left_dis = if !struct_ok {
        locked_tip
    } else {
        locale.pick("已是第一页", "Already first page")
    };
    let right_dis = if !struct_ok {
        locked_tip
    } else {
        locale.pick("已是最后一页", "Already last page")
    };
    let del_dis = if !struct_ok {
        locked_tip
    } else {
        locale.pick("至少保留一页", "Cannot delete the last page")
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        for (en, sym, tip, dis_tip, action) in [
            (
                rotatable,
                ph::ARROW_COUNTER_CLOCKWISE,
                locale.pick("逆时针旋转 90°", "Rotate 90° CCW"),
                rot_dis_tip,
                Cmd::RotatePage(slot.idx, -90),
            ),
            (
                rotatable,
                ph::ARROW_CLOCKWISE,
                locale.pick("顺时针旋转 90°", "Rotate 90° CW"),
                rot_dis_tip,
                Cmd::RotatePage(slot.idx, 90),
            ),
            (
                struct_ok && slot.idx > 0,
                ph::ARROW_LEFT,
                locale.pick("前移一页", "Move Earlier"),
                left_dis,
                Cmd::MovePage(slot.idx, slot.idx.saturating_sub(1)),
            ),
            (
                struct_ok && slot.idx + 1 < slot.total,
                ph::ARROW_RIGHT,
                locale.pick("后移一页", "Move Later"),
                right_dis,
                Cmd::MovePage(slot.idx, slot.idx + 1),
            ),
            (
                struct_ok && slot.total > 1,
                ph::TRASH,
                locale.pick("删除此页", "Delete Page"),
                del_dis,
                Cmd::DeletePage(slot.idx),
            ),
        ] {
            if ui
                .add_enabled(en, egui::Button::new(sym).small())
                .on_hover_text(tip)
                .on_disabled_hover_text(dis_tip)
                .clicked()
            {
                cmd = Some(action);
            }
        }
    });
    cmd
}
