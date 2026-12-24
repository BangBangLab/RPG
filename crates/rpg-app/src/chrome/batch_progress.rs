//! Live progress and audit table card for Batch Document Processing Studio.

use crate::chrome::batch::BatchState;
use crate::chrome::studio_ui::{studio_card_frame, truncate_text};
use crate::commands::{BatchCmd, Cmd};
use crate::i18n::Locale;
use crate::theme::Palette;
use eframe::egui::{self, RichText};
use egui_phosphor::regular as ph;
use rpg_model::BatchItemStatus;

/// Render the right-hand live progress bar, KPI summary, retry/open actions, and audit table.
pub(crate) fn show_batch_progress_card(
    ui: &mut egui::Ui,
    state: &BatchState,
    locale: Locale,
    palette: Palette,
    cmd: &mut Option<Cmd>,
) {
    studio_card_frame(palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.set_min_height(510.0);
        show_progress_header(ui, state, locale, cmd);
        ui.add_space(8.0);
        show_progress_bar_and_kpis(ui, state, locale, palette);
        ui.add_space(8.0);
        ui.separator();
        ui.add_space(6.0);
        show_audit_table(ui, state, locale, palette);
    });
}

fn show_progress_header(
    ui: &mut egui::Ui,
    state: &BatchState,
    locale: Locale,
    cmd: &mut Option<Cmd>,
) {
    let has_failed = !state.running
        && state.items.iter().any(|r| {
            matches!(r.status, BatchItemStatus::Failed(_)) && r.input_path.as_os_str() != "<batch>"
        });
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(format!(
                "{} {}",
                ph::LIST_CHECKS,
                locale.pick(
                    "2. 实时进度与批处理审计表",
                    "2. Live Progress & Audit Table"
                )
            ))
            .size(15.5)
            .strong(),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if state.last_summary.is_some() {
                if ui
                    .small_button(format!("{} JSON", ph::DOWNLOAD_SIMPLE))
                    .clicked()
                {
                    *cmd = Some(Cmd::Batch(BatchCmd::ExportJson));
                }
                if ui.small_button(format!("{} CSV", ph::TABLE)).clicked() {
                    *cmd = Some(Cmd::Batch(BatchCmd::ExportCsv));
                }
            }
            if state.out_dir.is_some()
                && ui
                    .small_button(format!(
                        "{} {}",
                        ph::FOLDER_OPEN,
                        locale.pick("输出目录", "Open Output")
                    ))
                    .clicked()
            {
                *cmd = Some(Cmd::Batch(BatchCmd::OpenOutputDir));
            }
            if has_failed
                && ui
                    .small_button(format!(
                        "{} {}",
                        ph::ARROW_CLOCKWISE,
                        locale.pick("重试失败项", "Retry Failed")
                    ))
                    .clicked()
            {
                *cmd = Some(Cmd::Batch(BatchCmd::RetryFailed));
            }
        });
    });
}

fn show_progress_bar_and_kpis(
    ui: &mut egui::Ui,
    state: &BatchState,
    locale: Locale,
    palette: Palette,
) {
    let done = state
        .items
        .iter()
        .filter(|i| {
            matches!(
                i.status,
                BatchItemStatus::Succeeded | BatchItemStatus::Failed(_) | BatchItemStatus::Skipped
            )
        })
        .count();
    let total = state.total_items.max(state.items.len());
    let frac = if total > 0 {
        done as f32 / total as f32
    } else {
        0.0
    };
    ui.horizontal(|ui| {
        let bar_w = (ui.available_width() - 68.0).max(120.0);
        ui.add(
            egui::ProgressBar::new(frac)
                .desired_width(bar_w)
                .desired_height(10.0)
                .fill(palette.button)
                .animate(state.running),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.colored_label(
                palette.text,
                RichText::new(format!("{done} / {total}")).strong(),
            );
        });
    });
    if let Some(sum) = &state.last_summary {
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(
                palette.ok,
                RichText::new(format!("{} {}", locale.pick("成功", "OK"), sum.succeeded)).strong(),
            );
            ui.separator();
            ui.colored_label(
                palette.error,
                RichText::new(format!("{} {}", locale.pick("失败", "Fail"), sum.failed)).strong(),
            );
            ui.separator();
            ui.colored_label(
                palette.warn,
                RichText::new(format!("{} {}", locale.pick("跳过", "Skip"), sum.skipped)).strong(),
            );
            ui.separator();
            ui.colored_label(
                palette.muted,
                format!(
                    "{}: {} ms",
                    locale.pick("总耗时", "Elapsed"),
                    sum.elapsed_ms
                ),
            );
        });
    }
}

fn show_audit_table(ui: &mut egui::Ui, state: &BatchState, locale: Locale, palette: Palette) {
    if state.items.is_empty() {
        ui.add_space(60.0);
        ui.centered_and_justified(|ui| {
            ui.colored_label(
                palette.muted,
                locale.pick(
                    "在左侧添加文件/目录并配置流水线步骤后，点击“开始批量执行”查看实时并行进度与审计明细。",
                    "Add files or folders on the left and configure steps, then run to monitor live parallel progress.",
                ),
            );
        });
        return;
    }
    egui::ScrollArea::both()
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
                        ui.label(RichText::new(truncate_text(fname, 24)).size(12.0))
                            .on_hover_text(row.input_path.display().to_string());
                        let (col, lbl) = match &row.status {
                            BatchItemStatus::Pending => {
                                (palette.muted, locale.pick("等待", "Pending"))
                            }
                            BatchItemStatus::Running => {
                                (palette.accent, locale.pick("执行中", "Running"))
                            }
                            BatchItemStatus::Succeeded => (palette.ok, locale.pick("成功", "OK")),
                            BatchItemStatus::Skipped => (palette.warn, locale.pick("跳过", "Skip")),
                            BatchItemStatus::Failed(_) => {
                                (palette.error, locale.pick("失败", "Fail"))
                            }
                        };
                        ui.colored_label(col, RichText::new(lbl).strong().size(12.0));
                        ui.colored_label(
                            palette.muted,
                            RichText::new(format!("{} ms", row.elapsed_ms)).size(11.5),
                        );
                        ui.label(RichText::new(truncate_text(&row.detail, 54)).size(11.5))
                            .on_hover_text(&row.detail);
                        ui.end_row();
                    }
                });
        });
}
