//! Individual paper-keyed AcroForm widget renderers & editors (Text, Checkbox,
//! Radio, and Signature field; Choice dropdown lives in [`super::forms_choice`]).

use crate::canvas::form_atomic::build_radio_selection_batch;
use crate::i18n::Locale;
use crate::tab::DocumentTab;
use crate::theme::{CanvasPalette, Palette, glyph, with_alpha};
use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Pos2, Rect, Stroke, StrokeKind};
use egui_phosphor::regular as ph;
use rpg_model::{FormFieldKind, FormWidget};

pub(super) use super::forms_choice::show_choice_field;

#[derive(Clone, Copy)]
pub(super) struct FieldBox {
    pub screen_r: Rect,
    pub clip: Rect,
    pub zoom: f32,
    pub page_h_pt: f32,
    pub fill: Color32,
    pub border: Color32,
    pub read_only: bool,
    pub block_pointer: bool,
    pub skip_unfocused_paint: bool,
    pub cp: CanvasPalette,
    pub palette: Palette,
    pub locale: Locale,
}

pub(super) fn paint_field_frame(
    painter: &egui::Painter,
    fbox: FieldBox,
    focused: bool,
    required: bool,
    is_empty: bool,
) {
    let sw = if focused || required { 1.4 } else { 1.0 };
    let border = if focused {
        fbox.cp.canvas_accent
    } else {
        fbox.border
    };
    painter.rect_filled(fbox.screen_r, 2u8, fbox.fill);
    painter.rect_stroke(
        fbox.screen_r,
        2u8,
        Stroke::new(sw, border),
        StrokeKind::Inside,
    );
    if required && is_empty {
        paint_required_marker(painter, fbox.screen_r, fbox.cp.form_required_border);
    }
}

pub(super) fn paint_checkbox_visual(
    painter: &egui::Painter,
    sr: Rect,
    checked: bool,
    fill: Color32,
    border: Color32,
    cp: CanvasPalette,
) {
    let bg = if checked {
        cp.form_checkbox_checked_bg
    } else {
        fill
    };
    painter.rect_filled(sr, 2u8, bg);
    painter.rect_stroke(sr, 2u8, Stroke::new(1.2, border), StrokeKind::Inside);
    if checked {
        glyph(
            painter,
            sr.center(),
            ph::CHECK,
            (sr.height() * 0.72).clamp(10.0, 20.0),
            cp.form_checkbox_checked_fg,
        );
    }
}

pub(super) fn paint_radio_visual(
    painter: &egui::Painter,
    sr: Rect,
    is_on: bool,
    border: Color32,
    cp: CanvasPalette,
) {
    let r = (sr.width().min(sr.height()) * 0.45).max(4.0);
    painter.circle_filled(sr.center(), r, cp.paper_bg);
    painter.circle_stroke(sr.center(), r, Stroke::new(1.3, border));
    if is_on {
        painter.circle_filled(sr.center(), r * 0.55, cp.canvas_accent);
    }
}

pub(super) fn paint_signature_visual(
    painter: &egui::Painter,
    sr: Rect,
    label: &str,
    signed: bool,
    hovered: bool,
    cp: CanvasPalette,
) {
    let (bg, fg, icon) = if signed {
        (
            with_alpha(cp.form_sig_signed_bg, 190),
            cp.form_sig_signed_fg,
            ph::CHECK_CIRCLE,
        )
    } else {
        (
            with_alpha(cp.form_sig_unsigned_bg, 210),
            cp.form_sig_unsigned_fg,
            ph::SIGNATURE,
        )
    };
    let sw = if hovered { 1.8 } else { 1.3 };
    painter.rect_filled(sr, 3u8, bg);
    painter.rect_stroke(sr, 3u8, Stroke::new(sw, fg), StrokeKind::Inside);
    let icon_sz = (sr.height() * 0.36).clamp(11.0, 16.0);
    let txt_sz = (sr.height() * 0.34).clamp(9.0, 14.0);
    let clip_p = painter.with_clip_rect(sr.shrink(3.0).intersect(painter.clip_rect()));
    let galley = clip_p.layout_no_wrap(label.to_owned(), FontId::proportional(txt_sz), fg);
    let total_w = icon_sz + 5.0 + galley.size().x;
    let start_x = (sr.center().x - total_w * 0.5).max(sr.min.x + 6.0);
    glyph(
        &clip_p,
        Pos2::new(start_x + icon_sz * 0.5, sr.center().y),
        icon,
        icon_sz,
        fg,
    );
    clip_p.galley(
        Pos2::new(
            start_x + icon_sz + 5.0,
            sr.center().y - galley.size().y * 0.5,
        ),
        galley,
        fg,
    );
}

pub(super) fn show_radio(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    tab: &DocumentTab,
    widget: &FormWidget,
    fbox: FieldBox,
    radio: (&str, &Option<String>, &[String]),
) -> Option<Vec<FormWidget>> {
    let (option_value, selected, options) = radio;
    let id = ui.make_persistent_id(("rpg_radio", widget.session_key()));
    let sense = if fbox.block_pointer {
        egui::Sense::hover()
    } else {
        egui::Sense::click()
    };
    let mut resp = ui.interact(fbox.screen_r, id, sense);
    if !fbox.read_only && !fbox.block_pointer {
        resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    }
    let is_on = selected.as_deref() == Some(option_value);
    if !fbox.skip_unfocused_paint || (resp.hovered() && !fbox.read_only) {
        paint_radio_visual(painter, fbox.screen_r, is_on, fbox.border, fbox.cp);
    }
    if fbox.read_only || fbox.block_pointer || is_on || !resp.clicked() {
        return None;
    }
    build_radio_selection_batch(tab, widget, option_value, options)
}

pub(super) fn show_checkbox(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    widget: &FormWidget,
    fbox: FieldBox,
    checked: bool,
    on_state: &str,
) -> Option<FormWidget> {
    let id = ui.make_persistent_id(("rpg_cb", widget.session_key()));
    let sense = if fbox.block_pointer {
        egui::Sense::hover()
    } else {
        egui::Sense::click()
    };
    let mut resp = ui.interact(fbox.screen_r, id, sense);
    if !fbox.read_only && !fbox.block_pointer {
        resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    }
    if !fbox.skip_unfocused_paint || (resp.hovered() && !fbox.read_only) {
        paint_checkbox_visual(
            painter,
            fbox.screen_r,
            checked,
            fbox.fill,
            fbox.border,
            fbox.cp,
        );
    }
    if !fbox.read_only && !fbox.block_pointer && resp.clicked() {
        let mut next = widget.clone();
        next.kind = FormFieldKind::Checkbox {
            checked: !checked,
            on_state: on_state.to_owned(),
        };
        return Some(next);
    }
    None
}

pub(super) fn show_text_field(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    widget: &FormWidget,
    fbox: FieldBox,
) -> Option<FormWidget> {
    let FormFieldKind::Text {
        value,
        multiline,
        max_len,
    } = &widget.kind
    else {
        return None;
    };
    let tx_id = ui.make_persistent_id(("rpg_tx", widget.session_key()));
    let is_focused = ui.ctx().memory(|m| m.has_focus(tx_id));
    if fbox.skip_unfocused_paint && !is_focused {
        if fbox.read_only || fbox.block_pointer {
            return None;
        }
        let resp = ui
            .interact(fbox.screen_r, tx_id, egui::Sense::click())
            .on_hover_cursor(CursorIcon::Text);
        if resp.hovered() {
            painter.rect_stroke(
                fbox.screen_r,
                2u8,
                Stroke::new(1.0, fbox.border),
                StrokeKind::Inside,
            );
        }
        if resp.clicked() || resp.has_focus() {
            ui.ctx().memory_mut(|m| m.request_focus(tx_id));
        }
        return None;
    }

    paint_field_frame(
        painter,
        fbox,
        is_focused,
        widget.required,
        value.trim().is_empty(),
    );

    let font_size = if *multiline {
        (11.0 * fbox.zoom).clamp(9.0, 18.0)
    } else {
        (fbox.page_h_pt * fbox.zoom * 0.56).clamp(9.0, 22.0)
    };
    let mut buf = value.clone();
    let inner_r = fbox.screen_r.shrink2(egui::Vec2::new(6.0, 2.0));
    let mut edit_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner_r)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    edit_ui.set_clip_rect(fbox.screen_r.intersect(fbox.clip));
    let edit = if *multiline {
        egui::TextEdit::multiline(&mut buf)
    } else {
        egui::TextEdit::singleline(&mut buf)
    };
    let resp = edit_ui.add_enabled(
        !fbox.read_only && !fbox.block_pointer,
        edit.id(tx_id)
            .font(FontId::proportional(font_size))
            .text_color(fbox.cp.form_text_ink)
            .frame(egui::Frame::NONE)
            .desired_width(inner_r.width().max(24.0)),
    );
    if resp.changed() {
        if let Some(limit) = *max_len {
            buf = buf.chars().take(limit).collect();
        }
        let mut next = widget.clone();
        next.kind = FormFieldKind::Text {
            value: buf,
            multiline: *multiline,
            max_len: *max_len,
        };
        return Some(next);
    }
    None
}

pub(super) fn show_signature_field(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    widget: &FormWidget,
    fbox: FieldBox,
    signed: bool,
) -> bool {
    let id = ui.make_persistent_id(("rpg_sig_fld", widget.session_key()));
    let sense = if fbox.block_pointer {
        egui::Sense::hover()
    } else {
        egui::Sense::click()
    };
    let resp = ui.interact(fbox.screen_r, id, sense);
    if !fbox.skip_unfocused_paint || !signed || resp.hovered() {
        paint_signature_visual(
            painter,
            fbox.screen_r,
            &widget.label,
            signed,
            resp.hovered(),
            fbox.cp,
        );
    }
    !signed
        && !fbox.block_pointer
        && resp
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(fbox.locale.pick(
                "点击前往「安全」工作台签署此签名域",
                "Click to sign this field in Security Studio",
            ))
            .clicked()
}

fn paint_required_marker(painter: &egui::Painter, r: Rect, color: Color32) {
    painter.text(
        Pos2::new(r.right() - 4.0, r.top() + 3.0),
        Align2::RIGHT_TOP,
        "*",
        FontId::proportional(12.0),
        color,
    );
}
