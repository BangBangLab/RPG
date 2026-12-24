//! Synchronized dual-pane side-by-side Diff viewport with zoom, drag-pan,
//! loading spinner, and vector/visual highlight overlays split from [`super::diff`].

use crate::chrome::diff::DiffState;
use crate::i18n::Locale;
use crate::theme::{CanvasPalette, Palette, with_alpha};
use eframe::egui::{self, Color32, CursorIcon, Pos2, Rect, RichText, Stroke, TextureHandle, Vec2};
use egui_phosphor::regular as ph;
use rpg_model::{DiffReport, PageDiffStatus, PageRect};

pub(super) fn show_dual_viewport(
    ui: &mut egui::Ui,
    state: &mut DiffState,
    report: &DiffReport,
    locale: Locale,
    palette: Palette,
) {
    show_viewport_nav_and_zoom(ui, state, report, locale, palette);
    let slot = &report.pages[state.active_slot.min(report.pages.len() - 1)];
    ui.add_space(6.0);
    let pane_w = ((ui.available_width() - 10.0) * 0.5).max(200.0);
    let pane_h = (ui.available_height() - 12.0).max(260.0);

    let rects_a: Vec<PageRect> = slot
        .text_hunks
        .iter()
        .flat_map(|h| h.rects_a.iter().copied())
        .collect();
    let rects_b: Vec<PageRect> = slot
        .text_hunks
        .iter()
        .flat_map(|h| h.rects_b.iter().copied())
        .collect();

    let cp = CanvasPalette::for_render_theme(rpg_render::RenderTheme::Normal);
    let zoom = state.preview_zoom;
    let mut pan = state.preview_pan;
    let loading = state.preview_loading;

    ui.horizontal_top(|ui| {
        let base_title = locale.pick("基线文档 A", "Base Document A");
        let empty_a = locale.pick("此页为文档 B 新增", "Added in Document B");
        let empty_b = locale.pick("此页在文档 B 中已删除", "Removed in Document B");
        render_pane_box(
            ui,
            &PagePaneSpec {
                w: pane_w,
                h: pane_h,
                title: base_title,
                empty_note: empty_a,
                tex: state.tex_a.as_ref(),
                highlights: &rects_a,
                fill: with_alpha(cp.error_fg, 56),
                stroke: cp.error_fg,
                palette,
                loading,
                zoom,
            },
            &mut pan,
        );
        ui.add_space(10.0);
        if state.show_heatmap && state.tex_heatmap.is_some() {
            let vis_rects: Vec<PageRect> = slot.visual_regions.iter().map(|r| r.rect).collect();
            render_pane_box(
                ui,
                &PagePaneSpec {
                    w: pane_w,
                    h: pane_h,
                    title: locale.pick("视觉差异热力图", "Visual Diff Heatmap"),
                    empty_note: empty_b,
                    tex: state.tex_heatmap.as_ref(),
                    highlights: &vis_rects,
                    fill: with_alpha(cp.error_fg, 28),
                    stroke: cp.error_fg,
                    palette,
                    loading,
                    zoom,
                },
                &mut pan,
            );
        } else {
            let target_title = locale.pick("目标文档 B", "Target Document B");
            render_pane_box(
                ui,
                &PagePaneSpec {
                    w: pane_w,
                    h: pane_h,
                    title: target_title,
                    empty_note: empty_b,
                    tex: state.tex_b.as_ref(),
                    highlights: &rects_b,
                    fill: with_alpha(cp.edit_image_active, 56),
                    stroke: cp.edit_image_active,
                    palette,
                    loading,
                    zoom,
                },
                &mut pan,
            );
        }
    });
    state.preview_pan = pan;
}

fn show_viewport_nav_and_zoom(
    ui: &mut egui::Ui,
    state: &mut DiffState,
    report: &DiffReport,
    locale: Locale,
    palette: Palette,
) {
    let prev_target = (0..state.active_slot)
        .rev()
        .find(|&i| report.pages[i].status != PageDiffStatus::Identical);
    let next_target = ((state.active_slot + 1)..report.pages.len())
        .find(|&i| report.pages[i].status != PageDiffStatus::Identical);
    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                prev_target.is_some(),
                egui::Button::new(format!(
                    "{} {}",
                    ph::CARET_LEFT,
                    locale.pick("上一差异", "Prev Change")
                ))
                .small(),
            )
            .on_disabled_hover_text(locale.pick("已是首处差异", "Already at first change"))
            .clicked()
            && let Some(prev) = prev_target
        {
            switch_active_slot(state, prev);
        }
        if ui
            .add_enabled(
                next_target.is_some(),
                egui::Button::new(format!(
                    "{} {}",
                    locale.pick("下一差异", "Next Change"),
                    ph::CARET_RIGHT
                ))
                .small(),
            )
            .on_disabled_hover_text(locale.pick("已是末处差异", "Already at last change"))
            .clicked()
            && let Some(next) = next_target
        {
            switch_active_slot(state, next);
        }
        let slot = &report.pages[state.active_slot.min(report.pages.len() - 1)];
        ui.separator();
        let a_str = slot
            .page_a
            .map_or_else(|| "—".to_owned(), |p| format!("A P.{}", p.to_number()));
        let b_str = slot
            .page_b
            .map_or_else(|| "—".to_owned(), |p| format!("B P.{}", p.to_number()));
        ui.strong(format!(
            "{} {} / {}  ({a_str} {} {b_str})",
            locale.pick("对齐槽", "Slot"),
            state.active_slot + 1,
            report.pages.len(),
            ph::ARROWS_LEFT_RIGHT
        ));
        if let Some(sim) = slot.visual_similarity {
            ui.colored_label(palette.muted, format!("· {sim:.1}%"));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button(ph::PLUS).clicked() {
                state.preview_zoom = (state.preview_zoom * 1.25).min(3.0);
            }
            if ui
                .small_button(format!("{:.0}%", state.preview_zoom * 100.0))
                .on_hover_text(locale.pick("重置为 100%", "Reset zoom to 100%"))
                .clicked()
            {
                state.preview_zoom = 1.0;
                state.preview_pan = Vec2::ZERO;
            }
            if ui.small_button(ph::MINUS).clicked() {
                state.preview_zoom = (state.preview_zoom / 1.25).max(0.5);
                if state.preview_zoom <= 1.01 {
                    state.preview_pan = Vec2::ZERO;
                }
            }
        });
    });
}

pub(super) fn switch_active_slot(state: &mut DiffState, new_slot: usize) {
    if state.active_slot != new_slot {
        state.active_slot = new_slot;
        state.tex_a = None;
        state.tex_b = None;
        state.tex_heatmap = None;
        state.preview_loading = true;
        state.preview_pan = Vec2::ZERO;
    }
}

struct PagePaneSpec<'a> {
    w: f32,
    h: f32,
    title: &'a str,
    empty_note: &'a str,
    tex: Option<&'a (TextureHandle, [f32; 2])>,
    highlights: &'a [PageRect],
    fill: Color32,
    stroke: Color32,
    palette: Palette,
    loading: bool,
    zoom: f32,
}

fn render_pane_box(ui: &mut egui::Ui, spec: &PagePaneSpec<'_>, pan: &mut Vec2) {
    egui::Frame::new()
        .fill(spec.palette.panel)
        .stroke(Stroke::new(1.0, spec.palette.border))
        .corner_radius(8u8)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width((spec.w - 18.0).max(160.0));
            ui.set_min_height((spec.h - 18.0).max(200.0));
            ui.colored_label(
                spec.palette.muted,
                RichText::new(spec.title).strong().size(12.0),
            );
            ui.add_space(4.0);

            if spec.loading && spec.tex.is_none() {
                ui.add_space(80.0);
                ui.centered_and_justified(|ui| ui.spinner());
                return;
            }
            let Some((tex, [pt_w, pt_h])) = spec.tex else {
                ui.add_space(80.0);
                ui.centered_and_justified(|ui| {
                    ui.colored_label(spec.palette.muted, spec.empty_note);
                });
                return;
            };
            let avail_w = ui.available_width().max(120.0);
            let avail_h = (ui.available_height() - 4.0).max(180.0);
            let (vp, resp) =
                ui.allocate_exact_size(Vec2::new(avail_w, avail_h), egui::Sense::drag());
            let base_scale = (avail_w / pt_w.max(1.0)).min(avail_h / pt_h.max(1.0));
            let scale = base_scale * spec.zoom.clamp(0.5, 3.0);
            let draw_w = (pt_w * scale).max(1.0);
            let draw_h = (pt_h * scale).max(1.0);
            if spec.zoom > 1.01 {
                if resp.dragged() {
                    *pan += resp.drag_delta();
                    ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                } else if resp.hovered() {
                    ui.ctx().set_cursor_icon(CursorIcon::Grab);
                }
            }
            let max_pan_x = ((draw_w - avail_w) * 0.5).max(0.0);
            let max_pan_y = ((draw_h - avail_h) * 0.5).max(0.0);
            pan.x = pan.x.clamp(-max_pan_x, max_pan_x);
            pan.y = pan.y.clamp(-max_pan_y, max_pan_y);

            let rect = Rect::from_center_size(vp.center() + *pan, Vec2::new(draw_w, draw_h));
            let painter = ui.painter_at(vp);
            painter.image(
                tex.id(),
                rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
            painter.rect_stroke(
                rect,
                0.0,
                Stroke::new(1.0, spec.palette.border),
                egui::StrokeKind::Inside,
            );
            for hr in spec.highlights {
                let screen = Rect::from_min_max(
                    Pos2::new(rect.min.x + hr.x0 * scale, rect.min.y + hr.y0 * scale),
                    Pos2::new(rect.min.x + hr.x1 * scale, rect.min.y + hr.y1 * scale),
                );
                painter.rect_filled(screen, 2.0, spec.fill);
                painter.rect_stroke(
                    screen,
                    2.0,
                    Stroke::new(1.0, spec.stroke),
                    egui::StrokeKind::Outside,
                );
            }
        });
}
