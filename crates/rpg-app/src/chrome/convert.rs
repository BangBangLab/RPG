//! Bidirectional Convert Studio workspace (`WorkspaceMode::Convert`) providing
//! PDF export (MD/DOCX/HTML/TXT/CSV/XLSX/PNG/JPEG/WebP/Multi-page TIFF) and
//! PDF creation (Documents + Images/TIFF/SVG + optional offline OCR searchable layer).

use crate::chrome::convert_create::show_create_card;
use crate::chrome::pdfa::show_pdfa_workspace;
use crate::commands::Cmd;
use crate::i18n::Locale;
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText, Stroke, Vec2};
use egui_phosphor::regular as ph;
use rpg_convert::{ExportFormat, PageSizePreset};
use rpg_model::{PdfAAttachment, PdfAAuditReport, PdfAConversionMode, PdfALevel};

/// Active sub-view inside the Convert & PDF/A Studio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ConvertStudioTab {
    /// Bidirectional PDF export and creation from office/markdown/image files.
    #[default]
    Convert,
    /// ISO 19005 PDF/A preflight compliance audit and archival export.
    PdfA,
}

/// Persistent UI configuration for Convert & PDF/A Studio.
#[derive(Debug, Clone)]
pub(crate) struct ConvertState {
    pub active_tab: ConvertStudioTab,
    pub export_format: ExportFormat,
    pub export_pages: String,
    pub export_dpi: u16,
    pub export_auto_ocr: bool,
    pub export_extract_images: bool,
    pub page_size: PageSizePreset,
    pub create_ocr_images: bool,
    pub create_page_numbers: bool,
    pub pdfa_audit_target: PdfALevel,
    pub pdfa_audit_report: Option<PdfAAuditReport>,
    pub pdfa_export_level: PdfALevel,
    pub pdfa_mode: PdfAConversionMode,
    pub pdfa_dpi: u16,
    pub pdfa_auto_ocr: bool,
    pub pdfa_attachments: Vec<PdfAAttachment>,
}

impl Default for ConvertState {
    fn default() -> Self {
        Self {
            active_tab: ConvertStudioTab::Convert,
            export_format: ExportFormat::Markdown,
            export_pages: String::new(),
            export_dpi: 150,
            export_auto_ocr: true,
            export_extract_images: true,
            page_size: PageSizePreset::A4,
            create_ocr_images: true,
            create_page_numbers: true,
            pdfa_audit_target: PdfALevel::A2u,
            pdfa_audit_report: None,
            pdfa_export_level: PdfALevel::A2u,
            pdfa_mode: PdfAConversionMode::ArchivalRasterText,
            pdfa_dpi: 200,
            pdfa_auto_ocr: true,
            pdfa_attachments: Vec::new(),
        }
    }
}

/// Contextual info passed into [`show_convert_studio`].
pub(crate) struct ConvertStudioContext<'a> {
    pub active_doc_title: Option<&'a str>,
    pub active_doc_pages: usize,
    pub active_doc_pdfa: Option<PdfALevel>,
    pub locale: Locale,
    pub palette: Palette,
    pub active_job: Option<&'a str>,
}

/// Render the Convert Studio dual-card workspace inside `CentralPanel`.
pub(crate) fn show_convert_studio(
    ui: &mut egui::Ui,
    state: &mut ConvertState,
    ctx: &ConvertStudioContext<'_>,
) -> Option<Cmd> {
    let mut cmd: Option<Cmd> = None;
    let locale = ctx.locale;
    let palette = ctx.palette;
    let busy = ctx.active_job.is_some();

    egui::ScrollArea::vertical().show(ui, |ui| {
        let avail_w = ui.available_width().max(640.0);
        let container_w = avail_w.min(1120.0);
        let side_margin = ((avail_w - container_w) * 0.5).max(16.0);

        ui.add_space(18.0);
        ui.horizontal(|ui| {
            ui.add_space(side_margin);
            ui.vertical(|ui| {
                ui.set_width(container_w);

                // Studio header banner + segmented sub-tab switcher
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "{} {}",
                            ph::ARROWS_LEFT_RIGHT,
                            locale.pick(
                                "格式转换与 PDF/A 归档工作台",
                                "Convert & PDF/A Archival Studio"
                            )
                        ))
                        .size(20.0)
                        .strong(),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .selectable_label(
                                state.active_tab == ConvertStudioTab::PdfA,
                                format!(
                                    "{} {}",
                                    ph::ARCHIVE,
                                    locale.pick("PDF/A 归档与预检", "PDF/A Archival & Preflight")
                                ),
                            )
                            .clicked()
                        {
                            state.active_tab = ConvertStudioTab::PdfA;
                        }
                        if ui
                            .selectable_label(
                                state.active_tab == ConvertStudioTab::Convert,
                                format!(
                                    "{} {}",
                                    ph::ARROWS_LEFT_RIGHT,
                                    locale.pick("双向格式转换", "Bidirectional Convert")
                                ),
                            )
                            .clicked()
                        {
                            state.active_tab = ConvertStudioTab::Convert;
                        }
                    });
                });
                ui.add_space(12.0);

                // Live progress bar when a background export/create job is active
                if let Some(job_label) = ctx.active_job {
                    show_active_job_banner(ui, job_label, locale, palette, &mut cmd);
                    ui.add_space(12.0);
                }

                if state.active_tab == ConvertStudioTab::PdfA {
                    cmd = show_pdfa_workspace(ui, state, ctx, container_w, busy);
                } else {
                    // Dual-card responsive two-column grid
                    let gap = 18.0;
                    let card_w = ((container_w - gap) * 0.5).max(340.0);
                    ui.horizontal_top(|ui| {
                        ui.set_width(container_w);
                        ui.allocate_ui_with_layout(
                            Vec2::new(card_w, 0.0),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                show_export_card(ui, state, ctx, busy, &mut cmd);
                            },
                        );
                        ui.add_space(gap);
                        ui.allocate_ui_with_layout(
                            Vec2::new(card_w, 0.0),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                show_create_card(ui, state, locale, palette, busy, &mut cmd);
                            },
                        );
                    });
                }
            });
        });
        ui.add_space(24.0);
    });

    cmd
}

fn show_active_job_banner(
    ui: &mut egui::Ui,
    label: &str,
    locale: Locale,
    palette: Palette,
    cmd: &mut Option<Cmd>,
) {
    egui::Frame::new()
        .fill(palette.panel_bg)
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

fn show_export_card(
    ui: &mut egui::Ui,
    state: &mut ConvertState,
    ctx: &ConvertStudioContext<'_>,
    busy: bool,
    cmd: &mut Option<Cmd>,
) {
    let locale = ctx.locale;
    let palette = ctx.palette;
    convert_card_frame(palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.set_min_height(386.0);
        ui.label(
            RichText::new(format!(
                "{} {}",
                ph::EXPORT,
                locale.pick("导出当前 PDF", "Export Active PDF")
            ))
            .size(16.0)
            .strong(),
        );
        ui.add_space(6.0);

        // Source PDF pill or prompt to open one
        if let Some(title) = ctx.active_doc_title {
            ui.horizontal(|ui| {
                ui.colored_label(palette.accent, ph::FILE_PDF);
                ui.strong(title);
                ui.colored_label(
                    palette.text_muted,
                    format!("({} {})", ctx.active_doc_pages, locale.pick("页", "pages")),
                );
            });
        } else {
            ui.horizontal(|ui| {
                ui.colored_label(
                    palette.text_muted,
                    locale.pick("当前未打开 PDF 文档。", "No active PDF document."),
                );
                if ui
                    .small_button(format!(
                        "{} {}",
                        ph::FOLDER_OPEN,
                        locale.pick("打开 PDF", "Open PDF")
                    ))
                    .clicked()
                {
                    *cmd = Some(Cmd::OpenDialog);
                }
            });
        }

        ui.add_space(10.0);
        ui.separator();
        ui.add_space(8.0);

        // Group 1: Document formats
        ui.colored_label(
            palette.text_muted,
            locale.pick("结构化文档", "Structured Documents"),
        );
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            for (fmt, label) in [
                (ExportFormat::Markdown, "Markdown (.md)"),
                (ExportFormat::Docx, "Word (.docx)"),
                (ExportFormat::Html, "HTML5 (.html)"),
                (
                    ExportFormat::Text,
                    locale.pick("纯文本 (.txt)", "Plain Text (.txt)"),
                ),
            ] {
                if ui
                    .selectable_label(state.export_format == fmt, label)
                    .clicked()
                {
                    state.export_format = fmt;
                }
            }
        });

        ui.add_space(10.0);
        // Group 2: Table extraction formats
        ui.colored_label(
            palette.text_muted,
            locale.pick("表格提取（规则线 + 文本列聚簇）", "Table Extraction"),
        );
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            for (fmt, label) in [
                (ExportFormat::Xlsx, "Excel (.xlsx)"),
                (ExportFormat::Csv, "CSV (.csv)"),
            ] {
                if ui
                    .selectable_label(state.export_format == fmt, label)
                    .clicked()
                {
                    state.export_format = fmt;
                }
            }
        });

        ui.add_space(10.0);
        // Group 3: Image formats
        ui.colored_label(
            palette.text_muted,
            locale.pick("页面光栅图像", "Page Images"),
        );
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            for (fmt, label) in [
                (ExportFormat::Png, "PNG"),
                (ExportFormat::Jpeg, "JPEG"),
                (ExportFormat::Webp, "WebP"),
                (
                    ExportFormat::Tiff,
                    locale.pick("多页 TIFF (.tif)", "Multi-page TIFF (.tif)"),
                ),
            ] {
                if ui
                    .selectable_label(state.export_format == fmt, label)
                    .clicked()
                {
                    state.export_format = fmt;
                }
            }
        });

        ui.add_space(12.0);
        ui.separator();
        ui.add_space(8.0);

        // Export options
        ui.horizontal(|ui| {
            ui.label(locale.pick("页码范围：", "Page range:"));
            ui.add(
                egui::TextEdit::singleline(&mut state.export_pages)
                    .hint_text(locale.pick("留空=全部，如 1-3,5", "Empty = all (e.g. 1-3,5)"))
                    .desired_width(180.0),
            );
        });
        ui.add_space(6.0);

        if state.export_format.is_image_format() {
            ui.horizontal(|ui| {
                ui.label(locale.pick("导出分辨率：", "Export DPI:"));
                for dpi in [120u16, 150, 220, 300] {
                    if ui
                        .selectable_label(state.export_dpi == dpi, format!("{dpi} DPI"))
                        .clicked()
                    {
                        state.export_dpi = dpi;
                    }
                }
            });
        } else {
            ui.checkbox(
                &mut state.export_auto_ocr,
                locale.pick(
                    "对扫描页自动启用离线 PP-OCRv6 识别",
                    "Auto-OCR scanned pages offline (PP-OCRv6)",
                ),
            );
            if matches!(
                state.export_format,
                ExportFormat::Markdown | ExportFormat::Html | ExportFormat::Docx
            ) {
                ui.checkbox(
                    &mut state.export_extract_images,
                    locale.pick("提取嵌入插图", "Extract embedded images"),
                );
            }
        }

        ui.add_space(14.0);
        let can_export = ctx.active_doc_title.is_some() && !busy;
        let btn_text = format!(
            "{} {} (.{})",
            ph::DOWNLOAD_SIMPLE,
            locale.pick("导出当前文档", "Export Active PDF"),
            state.export_format.extension()
        );
        ui.with_layout(
            egui::Layout::top_down_justified(egui::Align::Center),
            |ui| {
                let btn = egui::Button::new(RichText::new(btn_text).color(Color32::WHITE).strong())
                    .fill(palette.accent)
                    .min_size(Vec2::new(ui.available_width(), 36.0));
                if ui.add_enabled(can_export, btn).clicked() {
                    *cmd = Some(Cmd::ExportActivePdf);
                }
            },
        );
    });
}

pub(crate) fn convert_card_frame(palette: Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(palette.panel_bg)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(10u8)
        .inner_margin(egui::Margin::same(18))
}
