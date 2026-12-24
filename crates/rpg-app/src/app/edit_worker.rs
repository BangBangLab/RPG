//! Single bounded background worker thread for Edit-mode lazy page inspection,
//! off-thread local perimeter backdrop sampling, and bounded replacement image previews.

use crate::canvas::wysiwyg::sample_page_block_backdrops;
use eframe::egui::ColorImage;
use rpg_model::{ContentEditId, PageIndex, ResourceLimits};
use rpg_pdf::{PdfDocument, decode_image_bounded};
use rpg_text::{EditablePageSnapshot, extract_editable_page};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak, mpsc};

const MAX_EDIT_PREVIEW_PIXELS: u64 = 16_000_000;
const EDIT_PREVIEW_MAX_SIDE: u32 = 1024;

pub(super) enum EditInspectReq {
    Page {
        doc_weak: Weak<PdfDocument>,
        gen_counter: Arc<AtomicU64>,
        epoch: u64,
        page: PageIndex,
        limits: ResourceLimits,
    },
    DecodeImagePreview {
        doc_weak: Weak<PdfDocument>,
        id: ContentEditId,
        fp: u64,
        bytes: Arc<[u8]>,
    },
}

pub(super) struct EditInspectPayload {
    pub snapshot: EditablePageSnapshot,
    pub backdrops: Vec<(ContentEditId, Option<[u8; 3]>)>,
}

pub(super) enum EditInspectMsg {
    Page {
        doc_weak: Weak<PdfDocument>,
        epoch: u64,
        page: PageIndex,
        result: Result<EditInspectPayload, String>,
    },
    ImagePreview {
        doc_weak: Weak<PdfDocument>,
        id: ContentEditId,
        fp: u64,
        preview: Option<Arc<ColorImage>>,
    },
}

fn decode_preview_bounded(bytes: &[u8]) -> Option<Arc<ColorImage>> {
    let decoded = decode_image_bounded(bytes, MAX_EDIT_PREVIEW_PIXELS).ok()?;
    let (ow, oh) = (decoded.width().max(1), decoded.height().max(1));
    let thumb = if ow > EDIT_PREVIEW_MAX_SIDE || oh > EDIT_PREVIEW_MAX_SIDE {
        decoded
            .thumbnail(EDIT_PREVIEW_MAX_SIDE, EDIT_PREVIEW_MAX_SIDE)
            .into_rgba8()
    } else {
        decoded.into_rgba8()
    };
    let (w, h) = (thumb.width() as usize, thumb.height() as usize);
    Some(Arc::new(ColorImage::from_rgba_unmultiplied(
        [w, h],
        thumb.as_raw(),
    )))
}

/// Spawn a single persistent bounded worker thread for Edit-mode lazy page inspection,
/// off-thread local perimeter backdrop sampling, and bounded replacement image previews.
pub(super) fn spawn_edit_inspect_worker(
    wake_ui: Arc<dyn Fn() + Send + Sync>,
) -> (mpsc::Sender<EditInspectReq>, mpsc::Receiver<EditInspectMsg>) {
    let (req_tx, req_rx) = mpsc::channel::<EditInspectReq>();
    let (res_tx, res_rx) = mpsc::channel::<EditInspectMsg>();
    let _ = std::thread::Builder::new()
        .name("rpg-edit-inspect-worker".into())
        .stack_size(16 * 1024 * 1024)
        .spawn(move || {
            while let Ok(req) = req_rx.recv() {
                let msg = match req {
                    EditInspectReq::Page {
                        doc_weak,
                        gen_counter,
                        epoch,
                        page,
                        limits,
                    } => {
                        if gen_counter.load(Ordering::Relaxed) != epoch {
                            continue;
                        }
                        let Some(doc) = doc_weak.upgrade() else {
                            continue;
                        };
                        let result = catch_unwind(AssertUnwindSafe(|| {
                            let snapshot = extract_editable_page(&doc, page, &limits)
                                .map_err(|e| e.to_string())?;
                            let backdrops =
                                sample_page_block_backdrops(&doc, page, &snapshot.text_blocks);
                            Ok(EditInspectPayload {
                                snapshot,
                                backdrops,
                            })
                        }))
                        .unwrap_or_else(|_| Err("editable page inspection panicked".to_owned()));
                        EditInspectMsg::Page {
                            doc_weak,
                            epoch,
                            page,
                            result,
                        }
                    }
                    EditInspectReq::DecodeImagePreview {
                        doc_weak,
                        id,
                        fp,
                        bytes,
                    } => {
                        if doc_weak.upgrade().is_none() {
                            continue;
                        }
                        let preview =
                            catch_unwind(AssertUnwindSafe(|| decode_preview_bounded(&bytes)))
                                .unwrap_or(None);
                        EditInspectMsg::ImagePreview {
                            doc_weak,
                            id,
                            fp,
                            preview,
                        }
                    }
                };
                if res_tx.send(msg).is_err() {
                    break;
                }
                wake_ui();
            }
        });
    (req_tx, res_rx)
}
