//! Asynchronous Page Organizer operations for [`RpgApp`]: external PDF page
//! insertion/replacement, async image-page decoding/insertion, and atomic batch
//! delete/rotate commands (strictly zero UI-thread file I/O or image decoding).

use super::RpgApp;
use super::jobs::{JobOutcome, LoadedImagePayload};
use crate::chrome::InsertLocation;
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
            .pick("正在读取外部 PDF 信息...", "Inspecting external PDF...")
            .to_owned();
        if !self.jobs.spawn(label, move |_| {
            match PdfDocument::open(&path, "", OpenPolicy::Auto, &limits) {
                Ok(doc) => {
                    if doc.is_encrypted() {
                        JobOutcome {
                            message: locale
                                .pick(
                                    "暂不支持插入加密 PDF 的页面",
                                    "Encrypted external PDFs are not supported",
                                )
                                .to_owned(),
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
                            external_pdf_loaded: Some((path, Arc::new(doc))),
                            ..JobOutcome::default()
                        }
                    }
                }
                Err(err) => JobOutcome {
                    message: format!(
                        "{}: {err}",
                        locale.pick("读取外部 PDF 失败", "Failed to open external PDF")
                    ),
                    ..JobOutcome::default()
                },
            }
        }) {
            self.notify(locale.pick("已有后台任务正在执行", "Another background job is running"));
        }
    }

    pub(super) fn confirm_external_insert_pdf(&mut self) {
        let Some(path) = self.ext_insert_modal.source_path.clone() else {
            return;
        };
        let Some(ext_doc) = self.ext_insert_modal.source_doc.clone() else {
            return;
        };
        let total_ext = ext_doc.page_count();
        let spec = match PageRangeSpec::parse(&self.ext_insert_modal.range_expr, total_ext) {
            Ok(s) => s,
            Err(err) => {
                self.ext_insert_modal.error = Some(err.to_string());
                return;
            }
        };
        let entries: Vec<PagePlanEntry> = spec
            .pages()
            .iter()
            .map(|&p| {
                let (w, h) = ext_doc
                    .page_metrics(p)
                    .map_or((595.28, 841.89), |m| (m.width_pt, m.height_pt));
                PagePlanEntry::ExternalPdfPage {
                    source_path: path.clone(),
                    source_page: p,
                    width_pt: w,
                    height_pt: h,
                    extra_rotation: Rotation::Deg0,
                    crop_override: None,
                }
            })
            .collect();
        if entries.is_empty() {
            return;
        }

        let Some(tab) = self.tabs.get_mut(self.active_tab) else {
            return;
        };
        if tab.doc.is_encrypted() || !tab.doc.security_info().can_assemble() {
            self.notify(self.locale.pick(
                "受保护或加密文档禁止插入/替换页面",
                "Page insertion/replacement is restricted on encrypted or protected PDFs",
            ));
            return;
        }
        tab.ext_pdf_docs.insert(path, ext_doc);
        let total = tab.doc.page_count();
        let plan_len = tab.overlay.page_plan().map_or(total, |p| p.len());
        let added = entries.len();

        if self.ext_insert_modal.replace_mode {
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
            self.notify(match self.locale {
                crate::i18n::Locale::ZhCn => format!("已替换为外部 PDF 的 {added} 页"),
                crate::i18n::Locale::En => format!("Replaced with {added} external page(s)"),
            });
        } else {
            let first_sel = tab.org_selected.iter().next().copied().unwrap_or(0);
            let last_sel = tab.org_selected.iter().next_back().copied().unwrap_or(0);
            let pos = match self.ext_insert_modal.location {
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
            self.notify(match self.locale {
                crate::i18n::Locale::ZhCn => {
                    format!("已从第 {} 页起插入 {added} 页外部 PDF", pos + 1)
                }
                crate::i18n::Locale::En => {
                    format!("Inserted {added} external page(s) at page {}", pos + 1)
                }
            });
        }
        self.ext_insert_modal.open = false;
        self.ext_insert_modal.source_doc = None;
    }

    /// Pick local images and decode/downscale them asynchronously off the UI thread.
    pub(super) fn insert_image_pages_dialog(&mut self) {
        if !self.interactive {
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
        if !self.jobs.spawn(label, move |_| {
            let mut loaded = Vec::with_capacity(files.len());
            let mut failed = 0usize;
            for f in files {
                match load_image_payload_bounded(&f, 220) {
                    Ok(p) => loaded.push(p),
                    Err(_) => failed += 1,
                }
            }
            let message = match (locale, loaded.len(), failed) {
                (crate::i18n::Locale::ZhCn, ok, 0) => format!("已插入 {ok} 个图片页"),
                (crate::i18n::Locale::ZhCn, ok, bad) => {
                    format!("已插入 {ok} 个图片页（{bad} 个文件解码失败已跳过）")
                }
                (crate::i18n::Locale::En, ok, 0) => format!("Inserted {ok} image page(s)"),
                (crate::i18n::Locale::En, ok, bad) => {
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
            let ptr_key = Arc::as_ptr(&p.raw_bytes) as *const () as usize;
            let ci = ColorImage::from_rgba_unmultiplied(
                [p.preview_w as usize, p.preview_h as usize],
                &p.preview_rgba,
            );
            let tex =
                self.ctx
                    .load_texture(format!("rpg_org_img_{ptr_key}"), ci, TextureOptions::LINEAR);
            tab.inserted_img_textures.insert(ptr_key, tex);
            let w_pt = (p.orig_w as f32 * 0.75).clamp(144.0, 1200.0);
            let h_pt = (p.orig_h as f32 * 0.75).clamp(144.0, 1600.0);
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
        let first_idx = tab.org_selected.iter().next().copied().unwrap_or(0);
        let indices: Vec<usize> = tab.org_selected.iter().copied().collect();
        if indices.is_empty() {
            return;
        }
        tab.history.execute(
            Box::new(DeletePagesCmd::new(indices, total)),
            &mut tab.overlay,
        );
        let rem = tab
            .overlay
            .page_plan()
            .map_or(total, |p| p.len())
            .saturating_sub(1);
        tab.org_selected.clear();
        tab.org_selected.insert(first_idx.min(rem));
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
