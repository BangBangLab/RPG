//! Interactive AcroForm widget overlay painted and edited directly on PDF pages.

use crate::canvas::layout::page_rect_to_screen;
use crate::tab::DocumentTab;
use crate::theme::Palette;
use eframe::egui::{self, Align2, Color32, FontId, Rect, Stroke, StrokeKind};
use rpg_edit::{SetFormBatchCmd, SetFormFieldCmd};
use rpg_model::{FormFieldKind, FormWidget, PageIndex};

/// Parameter bundle describing one page's interactive AcroForm overlay geometry.
#[derive(Clone, Copy)]
pub(crate) struct FormOverlayArgs {
    pub page: PageIndex,
    pub page_screen: Rect,
    pub canvas_clip: Rect,
    pub zoom: f32,
    pub highlight_fields: bool,
    pub palette: Palette,
}

#[derive(Clone, Copy)]
struct FieldBox {
    screen_r: Rect,
    clip: Rect,
    fill: Color32,
    border: Color32,
    palette: Palette,
}

/// Draw and handle interactive AcroForm fields located on `args.page`.
pub(crate) fn show_page_forms(ui: &mut egui::Ui, tab: &mut DocumentTab, args: FormOverlayArgs) {
    let can_fill = tab.doc.security_info().can_fill_forms();
    let widgets: Vec<FormWidget> = tab
        .overlay
        .page_form_widgets(args.page)
        .into_iter()
        .cloned()
        .map(|mut w| {
            if !can_fill {
                w.read_only = true;
            }
            w
        })
        .collect();
    if widgets.is_empty() {
        return;
    }

    let mut single_updates: Vec<FormWidget> = Vec::new();
    let mut batch_updates: Vec<Vec<FormWidget>> = Vec::new();
    let fill = if args.highlight_fields {
        Color32::from_rgba_unmultiplied(219, 234, 254, 175)
    } else {
        Color32::from_rgba_unmultiplied(240, 246, 255, 110)
    };
    let border = if args.highlight_fields {
        args.palette.accent
    } else {
        Color32::from_rgb(138, 158, 192)
    };

    for widget in widgets {
        let screen_r = page_rect_to_screen(widget.rect, args.page_screen, args.zoom);
        if !screen_r.intersects(args.canvas_clip) {
            continue;
        }
        let painter = ui.painter().with_clip_rect(args.canvas_clip);
        let fbox = FieldBox {
            screen_r,
            clip: args.canvas_clip,
            fill,
            border,
            palette: args.palette,
        };

        match &widget.kind {
            FormFieldKind::Checkbox { checked, on_state } => {
                if let Some(next) = show_checkbox(ui, &painter, &widget, fbox, *checked, on_state) {
                    single_updates.push(next);
                }
            }
            FormFieldKind::Radio {
                option_value,
                selected,
                options,
            } => {
                let id = ui.make_persistent_id(("rpg_radio", widget.session_key()));
                let resp = ui.interact(fbox.screen_r, id, egui::Sense::click());
                let is_on = selected.as_deref() == Some(option_value.as_str());
                let r = (fbox.screen_r.width().min(fbox.screen_r.height()) * 0.45).max(4.0);
                painter.circle_filled(fbox.screen_r.center(), r, Color32::WHITE);
                painter.circle_stroke(fbox.screen_r.center(), r, Stroke::new(1.3, fbox.border));
                if is_on {
                    painter.circle_filled(fbox.screen_r.center(), r * 0.55, fbox.palette.accent);
                }
                if !widget.read_only && !is_on && resp.clicked() {
                    let sib_opts: Vec<String> = tab
                        .overlay
                        .form_widgets()
                        .filter(|w| w.field_id == widget.field_id)
                        .filter_map(|w| match &w.kind {
                            FormFieldKind::Radio { option_value, .. } => Some(option_value.clone()),
                            _ => None,
                        })
                        .collect();
                    let merged_opts = if sib_opts.is_empty() {
                        options.clone()
                    } else {
                        sib_opts
                    };
                    let group: Vec<FormWidget> = tab
                        .overlay
                        .form_widgets()
                        .filter(|w| w.field_id == widget.field_id)
                        .cloned()
                        .map(|mut sib| {
                            if let FormFieldKind::Radio {
                                option_value: sib_opt,
                                ..
                            } = &sib.kind
                            {
                                sib.kind = FormFieldKind::Radio {
                                    option_value: sib_opt.clone(),
                                    selected: Some(option_value.clone()),
                                    options: merged_opts.clone(),
                                };
                            }
                            sib
                        })
                        .collect();
                    if !group.is_empty() {
                        batch_updates.push(group);
                    }
                }
            }
            FormFieldKind::Text { .. } => {
                if let Some(next) = show_text_field(ui, &painter, &widget, fbox) {
                    single_updates.push(next);
                }
            }
            FormFieldKind::Choice { .. } => {
                if let Some(next) = show_choice_field(ui, &painter, &widget, fbox) {
                    single_updates.push(next);
                }
            }
            FormFieldKind::SignaturePlaceholder { signed } => {
                let bg = if *signed {
                    Color32::from_rgba_unmultiplied(220, 252, 231, 150)
                } else {
                    Color32::from_rgba_unmultiplied(224, 231, 255, 165)
                };
                let stroke_col = if *signed {
                    Color32::from_rgb(22, 163, 74)
                } else {
                    Color32::from_rgb(49, 46, 129)
                };
                painter.rect_filled(fbox.screen_r, 3u8, bg);
                painter.rect_stroke(
                    fbox.screen_r,
                    3u8,
                    Stroke::new(1.3, stroke_col),
                    StrokeKind::Inside,
                );
                let text = if *signed {
                    format!("✓ {}", widget.label)
                } else {
                    format!("✍ {}", widget.label)
                };
                painter.text(
                    fbox.screen_r.center(),
                    Align2::CENTER_CENTER,
                    text,
                    FontId::proportional((fbox.screen_r.height() * 0.34).clamp(9.0, 14.0)),
                    stroke_col,
                );
            }
        }
    }

    for next in single_updates {
        tab.history
            .execute(Box::new(SetFormFieldCmd::new(next)), &mut tab.overlay);
    }
    for group in batch_updates {
        tab.history
            .execute(Box::new(SetFormBatchCmd::new(group)), &mut tab.overlay);
    }
}

fn show_checkbox(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    widget: &FormWidget,
    fbox: FieldBox,
    checked: bool,
    on_state: &str,
) -> Option<FormWidget> {
    let id = ui.make_persistent_id(("rpg_cb", widget.session_key()));
    let resp = ui.interact(fbox.screen_r, id, egui::Sense::click());
    let bg = if checked {
        fbox.palette.accent
    } else {
        fbox.fill
    };
    painter.rect_filled(fbox.screen_r, 2u8, bg);
    painter.rect_stroke(
        fbox.screen_r,
        2u8,
        Stroke::new(1.2, fbox.border),
        StrokeKind::Inside,
    );
    if checked {
        painter.text(
            fbox.screen_r.center(),
            Align2::CENTER_CENTER,
            "✓",
            FontId::proportional((fbox.screen_r.height() * 0.78).clamp(10.0, 22.0)),
            Color32::WHITE,
        );
    }
    if !widget.read_only && resp.clicked() {
        let mut next = widget.clone();
        next.kind = FormFieldKind::Checkbox {
            checked: !checked,
            on_state: on_state.to_owned(),
        };
        return Some(next);
    }
    None
}

fn show_text_field(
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
    painter.rect_filled(fbox.screen_r, 2u8, fbox.fill);
    painter.rect_stroke(
        fbox.screen_r,
        2u8,
        Stroke::new(1.0, fbox.border),
        StrokeKind::Inside,
    );
    let mut buf = value.clone();
    let inner_r = fbox.screen_r.shrink2(egui::Vec2::new(6.0, 2.0));
    let mut edit_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner_r)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    edit_ui.set_clip_rect(fbox.screen_r.intersect(fbox.clip));
    let resp = if *multiline {
        edit_ui.add_enabled(
            !widget.read_only,
            egui::TextEdit::multiline(&mut buf)
                .id_salt(("rpg_tx", widget.session_key()))
                .frame(egui::Frame::NONE)
                .desired_width(inner_r.width().max(24.0)),
        )
    } else {
        edit_ui.add_enabled(
            !widget.read_only,
            egui::TextEdit::singleline(&mut buf)
                .id_salt(("rpg_tx", widget.session_key()))
                .frame(egui::Frame::NONE)
                .desired_width(inner_r.width().max(24.0)),
        )
    };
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

fn show_choice_field(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    widget: &FormWidget,
    fbox: FieldBox,
) -> Option<FormWidget> {
    let FormFieldKind::Choice {
        selected,
        options,
        editable,
    } = &widget.kind
    else {
        return None;
    };
    painter.rect_filled(fbox.screen_r, 2u8, fbox.fill);
    painter.rect_stroke(
        fbox.screen_r,
        2u8,
        Stroke::new(1.0, fbox.border),
        StrokeKind::Inside,
    );
    let combo_r = fbox.screen_r.shrink2(egui::Vec2::new(2.0, 1.0));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(combo_r)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    child.set_clip_rect(fbox.screen_r.intersect(fbox.clip));
    let cur_label = selected.as_deref().unwrap_or("—");
    let mut picked = selected.clone();
    child.add_enabled_ui(!widget.read_only, |ui| {
        if *editable {
            let mut custom_buf = picked.clone().unwrap_or_default();
            let text_w = (combo_r.width() - 26.0).max(24.0);
            if ui
                .add(
                    egui::TextEdit::singleline(&mut custom_buf)
                        .id_salt(("rpg_ch_ed", widget.session_key()))
                        .frame(egui::Frame::NONE)
                        .desired_width(text_w),
                )
                .changed()
            {
                picked = if custom_buf.is_empty() {
                    None
                } else {
                    Some(custom_buf)
                };
            }
            egui::ComboBox::from_id_salt(("rpg_ch", widget.session_key()))
                .width(18.0)
                .selected_text("")
                .show_ui(ui, |ui| {
                    for opt in options {
                        if ui
                            .selectable_label(picked.as_deref() == Some(opt.as_str()), opt)
                            .clicked()
                        {
                            picked = Some(opt.clone());
                        }
                    }
                });
        } else {
            egui::ComboBox::from_id_salt(("rpg_ch", widget.session_key()))
                .width(combo_r.width().max(48.0))
                .selected_text(cur_label)
                .show_ui(ui, |ui| {
                    for opt in options {
                        if ui
                            .selectable_label(picked.as_deref() == Some(opt.as_str()), opt)
                            .clicked()
                        {
                            picked = Some(opt.clone());
                        }
                    }
                });
        }
    });
    if picked != *selected && !widget.read_only {
        let mut next = widget.clone();
        next.kind = FormFieldKind::Choice {
            selected: picked,
            options: options.clone(),
            editable: *editable,
        };
        return Some(next);
    }
    None
}
