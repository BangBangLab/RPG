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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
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
    /// A page finished OCR and is ready to install into the live text overlay.
    Completed(OcrPageResult),
    /// OCR failed on a page (isolated; scheduler remains operational).
    Failed {
        /// Page index.
        page: PageIndex,
        /// User-facing diagnostic string.
        error: String,
    },
}

struct OcrTask {
    doc: Arc<PdfDocument>,
    page: PageIndex,
}

struct SchedulerQueue {
    pending: VecDeque<OcrTask>,
    queued_pages: HashSet<PageIndex>,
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

    /// Submit a page for OCR; `viewport_first = true` places it at the very front of the queue.
    pub fn enqueue(&self, doc: Arc<PdfDocument>, page: PageIndex, viewport_first: bool) {
        let (lock, cvar) = &*self.queue;
        let mut q = lock.lock();
        if q.shutdown {
            return;
        }
        if q.queued_pages.contains(&page) {
            if viewport_first
                && let Some(pos) = q.pending.iter().position(|t| t.page == page)
                && let Some(task) = q.pending.remove(pos)
            {
                q.pending.push_front(task);
            }
            return;
        }
        q.queued_pages.insert(page);
        let task = OcrTask { doc, page };
        if viewport_first {
            q.pending.push_front(task);
        } else {
            q.pending.push_back(task);
        }
        cvar.notify_one();
    }

    /// Clear all pending queued pages (e.g., when switching or closing a document).
    pub fn clear_pending(&self) {
        let (lock, _) = &*self.queue;
        let mut q = lock.lock();
        q.pending.clear();
        q.queued_pages.clear();
    }

    /// Number of pages currently waiting in the OCR queue.
    #[must_use]
    pub fn pending_len(&self) -> usize {
        self.queue.0.lock().pending.len()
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
                q.queued_pages.remove(&t.page);
            }
            next
        };

        let Some(task) = task else {
            continue;
        };

        let engine_ref = loaded_engine.get_or_insert_with(|| {
            OcrEngine::load(config.clone(), &locator).map_err(|e| e.to_string())
        });

        let event = match engine_ref {
            Ok(engine) => match recognize_page(engine, &task.doc, task.page, &limits) {
                Ok(res) => OcrEvent::Completed(res),
                Err(err) => OcrEvent::Failed {
                    page: task.page,
                    error: err.to_string(),
                },
            },
            Err(init_err) => OcrEvent::Failed {
                page: task.page,
                error: init_err.clone(),
            },
        };

        let _ = tx.send(event);
        if let Some(cb) = &wake {
            cb();
        }
    }
}
