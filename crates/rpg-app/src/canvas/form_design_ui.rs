//! Visual AcroForm Designer canvas overlay (Acrobat "Prepare Form"):
//! - Click OR drag-to-size creation for Text, Checkbox, Radio, Choice, and Signature fields
//!   using dedicated `tab.form_create_draft` state (isolated from Annotate `draw_draft`).
//! - 8-point resize, alignment snap guides (4 pt tolerance), and rotation-aware keyboard nudge.
//! - Strictly paper-keyed [`CanvasPalette`] tokens & Phosphor icons (zero PDF `/FT` jargon).

use super::form_design_helpers::{
    SnapGuides, create_field_at, field_visual_style, handle_keyboard_nudge, paint_snap_guides,
    snap_move_rect,
};
use crate::canvas::box_handles::{
    compute_resized_rect, handle_cursor, hit_box_handle, paint_dashed_rect,
    paint_resize_handles_with_fill, rotate_box_handle, unrotate_box_handle,
};
use crate::canvas::form_atomic::add_form_widget_atomic;
use crate::canvas::layout::{page_rect_to_screen_rot, screen_to_page_rot};
use crate::commands::{Cmd, ContextMenuTarget, FormDesignTool, MenuKind, OpenMenu};
use crate::i18n::Locale;
use crate::tab::{BoxDragState, BoxHandle, DocumentTab};
use crate::theme::{CanvasPalette, glyph};
use eframe::egui::{self, Align2, CursorIcon, FontId, Pos2, Rect, Sense, Stroke};
use rpg_edit::SetFormFieldCmd;
use rpg_model::{FormWidget, PageIndex, PageMetrics, PagePoint, PageRect, Rotation};
use rpg_render::RenderTheme;

/// Geometry & tool snapshot passed to [`show_page_form_designer`].
#[derive(Clone, Copy)]
pub(crate) struct FormDesignArgs {
    pub page: PageIndex,
    pub metrics: PageMetrics,
    pub view_rotation: Rotation,
    pub page_screen: Rect,
    pub canvas_clip: Rect,
    pub zoom: f32,
    pub design_tool: FormDesignTool,
    pub can_design: bool,
    pub block_pointer: bool,
    pub render_theme: RenderTheme,
    pub locale: Locale,
}

/// Draw and handle visual AcroForm Designer interactions on `args.page`.
pub(crate) fn show_page_form_designer(
    ui: &mut egui::Ui,
    tab: &mut DocumentTab,
    args: FormDesignArgs,
) -> Option<Cmd> {
    let cp = CanvasPalette::for_render_theme(args.render_theme);
    let painter = ui.painter().with_clip_rect(args.canvas_clip);
    let page_bounds = PageRect::new(0.0, 0.0, args.metrics.width_pt, args.metrics.height_pt);

    if args.can_design && !args.block_pointer {
        handle_keyboard_nudge(ui, tab, args.page, page_bounds, args.view_rotation);
    }

    paint_designer_widgets(ui, &painter, tab, args, cp);
    paint_creation_preview(&painter, tab, args, cp);

    // Paint live snap guide hairlines whenever an active move drag snaps to a sibling on this page.
    if let Some(drag) = tab.form_drag.as_ref()
        && drag.page == args.page
        && drag.handle == BoxHandle::Move
    {
        let mut probe = drag.current_rect;
        let widgets = tab.overlay.page_form_widgets(args.page);
        let guides = snap_move_rect(&mut probe, tab.selected_form_key, &widgets, page_bounds);
        paint_snap_guides(&painter, &guides, args, cp);
    }

    if !args.can_design || args.block_pointer {
        return None;
    }

    let interact_rect = args.page_screen.intersect(args.canvas_clip);
    if !interact_rect.is_positive() {
        return None;
    }
    let id = ui.make_persistent_id(("rpg_form_design", args.page.0));
    let resp = ui.interact(interact_rect, id, Sense::click_and_drag());
    let Some(pos) = ui.input(|i| i.pointer.interact_pos()) else {
        if !ui.input(|i| i.pointer.primary_down()) {
            tab.form_create_draft = None;
        }
        return None;
    };
    let active_here = tab.form_drag.as_ref().is_some_and(|d| d.page == args.page)
        || tab
            .form_create_draft
            .is_some_and(|(p, _, _)| p == args.page);
    if !interact_rect.contains(pos) && !active_here {
        return None;
    }
    let page_pt = screen_to_page_rot(
        pos,
        args.metrics.width_pt,
        args.metrics.height_pt,
        args.page_screen,
        args.zoom,
        args.view_rotation,
    );

    if resp.secondary_clicked() {
        return handle_design_context_click(tab, args.page, page_pt, pos);
    }

    if tab.form_drag.as_ref().is_some_and(|d| d.page == args.page) {
        advance_form_drag(ui, tab, args, page_pt, page_bounds, &resp);
        return None;
    }

    if args.design_tool != FormDesignTool::Select {
        handle_field_placement_gesture(ui, tab, args, page_pt, page_bounds, &resp);
        return None;
    }

    handle_select_and_start_drag(ui, tab, args, pos, page_pt, &resp);
    None
}

fn paint_designer_widgets(
    ui: &egui::Ui,
    painter: &egui::Painter,
    tab: &DocumentTab,
    args: FormDesignArgs,
    cp: CanvasPalette,
) {
    for w in tab.overlay.page_form_widgets(args.page) {
        let key = w.session_key();
        let is_sel = tab.selected_form_key == Some(key);
        let draw_rect = if is_sel
            && let Some(drag) = &tab.form_drag
            && drag.page == args.page
        {
            drag.current_rect
        } else {
            w.rect
        };
        let sr = page_rect_to_screen_rot(
            draw_rect,
            args.metrics.width_pt,
            args.metrics.height_pt,
            args.page_screen,
            args.zoom,
            args.view_rotation,
        );
        if !sr.intersects(args.canvas_clip) {
            continue;
        }
        let (fill, accent, icon) = field_visual_style(&w.kind, is_sel, cp);
        painter.rect_filled(sr, 2u8, fill);
        paint_dashed_rect(
            painter,
            sr,
            Stroke::new(if is_sel { 2.0 } else { 1.2 }, accent),
            !is_sel,
        );

        let inner_clip = sr
            .shrink2(egui::Vec2::new(8.0, 2.0))
            .intersect(args.canvas_clip);
        let box_painter = ui.painter().with_clip_rect(inner_clip);
        let icon_sz = (sr.height() * 0.50).clamp(9.0, 14.0);
        if sr.width() < 46.0 {
            glyph(&box_painter, sr.center(), icon, icon_sz, accent);
        } else {
            // Inset x0 by +11px so the left-middle resize handle never crowds the icon/label!
            let icon_cx = sr.min.x + 11.0 + icon_sz * 0.5;
            glyph(
                &box_painter,
                Pos2::new(icon_cx, sr.center().y),
                icon,
                icon_sz,
                accent,
            );
            let text_x = sr.min.x + 11.0 + icon_sz + 4.0;
            box_painter.text(
                Pos2::new(text_x, sr.center().y),
                Align2::LEFT_CENTER,
                &w.field_id.0,
                FontId::proportional((sr.height() * 0.44).clamp(8.5, 12.5)),
                accent,
            );
        }
        if is_sel {
            paint_resize_handles_with_fill(painter, sr, accent, cp.handle_fill);
        }
    }
}

fn paint_creation_preview(
    painter: &egui::Painter,
    tab: &DocumentTab,
    args: FormDesignArgs,
    cp: CanvasPalette,
) {
    if args.design_tool == FormDesignTool::Select {
        return;
    }
    let Some((page, a, b)) = tab.form_create_draft else {
        return;
    };
    if page != args.page {
        return;
    }
    let sr = page_rect_to_screen_rot(
        PageRect::new(a.x, a.y, b.x, b.y),
        args.metrics.width_pt,
        args.metrics.height_pt,
        args.page_screen,
        args.zoom,
        args.view_rotation,
    );
    painter.rect_filled(sr, 2u8, cp.form_design_text_bg);
    paint_dashed_rect(painter, sr, Stroke::new(1.6, cp.canvas_accent), true);
}

fn handle_design_context_click(
    tab: &mut DocumentTab,
    page: PageIndex,
    page_pt: PagePoint,
    pos: Pos2,
) -> Option<Cmd> {
    tab.flush_form_drafts();
    let hit_key = tab
        .overlay
        .page_form_widgets(page)
        .into_iter()
        .rev()
        .find(|w| w.rect.contains(page_pt))
        .map(FormWidget::session_key);
    if let Some(key) = hit_key {
        tab.selected_form_key = Some(key);
        return Some(Cmd::OpenMenu(OpenMenu {
            kind: MenuKind::Context(ContextMenuTarget::FormField(key)),
            anchor: pos,
            align_right: false,
        }));
    }
    Some(Cmd::OpenMenu(OpenMenu {
        kind: MenuKind::Context(ContextMenuTarget::CanvasBlank),
        anchor: pos,
        align_right: false,
    }))
}

fn advance_form_drag(
    ui: &egui::Ui,
    tab: &mut DocumentTab,
    args: FormDesignArgs,
    page_pt: PagePoint,
    page_bounds: PageRect,
    resp: &egui::Response,
) {
    if let Some(drag) = tab.form_drag.as_ref() {
        let mut rect = compute_resized_rect(
            drag.orig_rect,
            drag.handle,
            page_pt.x - drag.start_pt.x,
            page_pt.y - drag.start_pt.y,
            page_bounds,
            false,
        );
        if drag.handle == BoxHandle::Move {
            let widgets = tab.overlay.page_form_widgets(args.page);
            let _guides: SnapGuides =
                snap_move_rect(&mut rect, tab.selected_form_key, &widgets, page_bounds);
        }
        let handle = drag.handle;
        if let Some(d_mut) = tab.form_drag.as_mut() {
            d_mut.current_rect = rect;
        }
        let visual_handle = rotate_box_handle(handle, args.view_rotation);
        ui.ctx().set_cursor_icon(if handle == BoxHandle::Move {
            CursorIcon::Grabbing
        } else {
            handle_cursor(visual_handle)
        });
    }
    if (resp.drag_stopped() || !ui.input(|i| i.pointer.primary_down()))
        && let Some(done) = tab.form_drag.take()
        && done.current_rect != done.orig_rect
        && let Some(key) = tab.selected_form_key
        && let Some(mut w) = tab.overlay.form_widget(key).cloned()
    {
        w.rect = done.current_rect;
        tab.history
            .execute(Box::new(SetFormFieldCmd::new(w)), &mut tab.overlay);
    }
}

fn handle_field_placement_gesture(
    ui: &egui::Ui,
    tab: &mut DocumentTab,
    args: FormDesignArgs,
    page_pt: PagePoint,
    page_bounds: PageRect,
    resp: &egui::Response,
) {
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
    }
    if resp.drag_started() {
        tab.form_create_draft = Some((args.page, page_pt, page_pt));
        return;
    }
    if resp.dragged()
        && let Some((p, start, _)) = tab.form_create_draft
        && p == args.page
    {
        tab.form_create_draft = Some((p, start, page_pt));
        return;
    }
    if resp.drag_stopped()
        && let Some((p, start, end)) = tab.form_create_draft.take()
        && p == args.page
    {
        let dragged = PageRect::new(start.x, start.y, end.x, end.y);
        let custom_rect = (dragged.width() >= 16.0 && dragged.height() >= 12.0).then_some(dragged);
        tab.flush_form_drafts();
        let widget = create_field_at(
            tab,
            args.page,
            start,
            custom_rect,
            page_bounds,
            args.design_tool,
            args.locale,
        );
        let key = widget.session_key();
        add_form_widget_atomic(tab, widget);
        tab.selected_form_key = Some(key);
        return;
    }
    if resp.clicked() {
        tab.form_create_draft = None;
        tab.flush_form_drafts();
        let widget = create_field_at(
            tab,
            args.page,
            page_pt,
            None,
            page_bounds,
            args.design_tool,
            args.locale,
        );
        let key = widget.session_key();
        add_form_widget_atomic(tab, widget);
        tab.selected_form_key = Some(key);
    }
}

fn handle_select_and_start_drag(
    ui: &egui::Ui,
    tab: &mut DocumentTab,
    args: FormDesignArgs,
    pos: Pos2,
    page_pt: PagePoint,
    resp: &egui::Response,
) {
    if let Some(sel_key) = tab.selected_form_key
        && let Some(rect) = tab
            .overlay
            .form_widget(sel_key)
            .filter(|w| w.page == args.page)
            .map(|w| w.rect)
    {
        let sr = page_rect_to_screen_rot(
            rect,
            args.metrics.width_pt,
            args.metrics.height_pt,
            args.page_screen,
            args.zoom,
            args.view_rotation,
        );
        if let Some(screen_handle) = hit_box_handle(sr, pos) {
            let page_handle = unrotate_box_handle(screen_handle, args.view_rotation);
            ui.ctx().set_cursor_icon(handle_cursor(screen_handle));
            if resp.drag_started() {
                tab.form_drag = Some(BoxDragState {
                    handle: page_handle,
                    page: args.page,
                    start_pt: page_pt,
                    orig_rect: rect,
                    current_rect: rect,
                });
            }
            return;
        }
    }

    let hit_widget = tab
        .overlay
        .page_form_widgets(args.page)
        .into_iter()
        .rev()
        .find(|w| w.rect.contains(page_pt))
        .map(|w| (w.session_key(), w.rect));

    if hit_widget.is_some() && resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::Grab);
    }

    if resp.clicked() || resp.drag_started() {
        tab.flush_form_drafts();
        if let Some((key, rect)) = hit_widget {
            tab.selected_form_key = Some(key);
            if resp.drag_started() {
                tab.form_drag = Some(BoxDragState {
                    handle: BoxHandle::Move,
                    page: args.page,
                    start_pt: page_pt,
                    orig_rect: rect,
                    current_rect: rect,
                });
            }
        } else {
            tab.selected_form_key = None;
        }
    }
}
