//! Shared Minimalist Acrobat Crimson UI primitives for the 4 Toolbox Studios
//! (Convert/PDF-A, Security, Diff, Batch): single-source card frame, WCAG-compliant
//! primary/secondary CTAs, active-job banner, string truncation, and localized batch step titles.

use crate::commands::Cmd;
use crate::i18n::Locale;
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText, Stroke, Vec2};
use egui_phosphor::regular as ph;
use rpg_model::BatchStep;

/// Standard rounded panel card used across all 4 Toolbox Studios.
pub(crate) fn studio_card_frame(palette: Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(palette.panel)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(10u8)
        .inner_margin(egui::Margin::same(16))
}

/// Full-width solid crimson primary CTA button that uses `palette.text` (NOT `palette.muted`)
/// when disabled so egui's `disabled_alpha = 0.75` stays `>= 4.5:1` WCAG AA in Light & Dark modes.
pub(crate) fn studio_cta_button(
    ui: &mut egui::Ui,
    palette: Palette,
    enabled: bool,
    height: f32,
    text: &str,
    disabled_tip: &str,
) -> egui::Response {
    ui.with_layout(
        egui::Layout::top_down_justified(egui::Align::Center),
        |ui| {
            let (fill, fg, bstroke) = if enabled {
                (palette.button, Color32::WHITE, Stroke::NONE)
            } else {
                (
                    palette.code_bg,
                    palette.text,
                    Stroke::new(1.0, palette.border),
                )
            };
            let btn = egui::Button::new(RichText::new(text).color(fg).strong())
                .fill(fill)
                .stroke(bstroke)
                .min_size(Vec2::new(ui.available_width(), height));
            ui.add_enabled(enabled, btn)
                .on_disabled_hover_text(disabled_tip)
        },
    )
    .inner
}

/// Full-width secondary bordered action button for non-primary studio operations.
pub(crate) fn studio_secondary_cta(
    ui: &mut egui::Ui,
    palette: Palette,
    enabled: bool,
    height: f32,
    text: &str,
    disabled_tip: &str,
) -> egui::Response {
    ui.with_layout(
        egui::Layout::top_down_justified(egui::Align::Center),
        |ui| {
            let btn = egui::Button::new(RichText::new(text).color(palette.text).strong())
                .fill(palette.code_bg)
                .stroke(Stroke::new(1.0, palette.border))
                .min_size(Vec2::new(ui.available_width(), height));
            ui.add_enabled(enabled, btn)
                .on_disabled_hover_text(disabled_tip)
        },
    )
    .inner
}

/// Compact inline active background-job progress banner with Cancel button.
pub(crate) fn show_studio_job_banner(
    ui: &mut egui::Ui,
    label: &str,
    locale: Locale,
    palette: Palette,
    cmd: &mut Option<Cmd>,
) {
    egui::Frame::new()
        .fill(palette.panel)
        .stroke(Stroke::new(1.2, palette.accent))
        .corner_radius(8u8)
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.add_space(6.0);
                ui.strong(label);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .button(format!(
                            "{} {}",
                            ph::X_CIRCLE,
                            locale.pick("取消任务", "Cancel")
                        ))
                        .clicked()
                    {
                        *cmd = Some(Cmd::CancelActiveJob);
                    }
                });
            });
        });
}

/// Truncate UTF-8 text cleanly by character count with ellipsis.
pub(crate) fn truncate_text(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_owned()
    } else {
        format!("{}…", s.chars().take(max_chars).collect::<String>())
    }
}

/// Localized human-readable title for a [`BatchStep`] (never leaks raw PDF subfilters or wrong locale).
pub(crate) fn batch_step_title(step: &BatchStep, locale: Locale) -> String {
    match step {
        BatchStep::CreatePdf { pdfa_level, .. } => match pdfa_level {
            Some(lvl) => format!(
                "{} ({})",
                locale.pick("创建 PDF", "Create PDF"),
                lvl.label()
            ),
            None => locale.pick("创建 PDF", "Create PDF").to_owned(),
        },
        BatchStep::Ocr { .. } => locale.pick("离线 OCR 识别", "Offline OCR").to_owned(),
        BatchStep::ConvertToPdfA { level, .. } => {
            format!("{} {}", locale.pick("导出", "Export"), level.label())
        }
        BatchStep::AuditPdfA { target_level, .. } => {
            format!("{} {}", locale.pick("预检", "Audit"), target_level.label())
        }
        BatchStep::Export { format, .. } => format!(
            "{} {}",
            locale.pick("导出", "Export"),
            format.extension().to_uppercase()
        ),
        BatchStep::Encrypt { algorithm, .. } => {
            format!("{} {}", locale.pick("加密", "Encrypt"), algorithm.label())
        }
        BatchStep::Unlock { .. } => locale.pick("解除加密", "Unlock PDF").to_owned(),
        BatchStep::Sign { subfilter, .. } => {
            let profile = match subfilter {
                rpg_model::SignatureSubFilter::EtsiCadesDetached => "PAdES",
                rpg_model::SignatureSubFilter::AdbePkcs7Detached => "PKCS#7",
                _ => "Digital",
            };
            format!("{} ({profile})", locale.pick("数字签章", "Sign PDF"))
        }
        BatchStep::VerifySignatures { .. } => {
            locale.pick("验证数字签名", "Verify Signatures").to_owned()
        }
        BatchStep::RedactText { terms, .. } => match locale {
            Locale::ZhCn => format!("文本脱敏 ({} 项)", terms.len()),
            Locale::En => format!("Redact Text ({} terms)", terms.len()),
        },
        BatchStep::Split { ranges } => match locale {
            Locale::ZhCn => format!("按范围拆分 ({} 份)", ranges.len()),
            Locale::En => format!("Split Ranges ({} parts)", ranges.len()),
        },
        BatchStep::Watermark { spec } => {
            format!("{} \"{}\"", locale.pick("水印", "Watermark"), spec.text)
        }
        BatchStep::MergeAll { output_name } => {
            format!("{} ({output_name})", locale.pick("合并全部", "Merge All"))
        }
    }
}
