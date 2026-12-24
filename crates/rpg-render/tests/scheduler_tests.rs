//! Integration tests verifying `RenderScheduler` failed-tile caching, retry suppression,
//! monotonic viewport generations, and per-document cancellation.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use rpg_model::{DocRevision, PageIndex, PixelRect, ResourceLimits};
use rpg_pdf::PdfDocument;
use rpg_render::{RenderPriority, RenderRequest, RenderScheduler, RenderTheme, TileKey};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

fn minimal_one_page_pdf() -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"%PDF-1.4\n");
    let o1 = out.len();
    out.extend_from_slice(b"1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n");
    let o2 = out.len();
    out.extend_from_slice(b"2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n");
    let o3 = out.len();
    out.extend_from_slice(
        b"3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >> endobj\n",
    );
    let xref = out.len();
    out.extend_from_slice(b"xref\n0 4\n0000000000 65535 f \n");
    for off in [o1, o2, o3] {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!("trailer << /Size 4 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    out
}

fn wait_for_idle(scheduler: &RenderScheduler) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !scheduler.is_idle() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    assert!(scheduler.is_idle(), "scheduler did not become idle in time");
}

#[test]
fn worker_caches_failed_tile_blocks_retries_and_clears_by_doc() {
    let limits = ResourceLimits::default();
    let doc = Arc::new(PdfDocument::from_bytes(minimal_one_page_pdf(), "", &limits).unwrap());
    let scheduler = RenderScheduler::new(limits, 1, None);
    let bad_key = TileKey {
        doc_id: doc.doc_id(),
        revision: DocRevision(0),
        page: PageIndex(99),
        scale_milli: 1000,
        tile_x: 0,
        tile_y: 0,
        tile_size: 512,
        theme: RenderTheme::Normal,
        include_annotations: true,
    };
    let req = RenderRequest {
        doc: Arc::clone(&doc),
        key: bad_key,
        pixel_rect: PixelRect {
            x: 0,
            y: 0,
            width: 64,
            height: 64,
        },
        priority: RenderPriority::VisibleHiRes,
        generation: scheduler.current_generation(),
    };

    scheduler.enqueue(req.clone());
    wait_for_idle(&scheduler);
    let first = scheduler.poll_ready();
    assert_eq!(first.len(), 1);
    assert!(first[0].result.is_err());
    assert!(scheduler.is_failed(&bad_key));
    assert!(scheduler.failed_error(&bad_key).is_some());

    // Re-enqueuing the same failed key must be dropped immediately without running worker.
    scheduler.enqueue(req.clone());
    assert!(scheduler.is_idle());
    assert!(scheduler.poll_ready().is_empty());

    // Clearing by doc_id re-enables rendering attempts.
    scheduler.clear_failed_for_doc(doc.doc_id());
    assert!(!scheduler.is_failed(&bad_key));
    scheduler.enqueue(req);
    wait_for_idle(&scheduler);
    assert_eq!(scheduler.poll_ready().len(), 1);
}

#[test]
fn advance_generation_is_monotonic_and_cancel_doc_only_drops_target_doc() {
    let limits = ResourceLimits::default();
    let doc_a = Arc::new(PdfDocument::from_bytes(minimal_one_page_pdf(), "", &limits).unwrap());
    let doc_b = Arc::new(PdfDocument::from_bytes(minimal_one_page_pdf(), "", &limits).unwrap());
    let scheduler = RenderScheduler::new(limits, 1, None);
    let g1 = scheduler.current_generation();
    let g2 = scheduler.advance_generation();
    let g3 = scheduler.advance_generation();
    assert!(g1 < g2 && g2 < g3);

    // Enqueue doc_a, cancel doc_a, and verify doc_b still renders cleanly.
    let drop_key = TileKey {
        doc_id: doc_a.doc_id(),
        revision: DocRevision(0),
        page: PageIndex(0),
        scale_milli: 1000,
        tile_x: 0,
        tile_y: 0,
        tile_size: 0,
        theme: RenderTheme::Normal,
        include_annotations: true,
    };
    scheduler.enqueue(RenderRequest {
        doc: Arc::clone(&doc_a),
        key: drop_key,
        pixel_rect: PixelRect {
            x: 0,
            y: 0,
            width: 64,
            height: 64,
        },
        priority: RenderPriority::Prefetch,
        generation: scheduler.current_generation(),
    });
    scheduler.cancel_doc(doc_a.doc_id());
    let ok_key = TileKey {
        doc_id: doc_b.doc_id(),
        revision: DocRevision(0),
        page: PageIndex(0),
        scale_milli: 1000,
        tile_x: 0,
        tile_y: 0,
        tile_size: 0,
        theme: RenderTheme::Normal,
        include_annotations: true,
    };
    scheduler.enqueue(RenderRequest {
        doc: Arc::clone(&doc_b),
        key: ok_key,
        pixel_rect: PixelRect {
            x: 0,
            y: 0,
            width: 64,
            height: 64,
        },
        priority: RenderPriority::VisiblePreview,
        generation: scheduler.current_generation(),
    });
    wait_for_idle(&scheduler);
    let resps = scheduler.poll_ready();
    assert!(resps.iter().any(|r| r.key == ok_key && r.result.is_ok()));
}
