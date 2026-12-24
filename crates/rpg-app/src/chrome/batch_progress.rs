//! Live progress and audit table card for Batch Document Processing Studio.

use crate::chrome::batch::{BatchState, batch_card_frame, truncate_label};
use crate::commands::Cmd;
use crate::i18n::Locale;
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText};
use egui_phosphor::regular as ph;
use rpg_model::BatchItemStatus;

/// Render the right-hand live progress bar, KPI summary, and per-file audit table card.
pub(crate) fn show_batch_progress_card(
    ui: &mut egui::Ui,
    state: &BatchState,
    locale: Locale,
    palette: Palette,
    cmd: &mut Option<Cmd>,
) {
    batch_card_frame(palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.set_min_height(510.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!(
                    "{} {}",
                    ph::LIST_CHECKS,
                    locale.pick("2. 实时进度与批处理审计表", "2. Live Progress & Audit Table")
                ))
                .size(15.5)
                .strong(),
            );
            if state.last_summary.is_some() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .small_button(format!("{} JSON", ph::DOWNLOAD_SIMPLE))
                        .clicked()
                    {
                        *cmd = Some(Cmd::BatchExportJson);
                    }
                    if ui.small_button(format!("{} CSV", ph::TABLE)).clicked() {
                        *cmd = Some(Cmd::BatchExportCsv);
                    }
                });
            }
        });
        ui.add_space(8.0);

        let done = state
            .items
            .iter()
            .filter(|i| {
                matches!(
                    i.status,
                    BatchItemStatus::Succeeded
                        | BatchItemStatus::Failed(_)
                        | BatchItemStatus::Skipped
                )
            })
            .count();
        let total = state.total_items.max(state.items.len());
        let frac = if total > 0 {
            done as f32 / total as f32
        } else {
            0.0
        };
        ui.add(
            egui::ProgressBar::new(frac)
                .text(format!("{done} / {total}"))
                .animate(state.running),
        );

        if let Some(sum) = &state.last_summary {
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(
                    Color32::from_rgb(21, 128, 61),
                    RichText::new(format!("{} {}", locale.pick("成功", "OK"), sum.succeeded))
                        .strong(),
                );
                ui.separator();
                ui.colored_label(
                    Color32::from_rgb(185, 28, 28),
                    RichText::new(format!("{} {}", locale.pick("失败", "Fail"), sum.failed))
                        .strong(),
                );
                ui.separator();
                ui.colored_label(
                    Color32::from_rgb(194, 118, 12),
                    RichText::new(format!("{} {}", locale.pick("跳过", "Skip"), sum.skipped))
                        .strong(),
                );
                ui.separator();
                ui.colored_label(
                    palette.text_muted,
                    format!(
                        "{}: {} ms",
                        locale.pick("总耗时", "Elapsed"),
                        sum.elapsed_ms
                    ),
                );
            });
        }

        ui.add_space(8.0);
        ui.separator();
        ui.add_space(6.0);

        if state.items.is_empty() {
            ui.add_space(60.0);
            ui.centered_and_justified(|ui| {
                ui.colored_label(
                    palette.text_muted,
                    locale.pick(
                        "在左侧添加文件/目录并配置流水线步骤后，点击“开始批量执行”查看实时并行进度与审计明细。",
                        "Add files or folders on the left and configure steps, then run to monitor live parallel progress.",
                    ),
                );
            });
        } else {
            egui::ScrollArea::vertical()
                .id_salt("batch_progress_table")
                .max_height(380.0)
                .show(ui, |ui| {
                    egui::Grid::new("batch_results_grid")
                        .striped(true)
                        .num_columns(4)
                        .spacing([10.0, 6.0])
                        .show(ui, |ui| {
                            ui.strong(locale.pick("文件名", "File"));
                            ui.strong(locale.pick("状态", "Status"));
                            ui.strong(locale.pick("耗时", "Time"));
                            ui.strong(locale.pick("详情 / 输出", "Detail / Output"));
                            ui.end_row();

                            for row in &state.items {
                                let fname = row
                                    .input_path
                                    .file_name()
                                    .and_then(|s| s.to_str())
                                    .unwrap_or("file");
                                ui.label(RichText::new(truncate_label(fname, 24)).size(12.0));
                                let (col, lbl) = match &row.status {
                                    BatchItemStatus::Pending => {
                                        (palette.text_muted, locale.pick("等待", "Pending"))
                                    }
                                    BatchItemStatus::Running => {
                                        (palette.accent, locale.pick("执行中", "Running"))
                                    }
                                    BatchItemStatus::Succeeded => {
                                        (Color32::from_rgb(21, 128, 61), locale.pick("成功", "OK"))
                                    }
                                    BatchItemStatus::Skipped => {
                                        (Color32::from_rgb(194, 118, 12), locale.pick("跳过", "Skip"))
                                    }
                                    BatchItemStatus::Failed(_) => {
                                        (Color32::from_rgb(185, 28, 28), locale.pick("失败", "Fail"))
                                    }
                                };
                                ui.colored_label(col, RichText::new(lbl).strong().size(12.0));
                                ui.colored_label(
                                    palette.text_muted,
                                    RichText::new(format!("{} ms", row.elapsed_ms)).size(11.5),
                                );
                                ui.label(RichText::new(truncate_label(&row.detail, 54)).size(11.5));
                                ui.end_row();
                            }
                        });
                });
        }
    });
}
