//! Asynchronous Page Organizer operations for [`RpgApp`]: external PDF page
//! insertion/replacement, async image-page decoding/insertion, and atomic batch
//! delete/rotate commands (strictly zero UI-thread file I/O or image decoding).

use super::RpgApp;
use super::jobs::{JobOutcome, LoadedImagePayload};
use crate::chrome::InsertLocation;
use crate::i18n::Locale;
use crate::tab_nav::bytes_fingerprint;
use eframe::egui::{ColorImage, TextureOptions};
use rpg_edit::{
    DeletePagesCmd, InsertExternalPagesCmd, InsertImagePagesCmd, ReplacePagesCmd, RotatePagesCmd,
};
use rpg_io::OpenPolicy;
use rpg_model::{PagePlanEntry, PageRangeSpec, Rotation};
use rpg_pdf::{PdfDocument, decode_image_bounded};
use std::sync::{Arc, Weak};

const MAX_GUI_IMAGE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_GUI_IMAGE_PIXELS: u64 = 36_000_000;

impl RpgApp {
    pub(super) fn pick_external_insert_pdf_dialog(&mut self) {
        if !self.interactive || !self.ensure_not_busy() {
            return;
        }
        let Some(path) = rfd::FileDialog::new()
            .add_filter("PDF", &["pdf"])
            .pick_file()
        else {
            return;
        };
        let session_gen = self.ext_insert_modal.session_gen;
        let limits = self.limits;
        let locale = self.locale;
        let label = locale
            .pick("正在读取外部 PDF 信息...", "Inspecting external PDF...")
            .to_owned();
        if !self.jobs.spawn(label, move |_| {
            match PdfDocument::open(&path, "", OpenPolicy::Auto, &limits) {
                Ok(doc) => {
                    if doc.is_encrypted() {
                        let err = locale
                            .pick(
                                "加密 PDF 暂不支持直接插入，请先在「安全」工作台移除加密",
                                "Encrypted PDFs cannot be inserted directly; unlock in Security studio first",
                            )
                            .to_owned();
                        JobOutcome {
                            message: err.clone(),
                            external_pdf_error: Some((session_gen, err)),
                            ..JobOutcome::default()
                        }
                    } else {
                        let pages = doc.page_count();
                        JobOutcome {
                            message: format!(
                                "{} ({pages} {})",
                                locale.pick("已加载外部 PDF", "Loaded external PDF"),
                                locale.pick("页", "pages")
                            ),
                            external_pdf_loaded: Some((session_gen, path, Arc::new(doc))),
                            ..JobOutcome::default()
                        }
                    }
                }
                Err(err) => {
                    let msg = format!(
                        "{}: {err}",
                        locale.pick("读取外部 PDF 失败", "Failed to open external PDF")
                    );
                    JobOutcome {
                        message: msg.clone(),
                        external_pdf_error: Some((session_gen, msg)),
                        ..JobOutcome::default()
                    }
                }
            }
        }) {
            self.notify(locale.pick("已有后台任务正在执行", "Another background job is running"));
        }
    }

    pub(super) fn confirm_external_insert_pdf(&mut self) {
        let (Some(path), Some(ext_doc)) = (
            self.ext_insert_modal.source_path.clone(),
            self.ext_insert_modal.source_doc.clone(),
        ) else {
            return;
        };
        let entries =
            match build_external_plan_entries(&path, &ext_doc, &self.ext_insert_modal.range_expr) {
                Ok(e) if !e.is_empty() => e,
                Ok(_) => return,
                Err(err) => {
                    self.ext_insert_modal.error = Some(err);
                    return;
                }
            };
        let replace_mode = self.ext_insert_modal.replace_mode;
        let location = self.ext_insert_modal.location;
        if let Some(msg) =
            self.commit_external_entries(path, ext_doc, entries, replace_mode, location)
        {
            self.notify(msg);
            self.ext_insert_modal.cancel();
        }
    }

    fn commit_external_entries(
        &mut self,
        path: std::path::PathBuf,
        ext_doc: Arc<PdfDocument>,
        entries: Vec<PagePlanEntry>,
        replace_mode: bool,
        location: InsertLocation,
    ) -> Option<String> {
        let tab = self.tabs.get_mut(self.active_tab)?;
        if tab.doc.is_encrypted() || !tab.doc.security_info().can_assemble() {
            self.notify(self.locale.pick(
                "受保护或加密文档禁止插入/替换页面",
                "Page insertion/replacement is restricted on encrypted or protected PDFs",
            ));
            return None;
        }
        tab.ext_pdf_docs.insert(path, ext_doc);
        let total = tab.doc.page_count();
        let plan_len = tab.overlay.page_plan().map_or(total, |p| p.len());
        let added = entries.len();
        if replace_mode {
            let targets: Vec<usize> = if tab.org_selected.is_empty() {
                vec![0]
            } else {
                tab.org_selected.iter().copied().collect()
            };
            let first = targets[0];
            tab.history.execute(
                Box::new(ReplacePagesCmd::new(targets, total, entries)),
                &mut tab.overlay,
            );
            tab.org_selected.clear();
            tab.org_selected.insert(first);
            return Some(match self.locale {
                Locale::ZhCn => format!("已替换为外部 PDF 的 {added} 页"),
                Locale::En => format!("Replaced with {added} external page(s)"),
            });
        }
        let first_sel = tab.org_selected.iter().next().copied().unwrap_or(0);
        let last_sel = tab.org_selected.iter().next_back().copied().unwrap_or(0);
        let pos = match location {
            InsertLocation::BeforeSelected => first_sel.min(plan_len),
            InsertLocation::AfterSelected => (last_sel + 1).min(plan_len),
            InsertLocation::Beginning => 0,
            InsertLocation::End => plan_len,
        };
        tab.history.execute(
            Box::new(InsertExternalPagesCmd::new(pos, total, entries)),
            &mut tab.overlay,
        );
        tab.org_selected.clear();
        for i in pos..(pos + added) {
            tab.org_selected.insert(i);
        }
        Some(match self.locale {
            Locale::ZhCn => format!("已从第 {} 页起插入 {added} 页外部 PDF", pos + 1),
            Locale::En => format!("Inserted {added} external page(s) at page {}", pos + 1),
        })
    }

    /// Pick local images and decode/downscale them asynchronously off the UI thread.
    pub(super) fn insert_image_pages_dialog(&mut self) {
        if !self.interactive || !self.ensure_not_busy() {
            return;
        }
        let Some(tab) = self.tabs.get(self.active_tab) else {
            return;
        };
        if tab.doc.is_encrypted() || !tab.doc.security_info().can_assemble() {
            self.notify(self.locale.pick(
                "受保护或加密文档禁止插入页面",
                "Inserting pages is restricted on encrypted or protected PDFs",
            ));
            return;
        }
        let Some(files) = rfd::FileDialog::new()
            .add_filter(
                "Images",
                &["png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff"],
            )
            .pick_files()
        else {
            return;
        };
        let doc_weak = Arc::downgrade(&tab.doc);
        let locale = self.locale;
        let label = locale
            .pick("正在解码待插入图片...", "Decoding selected images...")
            .to_owned();
        if !self.jobs.spawn(label, move |token| {
            let mut loaded = Vec::with_capacity(files.len());
            let mut failed = 0usize;
            for f in files {
                if token.is_cancelled() {
                    return JobOutcome {
                        message: locale
                            .pick("已取消图片插入", "Image insertion cancelled")
                            .to_owned(),
                        ..JobOutcome::default()
                    };
                }
                match load_image_payload_bounded(&f, 220) {
                    Ok(p) => loaded.push(p),
                    Err(_) => failed += 1,
                }
            }
            let message = match (locale, loaded.len(), failed) {
                (Locale::ZhCn, ok, 0) => format!("已插入 {ok} 个图片页"),
                (Locale::ZhCn, ok, bad) => {
                    format!("已插入 {ok} 个图片页（{bad} 个文件解码失败已跳过）")
                }
                (Locale::En, ok, 0) => format!("Inserted {ok} image page(s)"),
                (Locale::En, ok, bad) => {
                    format!("Inserted {ok} image page(s) ({bad} failed to decode)")
                }
            };
            JobOutcome {
                message,
                org_images_loaded: (!loaded.is_empty()).then_some((doc_weak, loaded)),
                ..JobOutcome::default()
            }
        }) {
            self.notify(locale.pick("已有后台任务正在执行", "Another background job is running"));
        }
    }

    /// Commit asynchronously decoded image pages atomically via `InsertImagePagesCmd`.
    pub(super) fn apply_loaded_org_images(
        &mut self,
        doc_weak: Weak<PdfDocument>,
        payloads: Vec<LoadedImagePayload>,
    ) {
        let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|t| Weak::ptr_eq(&Arc::downgrade(&t.doc), &doc_weak))
        else {
            return;
        };
        let total = tab.doc.page_count();
        let plan_len = tab.overlay.page_plan().map_or(total, |p| p.len());
        let insert_at = tab
            .org_selected
            .iter()
            .next_back()
            .map_or(plan_len, |&i| (i + 1).min(plan_len));
        let mut entries = Vec::with_capacity(payloads.len());
        for p in payloads {
            let fp = bytes_fingerprint(Some(&p.raw_bytes));
            let ci = ColorImage::from_rgba_unmultiplied(
                [p.preview_w as usize, p.preview_h as usize],
                &p.preview_rgba,
            );
            let tex =
                self.ctx
                    .load_texture(format!("rpg_org_img_{fp:x}"), ci, TextureOptions::LINEAR);
            tab.cache_org_image_texture(&p.raw_bytes, tex);
            let (w_pt, h_pt) = scale_image_page_pt(p.orig_w, p.orig_h);
            entries.push((w_pt, h_pt, p.raw_bytes));
        }
        tab.history.execute(
            Box::new(InsertImagePagesCmd::new(insert_at, total, entries)),
            &mut tab.overlay,
        );
    }

    pub(super) fn delete_selected_org_pages(&mut self) {
        let Some(tab) = self.tabs.get_mut(self.active_tab) else {
            return;
        };
        if tab.doc.is_encrypted() || !tab.doc.security_info().can_assemble() {
            self.notify(self.locale.pick(
                "受保护或加密文档禁止删除页面",
                "Deleting pages is restricted on encrypted or protected PDFs",
            ));
            return;
        }
        let total = tab.doc.page_count();
        let before_len = tab.overlay.page_plan().map_or(total, |p| p.len());
        let first_idx = tab.org_selected.iter().next().copied().unwrap_or(0);
        let indices: Vec<usize> = tab.org_selected.iter().copied().collect();
        if indices.is_empty() {
            return;
        }
        tab.history.execute(
            Box::new(DeletePagesCmd::new(indices, total)),
            &mut tab.overlay,
        );
        let after_len = tab.overlay.page_plan().map_or(total, |p| p.len());
        let deleted = before_len.saturating_sub(after_len);
        let rem = after_len.saturating_sub(1);
        tab.org_selected.clear();
        tab.org_selected.insert(first_idx.min(rem));
        if deleted > 0 {
            self.notify(match self.locale {
                Locale::ZhCn => format!("已删除 {deleted} 页（Ctrl+Z 可撤销）"),
                Locale::En => format!("Deleted {deleted} page(s) (Ctrl+Z to undo)"),
            });
        }
    }

    pub(super) fn rotate_selected_org_pages(&mut self, delta: i32) {
        let Some(tab) = self.tabs.get_mut(self.active_tab) else {
            return;
        };
        if !tab.doc.security_info().can_assemble() {
            self.notify(self.locale.pick(
                "受保护文档禁止旋转页面",
                "Rotating pages is restricted by PDF permissions",
            ));
            return;
        }
        let total = tab.doc.page_count();
        let indices: Vec<usize> = if tab.org_selected.is_empty() {
            vec![0]
        } else {
            tab.org_selected.iter().copied().collect()
        };
        tab.history.execute(
            Box::new(RotatePagesCmd::new(indices, total, delta)),
            &mut tab.overlay,
        );
    }
}

/// Uniformly scale raster pixel dimensions into PDF points while strictly locking aspect ratio
/// (minimum side >= 144 pt when feasible, bounded within 1200 × 1600 pt).
pub(crate) fn scale_image_page_pt(orig_w: u32, orig_h: u32) -> (f32, f32) {
    let mut w = orig_w.max(1) as f32 * 0.75;
    let mut h = orig_h.max(1) as f32 * 0.75;
    let up = (144.0 / w.min(h)).max(1.0);
    w *= up;
    h *= up;
    let down = (1200.0 / w).min(1600.0 / h).min(1.0);
    (w * down, h * down)
}

fn build_external_plan_entries(
    path: &std::path::Path,
    ext_doc: &PdfDocument,
    range_expr: &str,
) -> Result<Vec<PagePlanEntry>, String> {
    let spec = PageRangeSpec::parse(range_expr, ext_doc.page_count()).map_err(|e| e.to_string())?;
    Ok(spec
        .pages()
        .iter()
        .map(|&p| {
            let (w, h) = ext_doc
                .page_metrics(p)
                .map_or((595.28, 841.89), |m| (m.width_pt, m.height_pt));
            PagePlanEntry::ExternalPdfPage {
                source_path: path.to_path_buf(),
                source_page: p,
                width_pt: w,
                height_pt: h,
                extra_rotation: Rotation::Deg0,
                crop_override: None,
            }
        })
        .collect())
}

/// Bounded off-thread image loader & preview downscaler shared by Edit & Organizer dialogs.
pub(super) fn load_image_payload_bounded(
    path: &std::path::Path,
    preview_max_side: u32,
) -> Result<LoadedImagePayload, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.len() > MAX_GUI_IMAGE_BYTES {
        return Err(format!(
            "image file exceeds {} MiB limit",
            MAX_GUI_IMAGE_BYTES / (1024 * 1024)
        ));
    }
    let raw = std::fs::read(path).map_err(|e| e.to_string())?;
    let decoded = decode_image_bounded(&raw, MAX_GUI_IMAGE_PIXELS).map_err(|e| e.to_string())?;
    let (orig_w, orig_h) = (decoded.width().max(1), decoded.height().max(1));
    let thumb = if orig_w > preview_max_side || orig_h > preview_max_side {
        decoded
            .thumbnail(preview_max_side, preview_max_side)
            .to_rgba8()
    } else {
        decoded.to_rgba8()
    };
    Ok(LoadedImagePayload {
        raw_bytes: Arc::from(raw),
        orig_w,
        orig_h,
        preview_w: thumb.width().max(1),
        preview_h: thumb.height().max(1),
        preview_rgba: thumb.into_raw(),
    })
}
