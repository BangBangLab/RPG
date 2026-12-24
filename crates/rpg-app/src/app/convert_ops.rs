//! Asynchronous Convert Studio export and PDF creation dialog handlers.

use super::RpgApp;
use super::jobs::JobOutcome;
use rpg_convert::{
    CreateOptions, ExportFormat, ExportOptions, PdfAExportOptions, create_pdf, export_pdf,
    export_pdf_to_pdfa, guess_mime_from_path,
};
use rpg_io::ResourceLocator;
use rpg_model::{OcrConfig, PdfAAssociationKind, PdfAAttachment};
use rpg_ocr::OcrEngine;
use rpg_pdf::audit_pdfa;
use std::path::PathBuf;
use std::sync::Arc;

impl RpgApp {
    pub(super) fn export_active_pdf_dialog(&mut self) {
        if !self.interactive || !self.ensure_not_busy() {
            return;
        }
        let Some(tab) = self.tabs.get(self.active_tab) else {
            self.notify(
                self.locale
                    .pick("请先打开一个 PDF 文档", "Open a PDF document first"),
            );
            return;
        };
        if !tab.doc.security_info().can_copy() {
            self.notify(self.locale.pick(
                "受保护文档禁止导出或提取内容",
                "Exporting/extracting content is restricted by PDF permissions",
            ));
            return;
        }

        let format = self.convert_state.export_format;
        let selected = match rpg_model::PageRangeSpec::parse(
            &self.convert_state.export_pages,
            tab.doc.page_count(),
        ) {
            Ok(spec) => spec,
            Err(err) => {
                self.notify(format!(
                    "{}: {err}",
                    self.locale.pick("页码范围无效", "Invalid page range")
                ));
                return;
            }
        };
        let stem = tab
            .title
            .trim_end_matches(".pdf")
            .trim_end_matches(".PDF")
            .to_owned();
        let Some(dest) = pick_export_destination(format, &stem, selected.pages().len()) else {
            return;
        };

        let doc = Arc::clone(&tab.doc);
        let mut opts = ExportOptions::new(format);
        opts.pages = self.convert_state.export_pages.clone();
        opts.dpi = f32::from(self.convert_state.export_dpi);
        opts.theme = if self.convert_state.export_apply_paper_theme {
            self.render_theme
        } else {
            rpg_render::RenderTheme::Normal
        };
        opts.auto_ocr = self.convert_state.export_auto_ocr;
        opts.extract_images = self.convert_state.export_extract_images;
        opts.limits = self.limits;

        let locale = self.locale;
        let label = format!(
            "{} (.{})...",
            locale.pick("正在导出 PDF", "Exporting PDF"),
            format.extension()
        );
        if !self.jobs.spawn(label, move |token| {
            let (ocr, ocr_note) =
                load_optional_ocr(opts.auto_ocr && !opts.format.is_image_format(), locale);
            match export_pdf(&doc, &opts, ocr.as_ref(), &dest, &token) {
                Ok(rep) => JobOutcome {
                    message: format!(
                        "{}: {} ({} {}, {} B){ocr_note}",
                        locale.pick("导出成功", "Exported"),
                        rep.primary_output.display(),
                        rep.pages_processed,
                        locale.pick("页", "pages"),
                        rep.total_bytes
                    ),
                    ..JobOutcome::default()
                },
                Err(err) => JobOutcome {
                    message: format!("{}: {err}", locale.pick("导出失败", "Export failed")),
                    ..JobOutcome::default()
                },
            }
        }) {
            self.notify(locale.pick("已有后台任务正在执行", "Another background job is running"));
        }
    }

    pub(super) fn create_pdf_from_documents_dialog(&mut self) {
        if !self.interactive || !self.ensure_not_busy() {
            return;
        }
        let Some(inputs) = rfd::FileDialog::new()
            .add_filter(
                "Documents (MD, DOCX, HTML, XLSX, ODS, CSV, TXT)",
                &[
                    "md", "markdown", "docx", "doc", "html", "htm", "xlsx", "xls", "ods", "csv",
                    "txt",
                ],
            )
            .pick_files()
        else {
            return;
        };
        if inputs.is_empty() {
            return;
        }
        let default_name = suggested_pdf_name(&inputs);
        let Some(dest) = rfd::FileDialog::new()
            .add_filter("PDF", &["pdf"])
            .set_file_name(&default_name)
            .save_file()
        else {
            return;
        };
        self.spawn_create_pdf_job(inputs, dest, false);
    }

    pub(super) fn create_pdf_from_images_dialog(&mut self) {
        if !self.interactive || !self.ensure_not_busy() {
            return;
        }
        let Some(inputs) = rfd::FileDialog::new()
            .add_filter(
                "Images / TIFF / SVG",
                &["png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff", "svg"],
            )
            .pick_files()
        else {
            return;
        };
        if inputs.is_empty() {
            return;
        }
        let default_name = suggested_pdf_name(&inputs);
        let Some(dest) = rfd::FileDialog::new()
            .add_filter("PDF", &["pdf"])
            .set_file_name(&default_name)
            .save_file()
        else {
            return;
        };
        let run_ocr = self.convert_state.create_ocr_images;
        self.spawn_create_pdf_job(inputs, dest, run_ocr);
    }

    fn spawn_create_pdf_job(&mut self, inputs: Vec<PathBuf>, dest: PathBuf, ocr_images: bool) {
        let opts = CreateOptions {
            page_size: self.convert_state.page_size,
            page_numbers: self.convert_state.create_page_numbers,
            ocr_images,
            ..CreateOptions::default()
        };
        let locale = self.locale;
        let label = locale.pick("正在生成 PDF...", "Creating PDF...").to_owned();
        if !self.jobs.spawn(label, move |token| {
            let (ocr, ocr_note) = load_optional_ocr(opts.ocr_images, locale);
            match create_pdf(&inputs, &opts, ocr.as_ref(), &dest, &token) {
                Ok(rep) => JobOutcome {
                    message: format!(
                        "{}: {} ({} {}, {} OCR){ocr_note}",
                        locale.pick("已生成 PDF", "Created PDF"),
                        rep.output_path.display(),
                        rep.page_count,
                        locale.pick("页", "pages"),
                        rep.ocr_pages_baked
                    ),
                    open_pdf: Some(rep.output_path),
                    ..JobOutcome::default()
                },
                Err(err) => JobOutcome {
                    message: format!(
                        "{}: {err}",
                        locale.pick("生成 PDF 失败", "Create PDF failed")
                    ),
                    ..JobOutcome::default()
                },
            }
        }) {
            self.notify(locale.pick("已有后台任务正在执行", "Another background job is running"));
        }
    }

    pub(super) fn run_pdfa_audit_active(&mut self) {
        if !self.ensure_not_busy() {
            return;
        }
        let Some(tab) = self.tabs.get(self.active_tab) else {
            self.notify(
                self.locale
                    .pick("请先打开一个 PDF 文档", "Open a PDF document first"),
            );
            return;
        };
        let doc = Arc::clone(&tab.doc);
        let doc_id = doc.doc_id();
        self.convert_state.sync_active_doc(Some(doc_id));
        self.convert_state.pdfa_last_exported = None;
        let target = self.convert_state.pdfa_audit_target;
        let locale = self.locale;
        let label = format!(
            "{} ({})...",
            locale.pick("运行 PDF/A 预检", "Auditing"),
            target.label()
        );
        if !self.jobs.spawn(label, move |_token| {
            let rep = audit_pdfa(&doc, target);
            let verdict = if rep.compliant {
                locale.pick("通过合规", "COMPLIANT")
            } else {
                locale.pick("未通过", "NON-COMPLIANT")
            };
            JobOutcome {
                message: format!(
                    "{} {}: {verdict} (Pass {}, Fail {})",
                    locale.pick("预检结果", "Preflight"),
                    target.label(),
                    rep.pass_count,
                    rep.fail_count
                ),
                pdfa_audit: Some((doc_id, rep)),
                ..JobOutcome::default()
            }
        }) {
            self.notify(locale.pick("已有后台任务正在执行", "Another background job is running"));
        }
    }

    pub(super) fn export_active_pdfa_dialog(&mut self) {
        if !self.interactive || !self.ensure_not_busy() {
            return;
        }
        let Some(tab) = self.tabs.get(self.active_tab) else {
            self.notify(
                self.locale
                    .pick("请先打开一个 PDF 文档", "Open a PDF document first"),
            );
            return;
        };
        if !tab.doc.security_info().can_copy() {
            self.notify(self.locale.pick(
                "受保护文档禁止导出为 PDF/A 归档",
                "Exporting to PDF/A is restricted by PDF permissions",
            ));
            return;
        }
        let doc = Arc::clone(&tab.doc);
        let doc_id = doc.doc_id();
        self.convert_state.sync_active_doc(Some(doc_id));
        let level = self.convert_state.pdfa_export_level;
        let stem = tab.title.trim_end_matches(".pdf").trim_end_matches(".PDF");
        let Some(dest) = rfd::FileDialog::new()
            .add_filter("PDF/A", &["pdf"])
            .set_file_name(format!("{stem}_pdfa_{}.pdf", level.short_code()))
            .save_file()
        else {
            return;
        };

        let opts = PdfAExportOptions {
            level,
            mode: self.convert_state.pdfa_mode,
            dpi: f32::from(self.convert_state.pdfa_dpi),
            auto_ocr: self.convert_state.pdfa_auto_ocr,
            attachments: if level.allows_embedded_files() {
                self.convert_state.pdfa_attachments.clone()
            } else {
                Vec::new()
            },
            limits: self.limits,
            ..PdfAExportOptions::default()
        };
        let locale = self.locale;
        let label = format!(
            "{} {}...",
            locale.pick("正在导出", "Exporting"),
            level.label()
        );
        if !self.jobs.spawn(label, move |token| {
            let (ocr, ocr_note) = load_optional_ocr(opts.auto_ocr, locale);
            match export_pdf_to_pdfa(&doc, &opts, ocr.as_ref(), &dest, &token) {
                Ok(rep) => JobOutcome {
                    message: format!(
                        "{} {}: {} ({} B, {}){ocr_note}",
                        locale.pick("已导出", "Exported"),
                        rep.level.label(),
                        rep.output_path.display(),
                        rep.output_bytes,
                        if rep.audit.compliant {
                            "COMPLIANT"
                        } else {
                            "CHECK"
                        }
                    ),
                    pdfa_audit: Some((doc_id, rep.audit)),
                    pdfa_exported: Some((doc_id, rep.output_path)),
                    ..JobOutcome::default()
                },
                Err(err) => JobOutcome {
                    message: format!(
                        "{}: {err}",
                        locale.pick("PDF/A 导出失败", "PDF/A export failed")
                    ),
                    ..JobOutcome::default()
                },
            }
        }) {
            self.notify(locale.pick("已有后台任务正在执行", "Another background job is running"));
        }
    }

    pub(super) fn open_exported_pdfa(&mut self) {
        let Some((_, path)) = self.convert_state.pdfa_last_exported.clone() else {
            return;
        };
        self.open_path(path, "");
    }

    pub(super) fn pick_pdfa_attachment_dialog(&mut self) {
        if !self.interactive {
            return;
        }
        if let Some(path) = rfd::FileDialog::new().pick_file() {
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("attachment")
                .to_owned();
            let mime = guess_mime_from_path(&path).to_owned();
            self.convert_state.pdfa_attachments.push(PdfAAttachment {
                path,
                mime_type: mime,
                description: format!("Associated file ({name})"),
                relationship: PdfAAssociationKind::Supplement,
            });
        }
    }

    #[cfg(test)]
    pub(crate) fn open_pdfa_studio_and_audit_sync(&mut self, target: rpg_model::PdfALevel) {
        self.mode = crate::commands::WorkspaceMode::Convert;
        self.convert_state.active_tab = crate::chrome::ConvertStudioTab::PdfA;
        self.convert_state.pdfa_audit_target = target;
        if let Some(tab) = self.tabs.get(self.active_tab) {
            self.convert_state.sync_active_doc(Some(tab.doc.doc_id()));
            self.convert_state.pdfa_audit_report = Some(audit_pdfa(&tab.doc, target));
        }
    }
}

fn pick_export_destination(format: ExportFormat, stem: &str, page_count: usize) -> Option<PathBuf> {
    let multi_image_dir =
        format.is_image_format() && format != ExportFormat::Tiff && page_count > 1;
    if multi_image_dir {
        rfd::FileDialog::new().pick_folder()
    } else {
        let ext = format.extension();
        rfd::FileDialog::new()
            .add_filter(ext.to_ascii_uppercase(), &[ext])
            .set_file_name(format!("{stem}.{ext}"))
            .save_file()
    }
}

pub(super) fn load_optional_ocr(
    enabled: bool,
    locale: crate::i18n::Locale,
) -> (Option<OcrEngine>, String) {
    if !enabled {
        return (None, String::new());
    }
    match OcrEngine::load(OcrConfig::default(), &ResourceLocator::new()) {
        Ok(engine) => (Some(engine), String::new()),
        Err(_) => (
            None,
            locale
                .pick(
                    "（OCR 模型未就绪，已跳过识别）",
                    " (OCR models unavailable; skipped)",
                )
                .to_owned(),
        ),
    }
}

fn suggested_pdf_name(inputs: &[PathBuf]) -> String {
    let stem = inputs
        .first()
        .and_then(|p| p.file_stem())
        .and_then(|s| s.to_str())
        .unwrap_or("converted");
    format!("{stem}.pdf")
}
