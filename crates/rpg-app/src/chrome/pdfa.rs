//! PDF/A Archival & Preflight Compliance Studio embedded inside Convert Studio.

use crate::chrome::convert::{ConvertState, ConvertStudioContext};
use crate::commands::Cmd;
use eframe::egui::{self, Color32, RichText, Stroke, Vec2};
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
    card_frame(palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.set_min_height(430.0);
        ui.label(
            RichText::new(format!(
                "{} {}",
                ph::CLIPBOARD_TEXT,
                locale.pick("ISO 19005 PDF/A 合规预检", "ISO 19005 PDF/A Preflight Audit")
            ))
            .size(16.0)
            .strong(),
        );
        ui.add_space(6.0);

        if let Some(title) = ctx.active_doc_title {
            ui.horizontal(|ui| {
                ui.colored_label(palette.accent, ph::FILE_PDF);
                ui.strong(title);
                if let Some(declared) = ctx.active_doc_pdfa {
                    ui.colored_label(
                        Color32::from_rgb(16, 138, 70),
                        RichText::new(format!("· {} {}", ph::SEAL_CHECK, declared.label())).strong(),
                    );
                }
            });
        } else {
            ui.colored_label(
                palette.text_muted,
                locale.pick("请先打开一个 PDF 文档以运行预检。", "Open a PDF document to run preflight audit."),
            );
        }

        ui.add_space(8.0);
        ui.colored_label(palette.text_muted, locale.pick("目标标准", "Target Standard"));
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
        ui.with_layout(
            egui::Layout::top_down_justified(egui::Align::Center),
            |ui| {
                let run_btn = egui::Button::new(
                    RichText::new(format!(
                        "{} {}",
                        ph::MAGNIFYING_GLASS,
                        locale.pick("运行合规模检", "Run Preflight Audit")
                    ))
                    .color(Color32::WHITE)
                    .strong(),
                )
                .fill(palette.accent)
                .min_size(Vec2::new(ui.available_width(), 34.0));
                if ui.add_enabled(can_run, run_btn).clicked() {
                    *cmd = Some(Cmd::RunPdfAAudit);
                }
            },
        );

        ui.add_space(10.0);
        ui.separator();
        ui.add_space(8.0);

        if let Some(rep) = &state.pdfa_audit_report {
            let (bg, border, fg, verdict) = if rep.compliant {
                (
                    Color32::from_rgba_unmultiplied(22, 163, 74, 22),
                    Color32::from_rgb(22, 163, 74),
                    Color32::from_rgb(15, 118, 56),
                    locale.pick("通过合规校验", "COMPLIANT"),
                )
            } else {
                (
                    Color32::from_rgba_unmultiplied(220, 38, 38, 22),
                    Color32::from_rgb(205, 44, 44),
                    Color32::from_rgb(180, 28, 28),
                    locale.pick("未通过合规校验", "NON-COMPLIANT"),
                )
            };
            egui::Frame::new()
                .fill(bg)
                .stroke(Stroke::new(1.0, border))
                .corner_radius(6u8)
                .inner_margin(egui::Margin::symmetric(10, 7))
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
                        ui.colored_label(
                            palette.text_muted,
                            format!(
                                "Pass {} · Warn {} · Fail {}",
                                rep.pass_count, rep.warning_count, rep.fail_count
                            ),
                        );
                    });
                });

            ui.add_space(8.0);
            egui::ScrollArea::vertical()
                .id_salt("pdfa_audit_list")
                .max_height(280.0)
                .show(ui, |ui| {
                    for item in &rep.checks {
                        let (tag, col) = match item.severity {
                            PdfACheckSeverity::Pass => ("PASS", Color32::from_rgb(22, 148, 72)),
                            PdfACheckSeverity::Warning => ("WARN", Color32::from_rgb(196, 118, 12)),
                            PdfACheckSeverity::Fail => ("FAIL", Color32::from_rgb(205, 42, 42)),
                        };
                        ui.horizontal_wrapped(|ui| {
                            ui.colored_label(col, RichText::new(format!("[{tag}]")).strong().size(11.5));
                            ui.colored_label(
                                palette.text_muted,
                                RichText::new(&item.rule_id).size(11.5),
                            );
                            ui.label(RichText::new(&item.message).size(12.0));
                        });
                        ui.add_space(3.0);
                    }
                });
        } else {
            ui.colored_label(
                palette.text_muted,
                locale.pick(
                    "将检查 XMP pdfaid 声明、/Info 同步、加密禁令、ICC GTS_PDFA1 色彩配置、字体嵌入与 /ToUnicode、LZW/JS/透明禁令等条款。",
                    "Audits XMP pdfaid, /Info sync, encryption ban, ICC GTS_PDFA1 OutputIntent, font embedding & /ToUnicode, and banned JS/LZW/transparency.",
                ),
            );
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
    card_frame(palette).show(ui, |ui| {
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
            palette.text_muted,
            locale.pick(
                "基于 krilla 0.8.2 原生校验器：内嵌 ICC v4 sRGB 色彩配置、同步 XMP pdfaid、子集 TrueType + /ToUnicode 映射。",
                "Powered by krilla 0.8.2 validator: ICC v4 sRGB OutputIntent, synchronized XMP pdfaid, subset TrueType + /ToUnicode.",
            ),
        );

        ui.add_space(10.0);
        ui.separator();
        ui.add_space(8.0);

        ui.colored_label(palette.text_muted, locale.pick("归档标准", "Archival Standard"));
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            for &lvl in PdfALevel::all() {
                let txt = if lvl == PdfALevel::A2u {
                    format!("{} ★", lvl.label())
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
        ui.colored_label(palette.text_muted, locale.pick("转换模式", "Conversion Mode"));
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            if ui
                .selectable_label(
                    state.pdfa_mode == PdfAConversionMode::ArchivalRasterText,
                    locale.pick("零透明归档光栅 + 可检索 Unicode 层（推荐）", "Searchable Archival Raster + Unicode (Recommended)"),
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
                "对无文字扫描页自动离线 OCR（保障 Level U / A-4 全文检索）",
                "Auto-OCR scanned pages offline (guarantees Level U / A-4 searchability)",
            ),
        );

        if state.pdfa_export_level.allows_embedded_files() {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.colored_label(
                    palette.text_muted,
                    locale.pick("PDF/A-3/4 关联附件 (/AF)：", "Associated Files (/AF):"),
                );
                if ui
                    .small_button(format!("{} {}", ph::PAPERCLIP, locale.pick("添加附件", "Attach")))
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

        ui.add_space(14.0);
        let can_export = ctx.active_doc_title.is_some() && !busy;
        ui.with_layout(
            egui::Layout::top_down_justified(egui::Align::Center),
            |ui| {
                let btn = egui::Button::new(
                    RichText::new(format!(
                        "{} {} ({})",
                        ph::SEAL_CHECK,
                        locale.pick("导出并验证 PDF/A 归档...", "Export & Verify PDF/A Archive..."),
                        state.pdfa_export_level.label()
                    ))
                    .color(Color32::WHITE)
                    .strong(),
                )
                .fill(palette.accent)
                .min_size(Vec2::new(ui.available_width(), 36.0));
                if ui.add_enabled(can_export, btn).clicked() {
                    *cmd = Some(Cmd::ExportActivePdfA);
                }
            },
        );
    });
}

fn card_frame(palette: crate::theme::Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(palette.panel_bg)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(10u8)
        .inner_margin(egui::Margin::same(18))
}
