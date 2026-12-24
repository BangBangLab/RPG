//! Pipelined batch OCR and viewport-first asynchronous streaming OCR scheduler.

use crate::engine::OcrEngine;
use crate::error::OcrError;
use crate::geometry::ocr_result_to_layer;
use crate::preprocess::{PageRasterInput, prepare_page_for_ocr};
use parking_lot::{Condvar, Mutex};
use rpg_io::ResourceLocator;
use rpg_model::{JobToken, OcrConfig, OcrPageResult, PageIndex, ResourceLimits};
use rpg_pdf::PdfDocument;
use std::collections::{HashSet, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Instant;

/// Recognize a single PDF page synchronously using an already-loaded [`OcrEngine`].
pub fn recognize_page(
    engine: &OcrEngine,
    doc: &PdfDocument,
    page: PageIndex,
    limits: &ResourceLimits,
) -> Result<OcrPageResult, OcrError> {
    let started = Instant::now();
    let input = prepare_page_for_ocr(doc, page, engine.config().render_dpi, limits)?;
    recognize_prepared(engine, page, input, started)
}

fn recognize_prepared(
    engine: &OcrEngine,
    page: PageIndex,
    input: PageRasterInput,
    started: Instant,
) -> Result<OcrPageResult, OcrError> {
    let raw = engine.recognize_rgb(page, input.width, input.height, input.rgb)?;
    let min_conf = f32::from(engine.config().min_confidence_pct) / 100.0;
    let (layer, mean_confidence) = ocr_result_to_layer(page, &raw, input.scale, min_conf);
    Ok(OcrPageResult {
        page,
        layer,
        elapsed_ms: started.elapsed().as_millis().min(u128::from(u32::MAX)) as u32,
        mean_confidence,
    })
}

/// Run pipelined multi-page OCR overlapping Stage A (page rasterization) with
/// Stage B (`qppocr` inference) via a bounded 2-page channel to cap peak RAM.
pub fn recognize_pages_pipelined(
    engine: Arc<OcrEngine>,
    doc: Arc<PdfDocument>,
    pages: &[PageIndex],
    limits: ResourceLimits,
    cancel: &JobToken,
    mut on_page: impl FnMut(&OcrPageResult),
) -> Result<Vec<OcrPageResult>, OcrError> {
    if pages.is_empty() {
        return Ok(Vec::new());
    }
    let (tx, rx) = mpsc::sync_channel::<(PageIndex, Instant, Result<PageRasterInput, OcrError>)>(2);
    let pages_owned = pages.to_vec();
    let dpi = engine.config().render_dpi;
    let cancel_prod = cancel.clone();
    let doc_prod = Arc::clone(&doc);

    let producer = thread::Builder::new()
        .name("rpg-ocr-prep".into())
        .stack_size(16 * 1024 * 1024)
        .spawn(move || {
            for page in pages_owned {
                if cancel_prod.is_cancelled() {
                    break;
                }
                let t0 = Instant::now();
                let prepared = prepare_page_for_ocr(&doc_prod, page, dpi, &limits);
                if tx.send((page, t0, prepared)).is_err() {
                    break;
                }
            }
        });

    let mut results = Vec::with_capacity(pages.len());
    for (page, started, prepared) in rx {
        cancel.check()?;
        let input = prepared?;
        let res = recognize_prepared(&engine, page, input, started)?;
        on_page(&res);
        results.push(res);
    }

    if let Ok(handle) = producer {
        let _ = handle.join();
    }
    cancel.check()?;
    Ok(results)
}

/// Events emitted asynchronously by [`StreamingOcrScheduler`].
#[derive(Debug, Clone)]
pub enum OcrEvent {
    /// A page finished OCR and is ready to install into the matching document's session layer.
    Completed {
        /// Unique document identifier (`PdfDocument::doc_id`) preventing cross-tab contamination.
        doc_id: u64,
        /// Completed page OCR result.
        result: OcrPageResult,
    },
    /// OCR failed on a page (isolated; scheduler remains operational).
    Failed {
        /// Unique document identifier (`PdfDocument::doc_id`).
        doc_id: u64,
        /// Page index.
        page: PageIndex,
        /// User-facing diagnostic string.
        error: String,
    },
}

struct OcrTask {
    doc_id: u64,
    doc: Weak<PdfDocument>,
    page: PageIndex,
}

struct SchedulerQueue {
    pending: VecDeque<OcrTask>,
    queued_pages: HashSet<(u64, PageIndex)>,
    in_flight: Option<(u64, PageIndex)>,
    shutdown: bool,
}

/// Viewport-first background OCR scheduler for desktop interactive reading.
///
/// Lazy-loads PP-OCRv6 on the first queued task so opening ordinary text PDFs
/// pays zero model startup or memory cost.
pub struct StreamingOcrScheduler {
    queue: Arc<(Mutex<SchedulerQueue>, Condvar)>,
    receiver: Mutex<mpsc::Receiver<OcrEvent>>,
    worker: Option<JoinHandle<()>>,
    stopped: AtomicBool,
}

impl StreamingOcrScheduler {
    /// Create a streaming OCR scheduler (model loads lazily upon first task).
    #[must_use]
    pub fn new(
        config: OcrConfig,
        locator: ResourceLocator,
        limits: ResourceLimits,
        on_event: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Self {
        let queue = Arc::new((
            Mutex::new(SchedulerQueue {
                pending: VecDeque::new(),
                queued_pages: HashSet::new(),
                in_flight: None,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let (tx, rx) = mpsc::channel();
        let q_clone = Arc::clone(&queue);
        let worker = thread::Builder::new()
            .name("rpg-ocr-stream".into())
            .stack_size(16 * 1024 * 1024)
            .spawn(move || {
                stream_worker(q_clone, config, locator, limits, tx, on_event);
            })
            .ok();

        Self {
            queue,
            receiver: Mutex::new(rx),
            worker,
            stopped: AtomicBool::new(false),
        }
    }

    #[cfg(test)]
    fn new_without_worker() -> Self {
        let queue = Arc::new((
            Mutex::new(SchedulerQueue {
                pending: VecDeque::new(),
                queued_pages: HashSet::new(),
                in_flight: None,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let (_tx, rx) = mpsc::channel();
        Self {
            queue,
            receiver: Mutex::new(rx),
            worker: None,
            stopped: AtomicBool::new(false),
        }
    }

    /// Submit a page for OCR; `viewport_first = true` places it at the very front of the queue.
    pub fn enqueue(&self, doc: &Arc<PdfDocument>, page: PageIndex, viewport_first: bool) {
        let doc_id = doc.doc_id();
        let key = (doc_id, page);
        let (lock, cvar) = &*self.queue;
        let mut q = lock.lock();
        if q.shutdown {
            return;
        }
        if q.in_flight == Some(key) {
            return;
        }
        if q.queued_pages.contains(&key) {
            if viewport_first
                && let Some(pos) = q
                    .pending
                    .iter()
                    .position(|t| t.doc_id == doc_id && t.page == page)
                && let Some(task) = q.pending.remove(pos)
            {
                q.pending.push_front(task);
            }
            return;
        }
        q.queued_pages.insert(key);
        let task = OcrTask {
            doc_id,
            doc: Arc::downgrade(doc),
            page,
        };
        if viewport_first {
            q.pending.push_front(task);
        } else {
            q.pending.push_back(task);
        }
        cvar.notify_one();
    }

    /// Cancel all pending queued pages belonging only to `doc_id`, leaving other open tabs intact.
    pub fn cancel_doc(&self, doc_id: u64) {
        let (lock, _) = &*self.queue;
        let mut q = lock.lock();
        q.pending.retain(|t| t.doc_id != doc_id);
        q.queued_pages.retain(|(id, _)| *id != doc_id);
    }

    /// Clear all pending queued pages across all documents.
    pub fn clear_pending(&self) {
        let (lock, _) = &*self.queue;
        let mut q = lock.lock();
        q.pending.clear();
        q.queued_pages.clear();
    }

    /// Number of pages currently waiting in or actively executing on the OCR queue.
    #[must_use]
    pub fn pending_len(&self) -> usize {
        let q = self.queue.0.lock();
        q.pending.len() + usize::from(q.in_flight.is_some())
    }

    /// Drain all completed OCR events without blocking the UI thread.
    #[must_use]
    pub fn poll_events(&self) -> Vec<OcrEvent> {
        let rx = self.receiver.lock();
        let mut out = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            out.push(ev);
        }
        out
    }
}

impl Drop for StreamingOcrScheduler {
    fn drop(&mut self) {
        if self.stopped.swap(true, Ordering::AcqRel) {
            return;
        }
        let (lock, cvar) = &*self.queue;
        {
            let mut q = lock.lock();
            q.shutdown = true;
            q.pending.clear();
            q.queued_pages.clear();
        }
        cvar.notify_all();
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

struct OcrInFlightGuard<'a> {
    queue: &'a (Mutex<SchedulerQueue>, Condvar),
}

impl Drop for OcrInFlightGuard<'_> {
    fn drop(&mut self) {
        self.queue.0.lock().in_flight = None;
    }
}

fn stream_worker(
    queue: Arc<(Mutex<SchedulerQueue>, Condvar)>,
    config: OcrConfig,
    locator: ResourceLocator,
    limits: ResourceLimits,
    tx: mpsc::Sender<OcrEvent>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
) {
    let mut loaded_engine: Option<Result<OcrEngine, String>> = None;

    loop {
        let task = {
            let (lock, cvar) = &*queue;
            let mut q = lock.lock();
            while q.pending.is_empty() && !q.shutdown {
                cvar.wait(&mut q);
            }
            if q.shutdown {
                return;
            }
            let next = q.pending.pop_front();
            if let Some(ref t) = next {
                let key = (t.doc_id, t.page);
                q.queued_pages.remove(&key);
                q.in_flight = Some(key);
            }
            next
        };

        let Some(task) = task else {
            continue;
        };
        let _in_flight_guard = OcrInFlightGuard { queue: &queue };

        // Drop tasks whose parent document tab has already been closed.
        let Some(doc) = task.doc.upgrade() else {
            continue;
        };

        let doc_id = task.doc_id;
        let page = task.page;
        let event = catch_unwind(AssertUnwindSafe(|| {
            let engine_ref = loaded_engine.get_or_insert_with(|| {
                OcrEngine::load(config.clone(), &locator).map_err(|e| e.to_string())
            });
            match engine_ref {
                Ok(engine) => match recognize_page(engine, &doc, page, &limits) {
                    Ok(result) => OcrEvent::Completed { doc_id, result },
                    Err(err) => OcrEvent::Failed {
                        doc_id,
                        page,
                        error: err.to_string(),
                    },
                },
                Err(init_err) => OcrEvent::Failed {
                    doc_id,
                    page,
                    error: init_err.clone(),
                },
            }
        }))
        .unwrap_or_else(|_| OcrEvent::Failed {
            doc_id,
            page,
            error: "OCR worker panicked".to_owned(),
        });

        let _ = tx.send(event);
        if let Some(cb) = &wake {
            cb();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn minimal_pdf() -> Arc<PdfDocument> {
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
        Arc::new(PdfDocument::from_bytes(out, "", &ResourceLimits::default()).unwrap())
    }

    #[test]
    fn streaming_scheduler_dedups_promotes_and_cancels_by_doc() {
        let doc_a = minimal_pdf();
        let doc_b = minimal_pdf();
        assert_ne!(doc_a.doc_id(), doc_b.doc_id());
        let scheduler = StreamingOcrScheduler::new_without_worker();
        // Deterministic queue test without a live worker thread racing `pending`/`in_flight`.
        {
            let mut q = scheduler.queue.0.lock();
            q.in_flight = Some((doc_a.doc_id(), PageIndex(0)));
        }
        // In-flight page must be deduped and counted in pending_len.
        scheduler.enqueue(&doc_a, PageIndex(0), true);
        assert_eq!(scheduler.pending_len(), 1);
        // Separate pages and docs enqueue cleanly; viewport_first promotes to front.
        scheduler.enqueue(&doc_a, PageIndex(1), false);
        scheduler.enqueue(&doc_b, PageIndex(0), false);
        scheduler.enqueue(&doc_b, PageIndex(0), true); // promote to front, dedup
        assert_eq!(scheduler.pending_len(), 3);
        {
            let q = scheduler.queue.0.lock();
            assert_eq!(q.pending[0].doc_id, doc_b.doc_id());
        }
        scheduler.cancel_doc(doc_a.doc_id());
        assert_eq!(scheduler.pending_len(), 2); // doc_a in_flight + doc_b pending
        scheduler.queue.0.lock().in_flight = None;
        scheduler.clear_pending();
        assert_eq!(scheduler.pending_len(), 0);
    }

    #[test]
    fn dropped_weak_document_is_silently_skipped_by_worker() {
        let doc = minimal_pdf();
        let scheduler = StreamingOcrScheduler::new(
            OcrConfig::default(),
            ResourceLocator::new().with_models_dir(PathBuf::from("/nonexistent-rpg-ocr-test")),
            ResourceLimits::default(),
            None,
        );
        // Hold lock while enqueuing and dropping Arc so worker observes dead Weak.
        {
            let mut q = scheduler.queue.0.lock();
            q.pending.push_back(OcrTask {
                doc_id: doc.doc_id(),
                doc: Arc::downgrade(&doc),
                page: PageIndex(0),
            });
            q.queued_pages.insert((doc.doc_id(), PageIndex(0)));
            drop(doc);
            scheduler.queue.1.notify_one();
        }
        let deadline = Instant::now() + std::time::Duration::from_secs(2);
        while scheduler.pending_len() > 0 && Instant::now() < deadline {
            thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(scheduler.pending_len(), 0);
        assert!(
            scheduler.poll_events().is_empty(),
            "dead Weak task must be skipped silently without emitting Failed event"
        );
    }
}
