//! Composable Batch Document Processing Workflow Studio (`WorkspaceMode::Batch`).

use crate::chrome::batch_progress::show_batch_progress_card;
use crate::commands::Cmd;
use crate::i18n::Locale;
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText, Stroke, Vec2};
use egui_phosphor::regular as ph;
use rpg_model::{
    BatchExportFormat, BatchItemResult, BatchStep, BatchSummaryReport, EncryptionAlgorithm,
    OcrPreset, PdfAConversionMode, PdfALevel, PdfPermissions, SignatureSubFilter, WatermarkSpec,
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
    pub concurrency: usize,
    pub mirror_subdirs: bool,
    pub continue_on_error: bool,
    pub dry_run: bool,
    // Quick-add step inline parameters
    pub watermark_text: String,
    pub redact_terms_input: String,
    pub encrypt_owner_pw: String,
    pub sign_p12_pw: String,
    pub pdfa_level: PdfALevel,
    pub export_format: BatchExportFormat,
    // Live execution telemetry
    pub running: bool,
    pub total_items: usize,
    pub items: Vec<BatchItemResult>,
    pub last_summary: Option<BatchSummaryReport>,
}

impl Default for BatchState {
    fn default() -> Self {
        Self {
            recipe_name: "Enterprise Archival Pipeline".to_owned(),
            inputs: Vec::new(),
            out_dir: None,
            glob_pattern: "*.pdf".to_owned(),
            steps: vec![
                BatchStep::Watermark {
                    spec: WatermarkSpec::default(),
                },
                BatchStep::ConvertToPdfA {
                    level: PdfALevel::A2u,
                    mode: PdfAConversionMode::ArchivalRasterText,
                    dpi: 200.0,
                    auto_ocr: true,
                },
                BatchStep::AuditPdfA {
                    target_level: PdfALevel::A2u,
                    fail_non_compliant: true,
                },
            ],
            concurrency: 0,
            mirror_subdirs: false,
            continue_on_error: true,
            dry_run: false,
            watermark_text: "CONFIDENTIAL".to_owned(),
            redact_terms_input: "SECRET, INTERNAL".to_owned(),
            encrypt_owner_pw: String::new(),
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
        self.encrypt_owner_pw.zeroize();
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
        let container_w = avail_w.min(1220.0);
        let side_margin = ((avail_w - container_w) * 0.5).max(16.0);

        ui.add_space(16.0);
        ui.horizontal(|ui| {
            ui.add_space(side_margin);
            ui.vertical(|ui| {
                ui.set_width(container_w);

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
                            cmd = Some(Cmd::BatchSaveRecipe);
                        }
                        if ui
                            .button(format!(
                                "{} {}",
                                ph::FOLDER_OPEN,
                                locale.pick("载入配方 JSON", "Load Recipe")
                            ))
                            .clicked()
                        {
                            cmd = Some(Cmd::BatchLoadRecipe);
                        }
                    });
                });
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

fn show_builder_card(
    ui: &mut egui::Ui,
    state: &mut BatchState,
    locale: Locale,
    palette: Palette,
    p12_default: Option<&PathBuf>,
    cmd: &mut Option<Cmd>,
) {
    batch_card_frame(palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.set_min_height(510.0);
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
        ui.add_space(8.0);

        ui.horizontal_wrapped(|ui| {
            if ui
                .button(format!(
                    "{} {}",
                    ph::FILE_PLUS,
                    locale.pick("添加文件", "Add Files")
                ))
                .clicked()
            {
                *cmd = Some(Cmd::BatchAddFiles);
            }
            if ui
                .button(format!(
                    "{} {}",
                    ph::FOLDER_PLUS,
                    locale.pick("添加文件夹", "Add Folder")
                ))
                .clicked()
            {
                *cmd = Some(Cmd::BatchAddFolder);
            }
            if !state.inputs.is_empty()
                && ui
                    .small_button(format!("{} {}", ph::TRASH, locale.pick("清空", "Clear")))
                    .clicked()
            {
                state.inputs.clear();
            }
            ui.colored_label(
                palette.text_muted,
                format!(
                    "({} {})",
                    state.inputs.len(),
                    locale.pick("项输入", "entries")
                ),
            );
        });

        if !state.inputs.is_empty() {
            ui.add_space(4.0);
            egui::ScrollArea::vertical()
                .id_salt("batch_inputs_scroll")
                .max_height(64.0)
                .show(ui, |ui| {
                    for p in &state.inputs {
                        ui.label(RichText::new(format!("• {}", p.display())).size(11.5));
                    }
                });
        }

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(locale.pick("通配符：", "Glob:"));
            ui.add(egui::TextEdit::singleline(&mut state.glob_pattern).desired_width(86.0));
            ui.label(locale.pick("输出目录：", "Output:"));
            let out_txt = state
                .out_dir
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| locale.pick("未选择", "Not selected").to_owned());
            ui.colored_label(palette.accent, truncate_label(&out_txt, 24));
            if ui.small_button(ph::FOLDER_OPEN).clicked() {
                *cmd = Some(Cmd::BatchPickOutputDir);
            }
        });

        ui.add_space(6.0);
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

        ui.add_space(8.0);
        ui.separator();
        ui.add_space(6.0);

        ui.colored_label(
            palette.text_muted,
            RichText::new(locale.pick("流水线步骤（按顺序串联执行）", "Ordered Pipeline Steps"))
                .strong(),
        );
        ui.add_space(4.0);

        let (mut swap_up, mut swap_down, mut remove_idx) = (None, None, None);
        let len = state.steps.len();

        for (idx, step) in state.steps.iter().enumerate() {
            egui::Frame::new()
                .fill(palette.chrome_bg)
                .stroke(Stroke::new(1.0, palette.border))
                .corner_radius(6u8)
                .inner_margin(egui::Margin::symmetric(8, 4))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.colored_label(
                            palette.accent,
                            RichText::new(format!("#{}", idx + 1)).strong(),
                        );
                        ui.strong(step.display_name());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button(ph::X).clicked() {
                                remove_idx = Some(idx);
                            }
                            if idx + 1 < len && ui.small_button(ph::ARROW_DOWN).clicked() {
                                swap_down = Some(idx);
                            }
                            if idx > 0 && ui.small_button(ph::ARROW_UP).clicked() {
                                swap_up = Some(idx);
                            }
                        });
                    });
                });
            ui.add_space(3.0);
        }
        if let Some(i) = swap_up {
            state.steps.swap(i - 1, i);
        } else if let Some(i) = swap_down {
            state.steps.swap(i, i + 1);
        } else if let Some(i) = remove_idx {
            state.steps.remove(i);
        }

        ui.add_space(6.0);
        ui.colored_label(
            palette.text_muted,
            RichText::new(locale.pick("快捷追加步骤：", "Add Step:")).size(12.0),
        );
        ui.horizontal_wrapped(|ui| {
            if ui.small_button("+ OCR").clicked() {
                state.steps.push(BatchStep::Ocr {
                    force: false,
                    preset: OcrPreset::Balanced,
                    dpi: 200.0,
                });
            }
            if ui
                .small_button(format!("+ {}", state.pdfa_level.label()))
                .clicked()
            {
                state.steps.push(BatchStep::ConvertToPdfA {
                    level: state.pdfa_level,
                    mode: PdfAConversionMode::ArchivalRasterText,
                    dpi: 200.0,
                    auto_ocr: true,
                });
            }
            if ui
                .small_button(locale.pick("+ PDF/A 预检", "+ Audit PDF/A"))
                .clicked()
            {
                state.steps.push(BatchStep::AuditPdfA {
                    target_level: state.pdfa_level,
                    fail_non_compliant: true,
                });
            }
            if ui
                .small_button(locale.pick("+ 水印", "+ Watermark"))
                .clicked()
            {
                state.steps.push(BatchStep::Watermark {
                    spec: WatermarkSpec {
                        text: state.watermark_text.clone(),
                        ..WatermarkSpec::default()
                    },
                });
            }
            if ui.small_button(locale.pick("+ 脱敏", "+ Redact")).clicked() {
                let terms: Vec<String> = state
                    .redact_terms_input
                    .split([',', '，'])
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .collect();
                state.steps.push(BatchStep::RedactText {
                    terms,
                    case_sensitive: false,
                    whole_word: false,
                });
            }
            if ui
                .small_button(locale.pick("+ 导出 MD", "+ Export MD"))
                .clicked()
            {
                state.steps.push(BatchStep::Export {
                    format: state.export_format,
                    dpi: 150.0,
                });
            }
            let can_encrypt = !state.encrypt_owner_pw.is_empty();
            if ui
                .add_enabled(
                    can_encrypt,
                    egui::Button::new(locale.pick("+ AES-256 加密", "+ Encrypt")).small(),
                )
                .on_disabled_hover_text(locale.pick(
                    "请先在下方输入加密所有者密码",
                    "Enter Owner Password below first",
                ))
                .clicked()
            {
                state.steps.push(BatchStep::Encrypt {
                    user_password: String::new(),
                    owner_password: state.encrypt_owner_pw.clone(),
                    algorithm: EncryptionAlgorithm::Aes256,
                    permissions: PdfPermissions::read_only(),
                });
            }
            if let Some(p12) = p12_default
                && ui
                    .small_button(locale.pick("+ PAdES 签章", "+ Sign"))
                    .clicked()
            {
                state.steps.push(BatchStep::Sign {
                    p12_path: p12.clone(),
                    p12_password: state.sign_p12_pw.clone(),
                    subfilter: SignatureSubFilter::EtsiCadesDetached,
                    reason: Some("Batch approved by RPG".into()),
                    location: None,
                    visible_stamp: true,
                });
            }
            if ui.small_button(locale.pick("+ 验签", "+ Verify")).clicked() {
                state.steps.push(BatchStep::VerifySignatures {
                    trust_dir: None,
                    require_trusted: false,
                });
            }
            if ui.small_button(locale.pick("+ 合并", "+ Merge")).clicked() {
                state.steps.insert(
                    0,
                    BatchStep::MergeAll {
                        output_name: "merged_batch.pdf".to_owned(),
                    },
                );
            }
        });

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(locale.pick("水印：", "Watermark:"));
            ui.add(egui::TextEdit::singleline(&mut state.watermark_text).desired_width(130.0));
            ui.label(locale.pick("脱敏词：", "Redact:"));
            ui.add(egui::TextEdit::singleline(&mut state.redact_terms_input).desired_width(155.0));
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(locale.pick("加密密码：", "Enc PW:"));
            ui.add(
                egui::TextEdit::singleline(&mut state.encrypt_owner_pw)
                    .password(true)
                    .desired_width(115.0),
            );
            ui.label(locale.pick("证书密码：", "P12 PW:"));
            ui.add(
                egui::TextEdit::singleline(&mut state.sign_p12_pw)
                    .password(true)
                    .desired_width(115.0),
            );
        });

        ui.add_space(10.0);
        ui.with_layout(
            egui::Layout::top_down_justified(egui::Align::Center),
            |ui| {
                if state.running {
                    let stop_btn = egui::Button::new(
                        RichText::new(format!(
                            "{} {}",
                            ph::STOP_CIRCLE,
                            locale.pick("取消批处理", "Cancel Batch")
                        ))
                        .color(Color32::WHITE)
                        .strong(),
                    )
                    .fill(Color32::from_rgb(198, 36, 36))
                    .min_size(Vec2::new(ui.available_width(), 36.0));
                    if ui.add(stop_btn).clicked() {
                        *cmd = Some(Cmd::BatchCancel);
                    }
                } else {
                    let can_run = !state.inputs.is_empty()
                        && state.out_dir.is_some()
                        && !state.steps.is_empty();
                    let run_btn = egui::Button::new(
                        RichText::new(format!(
                            "{} {}",
                            ph::PLAY_CIRCLE,
                            if state.dry_run {
                                locale.pick(
                                    "预览批处理计划 (Dry-Run)",
                                    "Preview Batch Plan (Dry-Run)",
                                )
                            } else {
                                locale.pick("开始批量执行流水线", "Run Batch Pipeline")
                            }
                        ))
                        .color(Color32::WHITE)
                        .strong(),
                    )
                    .fill(palette.accent)
                    .min_size(Vec2::new(ui.available_width(), 36.0));
                    if ui.add_enabled(can_run, run_btn).clicked() {
                        *cmd = Some(Cmd::BatchRun);
                    }
                }
            },
        );
    });
}

pub(crate) fn batch_card_frame(palette: Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(palette.panel_bg)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(10u8)
        .inner_margin(egui::Margin::same(16))
}

pub(crate) fn truncate_label(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_owned()
    } else {
        format!("{}…", s.chars().take(max_chars).collect::<String>())
    }
}
