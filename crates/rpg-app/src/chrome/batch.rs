//! Composable Batch Document Processing Workflow Studio (`WorkspaceMode::Batch`).

use crate::chrome::batch_progress::show_batch_progress_card;
use crate::chrome::batch_steps::show_batch_pipeline_editor;
use crate::chrome::studio_ui::{studio_card_frame, studio_cta_button, truncate_text};
use crate::commands::{BatchCmd, Cmd};
use crate::i18n::Locale;
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText, Vec2};
use egui_phosphor::regular as ph;
use rpg_model::{
    BatchExportFormat, BatchItemResult, BatchStep, BatchSummaryReport, EncryptionAlgorithm,
    OcrPreset, PdfAConversionMode, PdfALevel, PdfPermissions, WatermarkSpec,
};
use std::path::PathBuf;
use zeroize::Zeroize;

/// Persistent UI state for Batch Document Processing Studio (password fields zeroized on drop).
pub(crate) struct BatchState {
    pub recipe_name: String,
    pub inputs: Vec<PathBuf>,
    pub out_dir: Option<PathBuf>,
    pub glob_pattern: String,
    pub steps: Vec<BatchStep>,
    pub expanded_step: Option<usize>,
    pub concurrency: usize,
    pub mirror_subdirs: bool,
    pub continue_on_error: bool,
    pub dry_run: bool,
    // Quick-add step inline parameters
    pub watermark_text: String,
    pub redact_terms_input: String,
    pub split_ranges_input: String,
    pub encrypt_user_pw: String,
    pub encrypt_owner_pw: String,
    pub decrypt_pw: String,
    pub p12_path: Option<PathBuf>,
    pub sign_p12_pw: String,
    pub pdfa_level: PdfALevel,
    pub export_format: BatchExportFormat,
    // Live execution telemetry
    pub running: bool,
    pub total_items: usize,
    pub items: Vec<BatchItemResult>,
    pub last_summary: Option<BatchSummaryReport>,
}

impl BatchState {
    /// Load the one-click PDF/A archival + preflight recipe preset.
    pub fn apply_preset_pdfa(&mut self) {
        self.recipe_name = "PDF/A Archival Pipeline".to_owned();
        self.steps = vec![
            BatchStep::ConvertToPdfA {
                level: self.pdfa_level,
                mode: PdfAConversionMode::ArchivalRasterText,
                dpi: 200.0,
                auto_ocr: true,
            },
            BatchStep::AuditPdfA {
                target_level: self.pdfa_level,
                fail_non_compliant: true,
            },
        ];
        self.expanded_step = None;
    }

    /// Load the one-click Watermark + AES-256 protection recipe preset.
    pub fn apply_preset_protect(&mut self) {
        self.recipe_name = "Watermark & Protect".to_owned();
        self.steps = vec![
            BatchStep::Watermark {
                spec: WatermarkSpec {
                    text: self.watermark_text.clone(),
                    ..WatermarkSpec::default()
                },
            },
            BatchStep::Encrypt {
                user_password: self.encrypt_user_pw.clone(),
                owner_password: self.encrypt_owner_pw.clone(),
                algorithm: EncryptionAlgorithm::Aes256,
                permissions: PdfPermissions::read_only(),
            },
        ];
        self.expanded_step = Some(1);
    }

    /// Load the one-click offline streaming OCR recipe preset.
    pub fn apply_preset_ocr(&mut self) {
        self.recipe_name = "Offline Batch OCR".to_owned();
        self.steps = vec![BatchStep::Ocr {
            force: false,
            preset: OcrPreset::Balanced,
            dpi: 200.0,
        }];
        self.expanded_step = Some(0);
    }
}

impl Default for BatchState {
    fn default() -> Self {
        Self {
            recipe_name: "Custom Batch Workflow".to_owned(),
            inputs: Vec::new(),
            out_dir: None,
            glob_pattern: "*.pdf".to_owned(),
            steps: Vec::new(),
            expanded_step: None,
            concurrency: 0,
            mirror_subdirs: false,
            continue_on_error: true,
            dry_run: false,
            watermark_text: "CONFIDENTIAL".to_owned(),
            redact_terms_input: "SECRET, INTERNAL".to_owned(),
            split_ranges_input: "1-2; 3-4".to_owned(),
            encrypt_user_pw: String::new(),
            encrypt_owner_pw: String::new(),
            decrypt_pw: String::new(),
            p12_path: None,
            sign_p12_pw: String::new(),
            pdfa_level: PdfALevel::A2u,
            export_format: BatchExportFormat::Markdown,
            running: false,
            total_items: 0,
            items: Vec::new(),
            last_summary: None,
        }
    }
}

impl Drop for BatchState {
    fn drop(&mut self) {
        self.encrypt_user_pw.zeroize();
        self.encrypt_owner_pw.zeroize();
        self.decrypt_pw.zeroize();
        self.sign_p12_pw.zeroize();
    }
}

/// Render the two-card Batch Processing Studio inside `CentralPanel`.
pub(crate) fn show_batch_studio(
    ui: &mut egui::Ui,
    state: &mut BatchState,
    locale: Locale,
    palette: Palette,
    p12_default: Option<&PathBuf>,
) -> Option<Cmd> {
    let mut cmd: Option<Cmd> = None;

    egui::ScrollArea::vertical().show(ui, |ui| {
        let avail_w = ui.available_width().max(700.0);
        let container_w = (avail_w - 36.0).clamp(660.0, 1220.0);
        let side_margin = ((avail_w - container_w) * 0.5).max(16.0);

        ui.add_space(16.0);
        ui.horizontal(|ui| {
            ui.add_space(side_margin);
            ui.vertical(|ui| {
                ui.set_width(container_w);
                show_batch_header(ui, locale, &mut cmd);
                ui.add_space(12.0);
                let gap = 16.0;
                let left_w = ((container_w - gap) * 0.48).max(360.0);
                let right_w = (container_w - gap - left_w).max(360.0);
                ui.horizontal_top(|ui| {
                    ui.set_width(container_w);
                    ui.allocate_ui_with_layout(
                        Vec2::new(left_w, 0.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| show_builder_card(ui, state, locale, palette, p12_default, &mut cmd),
                    );
                    ui.add_space(gap);
                    ui.allocate_ui_with_layout(
                        Vec2::new(right_w, 0.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| show_batch_progress_card(ui, state, locale, palette, &mut cmd),
                    );
                });
            });
        });
        ui.add_space(20.0);
    });
    cmd
}

fn show_batch_header(ui: &mut egui::Ui, locale: Locale, cmd: &mut Option<Cmd>) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!(
                "{} {}",
                ph::STACK,
                locale.pick("批量文档处理工作流", "Batch Document Processing Studio")
            ))
            .size(20.0)
            .strong(),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .button(format!(
                    "{} {}",
                    ph::FLOPPY_DISK,
                    locale.pick("保存配方 JSON", "Save Recipe")
                ))
                .clicked()
            {
                *cmd = Some(Cmd::Batch(BatchCmd::SaveRecipe));
            }
            if ui
                .button(format!(
                    "{} {}",
                    ph::FOLDER_OPEN,
                    locale.pick("载入配方 JSON", "Load Recipe")
                ))
                .clicked()
            {
                *cmd = Some(Cmd::Batch(BatchCmd::LoadRecipe));
            }
        });
    });
}

fn show_builder_card(
    ui: &mut egui::Ui,
    state: &mut BatchState,
    locale: Locale,
    palette: Palette,
    p12_default: Option<&PathBuf>,
    cmd: &mut Option<Cmd>,
) {
    studio_card_frame(palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.set_min_height(480.0);
        ui.label(
            RichText::new(format!(
                "{} {}",
                ph::SLIDERS_HORIZONTAL,
                locale.pick(
                    "1. 输入队列与多步骤流水线配置",
                    "1. Input Queue & Multi-Step Pipeline"
                )
            ))
            .size(15.5)
            .strong(),
        );
        ui.add_space(5.0);
        show_input_queue_controls(ui, state, locale, palette, cmd);
        ui.add_space(5.0);
        ui.separator();
        ui.add_space(4.0);
        show_batch_pipeline_editor(ui, state, locale, palette, p12_default, cmd);
        ui.add_space(8.0);
        show_run_action_button(ui, state, locale, palette, cmd);
    });
}

fn show_input_queue_controls(
    ui: &mut egui::Ui,
    state: &mut BatchState,
    locale: Locale,
    palette: Palette,
    cmd: &mut Option<Cmd>,
) {
    ui.horizontal_wrapped(|ui| {
        if ui
            .button(format!(
                "{} {}",
                ph::FILE_PLUS,
                locale.pick("添加文件", "Add Files")
            ))
            .clicked()
        {
            *cmd = Some(Cmd::Batch(BatchCmd::AddFiles));
        }
        if ui
            .button(format!(
                "{} {}",
                ph::FOLDER_PLUS,
                locale.pick("添加文件夹", "Add Folder")
            ))
            .clicked()
        {
            *cmd = Some(Cmd::Batch(BatchCmd::AddFolder));
        }
        if !state.inputs.is_empty()
            && ui
                .small_button(format!("{} {}", ph::TRASH, locale.pick("清空", "Clear")))
                .clicked()
        {
            state.inputs.clear();
        }
        ui.colored_label(
            palette.muted,
            format!(
                "({} {})",
                state.inputs.len(),
                locale.pick("项输入", "entries")
            ),
        );
    });

    if !state.inputs.is_empty() {
        show_input_list_scroll(ui, &mut state.inputs);
    }

    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        ui.label(locale.pick("通配符：", "Glob:"));
        ui.add(egui::TextEdit::singleline(&mut state.glob_pattern).desired_width(72.0));
        ui.label(locale.pick("输出：", "Out:"));
        let (out_col, out_txt) = match state.out_dir.as_ref() {
            Some(p) => (palette.text, p.display().to_string()),
            None => (
                palette.muted,
                locale.pick("未选择", "Not selected").to_owned(),
            ),
        };
        ui.colored_label(out_col, truncate_text(&out_txt, 20))
            .on_hover_text(&out_txt);
        if ui.small_button(ph::FOLDER_OPEN).clicked() {
            *cmd = Some(Cmd::Batch(BatchCmd::PickOutputDir));
        }
    });
    ui.add_space(5.0);
    ui.horizontal_wrapped(|ui| {
        ui.label(locale.pick("并发：", "Jobs:"));
        for (val, lbl) in [
            (0, locale.pick("自动", "Auto")),
            (2, "2"),
            (4, "4"),
            (8, "8"),
        ] {
            if ui.selectable_label(state.concurrency == val, lbl).clicked() {
                state.concurrency = val;
            }
        }
        ui.checkbox(&mut state.mirror_subdirs, locale.pick("镜像目录", "Mirror"));
        ui.checkbox(
            &mut state.continue_on_error,
            locale.pick("遇错继续", "Continue"),
        );
        ui.checkbox(&mut state.dry_run, locale.pick("演练预览", "Dry-Run"));
    });
}

fn show_input_list_scroll(ui: &mut egui::Ui, inputs: &mut Vec<PathBuf>) {
    ui.add_space(4.0);
    let mut remove_input = None;
    egui::ScrollArea::vertical()
        .id_salt("batch_inputs_scroll")
        .max_height(74.0)
        .show(ui, |ui| {
            for (i, p) in inputs.iter().enumerate() {
                ui.horizontal(|ui| {
                    let name = p
                        .file_name()
                        .and_then(|s| s.to_str())
                        .map_or_else(|| p.display().to_string(), str::to_owned);
                    ui.label(RichText::new(format!("• {}", truncate_text(&name, 34))).size(11.5))
                        .on_hover_text(p.display().to_string());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button(ph::X).clicked() {
                            remove_input = Some(i);
                        }
                    });
                });
            }
        });
    if let Some(i) = remove_input {
        inputs.remove(i);
    }
}

fn show_run_action_button(
    ui: &mut egui::Ui,
    state: &BatchState,
    locale: Locale,
    palette: Palette,
    cmd: &mut Option<Cmd>,
) {
    if state.running {
        ui.with_layout(
            egui::Layout::top_down_justified(egui::Align::Center),
            |ui| {
                let stop_btn = egui::Button::new(
                    RichText::new(format!(
                        "{} {}",
                        ph::STOP_CIRCLE,
                        locale.pick("取消批处理", "Cancel Batch")
                    ))
                    .color(Color32::WHITE)
                    .strong(),
                )
                .fill(palette.button)
                .min_size(Vec2::new(ui.available_width(), 36.0));
                if ui.add(stop_btn).clicked() {
                    *cmd = Some(Cmd::Batch(BatchCmd::Cancel));
                }
            },
        );
        return;
    }
    let can_run = !state.inputs.is_empty() && state.out_dir.is_some() && !state.steps.is_empty();
    let disabled_tip = if state.inputs.is_empty() {
        locale.pick(
            "请先添加待处理的文件或文件夹",
            "Add input files or folders first",
        )
    } else if state.out_dir.is_none() {
        locale.pick("请先选择批处理输出目录", "Pick an output directory first")
    } else {
        locale.pick(
            "请先添加至少一个流水线步骤",
            "Add at least one pipeline step first",
        )
    };
    let run_label = format!(
        "{} {}",
        ph::PLAY_CIRCLE,
        if state.dry_run {
            locale.pick("预览批处理计划 (Dry-Run)", "Preview Batch Plan (Dry-Run)")
        } else {
            locale.pick("开始批量执行流水线", "Run Batch Pipeline")
        }
    );
    if studio_cta_button(ui, palette, can_run, 36.0, &run_label, disabled_tip).clicked() {
        *cmd = Some(Cmd::Batch(BatchCmd::Run));
    }
}
