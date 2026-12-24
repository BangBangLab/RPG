//! Visual AcroForm Designer canvas overlay (Acrobat "Prepare Form").
//!
//! Lets users click/drag to place new Text, Checkbox, Radio, Dropdown Choice,
//! and Signature Placeholder fields on any PDF page, plus move and 8-point
//! resize existing or newly designed widgets with full undo/redo support.

use crate::canvas::box_handles::{
    compute_resized_rect, handle_cursor, hit_box_handle, paint_dashed_rect, paint_resize_handles,
};
use crate::canvas::layout::{page_rect_to_screen, screen_to_page};
use crate::commands::FormDesignTool;
use crate::tab::{BoxDragState, BoxHandle, DocumentTab};
use crate::theme::Palette;
use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Pos2, Rect, Sense, Stroke};
use rpg_edit::{AddFormFieldCmd, SetFormBatchCmd, SetFormFieldCmd};
use rpg_model::{FormFieldId, FormFieldKind, FormWidget, PageIndex, PagePoint, PageRect};

/// Geometry & tool snapshot passed to [`show_page_form_designer`].
#[derive(Clone, Copy)]
pub(crate) struct FormDesignArgs {
    pub page: PageIndex,
    pub page_screen: Rect,
    pub canvas_clip: Rect,
    pub zoom: f32,
    pub design_tool: FormDesignTool,
    pub can_design: bool,
    pub palette: Palette,
}

/// Draw and handle visual AcroForm Designer interactions on `args.page`.
pub(crate) fn show_page_form_designer(
    ui: &mut egui::Ui,
    tab: &mut DocumentTab,
    args: FormDesignArgs,
) {
    let painter = ui.painter().with_clip_rect(args.canvas_clip);
    let page_bounds = tab
        .doc
        .page_metrics(args.page)
        .map(|m| PageRect::new(0.0, 0.0, m.width_pt, m.height_pt))
        .unwrap_or_else(|_| PageRect::new(0.0, 0.0, 612.0, 792.0));

    let widgets: Vec<FormWidget> = tab
        .overlay
        .page_form_widgets(args.page)
        .into_iter()
        .cloned()
        .collect();

    // 1. Paint all existing and newly designed form widgets with clear badges & handles.
    for w in &widgets {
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
        let sr = page_rect_to_screen(draw_rect, args.page_screen, args.zoom);
        if !sr.intersects(args.canvas_clip) {
            continue;
        }
        let (fill, accent, badge) = field_visual_style(&w.kind, is_sel, args.palette);
        painter.rect_filled(sr, 2u8, fill);
        paint_dashed_rect(
            &painter,
            sr,
            Stroke::new(if is_sel { 2.0 } else { 1.2 }, accent),
            !is_sel,
        );

        // Clip field label cleanly inside box; for tiny checkboxes/radios show compact glyph only.
        let inner_clip = sr.shrink(1.5).intersect(args.canvas_clip);
        let box_painter = ui.painter().with_clip_rect(inner_clip);
        if sr.width() < 44.0 {
            box_painter.text(
                sr.center(),
                Align2::CENTER_CENTER,
                badge,
                FontId::proportional((sr.height() * 0.55).clamp(8.0, 12.0)),
                accent,
            );
        } else {
            let label = format!("{badge} {}", w.field_id.0);
            box_painter.text(
                Pos2::new(sr.min.x + 4.0, sr.center().y),
                Align2::LEFT_CENTER,
                label,
                FontId::proportional((sr.height() * 0.48).clamp(8.5, 12.5)),
                accent,
            );
        }

        if is_sel {
            paint_resize_handles(&painter, sr, accent);
        }
    }

    if !args.can_design {
        return;
    }

    let interact_rect = args.page_screen.intersect(args.canvas_clip);
    if !interact_rect.is_positive() {
        return;
    }
    let id = ui.make_persistent_id(("rpg_form_design", args.page.0));
    let resp = ui.interact(interact_rect, id, Sense::click_and_drag());
    let Some(pos) = ui.input(|i| i.pointer.interact_pos()) else {
        return;
    };
    if !interact_rect.contains(pos) && tab.form_drag.is_none() {
        return;
    }
    let page_pt = screen_to_page(pos, args.page_screen, args.zoom);

    // 2. Active move/resize gesture continuation.
    if let Some(drag) = tab.form_drag.as_mut()
        && drag.page == args.page
    {
        drag.current_rect = compute_resized_rect(
            drag.orig_rect,
            drag.handle,
            page_pt.x - drag.start_pt.x,
            page_pt.y - drag.start_pt.y,
            page_bounds,
            false,
        );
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
        return;
    }

    // 3. Field placement tool (click to drop a crisp Acrobat-sized field).
    if args.design_tool != FormDesignTool::Select {
        if resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        }
        if resp.clicked() {
            let widget = create_field_at(tab, args.page, page_pt, page_bounds, args.design_tool);
            let key = widget.session_key();
            let radio_group = matches!(widget.kind, FormFieldKind::Radio { .. })
                .then(|| widget.field_id.0.clone());
            tab.history
                .execute(Box::new(AddFormFieldCmd::new(widget)), &mut tab.overlay);
            if let Some(grp) = radio_group {
                sync_radio_group_options(tab, &grp);
            }
            tab.selected_form_key = Some(key);
        }
        return;
    }

    // 4. Select mode: resize handles on selected field, or click/drag any field.
    if let Some(sel_key) = tab.selected_form_key
        && let Some(w) = widgets.iter().find(|w| w.session_key() == sel_key)
    {
        let sr = page_rect_to_screen(w.rect, args.page_screen, args.zoom);
        if let Some(handle) = hit_box_handle(sr, pos) {
            ui.ctx().set_cursor_icon(handle_cursor(handle));
            if resp.drag_started() {
                tab.form_drag = Some(BoxDragState {
                    handle,
                    page: args.page,
                    start_pt: page_pt,
                    orig_rect: w.rect,
                    current_rect: w.rect,
                });
                return;
            }
        }
    }

    if resp.clicked() || resp.drag_started() {
        if let Some(w) = widgets.iter().rev().find(|w| w.rect.contains(page_pt)) {
            tab.selected_form_key = Some(w.session_key());
            if resp.drag_started() {
                tab.form_drag = Some(BoxDragState {
                    handle: BoxHandle::Move,
                    page: args.page,
                    start_pt: page_pt,
                    orig_rect: w.rect,
                    current_rect: w.rect,
                });
            }
        } else {
            tab.selected_form_key = None;
        }
    }
}

fn create_field_at(
    tab: &mut DocumentTab,
    page: PageIndex,
    pt: PagePoint,
    bounds: PageRect,
    tool: FormDesignTool,
) -> FormWidget {
    let draft_id = tab.overlay.alloc_form_draft_id();
    let (w, h, prefix, kind) = match tool {
        FormDesignTool::Text | FormDesignTool::Select => (
            180.0f32,
            24.0f32,
            "text_field",
            FormFieldKind::Text {
                value: String::new(),
                multiline: false,
                max_len: None,
            },
        ),
        FormDesignTool::Checkbox => (
            18.0,
            18.0,
            "checkbox",
            FormFieldKind::Checkbox {
                checked: false,
                on_state: "Yes".to_owned(),
            },
        ),
        FormDesignTool::Radio => (
            18.0,
            18.0,
            "radio_group",
            FormFieldKind::Radio {
                option_value: format!("Opt{draft_id}"),
                selected: None,
                options: vec![format!("Opt{draft_id}")],
            },
        ),
        FormDesignTool::Choice => (
            168.0,
            24.0,
            "dropdown",
            FormFieldKind::Choice {
                selected: Some("Option 1".to_owned()),
                options: vec![
                    "Option 1".to_owned(),
                    "Option 2".to_owned(),
                    "Option 3".to_owned(),
                ],
                editable: false,
            },
        ),
        FormDesignTool::Signature => (
            190.0,
            54.0,
            "signature",
            FormFieldKind::SignaturePlaceholder { signed: false },
        ),
    };

    let x0 = pt.x.clamp(bounds.x0, (bounds.x1 - w).max(bounds.x0));
    let y0 = pt.y.clamp(bounds.y0, (bounds.y1 - h).max(bounds.y0));
    let rect = PageRect::new(x0, y0, (x0 + w).min(bounds.x1), (y0 + h).min(bounds.y1));

    let name = if tool == FormDesignTool::Radio {
        prefix.to_owned()
    } else {
        format!("{prefix}_{draft_id}")
    };

    FormWidget {
        field_id: FormFieldId(name.clone()),
        label: name,
        page,
        rect,
        kind,
        read_only: false,
        required: false,
        widget_obj_num: 0,
        parent_obj_num: None,
        draft_id: Some(draft_id),
    }
}

fn field_visual_style(
    kind: &FormFieldKind,
    selected: bool,
    palette: Palette,
) -> (Color32, Color32, &'static str) {
    let alpha = if selected { 190 } else { 135 };
    match kind {
        FormFieldKind::Text { .. } => (
            Color32::from_rgba_unmultiplied(219, 234, 254, alpha),
            palette.accent,
            "[Tx]",
        ),
        FormFieldKind::Checkbox { .. } => (
            Color32::from_rgba_unmultiplied(220, 252, 231, alpha),
            Color32::from_rgb(22, 163, 74),
            "[✓]",
        ),
        FormFieldKind::Radio { .. } => (
            Color32::from_rgba_unmultiplied(243, 232, 255, alpha),
            Color32::from_rgb(147, 51, 234),
            "(•)",
        ),
        FormFieldKind::Choice { .. } => (
            Color32::from_rgba_unmultiplied(254, 243, 199, alpha),
            Color32::from_rgb(217, 119, 6),
            "[▾]",
        ),
        FormFieldKind::SignaturePlaceholder { .. } => (
            Color32::from_rgba_unmultiplied(224, 231, 255, alpha),
            Color32::from_rgb(49, 46, 129),
            "[Sig]",
        ),
    }
}

/// Synchronize the `options` list across all radio buttons sharing `group_name`.
pub(crate) fn sync_radio_group_options(tab: &mut DocumentTab, group_name: &str) {
    let mut all_opts: Vec<String> = Vec::new();
    let mut members: Vec<FormWidget> = tab
        .overlay
        .form_widgets()
        .filter(|w| w.field_id.0 == group_name && matches!(w.kind, FormFieldKind::Radio { .. }))
        .cloned()
        .collect();
    if members.is_empty() {
        return;
    }
    for m in &members {
        if let FormFieldKind::Radio { option_value, .. } = &m.kind
            && !all_opts.contains(option_value)
        {
            all_opts.push(option_value.clone());
        }
    }
    let mut any_changed = false;
    for m in &mut members {
        if let FormFieldKind::Radio {
            options, selected, ..
        } = &mut m.kind
        {
            if *options != all_opts {
                *options = all_opts.clone();
                any_changed = true;
            }
            if let Some(sel) = selected.as_ref()
                && !all_opts.contains(sel)
            {
                *selected = None;
                any_changed = true;
            }
        }
    }
    if any_changed {
        tab.history
            .execute(Box::new(SetFormBatchCmd::new(members)), &mut tab.overlay);
    }
}
