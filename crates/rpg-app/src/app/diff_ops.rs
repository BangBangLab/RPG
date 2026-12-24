//! Asynchronous Multi-Document Diff Studio controllers and non-blocking background preview renderer.

use super::RpgApp;
use super::jobs::JobOutcome;
use eframe::egui::{ColorImage, TextureOptions};
use rpg_diff::{
    ReportRenderContext, compare_pdfs, diff_raster_bitmaps, write_diff_report_html,
    write_diff_report_pdf,
};
use rpg_io::OpenPolicy;
use rpg_model::DiffOptions;
use rpg_pdf::PdfDocument;
use rpg_render::{RenderTheme, rasterize_page};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

/// Background-rendered preview bitmaps for a single aligned Diff slot.
pub(super) struct DiffPreviewPayload {
    pub generation: u64,
    pub slot_idx: usize,
    pub page_a: Option<(ColorImage, [f32; 2])>,
    pub page_b: Option<(ColorImage, [f32; 2])>,
    pub heatmap: Option<(ColorImage, [f32; 2])>,
}

impl RpgApp {
    pub(super) fn diff_pick_doc_dialog(&mut self, is_a: bool) {
        if !self.interactive {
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
        let Some(tab) = self.tabs.get(self.active_tab) else {
            return;
        };
        self.diff_state.doc_a = Some(Arc::clone(&tab.doc));
        self.diff_state.doc_a_label = tab.title.clone();
        self.diff_state.doc_a_path = tab.path.clone();
        self.diff_state.report = None;
        self.diff_state.requested_preview = None;
    }

    pub(super) fn diff_run_compare(&mut self) {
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
        let opts = DiffOptions {
            align_mode: self.diff_state.align_mode,
            ignore_whitespace: self.diff_state.ignore_whitespace,
            ignore_case: self.diff_state.ignore_case,
            visual_diff: true,
            visual_dpi: 120.0,
            pixel_threshold: 18,
            auto_ocr: false,
            limits: self.limits,
        };
        let locale = self.locale;
        let label = locale
            .pick("正在对比 PDF 文档...", "Comparing PDFs...")
            .to_owned();
        if !self.jobs.spawn(label, move |token| {
            match compare_pdfs(&doc_a, &doc_b, &opts, None, &token) {
                Ok(rep) => JobOutcome {
                    message: format!(
                        "{}: {} {}, {} {}",
                        locale.pick("对比完成", "Diff complete"),
                        rep.summary.modified_pages,
                        locale.pick("页修改", "modified"),
                        rep.summary.total_text_hunks,
                        locale.pick("处文本差异", "text hunks")
                    ),
                    diff_report: Some(rep),
                    ..JobOutcome::default()
                },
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
        if !self.interactive {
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

    /// Schedule background rasterization (and lazy heatmap diff reusing A/B bitmaps) without blocking UI.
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
        self.diff_state.requested_preview = Some((slot_idx, want_hm));
        self.diff_state.preview_gen = self.diff_state.preview_gen.wrapping_add(1);
        let generation = self.diff_state.preview_gen;

        let slot = &rep.pages[slot_idx];
        let page_a = slot.page_a;
        let page_b = slot.page_b;
        let doc_a = self.diff_state.doc_a.as_ref().map(Arc::clone);
        let doc_b = self.diff_state.doc_b.as_ref().map(Arc::clone);
        let limits = self.limits;
        let tx = self.diff_preview_tx.clone();
        let wake_ctx = self.ctx.clone();

        let _ = std::thread::Builder::new()
            .name("rpg-diff-preview".into())
            .stack_size(16 * 1024 * 1024)
            .spawn(move || {
                let res = catch_unwind(AssertUnwindSafe(|| {
                    render_slot_payload(&SlotRenderReq {
                        generation,
                        slot_idx,
                        doc_a: doc_a.as_deref(),
                        page_a,
                        doc_b: doc_b.as_deref(),
                        page_b,
                        want_heatmap: want_hm,
                        limits: &limits,
                    })
                }));
                if let Ok(payload) = res {
                    let _ = tx.send(payload);
                    wake_ctx.request_repaint();
                }
            });
    }

    /// Drain completed background diff preview bitmaps and upload textures in < 0.2 ms.
    pub(super) fn poll_diff_preview(&mut self) {
        while let Ok(payload) = self.diff_preview_rx.try_recv() {
            if payload.generation != self.diff_state.preview_gen {
                continue;
            }
            let s = payload.slot_idx;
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
    }

    /// Headless test helper to load two documents and render Diff Studio synchronously for visual scenario 12.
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
            self.diff_state.preview_gen = self.diff_state.preview_gen.wrapping_add(1);
            let payload = render_slot_payload(&SlotRenderReq {
                generation: self.diff_state.preview_gen,
                slot_idx,
                doc_a: Some(&doc_a),
                page_a: slot.page_a,
                doc_b: Some(&doc_b),
                page_b: slot.page_b,
                want_heatmap: true,
                limits: &self.limits,
            });
            let _ = self.diff_preview_tx.send(payload);
            self.diff_state.requested_preview = Some((slot_idx, self.diff_state.show_heatmap));
            self.diff_state.report = Some(rep);
            self.poll_diff_preview();
        }
    }
}

struct SlotRenderReq<'a> {
    generation: u64,
    slot_idx: usize,
    doc_a: Option<&'a PdfDocument>,
    page_a: Option<rpg_model::PageIndex>,
    doc_b: Option<&'a PdfDocument>,
    page_b: Option<rpg_model::PageIndex>,
    want_heatmap: bool,
    limits: &'a rpg_model::ResourceLimits,
}

fn render_slot_payload(req: &SlotRenderReq<'_>) -> DiffPreviewPayload {
    let scale = 110.0f32 / 72.0;
    let rast_a = match (req.doc_a, req.page_a) {
        (Some(d), Some(p)) => d.page_metrics(p).ok().and_then(|m| {
            rasterize_page(d, p, scale, RenderTheme::Normal, true, req.limits)
                .ok()
                .map(|bmp| (bmp, [m.width_pt, m.height_pt]))
        }),
        _ => None,
    };
    let rast_b = match (req.doc_b, req.page_b) {
        (Some(d), Some(p)) => d.page_metrics(p).ok().and_then(|m| {
            rasterize_page(d, p, scale, RenderTheme::Normal, true, req.limits)
                .ok()
                .map(|bmp| (bmp, [m.width_pt, m.height_pt]))
        }),
        _ => None,
    };

    // Reuse already-rasterized A and B bitmaps — ZERO redundant rasterization!
    let heatmap = if req.want_heatmap
        && let (Some((ba, sza)), Some((bb, szb))) = (&rast_a, &rast_b)
    {
        let pt_w = sza[0].max(szb[0]);
        let pt_h = sza[1].max(szb[1]);
        diff_raster_bitmaps(ba, bb, pt_w, pt_h, 18, req.limits)
            .ok()
            .map(|hm| {
                (
                    ColorImage::from_rgba_unmultiplied(
                        [hm.width as usize, hm.height as usize],
                        &hm.rgba,
                    ),
                    [pt_w, pt_h],
                )
            })
    } else {
        None
    };

    let page_a_img = rast_a.map(|(b, sz)| {
        (
            ColorImage::from_rgba_unmultiplied([b.width as usize, b.height as usize], &b.rgba),
            sz,
        )
    });
    let page_b_img = rast_b.map(|(b, sz)| {
        (
            ColorImage::from_rgba_unmultiplied([b.width as usize, b.height as usize], &b.rgba),
            sz,
        )
    });

    DiffPreviewPayload {
        generation: req.generation,
        slot_idx: req.slot_idx,
        page_a: page_a_img,
        page_b: page_b_img,
        heatmap,
    }
}
