//! Inline parameter editor for expanded [`BatchStep`] cards split from [`super::batch_steps`].

use crate::i18n::Locale;
use eframe::egui;
use rpg_model::{BatchExportFormat, BatchStep, PdfALevel};

pub(super) const BATCH_EXPORT_FORMATS: [BatchExportFormat; 6] = [
    BatchExportFormat::Markdown,
    BatchExportFormat::Docx,
    BatchExportFormat::Html,
    BatchExportFormat::Xlsx,
    BatchExportFormat::Png,
    BatchExportFormat::Tiff,
];

/// Render inline editable parameters for one expanded [`BatchStep`].
pub(super) fn edit_step_inline(
    ui: &mut egui::Ui,
    step_idx: usize,
    step: &mut BatchStep,
    locale: Locale,
) {
    match step {
        BatchStep::Watermark { spec } => {
            ui.horizontal(|ui| {
                ui.label(locale.pick("水印文字：", "Text:"));
                ui.add(egui::TextEdit::singleline(&mut spec.text).desired_width(180.0));
            });
        }
        BatchStep::Ocr { force, dpi, .. } => {
            ui.horizontal(|ui| {
                ui.checkbox(force, locale.pick("强制覆盖已有文字", "Force re-OCR"));
                ui.label("DPI:");
                ui.add(egui::DragValue::new(dpi).range(120.0..=300.0).speed(5.0));
            });
        }
        BatchStep::ConvertToPdfA {
            level, auto_ocr, ..
        } => edit_pdfa_level_inline(ui, level, auto_ocr, "OCR"),
        BatchStep::AuditPdfA {
            target_level,
            fail_non_compliant,
        } => edit_pdfa_level_inline(
            ui,
            target_level,
            fail_non_compliant,
            locale.pick("不合规记失败", "Fail non-compliant"),
        ),
        BatchStep::Export { format, dpi } => edit_export_inline(ui, format, dpi),
        BatchStep::Encrypt {
            user_password,
            owner_password,
            ..
        } => edit_encrypt_inline(ui, user_password, owner_password, locale),
        BatchStep::Unlock { password } => {
            ui.horizontal(|ui| {
                ui.label(locale.pick("权限密码：", "Owner PW:"));
                ui.add(
                    egui::TextEdit::singleline(password)
                        .password(true)
                        .desired_width(140.0),
                );
            });
        }
        BatchStep::RedactText {
            terms,
            case_sensitive,
            ..
        } => edit_redact_inline(ui, step_idx, terms, case_sensitive, locale),
        BatchStep::Split { ranges } => edit_split_inline(ui, step_idx, ranges, locale),
        BatchStep::VerifySignatures {
            require_trusted, ..
        } => {
            ui.checkbox(
                require_trusted,
                locale.pick("要求证书链受本地 CA 信任", "Require trusted CA chain"),
            );
        }
        BatchStep::CreatePdf {
            pdfa_level,
            embed_source,
        } => edit_create_pdf_inline(ui, pdfa_level, embed_source, locale),
        BatchStep::Sign {
            visible_stamp,
            p12_password,
            ..
        } => {
            ui.horizontal(|ui| {
                ui.label(locale.pick("证书密码：", "Cert PW:"));
                ui.add(
                    egui::TextEdit::singleline(p12_password)
                        .password(true)
                        .desired_width(110.0),
                );
                ui.checkbox(visible_stamp, locale.pick("可视化签章", "Visible Seal"));
            });
        }
        BatchStep::MergeAll { output_name } => {
            ui.horizontal(|ui| {
                ui.label(locale.pick("输出文件名：", "Merged file:"));
                ui.add(egui::TextEdit::singleline(output_name).desired_width(170.0));
            });
        }
    }
}

fn edit_pdfa_level_inline(
    ui: &mut egui::Ui,
    level: &mut PdfALevel,
    flag: &mut bool,
    flag_label: &str,
) {
    ui.horizontal_wrapped(|ui| {
        for &lvl in PdfALevel::all() {
            if ui.selectable_label(*level == lvl, lvl.label()).clicked() {
                *level = lvl;
            }
        }
        ui.checkbox(flag, flag_label);
    });
}

fn edit_export_inline(ui: &mut egui::Ui, format: &mut BatchExportFormat, dpi: &mut f32) {
    ui.horizontal_wrapped(|ui| {
        for fmt in BATCH_EXPORT_FORMATS {
            if ui
                .selectable_label(*format == fmt, fmt.extension().to_uppercase())
                .clicked()
            {
                *format = fmt;
            }
        }
        ui.add(egui::DragValue::new(dpi).range(96.0..=300.0).suffix(" DPI"));
    });
}

fn edit_encrypt_inline(
    ui: &mut egui::Ui,
    user_password: &mut String,
    owner_password: &mut String,
    locale: Locale,
) {
    ui.horizontal(|ui| {
        ui.label(locale.pick("打开密码:", "Open PW:"));
        ui.add(
            egui::TextEdit::singleline(user_password)
                .password(true)
                .desired_width(86.0),
        );
        ui.label(locale.pick("权限密码:", "Owner PW:"));
        ui.add(
            egui::TextEdit::singleline(owner_password)
                .password(true)
                .desired_width(86.0),
        );
    });
}

#[derive(Clone)]
struct ListDraft {
    raw: String,
    synced: Vec<String>,
}

fn edit_delimited_list(
    ui: &mut egui::Ui,
    id_key: (&'static str, usize),
    items: &mut Vec<String>,
    seps: &[char],
    join_sep: &str,
    width: f32,
) {
    let draft_id = egui::Id::NULL.with(("rpg_batch_list_draft", id_key.0, id_key.1));
    let mut state = ui
        .ctx()
        .data_mut(|d| d.get_temp::<ListDraft>(draft_id))
        .filter(|s| s.synced == *items)
        .unwrap_or_else(|| ListDraft {
            raw: items.join(join_sep),
            synced: items.clone(),
        });
    if ui
        .add(egui::TextEdit::singleline(&mut state.raw).desired_width(width))
        .changed()
    {
        *items = state
            .raw
            .split(seps)
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
        state.synced = items.clone();
    }
    ui.ctx().data_mut(|d| d.insert_temp(draft_id, state));
}

fn edit_redact_inline(
    ui: &mut egui::Ui,
    step_idx: usize,
    terms: &mut Vec<String>,
    case_sensitive: &mut bool,
    locale: Locale,
) {
    ui.horizontal(|ui| {
        ui.label(locale.pick("脱敏词：", "Terms:"));
        edit_delimited_list(ui, ("redact", step_idx), terms, &[',', '，'], ", ", 170.0);
        ui.checkbox(case_sensitive, locale.pick("区分大小写", "Case"));
    });
}

fn edit_split_inline(ui: &mut egui::Ui, step_idx: usize, ranges: &mut Vec<String>, locale: Locale) {
    ui.horizontal(|ui| {
        ui.label(locale.pick("拆分范围：", "Ranges:"));
        edit_delimited_list(ui, ("split", step_idx), ranges, &[';', '；'], "; ", 190.0);
    });
}

fn edit_create_pdf_inline(
    ui: &mut egui::Ui,
    pdfa_level: &mut Option<PdfALevel>,
    embed_source: &mut bool,
    locale: Locale,
) {
    ui.horizontal(|ui| {
        ui.checkbox(embed_source, locale.pick("嵌入源文件", "Embed source"));
        if ui
            .selectable_label(pdfa_level.is_none(), locale.pick("标准 PDF", "Plain PDF"))
            .clicked()
        {
            *pdfa_level = None;
        }
        if ui
            .selectable_label(*pdfa_level == Some(PdfALevel::A2u), "PDF/A-2u")
            .clicked()
        {
            *pdfa_level = Some(PdfALevel::A2u);
        }
    });
}
