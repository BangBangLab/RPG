//! Geometry helpers, alignment snap guides, rotation-aware keyboard nudging,
//! and widget creation/styling for [`super::form_design_ui`].

use super::form_design_ui::FormDesignArgs;
use crate::canvas::layout::page_pt_to_screen_rot;
use crate::commands::FormDesignTool;
use crate::i18n::Locale;
use crate::tab::DocumentTab;
use crate::theme::{CanvasPalette, with_alpha};
use eframe::egui::{self, Color32, Key, Modifiers, Stroke};
use egui_phosphor::regular as ph;
use rpg_edit::SetFormFieldCmd;
use rpg_model::{FormFieldId, FormFieldKind, FormWidget, PageIndex, PagePoint, PageRect, Rotation};

const SNAP_TOL_PT: f32 = 4.0;

#[derive(Default)]
pub(super) struct SnapGuides {
    pub vertical_x: Option<f32>,
    pub horizontal_y: Option<f32>,
}

pub(super) fn snap_move_rect(
    rect: &mut PageRect,
    sel_key: Option<u64>,
    widgets: &[&FormWidget],
    bounds: PageRect,
) -> SnapGuides {
    let mut best_dx: Option<(f32, f32, f32)> = None;
    let mut best_dy: Option<(f32, f32, f32)> = None;
    let (rw, rh) = (rect.width(), rect.height());
    let my_xs = [rect.x0, (rect.x0 + rect.x1) * 0.5, rect.x1];
    let my_ys = [rect.y0, (rect.y0 + rect.y1) * 0.5, rect.y1];

    for other in widgets {
        if Some(other.session_key()) == sel_key {
            continue;
        }
        for ox in [
            other.rect.x0,
            (other.rect.x0 + other.rect.x1) * 0.5,
            other.rect.x1,
        ] {
            for &mx in &my_xs {
                let d = ox - mx;
                if d.abs() <= SNAP_TOL_PT && best_dx.is_none_or(|(b, _, _)| d.abs() < b) {
                    best_dx = Some((d.abs(), d, ox));
                }
            }
        }
        for oy in [
            other.rect.y0,
            (other.rect.y0 + other.rect.y1) * 0.5,
            other.rect.y1,
        ] {
            for &my in &my_ys {
                let d = oy - my;
                if d.abs() <= SNAP_TOL_PT && best_dy.is_none_or(|(b, _, _)| d.abs() < b) {
                    best_dy = Some((d.abs(), d, oy));
                }
            }
        }
    }

    let mut guides = SnapGuides::default();
    if let Some((_, dx, gx)) = best_dx {
        let nx0 = (rect.x0 + dx).clamp(bounds.x0, (bounds.x1 - rw).max(bounds.x0));
        rect.x0 = nx0;
        rect.x1 = (nx0 + rw).min(bounds.x1);
        guides.vertical_x = Some(gx);
    }
    if let Some((_, dy, gy)) = best_dy {
        let ny0 = (rect.y0 + dy).clamp(bounds.y0, (bounds.y1 - rh).max(bounds.y0));
        rect.y0 = ny0;
        rect.y1 = (ny0 + rh).min(bounds.y1);
        guides.horizontal_y = Some(gy);
    }
    guides
}

pub(super) fn paint_snap_guides(
    painter: &egui::Painter,
    guides: &SnapGuides,
    args: FormDesignArgs,
    cp: CanvasPalette,
) {
    let st = Stroke::new(1.0, cp.form_design_snap_guide);
    if let Some(gx) = guides.vertical_x {
        let p0 = page_pt_to_screen_rot(
            PagePoint::new(gx, 0.0),
            args.metrics.width_pt,
            args.metrics.height_pt,
            args.page_screen,
            args.zoom,
            args.view_rotation,
        );
        let p1 = page_pt_to_screen_rot(
            PagePoint::new(gx, args.metrics.height_pt),
            args.metrics.width_pt,
            args.metrics.height_pt,
            args.page_screen,
            args.zoom,
            args.view_rotation,
        );
        painter.line_segment([p0, p1], st);
    }
    if let Some(gy) = guides.horizontal_y {
        let p0 = page_pt_to_screen_rot(
            PagePoint::new(0.0, gy),
            args.metrics.width_pt,
            args.metrics.height_pt,
            args.page_screen,
            args.zoom,
            args.view_rotation,
        );
        let p1 = page_pt_to_screen_rot(
            PagePoint::new(args.metrics.width_pt, gy),
            args.metrics.width_pt,
            args.metrics.height_pt,
            args.page_screen,
            args.zoom,
            args.view_rotation,
        );
        painter.line_segment([p0, p1], st);
    }
}

pub(super) fn handle_keyboard_nudge(
    ui: &egui::Ui,
    tab: &mut DocumentTab,
    page: PageIndex,
    bounds: PageRect,
    view_rotation: Rotation,
) {
    if ui.ctx().egui_wants_keyboard_input() {
        return;
    }
    let Some(sel_key) = tab.selected_form_key else {
        return;
    };
    let Some(mut w) = tab
        .overlay
        .form_widget(sel_key)
        .filter(|w| w.page == page)
        .cloned()
    else {
        return;
    };
    let (sx, sy) = ui.input_mut(|i| {
        let mut x = 0.0f32;
        let mut y = 0.0f32;
        for (key, vx, vy) in [
            (Key::ArrowLeft, -1.0, 0.0),
            (Key::ArrowRight, 1.0, 0.0),
            (Key::ArrowUp, 0.0, -1.0),
            (Key::ArrowDown, 0.0, 1.0),
        ] {
            if i.consume_key(Modifiers::SHIFT, key) {
                x += vx * 10.0;
                y += vy * 10.0;
            } else if i.consume_key(Modifiers::NONE, key) {
                x += vx;
                y += vy;
            }
        }
        (x, y)
    });
    if sx == 0.0 && sy == 0.0 {
        return;
    }
    // Map visual screen-space arrow direction into canonical page coordinates under view_rotation.
    let (dx, dy) = match view_rotation {
        Rotation::Deg0 => (sx, sy),
        Rotation::Deg90 => (sy, -sx),
        Rotation::Deg180 => (-sx, -sy),
        Rotation::Deg270 => (-sy, sx),
    };
    let (rw, rh) = (w.rect.width(), w.rect.height());
    let nx0 = (w.rect.x0 + dx).clamp(bounds.x0, (bounds.x1 - rw).max(bounds.x0));
    let ny0 = (w.rect.y0 + dy).clamp(bounds.y0, (bounds.y1 - rh).max(bounds.y0));
    let next_rect = PageRect::new(
        nx0,
        ny0,
        (nx0 + rw).min(bounds.x1),
        (ny0 + rh).min(bounds.y1),
    );
    if next_rect != w.rect {
        w.rect = next_rect;
        tab.history
            .execute(Box::new(SetFormFieldCmd::new(w)), &mut tab.overlay);
    }
}

pub(super) fn create_field_at(
    tab: &mut DocumentTab,
    page: PageIndex,
    pt: PagePoint,
    custom_rect: Option<PageRect>,
    bounds: PageRect,
    tool: FormDesignTool,
    locale: Locale,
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
        FormDesignTool::Choice => {
            let opt1 = locale.pick("选项 1", "Option 1").to_owned();
            let opt2 = locale.pick("选项 2", "Option 2").to_owned();
            let opt3 = locale.pick("选项 3", "Option 3").to_owned();
            (
                168.0,
                24.0,
                "dropdown",
                FormFieldKind::Choice {
                    selected: Some(opt1.clone()),
                    options: vec![opt1, opt2, opt3],
                    editable: false,
                },
            )
        }
        FormDesignTool::Signature => (
            190.0,
            54.0,
            "signature",
            FormFieldKind::SignaturePlaceholder { signed: false },
        ),
    };

    let rect = match custom_rect {
        Some(r) => PageRect::new(
            r.x0.clamp(bounds.x0, bounds.x1),
            r.y0.clamp(bounds.y0, bounds.y1),
            r.x1.clamp(bounds.x0, bounds.x1),
            r.y1.clamp(bounds.y0, bounds.y1),
        ),
        None => {
            let x0 = pt.x.clamp(bounds.x0, (bounds.x1 - w).max(bounds.x0));
            let y0 = pt.y.clamp(bounds.y0, (bounds.y1 - h).max(bounds.y0));
            PageRect::new(x0, y0, (x0 + w).min(bounds.x1), (y0 + h).min(bounds.y1))
        }
    };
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

pub(super) fn field_visual_style(
    kind: &FormFieldKind,
    selected: bool,
    cp: CanvasPalette,
) -> (Color32, Color32, &'static str) {
    let alpha = if selected { 205 } else { 145 };
    match kind {
        FormFieldKind::Text { .. } => (
            with_alpha(cp.form_design_text_bg, alpha),
            cp.canvas_accent,
            ph::TEXTBOX,
        ),
        FormFieldKind::Checkbox { .. } => (
            with_alpha(cp.form_design_checkbox_bg, alpha),
            cp.form_design_checkbox,
            ph::CHECK_SQUARE,
        ),
        FormFieldKind::Radio { .. } => (
            with_alpha(cp.form_design_radio_bg, alpha),
            cp.form_design_radio,
            ph::RADIO_BUTTON,
        ),
        FormFieldKind::Choice { .. } => (
            with_alpha(cp.form_design_choice_bg, alpha),
            cp.form_design_choice,
            ph::CARET_CIRCLE_DOWN,
        ),
        FormFieldKind::SignaturePlaceholder { .. } => (
            with_alpha(cp.form_sig_unsigned_bg, alpha),
            cp.form_sig_unsigned_fg,
            ph::SIGNATURE,
        ),
    }
}
