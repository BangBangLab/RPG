//! Self-drawn rounded `egui::Area` dropdown popup rendered inside a SINGLE `Order::Foreground`
//! `Area` (transparent outside backdrop first, rounded menu card second — eliminating two-Area
//! z-order flips), with smart viewport clamping, upward flip, and `Esc` dismissal.

use super::{MenuContext, MenuEntry, build_entries};
use crate::commands::{Cmd, MenuKind, OpenMenu};
use crate::theme::{Palette, divider_h, font, glyph, mono, short, text_width};
use eframe::egui::{
    self, Align2, Area, CursorIcon, Frame, Id, Key, LayerId, Modifiers, Order, Rect, Sense, Stroke,
    Ui, UiBuilder, Vec2, pos2, vec2,
};
use egui_phosphor::regular as ph;

const ROW_H: f32 = 32.0;
const DIVIDER_H: f32 = 9.0;
const INSET: f32 = 7.0;

fn compute_popup_rect(
    screen: Rect,
    menu: &OpenMenu,
    entries: &[MenuEntry],
    preferred_w: f32,
) -> Rect {
    let room = screen.shrink(8.0);
    let min_w = match menu.kind {
        MenuKind::Zoom => 160.0,
        MenuKind::File | MenuKind::Docs | MenuKind::Context(_) => 228.0,
        _ => 220.0,
    };
    let w = room.width().min(preferred_w.clamp(min_w, 360.0));
    let content_h: f32 = entries
        .iter()
        .map(|e| ROW_H + if e.divider_before { DIVIDER_H } else { 0.0 })
        .sum();
    let h = (content_h + INSET * 2.0).min(room.height());

    let x = if menu.align_right {
        menu.anchor.x - w
    } else {
        menu.anchor.x
    }
    .clamp(room.left(), (room.right() - w).max(room.left()));

    let open_upward = menu.kind == MenuKind::Zoom
        || (room.bottom() - menu.anchor.y < h && menu.anchor.y - room.top() > h);
    let y = if open_upward {
        (menu.anchor.y - h).max(room.top())
    } else {
        menu.anchor.y.min((room.bottom() - h).max(room.top()))
    };

    Rect::from_min_size(pos2(x, y), vec2(w, h))
}

pub(crate) fn show_menu_popup(
    ui: &Ui,
    screen: Rect,
    open_menu: &mut Option<OpenMenu>,
    mctx: &MenuContext<'_>,
) -> Option<Cmd> {
    let menu = open_menu.clone()?;
    let ctx = ui.ctx();
    let t = mctx.palette;

    if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
        *open_menu = None;
        return None;
    }

    let entries = build_entries(&menu.kind, mctx);
    if entries.is_empty() {
        *open_menu = None;
        return None;
    }

    let preferred_w = entries.iter().fold(0.0_f32, |acc, e| {
        let lw = text_width(ui.painter(), &e.label, font(13.0));
        let sw = text_width(ui.painter(), e.shortcut, mono(11.5));
        acc.max(lw + sw + 82.0)
    });
    let rect = compute_popup_rect(screen, &menu, &entries, preferred_w);
    let area_id = Id::NULL.with(("rpg_popup_menu_unified", menu.kind.id_tag()));
    let layer = LayerId::new(Order::Foreground, area_id);
    let opening = !ctx.memory(|m| m.areas().visible_last_frame(&layer));

    // Single Order::Foreground Area allocates transparent backdrop FIRST and menu card SECOND
    // so menu items ALWAYS sit on top of the backdrop with zero two-Area z-order flip.
    let mut dismissed_by_backdrop = false;
    let mut chosen: Option<Cmd> = None;
    Area::new(area_id)
        .fixed_pos(screen.min)
        .default_size(screen.size())
        .order(Order::Foreground)
        .movable(false)
        .show(ctx, |ui| {
            let (_, bg_resp) = ui.allocate_exact_size(screen.size(), Sense::click_and_drag());
            if !opening
                && (bg_resp.clicked()
                    || bg_resp.secondary_clicked()
                    || bg_resp.middle_clicked()
                    || bg_resp.drag_started())
            {
                dismissed_by_backdrop = true;
            }
            // Middle shield absorbs clicks on card padding/dividers/disabled rows so they
            // never fall through to `bg_resp`, while menu rows rendered after sit on top.
            let _ = ui.interact(
                rect,
                ui.scope_id().with("rpg_popup_card_shield"),
                Sense::click_and_drag(),
            );

            ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
                Frame::popup(ui.style())
                    .fill(t.panel)
                    .inner_margin(6)
                    .corner_radius(10u8)
                    .stroke(Stroke::new(1.0, t.border))
                    .show(ui, |ui| {
                        ui.set_width((rect.width() - INSET * 2.0).max(40.0));
                        ui.set_height((rect.height() - INSET * 2.0).max(20.0));
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        let mut scroll = egui::ScrollArea::vertical().auto_shrink([false, false]);
                        if opening {
                            scroll = scroll.vertical_scroll_offset(0.0);
                        }
                        scroll.show(ui, |ui| {
                            for entry in &entries {
                                if let Some(c) = draw_menu_row(ui, entry, t) {
                                    chosen = Some(c);
                                }
                            }
                        });
                    });
            });
        });

    if chosen.is_some() {
        *open_menu = None;
        return chosen;
    }
    if dismissed_by_backdrop {
        *open_menu = None;
    }
    None
}

fn draw_menu_row(ui: &mut Ui, entry: &MenuEntry, t: Palette) -> Option<Cmd> {
    if entry.divider_before {
        let (dr, _) = ui.allocate_exact_size(vec2(ui.available_width(), DIVIDER_H), Sense::hover());
        divider_h(
            ui.painter(),
            dr.shrink2(vec2(6.0, 0.0)),
            dr.center().y,
            t.border,
        );
    }
    let sense = if entry.enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), sense);
    let resp = if entry.enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    };
    if entry.enabled && resp.hovered() {
        ui.painter().rect_filled(row, 6u8, t.hover);
    }
    let (icon_col, text_col) = if !entry.enabled {
        (t.muted, t.muted)
    } else if entry.checked {
        (t.accent, t.accent)
    } else {
        (t.minor, t.text)
    };
    glyph(
        ui.painter(),
        pos2(row.left() + 16.0, row.center().y),
        entry.icon,
        16.0,
        icon_col,
    );
    let shortcut_w = if entry.shortcut.is_empty() {
        0.0
    } else {
        text_width(ui.painter(), entry.shortcut, mono(11.5)) + 10.0
    };
    let check_w = if entry.checked { 20.0 } else { 0.0 };
    let right_pad = (shortcut_w + check_w + 10.0).max(10.0);
    short(
        ui.painter(),
        pos2(row.left() + 34.0, row.center().y),
        &entry.label,
        font(13.0),
        text_col,
        (row.width() - 36.0 - right_pad).max(20.0),
    );
    if entry.checked {
        glyph(
            ui.painter(),
            pos2(row.right() - 14.0, row.center().y),
            ph::CHECK,
            14.0,
            t.accent,
        );
    }
    if !entry.shortcut.is_empty() {
        let sx = row.right() - if entry.checked { 28.0 } else { 10.0 };
        ui.painter().text(
            pos2(sx, row.center().y),
            Align2::RIGHT_CENTER,
            entry.shortcut,
            mono(11.5),
            t.muted,
        );
    }
    (entry.enabled && resp.clicked()).then(|| entry.cmd.clone())
}
