//! Single persistent reusable background worker thread for Document Diff Studio
//! page rasterization and visual heatmap synthesis (zero thread-per-click, stale-gen skip).

use eframe::egui::ColorImage;
use rpg_diff::diff_raster_bitmaps;
use rpg_model::{PageIndex, ResourceLimits};
use rpg_pdf::PdfDocument;
use rpg_render::{RenderTheme, rasterize_page};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};

/// Request queued to the persistent diff preview worker thread.
pub(super) struct DiffPreviewReq {
    pub generation: u64,
    pub slot_idx: usize,
    pub doc_a: Option<Arc<PdfDocument>>,
    pub page_a: Option<PageIndex>,
    pub doc_b: Option<Arc<PdfDocument>>,
    pub page_b: Option<PageIndex>,
    pub want_heatmap: bool,
    pub limits: ResourceLimits,
}

/// Background-rendered preview bitmaps for a single aligned Diff slot.
pub(super) struct DiffPreviewPayload {
    pub generation: u64,
    pub slot_idx: usize,
    pub page_a: Option<(ColorImage, [f32; 2])>,
    pub page_b: Option<(ColorImage, [f32; 2])>,
    pub heatmap: Option<(ColorImage, [f32; 2])>,
}

/// Spawn one persistent bounded worker thread for Diff slot previews, skipping stale
/// queued generations automatically whenever the user steps quickly across pages.
pub(super) fn spawn_diff_preview_worker(
    latest_gen: Arc<AtomicU64>,
    wake_ui: Arc<dyn Fn() + Send + Sync>,
) -> (
    mpsc::Sender<DiffPreviewReq>,
    mpsc::Receiver<DiffPreviewPayload>,
) {
    let (req_tx, req_rx) = mpsc::channel::<DiffPreviewReq>();
    let (res_tx, res_rx) = mpsc::channel::<DiffPreviewPayload>();
    let _ = std::thread::Builder::new()
        .name("rpg-diff-preview-worker".into())
        .stack_size(16 * 1024 * 1024)
        .spawn(move || {
            while let Ok(req) = req_rx.recv() {
                if latest_gen.load(Ordering::Relaxed) != req.generation {
                    continue;
                }
                let payload = catch_unwind(AssertUnwindSafe(|| render_slot_payload(&req)))
                    .unwrap_or(DiffPreviewPayload {
                        generation: req.generation,
                        slot_idx: req.slot_idx,
                        page_a: None,
                        page_b: None,
                        heatmap: None,
                    });
                if latest_gen.load(Ordering::Relaxed) != req.generation {
                    continue;
                }
                if res_tx.send(payload).is_err() {
                    break;
                }
                wake_ui();
            }
        });
    (req_tx, res_rx)
}

pub(super) fn render_slot_payload(req: &DiffPreviewReq) -> DiffPreviewPayload {
    let scale = 120.0f32 / 72.0;
    let rast_a = match (req.doc_a.as_deref(), req.page_a) {
        (Some(d), Some(p)) => d.page_metrics(p).ok().and_then(|m| {
            rasterize_page(d, p, scale, RenderTheme::Normal, true, &req.limits)
                .ok()
                .map(|bmp| (bmp, [m.width_pt, m.height_pt]))
        }),
        _ => None,
    };
    let rast_b = match (req.doc_b.as_deref(), req.page_b) {
        (Some(d), Some(p)) => d.page_metrics(p).ok().and_then(|m| {
            rasterize_page(d, p, scale, RenderTheme::Normal, true, &req.limits)
                .ok()
                .map(|bmp| (bmp, [m.width_pt, m.height_pt]))
        }),
        _ => None,
    };

    let heatmap = if req.want_heatmap
        && let (Some((ba, sza)), Some((bb, szb))) = (&rast_a, &rast_b)
    {
        let pt_w = sza[0].max(szb[0]);
        let pt_h = sza[1].max(szb[1]);
        diff_raster_bitmaps(ba, bb, pt_w, pt_h, 18, &req.limits)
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
