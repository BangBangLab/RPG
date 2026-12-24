//! Right-hand Change List & Metadata Inspector for the Document Diff Studio.

use crate::chrome::diff::DiffState;
use crate::chrome::diff_viewport::switch_active_slot;
use crate::chrome::studio_ui::truncate_text;
use crate::i18n::Locale;
use crate::theme::Palette;
use eframe::egui::{self, RichText, Stroke};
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
        .fill(palette.panel)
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
                    show_metadata_diffs(ui, report, locale, palette);
                    for p in &report.pages {
                        show_page_diff_card(ui, state, p, locale, palette);
                        ui.add_space(5.0);
                    }
                });
        });
}

fn show_metadata_diffs(ui: &mut egui::Ui, report: &DiffReport, locale: Locale, palette: Palette) {
    if report.metadata_diffs.is_empty() {
        return;
    }
    ui.colored_label(
        palette.muted,
        RichText::new(locale.pick("元数据与结构变更", "Metadata & Structure"))
            .strong()
            .size(12.0),
    );
    for m in &report.metadata_diffs {
        ui.label(
            RichText::new(format!(
                "• {}: {} {} {}",
                m.field,
                m.value_a,
                ph::ARROW_RIGHT,
                m.value_b
            ))
            .size(11.5),
        );
    }
    ui.separator();
}

fn show_page_diff_card(
    ui: &mut egui::Ui,
    state: &mut DiffState,
    p: &rpg_model::PageDiff,
    locale: Locale,
    palette: Palette,
) {
    let selected = p.pair_index == state.active_slot;
    let (badge_col, badge_txt) = match p.status {
        PageDiffStatus::Identical => (palette.muted, locale.pick("一致", "Same")),
        PageDiffStatus::Modified => (palette.warn, locale.pick("修改", "Modified")),
        PageDiffStatus::AddedInB => (palette.ok, locale.pick("新增", "Added")),
        PageDiffStatus::RemovedFromA => (palette.error, locale.pick("删除", "Removed")),
    };
    let title = match (p.page_a, p.page_b) {
        (Some(a), Some(b)) => format!(
            "A P.{} {} B P.{}",
            a.to_number(),
            ph::ARROWS_LEFT_RIGHT,
            b.to_number()
        ),
        (Some(a), None) => format!(
            "A P.{} ({})",
            a.to_number(),
            locale.pick("已删除", "Removed")
        ),
        (None, Some(b)) => format!("B P.{} ({})", b.to_number(), locale.pick("新增", "Added")),
        (None, None) => match locale {
            Locale::ZhCn => format!("第 {} 槽", p.pair_index + 1),
            Locale::En => format!("Slot {}", p.pair_index + 1),
        },
    };
    let stroke_col = if selected {
        palette.accent
    } else {
        palette.border
    };
    egui::Frame::new()
        .fill(if selected {
            palette.selected
        } else {
            palette.panel
        })
        .stroke(Stroke::new(if selected { 1.5 } else { 1.0 }, stroke_col))
        .corner_radius(6u8)
        .inner_margin(egui::Margin::same(7))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let title_col = if selected {
                    palette.accent
                } else {
                    palette.text
                };
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(title).color(title_col).strong().size(12.0),
                        )
                        .frame(false),
                    )
                    .clicked()
                {
                    switch_active_slot(state, p.pair_index);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.colored_label(badge_col, RichText::new(badge_txt).strong().size(11.0));
                });
            });
            for h in p.text_hunks.iter().take(4) {
                if !h.deleted_text.is_empty() {
                    ui.colored_label(
                        palette.error,
                        RichText::new(format!("- {}", truncate_text(&h.deleted_text, 44)))
                            .size(11.5),
                    );
                }
                if !h.inserted_text.is_empty() {
                    ui.colored_label(
                        palette.ok,
                        RichText::new(format!("+ {}", truncate_text(&h.inserted_text, 44)))
                            .size(11.5),
                    );
                }
            }
        });
}
