//! PDF/A Archival & Preflight Compliance Studio embedded inside Convert Studio.

use crate::chrome::convert::{ConvertState, ConvertStudioContext};
use crate::chrome::studio_ui::{studio_card_frame, studio_cta_button, studio_secondary_cta};
use crate::commands::Cmd;
use crate::i18n::Locale;
use crate::theme::Palette;
use eframe::egui::{self, RichText, Stroke, Vec2};
use egui_phosphor::regular as ph;
use rpg_model::{PdfACheckSeverity, PdfAConversionMode, PdfALevel};

/// Render the two-card PDF/A Preflight Audit + PDF/A Export workspace.
pub(crate) fn show_pdfa_workspace(
    ui: &mut egui::Ui,
    state: &mut ConvertState,
    ctx: &ConvertStudioContext<'_>,
    container_w: f32,
    busy: bool,
) -> Option<Cmd> {
    let mut cmd: Option<Cmd> = None;
    let gap = 18.0;
    let card_w = ((container_w - gap) * 0.5).max(340.0);

    ui.horizontal_top(|ui| {
        ui.set_width(container_w);
        ui.allocate_ui_with_layout(
            Vec2::new(card_w, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| show_audit_card(ui, state, ctx, busy, &mut cmd),
        );
        ui.add_space(gap);
        ui.allocate_ui_with_layout(
            Vec2::new(card_w, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| show_pdfa_export_card(ui, state, ctx, busy, &mut cmd),
        );
    });

    cmd
}

fn show_audit_card(
    ui: &mut egui::Ui,
    state: &mut ConvertState,
    ctx: &ConvertStudioContext<'_>,
    busy: bool,
    cmd: &mut Option<Cmd>,
) {
    let locale = ctx.locale;
    let palette = ctx.palette;
    studio_card_frame(palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.set_min_height(430.0);
        ui.label(
            RichText::new(format!(
                "{} {}",
                ph::CLIPBOARD_TEXT,
                locale.pick(
                    "ISO 19005 PDF/A 合规预检",
                    "ISO 19005 PDF/A Preflight Audit"
                )
            ))
            .size(16.0)
            .strong(),
        );
        ui.add_space(6.0);
        show_audit_doc_banner(ui, ctx);
        ui.add_space(8.0);
        ui.colored_label(palette.muted, locale.pick("目标标准", "Target Standard"));
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            for &lvl in PdfALevel::all() {
                if ui
                    .selectable_label(state.pdfa_audit_target == lvl, lvl.label())
                    .clicked()
                {
                    state.pdfa_audit_target = lvl;
                }
            }
        });
        ui.add_space(8.0);
        let can_run = ctx.active_doc_title.is_some() && !busy;
        let dis_tip = if busy {
            locale.pick(
                "当前有后台任务正在执行，请稍候",
                "Wait for active task to finish",
            )
        } else {
            locale.pick(
                "请先打开一个 PDF 文档再运行预检",
                "Open a PDF document to run preflight audit",
            )
        };
        let run_lbl = format!(
            "{} {}",
            ph::MAGNIFYING_GLASS,
            locale.pick("运行合规预检", "Run Preflight Audit")
        );
        if studio_secondary_cta(ui, palette, can_run, 34.0, &run_lbl, dis_tip).clicked() {
            *cmd = Some(Cmd::RunPdfAAudit);
        }
        ui.add_space(10.0);
        ui.separator();
        ui.add_space(8.0);
        show_audit_report_body(ui, state, ctx, cmd);
    });
}

fn show_audit_doc_banner(ui: &mut egui::Ui, ctx: &ConvertStudioContext<'_>) {
    let palette = ctx.palette;
    if let Some(title) = ctx.active_doc_title {
        ui.horizontal(|ui| {
            ui.colored_label(palette.accent, ph::FILE_PDF);
            ui.strong(title);
            if let Some(declared) = ctx.active_doc_pdfa {
                ui.colored_label(
                    palette.ok,
                    RichText::new(format!("· {} {}", ph::SEAL_CHECK, declared.label())).strong(),
                );
            }
        });
    } else {
        ui.colored_label(
            palette.muted,
            ctx.locale.pick(
                "请先打开一个 PDF 文档以运行预检。",
                "Open a PDF document to run preflight audit.",
            ),
        );
    }
}

fn show_audit_report_body(
    ui: &mut egui::Ui,
    state: &ConvertState,
    ctx: &ConvertStudioContext<'_>,
    cmd: &mut Option<Cmd>,
) {
    let locale = ctx.locale;
    let palette = ctx.palette;
    let Some(rep) = &state.pdfa_audit_report else {
        ui.colored_label(
            palette.muted,
            locale.pick(
                "将检查归档元数据声明与同步性、无加密要求、色彩配置文件、字体嵌入与文字映射，以及脚本和透明限制。",
                "Audits archival metadata declaration and sync, encryption ban, color profile, font embedding & character mapping, and prohibited scripts or transparency.",
            ),
        );
        return;
    };
    let (bg, border, fg, verdict) = if rep.compliant {
        (
            palette.ok_bg,
            palette.ok_border,
            palette.ok,
            locale.pick("通过合规校验", "COMPLIANT"),
        )
    } else {
        (
            palette.error_bg,
            palette.error_border,
            palette.error,
            locale.pick("未通过合规校验", "NON-COMPLIANT"),
        )
    };
    egui::Frame::new()
        .fill(bg)
        .stroke(Stroke::new(1.0, border))
        .corner_radius(6u8)
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(
                    fg,
                    RichText::new(format!(
                        "{} {} ({})",
                        if rep.compliant {
                            ph::SEAL_CHECK
                        } else {
                            ph::WARNING_CIRCLE
                        },
                        verdict,
                        rep.target_level.label()
                    ))
                    .strong(),
                );
                let counts = match locale {
                    Locale::ZhCn => format!(
                        "通过 {} · 警告 {} · 失败 {}",
                        rep.pass_count, rep.warning_count, rep.fail_count
                    ),
                    Locale::En => format!(
                        "Pass {} · Warn {} · Fail {}",
                        rep.pass_count, rep.warning_count, rep.fail_count
                    ),
                };
                ui.colored_label(palette.muted, counts);
            });
            if state
                .pdfa_last_exported
                .as_ref()
                .is_some_and(|(id, _)| Some(*id) == ctx.active_doc_id)
            {
                ui.add_space(6.0);
                let open_btn = egui::Button::new(format!(
                    "{} {}",
                    ph::ARROW_SQUARE_OUT,
                    locale.pick("打开归档副本", "Open Archived Copy")
                ))
                .fill(palette.panel)
                .stroke(Stroke::new(1.0, palette.border));
                if ui.add(open_btn).clicked() {
                    *cmd = Some(Cmd::OpenExportedPdfA);
                }
            }
        });
    ui.add_space(8.0);
    show_audit_checks_list(ui, &rep.checks, locale, palette);
}

fn show_audit_checks_list(
    ui: &mut egui::Ui,
    checks: &[rpg_model::PdfACheckItem],
    locale: Locale,
    palette: Palette,
) {
    egui::ScrollArea::vertical()
        .id_salt("pdfa_audit_list")
        .max_height(268.0)
        .show(ui, |ui| {
            for item in checks {
                let (tag, col) = match item.severity {
                    PdfACheckSeverity::Pass => (locale.pick("通过", "PASS"), palette.ok),
                    PdfACheckSeverity::Warning => (locale.pick("警告", "WARN"), palette.warn),
                    PdfACheckSeverity::Fail => (locale.pick("失败", "FAIL"), palette.error),
                };
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(col, RichText::new(format!("[{tag}]")).strong().size(11.5));
                    ui.colored_label(palette.muted, RichText::new(&item.rule_id).size(11.5));
                    ui.label(RichText::new(&item.message).size(12.0));
                });
                ui.add_space(3.0);
            }
        });
}

fn show_pdfa_export_card(
    ui: &mut egui::Ui,
    state: &mut ConvertState,
    ctx: &ConvertStudioContext<'_>,
    busy: bool,
    cmd: &mut Option<Cmd>,
) {
    let locale = ctx.locale;
    let palette = ctx.palette;
    studio_card_frame(palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.set_min_height(430.0);
        ui.label(
            RichText::new(format!(
                "{} {}",
                ph::ARCHIVE,
                locale.pick("导出 PDF/A 长期归档副本", "Export ISO 19005 PDF/A Archive")
            ))
            .size(16.0)
            .strong(),
        );
        ui.add_space(6.0);
        ui.colored_label(
            palette.muted,
            locale.pick(
                "生成符合长期保存标准的归档文件：内嵌标准 sRGB 色彩配置、归档元数据声明、子集字体与完整文字映射。",
                "Generates long-term archival PDFs with embedded sRGB color profile, synchronized archival metadata, and subset Unicode fonts.",
            ),
        );
        ui.add_space(10.0);
        ui.separator();
        ui.add_space(8.0);
        show_pdfa_export_options(ui, state, locale, palette);
        if state.pdfa_export_level.allows_embedded_files() {
            show_pdfa_attachments(ui, state, locale, palette, cmd);
        }
        ui.add_space(14.0);
        let can_export = ctx.active_doc_title.is_some() && !busy;
        let dis_tip = if busy {
            locale.pick("当前有后台任务正在执行，请稍候", "Wait for active task to finish")
        } else {
            locale.pick("请先打开一个 PDF 文档再导出归档", "Open a PDF document before exporting PDF/A")
        };
        let export_lbl = format!(
            "{} {} ({})",
            ph::SEAL_CHECK,
            locale.pick("导出并验证 PDF/A 归档...", "Export & Verify PDF/A Archive..."),
            state.pdfa_export_level.label()
        );
        if studio_cta_button(ui, palette, can_export, 36.0, &export_lbl, dis_tip).clicked() {
            *cmd = Some(Cmd::ExportActivePdfA);
        }
    });
}

fn show_pdfa_export_options(
    ui: &mut egui::Ui,
    state: &mut ConvertState,
    locale: Locale,
    palette: Palette,
) {
    ui.colored_label(palette.muted, locale.pick("归档标准", "Archival Standard"));
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        for &lvl in PdfALevel::all() {
            let txt = if lvl == PdfALevel::A2u {
                format!("{} {}", lvl.label(), locale.pick("(推荐)", "(Rec)"))
            } else {
                lvl.label().to_owned()
            };
            if ui
                .selectable_label(state.pdfa_export_level == lvl, txt)
                .clicked()
            {
                state.pdfa_export_level = lvl;
            }
        }
    });
    ui.add_space(10.0);
    ui.colored_label(palette.muted, locale.pick("转换模式", "Conversion Mode"));
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        if ui
            .selectable_label(
                state.pdfa_mode == PdfAConversionMode::ArchivalRasterText,
                locale.pick(
                    "零透明归档光栅 + 可检索文字层（推荐）",
                    "Searchable Archival Raster + Text (Recommended)",
                ),
            )
            .clicked()
        {
            state.pdfa_mode = PdfAConversionMode::ArchivalRasterText;
        }
        if ui
            .selectable_label(
                state.pdfa_mode == PdfAConversionMode::VectorRebuild,
                locale.pick("纯矢量文档重建", "Pure Vector Rebuild"),
            )
            .clicked()
        {
            state.pdfa_mode = PdfAConversionMode::VectorRebuild;
        }
    });
    ui.add_space(10.0);
    if state.pdfa_mode == PdfAConversionMode::ArchivalRasterText {
        ui.horizontal(|ui| {
            ui.label(locale.pick("归档分辨率：", "Archival DPI:"));
            for dpi in [150u16, 200, 300] {
                if ui
                    .selectable_label(state.pdfa_dpi == dpi, format!("{dpi} DPI"))
                    .clicked()
                {
                    state.pdfa_dpi = dpi;
                }
            }
        });
        ui.add_space(4.0);
    }
    ui.checkbox(
        &mut state.pdfa_auto_ocr,
        locale.pick(
            "对无文字扫描页自动离线 OCR（保障全文检索）",
            "Auto-OCR scanned pages offline (guarantees full-text searchability)",
        ),
    );
}

fn show_pdfa_attachments(
    ui: &mut egui::Ui,
    state: &mut ConvertState,
    locale: Locale,
    palette: Palette,
    cmd: &mut Option<Cmd>,
) {
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.colored_label(
            palette.muted,
            locale.pick("PDF/A-3/4 关联附件：", "Associated Files:"),
        );
        if ui
            .small_button(format!(
                "{} {}",
                ph::PAPERCLIP,
                locale.pick("添加附件", "Attach")
            ))
            .clicked()
        {
            *cmd = Some(Cmd::PickPdfAAttachment);
        }
    });
    let mut remove_idx = None;
    for (idx, att) in state.pdfa_attachments.iter().enumerate() {
        ui.horizontal(|ui| {
            let name = att
                .path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("file");
            ui.label(RichText::new(format!("• {name} ({})", att.mime_type)).size(12.0));
            if ui.small_button(ph::X).clicked() {
                remove_idx = Some(idx);
            }
        });
    }
    if let Some(idx) = remove_idx {
        state.pdfa_attachments.remove(idx);
    }
}
