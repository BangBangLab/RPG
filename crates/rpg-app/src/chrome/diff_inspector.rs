//! Right-hand Change List & Metadata Inspector for the Document Diff Studio.

use crate::chrome::diff::DiffState;
use crate::i18n::Locale;
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText, Stroke};
use egui_phosphor::regular as ph;
use rpg_model::{DiffReport, PageDiffStatus};

/// Render the scrollable Change List & Metadata Diff inspector panel.
pub(crate) fn show_change_inspector(
    ui: &mut egui::Ui,
    state: &mut DiffState,
    report: &DiffReport,
    locale: Locale,
    palette: Palette,
) {
    egui::Frame::new()
        .fill(palette.panel_bg)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(8u8)
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(format!(
                    "{} {}",
                    ph::LIST_BULLETS,
                    locale.pick("差异变更列表", "Change List")
                ))
                .strong()
                .size(14.0),
            );
            ui.separator();

            egui::ScrollArea::vertical()
                .id_salt("diff_change_list")
                .show(ui, |ui| {
                    if !report.metadata_diffs.is_empty() {
                        ui.colored_label(
                            palette.text_muted,
                            RichText::new(locale.pick("元数据与结构变更", "Metadata & Structure"))
                                .strong()
                                .size(12.0),
                        );
                        for m in &report.metadata_diffs {
                            ui.label(
                                RichText::new(format!(
                                    "• {}: {} → {}",
                                    m.field, m.value_a, m.value_b
                                ))
                                .size(11.5),
                            );
                        }
                        ui.separator();
                    }

                    for p in &report.pages {
                        let selected = p.pair_index == state.active_slot;
                        let (badge_col, badge_txt) = match p.status {
                            PageDiffStatus::Identical => (
                                Color32::from_rgb(100, 116, 139),
                                locale.pick("一致", "Same"),
                            ),
                            PageDiffStatus::Modified => (
                                Color32::from_rgb(194, 118, 12),
                                locale.pick("修改", "Modified"),
                            ),
                            PageDiffStatus::AddedInB => {
                                (Color32::from_rgb(21, 128, 61), locale.pick("新增", "Added"))
                            }
                            PageDiffStatus::RemovedFromA => (
                                Color32::from_rgb(185, 28, 28),
                                locale.pick("删除", "Removed"),
                            ),
                        };
                        let title = match (p.page_a, p.page_b) {
                            (Some(a), Some(b)) => {
                                format!("A P.{} ↔ B P.{}", a.to_number(), b.to_number())
                            }
                            (Some(a), None) => format!("A P.{} (Removed)", a.to_number()),
                            (None, Some(b)) => format!("B P.{} (Added)", b.to_number()),
                            (None, None) => format!("Slot {}", p.pair_index + 1),
                        };

                        let stroke_col = if selected {
                            palette.accent
                        } else {
                            palette.border
                        };
                        egui::Frame::new()
                            .fill(if selected {
                                palette.chrome_bg
                            } else {
                                palette.panel_bg
                            })
                            .stroke(Stroke::new(if selected { 1.5 } else { 1.0 }, stroke_col))
                            .corner_radius(6u8)
                            .inner_margin(egui::Margin::same(7))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    if ui
                                        .selectable_label(
                                            selected,
                                            RichText::new(title).strong().size(12.0),
                                        )
                                        .clicked()
                                    {
                                        state.active_slot = p.pair_index;
                                    }
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.colored_label(
                                                badge_col,
                                                RichText::new(badge_txt).strong().size(11.0),
                                            );
                                        },
                                    );
                                });
                                for h in p.text_hunks.iter().take(4) {
                                    if !h.deleted_text.is_empty() {
                                        ui.colored_label(
                                            Color32::from_rgb(185, 28, 28),
                                            RichText::new(format!(
                                                "- {}",
                                                truncate(&h.deleted_text, 44)
                                            ))
                                            .size(11.5),
                                        );
                                    }
                                    if !h.inserted_text.is_empty() {
                                        ui.colored_label(
                                            Color32::from_rgb(21, 128, 61),
                                            RichText::new(format!(
                                                "+ {}",
                                                truncate(&h.inserted_text, 44)
                                            ))
                                            .size(11.5),
                                        );
                                    }
                                }
                            });
                        ui.add_space(5.0);
                    }
                });
        });
}

fn truncate(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_owned()
    } else {
        let mut out: String = s.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}
