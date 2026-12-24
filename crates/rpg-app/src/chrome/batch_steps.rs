//! Ordered Batch Pipeline step list with click-to-expand inline parameter editor,
//! recipe preset pills, and full step-addition controls split from [`super::batch`].

use crate::chrome::batch::BatchState;
use crate::chrome::batch_step_edit::{BATCH_EXPORT_FORMATS, edit_step_inline};
use crate::chrome::studio_ui::batch_step_title;
use crate::commands::{BatchCmd, Cmd};
use crate::i18n::Locale;
use crate::theme::Palette;
use eframe::egui::{self, RichText, Stroke};
use egui_phosphor::regular as ph;
use rpg_model::{
    BatchStep, EncryptionAlgorithm, OcrPreset, PdfAConversionMode, PdfALevel, PdfPermissions,
    SignatureSubFilter, WatermarkSpec,
};
use std::path::PathBuf;

/// Render one-click recipe presets, expandable ordered step cards, and step-add buttons.
pub(super) fn show_batch_pipeline_editor(
    ui: &mut egui::Ui,
    state: &mut BatchState,
    locale: Locale,
    palette: Palette,
    p12_default: Option<&PathBuf>,
    cmd: &mut Option<Cmd>,
) {
    show_preset_recipes(ui, state, locale, palette);
    ui.add_space(6.0);
    show_ordered_steps_list(ui, state, locale, palette);
    ui.add_space(6.0);
    show_quick_add_steps(ui, state, locale, palette, p12_default, cmd);
    ui.add_space(6.0);
    show_step_defaults_bar(ui, state, locale, palette, p12_default, cmd);
}

fn show_preset_recipes(
    ui: &mut egui::Ui,
    state: &mut BatchState,
    locale: Locale,
    palette: Palette,
) {
    ui.horizontal_wrapped(|ui| {
        ui.colored_label(
            palette.muted,
            RichText::new(locale.pick("快捷模板：", "Presets:")).size(12.0),
        );
        if ui
            .small_button(format!(
                "{} {}",
                ph::ARCHIVE,
                locale.pick("PDF/A 归档", "PDF/A Archive")
            ))
            .clicked()
        {
            state.apply_preset_pdfa();
        }
        if ui
            .small_button(format!(
                "{} {}",
                ph::LOCK_KEY,
                locale.pick("加密+水印", "Protect + Watermark")
            ))
            .clicked()
        {
            state.apply_preset_protect();
        }
        if ui
            .small_button(format!(
                "{} {}",
                ph::SCAN,
                locale.pick("批量 OCR", "Batch OCR")
            ))
            .clicked()
        {
            state.apply_preset_ocr();
        }
    });
}

fn show_ordered_steps_list(
    ui: &mut egui::Ui,
    state: &mut BatchState,
    locale: Locale,
    palette: Palette,
) {
    ui.colored_label(
        palette.muted,
        RichText::new(locale.pick(
            "流水线步骤（点击步骤展开参数编辑）",
            "Ordered Pipeline Steps (click to edit parameters)",
        ))
        .strong(),
    );
    ui.add_space(4.0);
    if state.steps.is_empty() {
        ui.colored_label(
            palette.muted,
            RichText::new(locale.pick(
                "尚未添加步骤：请选择上方快捷模板或点击下方按钮逐一添加。",
                "No steps yet — pick a preset above or add individual steps below.",
            ))
            .size(12.0),
        );
        return;
    }

    let mut action = StepListAction::None;
    let len = state.steps.len();
    for idx in 0..len {
        let expanded = state.expanded_step == Some(idx);
        let step_name = batch_step_title(&state.steps[idx], locale);
        show_ordered_step_card(
            ui,
            idx,
            len,
            expanded,
            &step_name,
            &mut state.steps[idx],
            &mut state.expanded_step,
            locale,
            palette,
            &mut action,
        );
        ui.add_space(3.0);
    }

    match action {
        StepListAction::None => {}
        StepListAction::SwapUp(i) => {
            state.steps.swap(i - 1, i);
            state.expanded_step = Some(i - 1);
        }
        StepListAction::SwapDown(i) => {
            state.steps.swap(i, i + 1);
            state.expanded_step = Some(i + 1);
        }
        StepListAction::Remove(i) => {
            state.steps.remove(i);
            state.expanded_step = None;
        }
    }
}

enum StepListAction {
    None,
    SwapUp(usize),
    SwapDown(usize),
    Remove(usize),
}

#[allow(clippy::too_many_arguments)]
fn show_ordered_step_card(
    ui: &mut egui::Ui,
    idx: usize,
    len: usize,
    expanded: bool,
    step_name: &str,
    step: &mut BatchStep,
    expanded_slot: &mut Option<usize>,
    locale: Locale,
    palette: Palette,
    action: &mut StepListAction,
) {
    egui::Frame::new()
        .fill(if expanded {
            palette.selected
        } else {
            palette.code_bg
        })
        .stroke(Stroke::new(
            1.0,
            if expanded {
                palette.accent
            } else {
                palette.border
            },
        ))
        .corner_radius(6u8)
        .inner_margin(egui::Margin::symmetric(8, 5))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.colored_label(
                    palette.accent,
                    RichText::new(format!("#{}", idx + 1)).strong(),
                );
                let caret = if expanded {
                    ph::CARET_DOWN
                } else {
                    ph::CARET_RIGHT
                };
                let title_col = if expanded {
                    palette.accent
                } else {
                    palette.text
                };
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(format!("{caret} {step_name}"))
                                .color(title_col)
                                .strong(),
                        )
                        .frame(false),
                    )
                    .clicked()
                {
                    *expanded_slot = (!expanded).then_some(idx);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button(ph::X).clicked() {
                        *action = StepListAction::Remove(idx);
                    }
                    if idx + 1 < len && ui.small_button(ph::ARROW_DOWN).clicked() {
                        *action = StepListAction::SwapDown(idx);
                    }
                    if idx > 0 && ui.small_button(ph::ARROW_UP).clicked() {
                        *action = StepListAction::SwapUp(idx);
                    }
                });
            });
            if expanded {
                ui.add_space(4.0);
                edit_step_inline(ui, idx, step, locale);
            }
        });
}

fn show_quick_add_steps(
    ui: &mut egui::Ui,
    state: &mut BatchState,
    locale: Locale,
    palette: Palette,
    p12_default: Option<&PathBuf>,
    cmd: &mut Option<Cmd>,
) {
    ui.colored_label(
        palette.muted,
        RichText::new(locale.pick("快捷追加步骤：", "Add Step:")).size(12.0),
    );
    let active_p12 = state.p12_path.clone().or_else(|| p12_default.cloned());
    ui.horizontal_wrapped(|ui| {
        show_quick_add_doc_steps(ui, state, locale);
        show_quick_add_sec_steps(ui, state, locale, active_p12.as_ref(), cmd);
    });
}

fn show_quick_add_doc_steps(ui: &mut egui::Ui, state: &mut BatchState, locale: Locale) {
    if ui
        .small_button(locale.pick("+ 创建 PDF", "+ Create PDF"))
        .clicked()
    {
        state.steps.push(BatchStep::CreatePdf {
            pdfa_level: None,
            embed_source: false,
        });
    }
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
    if ui.small_button(locale.pick("+ 预检", "+ Audit")).clicked() {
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
        let terms = state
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
        .small_button(format!(
            "+ {} {}",
            locale.pick("导出", "Export"),
            state.export_format.extension().to_uppercase()
        ))
        .clicked()
    {
        state.steps.push(BatchStep::Export {
            format: state.export_format,
            dpi: 150.0,
        });
    }
    if ui.small_button(locale.pick("+ 拆分", "+ Split")).clicked() {
        let ranges = state
            .split_ranges_input
            .split([';', '；'])
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
        state.steps.push(BatchStep::Split { ranges });
    }
}

fn show_quick_add_sec_steps(
    ui: &mut egui::Ui,
    state: &mut BatchState,
    locale: Locale,
    active_p12: Option<&PathBuf>,
    cmd: &mut Option<Cmd>,
) {
    let can_enc = !state.encrypt_owner_pw.is_empty();
    if ui
        .add_enabled(
            can_enc,
            egui::Button::new(locale.pick("+ 加密", "+ Encrypt")).small(),
        )
        .on_disabled_hover_text(locale.pick(
            "请先在下方输入加密密码",
            "Enter Encrypt Owner PW below first",
        ))
        .clicked()
    {
        state.steps.push(BatchStep::Encrypt {
            user_password: state.encrypt_user_pw.clone(),
            owner_password: state.encrypt_owner_pw.clone(),
            algorithm: EncryptionAlgorithm::Aes256,
            permissions: PdfPermissions::read_only(),
        });
    }
    let can_dec = !state.decrypt_pw.is_empty();
    if ui
        .add_enabled(
            can_dec,
            egui::Button::new(locale.pick("+ 解密", "+ Unlock")).small(),
        )
        .on_disabled_hover_text(
            locale.pick("请先在下方输入解密密码", "Enter Unlock PW below first"),
        )
        .clicked()
    {
        state.steps.push(BatchStep::Unlock {
            password: state.decrypt_pw.clone(),
        });
    }
    if let Some(p12) = active_p12 {
        if ui.small_button(locale.pick("+ 签章", "+ Sign")).clicked() {
            state.steps.push(BatchStep::Sign {
                p12_path: p12.clone(),
                p12_password: state.sign_p12_pw.clone(),
                subfilter: SignatureSubFilter::EtsiCadesDetached,
                reason: Some("Batch approved by RPG".into()),
                location: None,
                visible_stamp: true,
            });
        }
    } else if ui
        .small_button(format!(
            "{} {}",
            ph::KEY,
            locale.pick("选证书签章...", "Pick .p12...")
        ))
        .clicked()
    {
        *cmd = Some(Cmd::Batch(BatchCmd::PickP12));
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
}

fn show_step_defaults_bar(
    ui: &mut egui::Ui,
    state: &mut BatchState,
    locale: Locale,
    palette: Palette,
    p12_default: Option<&PathBuf>,
    cmd: &mut Option<Cmd>,
) {
    ui.horizontal_wrapped(|ui| {
        ui.colored_label(palette.muted, "PDF/A:");
        for &lvl in PdfALevel::all() {
            if ui
                .selectable_label(state.pdfa_level == lvl, lvl.short_code().to_uppercase())
                .clicked()
            {
                state.pdfa_level = lvl;
            }
        }
        ui.separator();
        ui.colored_label(palette.muted, locale.pick("导出:", "Export:"));
        for fmt in BATCH_EXPORT_FORMATS {
            if ui
                .selectable_label(state.export_format == fmt, fmt.extension().to_uppercase())
                .clicked()
            {
                state.export_format = fmt;
            }
        }
    });
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        ui.label(locale.pick("水印:", "Watermark:"));
        ui.add(egui::TextEdit::singleline(&mut state.watermark_text).desired_width(142.0));
        ui.label(locale.pick("加密:", "Enc PW:"));
        ui.add(
            egui::TextEdit::singleline(&mut state.encrypt_owner_pw)
                .password(true)
                .desired_width(92.0),
        );
        ui.label(locale.pick("解密:", "Unlock:"));
        ui.add(
            egui::TextEdit::singleline(&mut state.decrypt_pw)
                .password(true)
                .desired_width(92.0),
        );
    });
    ui.add_space(3.0);
    ui.horizontal_wrapped(|ui| {
        if ui
            .small_button(format!(
                "{} {}",
                ph::KEY,
                locale.pick("证书 .p12", "Cert .p12")
            ))
            .clicked()
        {
            *cmd = Some(Cmd::Batch(BatchCmd::PickP12));
        }
        let active_p12 = state.p12_path.as_ref().or(p12_default);
        if let Some(p) = active_p12 {
            let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("cert.p12");
            ui.colored_label(palette.text, RichText::new(name).strong());
        }
        ui.label(locale.pick("证书密码:", "Cert PW:"));
        ui.add(
            egui::TextEdit::singleline(&mut state.sign_p12_pw)
                .password(true)
                .desired_width(90.0),
        );
    });
}
