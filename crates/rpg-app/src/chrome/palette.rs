//! Fuzzy searchable Command Palette (`Ctrl+Shift+P`) modal widget rendered inside a
//! single `Order::Middle` `Area` (dimmed `palette.backdrop` scrim + centered card),
//! immune to two-Area z-order inversion, with subsequence ranking, arrow auto-scroll,
//! full-row clickable entries, and unified CJK IME composition guard.

use super::palette_entries::{PALETTE_ENTRIES, PaletteEntry};
use crate::app::is_ime_busy;
use crate::commands::Cmd;
use crate::i18n::Locale;
use crate::theme::{Palette, font, glyph, mono, short};
use eframe::egui::{
    self, Align, Align2, Area, CursorIcon, Frame, Id, Key, Margin, Modifiers, Order, Rect, Sense,
    Stroke, UiBuilder, Vec2, pos2, vec2,
};
use egui_phosphor::regular as ph;

/// Compute a fuzzy subsequence match score (`None` if not all query chars appear in order).
#[must_use]
pub(crate) fn fuzzy_score(haystack: &str, needle: &str) -> Option<i32> {
    if needle.is_empty() {
        return Some(0);
    }
    let hay: Vec<char> = haystack.chars().flat_map(char::to_lowercase).collect();
    let ned: Vec<char> = needle.chars().flat_map(char::to_lowercase).collect();
    if ned.is_empty() {
        return Some(0);
    }
    let mut score = 0i32;
    let mut hi = 0usize;
    let mut prev_match: Option<usize> = None;
    for &nc in &ned {
        let mut found = None;
        while hi < hay.len() {
            if hay[hi] == nc {
                found = Some(hi);
                hi += 1;
                break;
            }
            hi += 1;
        }
        let pos = found?;
        score += 10;
        if pos == 0 {
            score += 24;
        } else if matches!(hay[pos - 1], ' ' | ':' | '/' | '(' | '-' | '：' | '（') {
            score += 16;
        }
        if let Some(prev) = prev_match {
            if pos == prev + 1 {
                score += 14;
            } else {
                score -= (pos - prev - 1).min(8) as i32;
            }
        }
        prev_match = Some(pos);
    }
    Some(score - (hay.len() as i32 / 8))
}

/// Interactive fuzzy Command Palette modal state.
#[derive(Default)]
pub(crate) struct CommandPalette {
    pub visible: bool,
    pub query: String,
    pub selected: usize,
    scroll_to_selected: bool,
}

impl CommandPalette {
    /// Open and focus the command palette.
    pub fn open(&mut self) {
        self.visible = true;
        self.query.clear();
        self.selected = 0;
        self.scroll_to_selected = true;
    }

    /// Close the command palette.
    pub fn close(&mut self) {
        self.visible = false;
        self.query.clear();
        self.selected = 0;
        self.scroll_to_selected = false;
    }

    /// Draw the palette modal inside a single `Order::Middle` `Area` (dimmed scrim + card).
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        locale: Locale,
        palette: Palette,
        allow_keyboard: bool,
    ) -> Option<Cmd> {
        if !self.visible {
            return None;
        }
        let ime_busy = is_ime_busy(ctx);
        let filtered = filter_and_rank_entries(self.query.trim());
        if !filtered.is_empty() {
            self.selected = self.selected.min(filtered.len() - 1);
        } else {
            self.selected = 0;
        }

        let mut chosen: Option<Cmd> = None;
        let mut close_now = false;

        if allow_keyboard {
            if ime_busy {
                // Swallow OS-leaked Enter/Escape while IME is composing/committing so
                // the singleline TextEdit never blurs mid-composition.
                ctx.input_mut(|i| {
                    let _ = i.consume_key(Modifiers::NONE, Key::Enter);
                    let _ = i.consume_key(Modifiers::NONE, Key::Escape);
                });
            } else {
                ctx.input_mut(|i| {
                    if i.consume_key(Modifiers::NONE, Key::Escape) {
                        close_now = true;
                    } else if i.consume_key(Modifiers::NONE, Key::ArrowDown) && !filtered.is_empty()
                    {
                        self.selected = (self.selected + 1) % filtered.len();
                        self.scroll_to_selected = true;
                    } else if i.consume_key(Modifiers::NONE, Key::ArrowUp) && !filtered.is_empty() {
                        self.selected = (self.selected + filtered.len() - 1) % filtered.len();
                        self.scroll_to_selected = true;
                    } else if i.consume_key(Modifiers::NONE, Key::Enter)
                        && let Some(entry) = filtered.get(self.selected)
                    {
                        chosen = Some(entry.cmd.clone());
                        close_now = true;
                    }
                });
            }
        }

        let screen = ctx.content_rect();
        let card_w = 520.0_f32.min((screen.width() - 32.0).max(260.0));
        let card_x = screen.center().x - card_w * 0.5;
        let card_y = screen.top() + 76.0;
        let card_max_h = (screen.bottom() - card_y - 24.0).max(160.0);
        let card_bounds = Rect::from_min_size(pos2(card_x, card_y), vec2(card_w, card_max_h));

        let card_rect_id = Id::NULL.with("rpg_command_palette_card_rect");
        let shield_rect = ctx
            .data(|d| d.get_temp::<Rect>(card_rect_id))
            .filter(|r| card_bounds.intersects(*r))
            .unwrap_or(card_bounds);

        // Single Area holds dimmed scrim first, tight card shield second, and interactive card last:
        // zero z-order flip and zero padding click-through!
        Area::new(Id::NULL.with("rpg_command_palette_area"))
            .fixed_pos(screen.min)
            .default_size(screen.size())
            .order(Order::Middle)
            .movable(false)
            .show(ctx, |ui| {
                ui.painter().rect_filled(screen, 0u8, palette.backdrop);
                let (_, bg_resp) = ui.allocate_exact_size(screen.size(), Sense::click_and_drag());
                if allow_keyboard
                    && (bg_resp.clicked()
                        || bg_resp.secondary_clicked()
                        || bg_resp.middle_clicked()
                        || bg_resp.drag_started())
                {
                    close_now = true;
                }
                let _ = ui.interact(
                    shield_rect,
                    ui.scope_id().with("rpg_palette_card_shield"),
                    Sense::click_and_drag(),
                );

                ui.scope_builder(UiBuilder::new().max_rect(card_bounds), |ui| {
                    let (out, painted_rect) =
                        self.draw_card(ui, &filtered, locale, palette, allow_keyboard);
                    ctx.data_mut(|d| d.insert_temp(card_rect_id, painted_rect));
                    if let Some(c) = out {
                        chosen = Some(c);
                        close_now = true;
                    }
                });
            });

        if close_now {
            self.close();
        }
        chosen
    }

    fn draw_card(
        &mut self,
        ui: &mut egui::Ui,
        filtered: &[&PaletteEntry],
        locale: Locale,
        palette: Palette,
        allow_keyboard: bool,
    ) -> (Option<Cmd>, Rect) {
        let mut chosen = None;
        let frame_resp = Frame::new()
            .fill(palette.panel)
            .stroke(Stroke::new(1.0, palette.border))
            .corner_radius(10u8)
            .inner_margin(Margin::same(10))
            .shadow(egui::Shadow {
                offset: [0, 8],
                blur: 24,
                spread: 0,
                color: palette.page_shadow,
            })
            .show(ui, |ui| {
                ui.set_width((ui.available_width()).max(220.0));
                ui.horizontal(|ui| {
                    let (icon_r, _) = ui.allocate_exact_size(vec2(22.0, 30.0), Sense::hover());
                    glyph(
                        ui.painter(),
                        icon_r.center(),
                        ph::MAGNIFYING_GLASS,
                        15.0,
                        palette.minor,
                    );
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.query)
                            .id(Id::NULL.with("rpg_command_palette_input"))
                            .hint_text(
                                locale.pick("输入关键词模糊搜索命令…", "Fuzzy search commands…"),
                            )
                            .margin(Margin::symmetric(10, 7))
                            .desired_width(f32::INFINITY),
                    );
                    if resp.changed() {
                        self.selected = 0;
                        self.scroll_to_selected = true;
                    }
                    if allow_keyboard {
                        resp.request_focus();
                    }
                });
                ui.add_space(6.0);
                ui.separator();
                ui.add_space(2.0);
                egui::ScrollArea::vertical()
                    .id_salt("rpg_palette_list")
                    .max_height(338.0)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(0.0, 2.0);
                        for (idx, entry) in filtered.iter().enumerate() {
                            let is_sel = idx == self.selected;
                            if draw_palette_row(
                                ui,
                                entry,
                                is_sel,
                                is_sel && self.scroll_to_selected,
                                locale,
                                palette,
                            ) {
                                chosen = Some(entry.cmd.clone());
                            }
                        }
                        self.scroll_to_selected = false;
                        if filtered.is_empty() {
                            ui.add_space(8.0);
                            ui.colored_label(
                                palette.muted,
                                locale.pick("未找到匹配命令", "No matching commands"),
                            );
                        }
                    });
            });
        (chosen, frame_resp.response.rect)
    }
}

fn filter_and_rank_entries(needle: &str) -> Vec<&'static PaletteEntry> {
    if needle.is_empty() {
        return PALETTE_ENTRIES.iter().collect();
    }
    let mut scored: Vec<(i32, usize, &'static PaletteEntry)> = PALETTE_ENTRIES
        .iter()
        .enumerate()
        .filter_map(|(idx, e)| {
            let best = match (fuzzy_score(e.zh, needle), fuzzy_score(e.en, needle)) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (Some(a), None) | (None, Some(a)) => Some(a),
                (None, None) => None,
            }?;
            Some((best, idx, e))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, _, e)| e).collect()
}

fn draw_palette_row(
    ui: &mut egui::Ui,
    entry: &PaletteEntry,
    is_sel: bool,
    scroll_into_view: bool,
    locale: Locale,
    t: Palette,
) -> bool {
    let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    if scroll_into_view {
        resp.scroll_to_me(Some(Align::Center));
    }
    if is_sel || resp.hovered() {
        ui.painter()
            .rect_filled(row, 6u8, if is_sel { t.selected } else { t.hover });
    }
    if is_sel {
        let bar = Rect::from_center_size(pos2(row.left() + 2.5, row.center().y), vec2(3.0, 14.0));
        ui.painter().rect_filled(bar, 2u8, t.accent);
    }
    let sc_w = if entry.shortcut.is_empty() {
        0.0
    } else {
        crate::theme::text_width(ui.painter(), entry.shortcut, mono(11.5)) + 16.0
    };
    short(
        ui.painter(),
        pos2(row.left() + 12.0, row.center().y),
        locale.pick(entry.zh, entry.en),
        font(13.0),
        if is_sel { t.accent } else { t.text },
        (row.width() - sc_w - 20.0).max(40.0),
    );
    if !entry.shortcut.is_empty() {
        ui.painter().text(
            pos2(row.right() - 10.0, row.center().y),
            Align2::RIGHT_CENTER,
            entry.shortcut,
            mono(11.5),
            t.muted,
        );
    }
    resp.clicked()
}
