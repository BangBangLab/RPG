//! Asynchronous Multi-Document Diff Studio controllers driven by the persistent
//! reusable background preview worker (`diff_worker.rs`).

use super::RpgApp;
use super::convert_ops::load_optional_ocr;
use super::diff_worker::{DiffPreviewPayload, DiffPreviewReq};
use super::jobs::JobOutcome;
use eframe::egui::TextureOptions;
use rpg_diff::{ReportRenderContext, compare_pdfs, write_diff_report_html, write_diff_report_pdf};
use rpg_io::OpenPolicy;
use rpg_model::DiffOptions;
use rpg_pdf::PdfDocument;
use std::sync::Arc;
use std::sync::atomic::Ordering;

impl RpgApp {
    pub(super) fn invalidate_diff_preview_gen(&mut self) {
        let next = self.diff_preview_gen.fetch_add(1, Ordering::Relaxed) + 1;
        self.diff_state.preview_gen = next;
    }

    pub(super) fn diff_pick_doc_dialog(&mut self, is_a: bool) {
        if !self.interactive || !self.ensure_not_busy() {
            return;
        }
        let Some(path) = rfd::FileDialog::new()
            .add_filter("PDF", &["pdf"])
            .pick_file()
        else {
            return;
        };
        let limits = self.limits;
        let locale = self.locale;
        let label = locale
            .pick("正在加载对比 PDF...", "Opening diff PDF...")
            .to_owned();
        if !self.jobs.spawn(label, move |_token| {
            match PdfDocument::open(&path, "", OpenPolicy::Auto, &limits) {
                Ok(doc) => {
                    let name = path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("document.pdf")
                        .to_owned();
                    JobOutcome {
                        message: format!(
                            "{}: {name}",
                            locale.pick("已载入对比文档", "Loaded diff PDF")
                        ),
                        diff_doc_loaded: Some((is_a, name, path, Arc::new(doc))),
                        ..JobOutcome::default()
                    }
                }
                Err(err) => JobOutcome {
                    message: format!(
                        "{}: {err}",
                        locale.pick("无法打开对比文档", "Cannot open diff PDF")
                    ),
                    ..JobOutcome::default()
                },
            }
        }) {
            self.notify(locale.pick("已有后台任务正在执行", "Another background job is running"));
        }
    }

    pub(super) fn diff_use_active_as_a(&mut self) {
        if !self.ensure_not_busy() {
            return;
        }
        let Some(tab) = self.tabs.get(self.active_tab) else {
            return;
        };
        self.diff_state.doc_a = Some(Arc::clone(&tab.doc));
        self.diff_state.doc_a_label = tab.title.clone();
        self.diff_state.doc_a_path = tab.path.clone();
        self.diff_state.invalidate_results();
        self.invalidate_diff_preview_gen();
    }

    pub(super) fn diff_swap_docs(&mut self) {
        if !self.ensure_not_busy() {
            return;
        }
        std::mem::swap(&mut self.diff_state.doc_a, &mut self.diff_state.doc_b);
        std::mem::swap(
            &mut self.diff_state.doc_a_label,
            &mut self.diff_state.doc_b_label,
        );
        std::mem::swap(
            &mut self.diff_state.doc_a_path,
            &mut self.diff_state.doc_b_path,
        );
        self.diff_state.invalidate_results();
        self.invalidate_diff_preview_gen();
    }

    pub(super) fn diff_run_compare(&mut self) {
        if !self.ensure_not_busy() {
            return;
        }
        let (Some(doc_a), Some(doc_b)) = (
            self.diff_state.doc_a.as_ref().map(Arc::clone),
            self.diff_state.doc_b.as_ref().map(Arc::clone),
        ) else {
            return;
        };
        if !doc_a.security_info().can_copy() || !doc_b.security_info().can_copy() {
            self.notify(self.locale.pick(
                "受保护文档禁止提取文本进行对比分析",
                "Comparing restricted PDFs requires content extraction permission",
            ));
            return;
        }
        let id_a = doc_a.doc_id();
        let id_b = doc_b.doc_id();
        let opts = DiffOptions {
            align_mode: self.diff_state.align_mode,
            ignore_whitespace: self.diff_state.ignore_whitespace,
            ignore_case: self.diff_state.ignore_case,
            visual_diff: true,
            visual_dpi: 120.0,
            pixel_threshold: 18,
            auto_ocr: self.diff_state.auto_ocr,
            limits: self.limits,
        };
        let label_a = self.diff_state.doc_a_label.clone();
        let label_b = self.diff_state.doc_b_label.clone();
        let locale = self.locale;
        let label = locale
            .pick("正在对比 PDF 文档...", "Comparing PDFs...")
            .to_owned();
        if !self.jobs.spawn(label, move |token| {
            let (ocr, ocr_note) = load_optional_ocr(opts.auto_ocr, locale);
            match compare_pdfs(&doc_a, &doc_b, &opts, ocr.as_ref(), &token) {
                Ok(mut rep) => {
                    if !label_a.is_empty() {
                        rep.doc_a_label = label_a;
                    }
                    if !label_b.is_empty() {
                        rep.doc_b_label = label_b;
                    }
                    JobOutcome {
                        message: format!(
                            "{}: {} {}, {} {}{ocr_note}",
                            locale.pick("对比完成", "Diff complete"),
                            rep.summary.modified_pages,
                            locale.pick("页修改", "modified"),
                            rep.summary.total_text_hunks,
                            locale.pick("处文本差异", "text hunks")
                        ),
                        diff_report: Some((id_a, id_b, Arc::new(rep))),
                        ..JobOutcome::default()
                    }
                }
                Err(err) => JobOutcome {
                    message: format!("{}: {err}", locale.pick("对比失败", "Diff failed")),
                    ..JobOutcome::default()
                },
            }
        }) {
            self.notify(locale.pick("已有后台任务正在执行", "Another background job is running"));
        }
    }

    pub(super) fn diff_export_report(&mut self, as_pdf: bool) {
        if !self.interactive || !self.ensure_not_busy() {
            return;
        }
        let Some(report) = self.diff_state.report.clone() else {
            return;
        };
        if self
            .diff_state
            .doc_a
            .as_ref()
            .is_some_and(|d| !d.security_info().can_copy())
            || self
                .diff_state
                .doc_b
                .as_ref()
                .is_some_and(|d| !d.security_info().can_copy())
        {
            self.notify(self.locale.pick(
                "受保护文档禁止导出差异报告",
                "Exporting diff report is restricted by PDF permissions",
            ));
            return;
        }
        let (ext, filter_name) = if as_pdf {
            ("pdf", "PDF")
        } else {
            ("html", "HTML5")
        };
        let Some(dest) = rfd::FileDialog::new()
            .add_filter(filter_name, &[ext])
            .set_file_name(format!("diff_report.{ext}"))
            .save_file()
        else {
            return;
        };

        let doc_a = self.diff_state.doc_a.as_ref().map(Arc::clone);
        let doc_b = self.diff_state.doc_b.as_ref().map(Arc::clone);
        let limits = self.limits;
        let locale = self.locale;
        let label = format!(
            "{} (.{ext})...",
            locale.pick("导出对比报告", "Exporting diff report")
        );
        if !self.jobs.spawn(label, move |token| {
            let ctx = ReportRenderContext {
                doc_a: doc_a.as_deref(),
                doc_b: doc_b.as_deref(),
                dpi: 120.0,
                pixel_threshold: 18,
                limits,
                token,
            };
            let res = if as_pdf {
                write_diff_report_pdf(&report, &ctx, &dest)
            } else {
                write_diff_report_html(&report, &ctx, &dest)
            };
            match res {
                Ok(()) => JobOutcome {
                    message: format!(
                        "{}: {}",
                        locale.pick("已导出差异报告", "Exported diff report"),
                        dest.display()
                    ),
                    open_pdf: as_pdf.then_some(dest),
                    ..JobOutcome::default()
                },
                Err(err) => JobOutcome {
                    message: format!(
                        "{}: {err}",
                        locale.pick("报告导出失败", "Report export failed")
                    ),
                    ..JobOutcome::default()
                },
            }
        }) {
            self.notify(locale.pick("已有后台任务正在执行", "Another background job is running"));
        }
    }

    /// Enqueue slot preview rendering onto the single persistent background diff worker.
    pub(super) fn request_diff_slot_preview(&mut self) {
        let Some(rep) = self.diff_state.report.as_ref() else {
            return;
        };
        if rep.pages.is_empty() {
            return;
        }
        let slot_idx = self.diff_state.active_slot.min(rep.pages.len() - 1);
        let want_hm = self.diff_state.show_heatmap;
        if self.diff_state.requested_preview == Some((slot_idx, want_hm)) {
            return;
        }
        let prev_slot = self.diff_state.requested_preview.map(|(s, _)| s);
        if prev_slot != Some(slot_idx) {
            self.diff_state.tex_a = None;
            self.diff_state.tex_b = None;
            self.diff_state.tex_heatmap = None;
            self.diff_state.preview_pan = eframe::egui::Vec2::ZERO;
        }
        self.diff_state.requested_preview = Some((slot_idx, want_hm));
        self.diff_state.preview_loading = true;
        self.ctx.request_repaint();
        let generation = self.diff_preview_gen.fetch_add(1, Ordering::Relaxed) + 1;
        self.diff_state.preview_gen = generation;

        let slot = &rep.pages[slot_idx];
        let req = DiffPreviewReq {
            generation,
            slot_idx,
            doc_a: self.diff_state.doc_a.as_ref().map(Arc::clone),
            page_a: slot.page_a,
            doc_b: self.diff_state.doc_b.as_ref().map(Arc::clone),
            page_b: slot.page_b,
            want_heatmap: want_hm,
            limits: self.limits,
        };
        if self.diff_preview_req_tx.send(req).is_err() {
            self.diff_state.preview_loading = false;
        }
    }

    /// Drain completed background diff preview bitmaps and upload textures cleanly.
    pub(super) fn poll_diff_preview(&mut self) {
        while let Ok(payload) = self.diff_preview_rx.try_recv() {
            self.install_diff_preview_payload(payload);
        }
    }

    fn install_diff_preview_payload(&mut self, payload: DiffPreviewPayload) {
        if self.diff_state.report.is_none() || payload.generation != self.diff_state.preview_gen {
            return;
        }
        let s = payload.slot_idx;
        self.diff_state.preview_loading = false;
        self.diff_state.tex_a = payload.page_a.map(|(img, sz)| {
            (
                self.ctx
                    .load_texture(format!("diff_a_{s}"), img, TextureOptions::LINEAR),
                sz,
            )
        });
        self.diff_state.tex_b = payload.page_b.map(|(img, sz)| {
            (
                self.ctx
                    .load_texture(format!("diff_b_{s}"), img, TextureOptions::LINEAR),
                sz,
            )
        });
        self.diff_state.tex_heatmap = payload.heatmap.map(|(img, sz)| {
            (
                self.ctx
                    .load_texture(format!("diff_hm_{s}"), img, TextureOptions::LINEAR),
                sz,
            )
        });
    }

    /// Headless test helper to load two documents and render Diff Studio synchronously.
    #[cfg(test)]
    pub(crate) fn load_diff_docs_and_compare_sync(
        &mut self,
        label_a: &str,
        doc_a: Arc<PdfDocument>,
        label_b: &str,
        doc_b: Arc<PdfDocument>,
    ) {
        self.diff_state.doc_a = Some(Arc::clone(&doc_a));
        self.diff_state.doc_a_label = label_a.to_owned();
        self.diff_state.doc_b = Some(Arc::clone(&doc_b));
        self.diff_state.doc_b_label = label_b.to_owned();
        let opts = DiffOptions {
            visual_diff: true,
            visual_dpi: 110.0,
            limits: self.limits,
            ..DiffOptions::default()
        };
        if let Ok(mut rep) = compare_pdfs(&doc_a, &doc_b, &opts, None, &rpg_model::JobToken::new())
        {
            rep.doc_a_label = label_a.to_owned();
            rep.doc_b_label = label_b.to_owned();
            let slot_idx = rep
                .pages
                .iter()
                .position(|p| p.status != rpg_model::PageDiffStatus::Identical)
                .unwrap_or(0);
            let slot = &rep.pages[slot_idx];
            self.diff_state.active_slot = slot_idx;
            let generation = self.diff_preview_gen.fetch_add(1, Ordering::Relaxed) + 1;
            self.diff_state.preview_gen = generation;
            let payload = super::diff_worker::render_slot_payload(&DiffPreviewReq {
                generation,
                slot_idx,
                doc_a: Some(doc_a),
                page_a: slot.page_a,
                doc_b: Some(doc_b),
                page_b: slot.page_b,
                want_heatmap: true,
                limits: self.limits,
            });
            self.diff_state.requested_preview = Some((slot_idx, self.diff_state.show_heatmap));
            self.diff_state.report = Some(Arc::new(rep));
            self.install_diff_preview_payload(payload);
        }
    }
}
