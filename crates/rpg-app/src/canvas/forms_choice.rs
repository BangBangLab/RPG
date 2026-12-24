//! Self-drawn paper-keyed AcroForm Choice dropdown widget & `Palette`-styled popup
//! extracted from [`super::forms_widgets`] to keep each module focused and concise.

use super::forms_widgets::{FieldBox, paint_field_frame};
use crate::theme::{font, glyph, short, stroke};
use eframe::egui::{self, Align2, CursorIcon, FontId, Id, Pos2, Rect, Stroke};
use egui_phosphor::regular as ph;
use rpg_model::{FormFieldKind, FormWidget};

pub(super) fn show_choice_field(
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
    let key = widget.session_key();
    let open_id = Id::NULL.with(("rpg_ch_open", key));
    if fbox.block_pointer || fbox.read_only {
        ui.ctx().data_mut(|d| d.insert_temp(open_id, false));
    }
    let is_open = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(open_id).unwrap_or(false))
        && !fbox.read_only
        && !fbox.block_pointer;
    let ed_id = ui.make_persistent_id(("rpg_ch_ed", key));
    let ed_focused = *editable && ui.ctx().memory(|m| m.has_focus(ed_id));

    let trigger_id = ui.make_persistent_id(("rpg_ch_trig", key));
    let sense = if fbox.block_pointer || fbox.read_only {
        egui::Sense::hover()
    } else {
        egui::Sense::click()
    };
    let mut trig_resp = if *editable && !fbox.skip_unfocused_paint {
        let caret_r = Rect::from_min_max(
            Pos2::new(
                (fbox.screen_r.right() - 24.0).max(fbox.screen_r.left()),
                fbox.screen_r.top(),
            ),
            fbox.screen_r.max,
        );
        ui.interact(caret_r, trigger_id, sense)
    } else {
        ui.interact(fbox.screen_r, trigger_id, sense)
    };
    if !fbox.read_only && !fbox.block_pointer {
        trig_resp = trig_resp.on_hover_cursor(CursorIcon::PointingHand);
    }

    if fbox.skip_unfocused_paint && !is_open && !ed_focused {
        if !fbox.read_only && !fbox.block_pointer && trig_resp.hovered() {
            painter.rect_stroke(
                fbox.screen_r,
                2u8,
                Stroke::new(1.0, fbox.border),
                egui::StrokeKind::Inside,
            );
        }
        if !fbox.read_only && !fbox.block_pointer && trig_resp.clicked() {
            ui.ctx().data_mut(|d| d.insert_temp(open_id, true));
        }
        return None;
    }

    let font_size = (fbox.page_h_pt * fbox.zoom * 0.52).clamp(9.0, 20.0);
    paint_field_frame(
        painter,
        fbox,
        is_open || ed_focused,
        widget.required,
        selected.as_deref().unwrap_or("").trim().is_empty(),
    );
    let mut picked = selected.clone();
    paint_choice_contents(ui, painter, fbox, ed_id, *editable, font_size, &mut picked);

    let caret_pos = Pos2::new(fbox.screen_r.right() - 12.0, fbox.screen_r.center().y);
    glyph(
        painter,
        caret_pos,
        ph::CARET_DOWN,
        (font_size * 0.88).clamp(10.0, 14.0),
        fbox.cp.form_text_ink,
    );

    if trig_resp.clicked() && !fbox.read_only && !fbox.block_pointer {
        ui.ctx().data_mut(|d| d.insert_temp(open_id, !is_open));
    }
    if is_open {
        show_choice_dropdown_popup(ui.ctx(), key, open_id, fbox, options, &mut picked);
    }

    if picked != *selected && !fbox.read_only {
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

fn paint_choice_contents(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    fbox: FieldBox,
    ed_id: Id,
    editable: bool,
    font_size: f32,
    picked: &mut Option<String>,
) {
    if editable {
        let mut custom_buf = picked.clone().unwrap_or_default();
        let edit_r = Rect::from_min_max(
            fbox.screen_r.min + egui::Vec2::new(6.0, 2.0),
            Pos2::new(
                (fbox.screen_r.right() - 24.0).max(fbox.screen_r.left() + 20.0),
                fbox.screen_r.bottom() - 2.0,
            ),
        );
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(edit_r)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        child.set_clip_rect(edit_r.intersect(fbox.clip));
        if child
            .add_enabled(
                !fbox.read_only && !fbox.block_pointer,
                egui::TextEdit::singleline(&mut custom_buf)
                    .id(ed_id)
                    .font(FontId::proportional(font_size))
                    .text_color(fbox.cp.form_text_ink)
                    .frame(egui::Frame::NONE)
                    .desired_width(edit_r.width().max(20.0)),
            )
            .changed()
        {
            *picked = (!custom_buf.is_empty()).then_some(custom_buf);
        }
    } else {
        let txt_clip = Rect::from_min_max(
            fbox.screen_r.min + egui::Vec2::new(6.0, 1.0),
            Pos2::new(
                (fbox.screen_r.right() - 22.0).max(fbox.screen_r.left() + 12.0),
                fbox.screen_r.bottom() - 1.0,
            ),
        )
        .intersect(fbox.clip);
        let tp = painter.with_clip_rect(txt_clip);
        tp.text(
            Pos2::new(fbox.screen_r.left() + 6.0, fbox.screen_r.center().y),
            Align2::LEFT_CENTER,
            picked.as_deref().unwrap_or("—"),
            FontId::proportional(font_size),
            fbox.cp.form_text_ink,
        );
    }
}

fn show_choice_dropdown_popup(
    ctx: &egui::Context,
    key: u64,
    open_id: Id,
    fbox: FieldBox,
    options: &[String],
    picked: &mut Option<String>,
) {
    let t = fbox.palette;
    let popup_w = fbox.screen_r.width().clamp(120.0, 320.0);
    let est_h = (options.len().max(1) as f32 * 26.0 + 10.0).min(230.0);
    let vp = ctx.content_rect();
    let anchor_y = if fbox.screen_r.bottom() + 2.0 + est_h > vp.bottom() - 8.0
        && fbox.screen_r.top() - 2.0 - est_h >= vp.top() + 4.0
    {
        fbox.screen_r.top() - 2.0 - est_h
    } else {
        fbox.screen_r.bottom() + 2.0
    };
    let anchor_x = fbox.screen_r.left().clamp(
        vp.left() + 4.0,
        (vp.right() - popup_w - 4.0).max(vp.left() + 4.0),
    );
    let anchor = Pos2::new(anchor_x, anchor_y);
    let area_resp = egui::Area::new(Id::NULL.with(("rpg_ch_pop", key)))
        .fixed_pos(anchor)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            let mut close = false;
            egui::Frame::new()
                .fill(t.panel)
                .corner_radius(6u8)
                .inner_margin(egui::Margin::symmetric(4, 4))
                .stroke(Stroke::new(1.0, t.border))
                .shadow(egui::Shadow {
                    offset: [0, 3],
                    blur: 10,
                    spread: 0,
                    color: t.page_shadow,
                })
                .show(ui, |ui| {
                    ui.set_min_width(popup_w - 8.0);
                    egui::ScrollArea::vertical()
                        .id_salt(("rpg_ch_pop_scroll", key))
                        .max_height(220.0)
                        .show(ui, |ui| {
                            for opt in options {
                                let active = picked.as_deref() == Some(opt.as_str());
                                let (r, resp) = ui.allocate_exact_size(
                                    egui::Vec2::new(popup_w - 8.0, 26.0),
                                    egui::Sense::click(),
                                );
                                let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                                if active {
                                    ui.painter().rect_filled(r, 4u8, t.selected);
                                    stroke(ui.painter(), r, 4, t.marker);
                                } else if resp.hovered() {
                                    ui.painter().rect_filled(r, 4u8, t.hover);
                                }
                                short(
                                    ui.painter(),
                                    Pos2::new(r.left() + 8.0, r.center().y),
                                    opt,
                                    font(12.5),
                                    if active { t.ink } else { t.text },
                                    (popup_w - 22.0).max(40.0),
                                );
                                if resp.clicked() {
                                    *picked = Some(opt.clone());
                                    close = true;
                                }
                            }
                        });
                });
            close
        });
    let clicked_outside = ctx.input(|i| {
        i.pointer.primary_pressed()
            && i.pointer
                .interact_pos()
                .is_some_and(|p| !area_resp.response.rect.contains(p) && !fbox.screen_r.contains(p))
    });
    let esc = !crate::app::is_ime_busy(ctx)
        && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    if area_resp.inner || clicked_outside || esc {
        ctx.data_mut(|d| d.insert_temp(open_id, false));
    }
}
