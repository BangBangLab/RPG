//! Prioritized multi-threaded PDF tile rendering scheduler with generation-based
//! stale-request cancellation.

use crate::cache::ByteBudgetCache;
use crate::raster::rasterize_tile;
use crate::tile::{TileBitmap, TileKey};
use parking_lot::{Condvar, Mutex};
use rpg_model::{PixelRect, ResourceLimits};
use rpg_pdf::PdfDocument;
use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};

/// Scheduling priority (lower numeric value executes first).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RenderPriority {
    /// Crisp viewport tiles currently on screen.
    VisibleHiRes = 0,
    /// Low-res whole-page preview for immediate display during fast scrolling.
    VisiblePreview = 1,
    /// Neighboring pages prefetched just outside the viewport.
    Prefetch = 2,
    /// Sidebar thumbnails.
    Thumbnail = 3,
}

/// Request submitted to [`RenderScheduler`].
#[derive(Clone)]
pub struct RenderRequest {
    /// Target document snapshot.
    pub doc: Arc<PdfDocument>,
    /// Unique cache key.
    pub key: TileKey,
    /// Physical pixel region to rasterize.
    pub pixel_rect: PixelRect,
    /// Scheduling priority.
    pub priority: RenderPriority,
    /// Viewport generation at submission time.
    pub generation: u64,
    /// Whether to draw PDF annotations/form appearances.
    pub include_annotations: bool,
}

/// Asynchronous result produced by a worker thread.
pub struct RenderResponse {
    /// Generation copied from the request.
    pub generation: u64,
    /// Rendered tile key.
    pub key: TileKey,
    /// Resulting bitmap or user-safe error string.
    pub result: Result<TileBitmap, String>,
}

struct QueueState {
    pending: VecDeque<RenderRequest>,
    in_flight: HashSet<TileKey>,
    shutdown: bool,
}

/// Background tile rasterizer pool with shared [`ByteBudgetCache`] and instant
/// viewport-generation preemption.
pub struct RenderScheduler {
    cache: Arc<ByteBudgetCache>,
    state: Arc<(Mutex<QueueState>, Condvar)>,
    active_generation: Arc<AtomicU64>,
    receiver: Mutex<mpsc::Receiver<RenderResponse>>,
    workers: Vec<JoinHandle<()>>,
    stopped: AtomicBool,
}

impl RenderScheduler {
    /// Start a new background render pool with `worker_count` threads (0 = auto).
    #[must_use]
    pub fn new(
        limits: ResourceLimits,
        worker_count: usize,
        on_complete: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Self {
        let workers_n = if worker_count == 0 {
            thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(2, 6))
        } else {
            worker_count.clamp(1, 16)
        };
        let cache = Arc::new(ByteBudgetCache::new(limits.max_tile_cache_bytes));
        let state = Arc::new((
            Mutex::new(QueueState {
                pending: VecDeque::new(),
                in_flight: HashSet::new(),
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let active_generation = Arc::new(AtomicU64::new(0));
        let (tx, rx) = mpsc::channel();

        let mut workers = Vec::with_capacity(workers_n);
        for idx in 0..workers_n {
            let state_c = Arc::clone(&state);
            let cache_c = Arc::clone(&cache);
            let gen_c = Arc::clone(&active_generation);
            let tx_c = tx.clone();
            let wake = on_complete.clone();
            if let Ok(handle) = thread::Builder::new()
                .name(format!("rpg-render-{idx}"))
                .stack_size(16 * 1024 * 1024)
                .spawn(move || {
                    worker_loop(state_c, cache_c, gen_c, limits, tx_c, wake);
                })
            {
                workers.push(handle);
            }
        }

        Self {
            cache,
            state,
            active_generation,
            receiver: Mutex::new(rx),
            workers,
            stopped: AtomicBool::new(false),
        }
    }

    /// Access the shared byte-budget tile cache.
    #[must_use]
    pub fn cache(&self) -> &Arc<ByteBudgetCache> {
        &self.cache
    }

    /// Advance the viewport generation, immediately cancelling queued obsolete viewport requests.
    pub fn set_generation(&self, generation: u64) {
        self.active_generation.store(generation, Ordering::Release);
        let (lock, _) = &*self.state;
        let mut q = lock.lock();
        let QueueState {
            pending, in_flight, ..
        } = &mut *q;
        pending.retain(|req| {
            let keep = req.priority == RenderPriority::Thumbnail || req.generation >= generation;
            if !keep {
                in_flight.remove(&req.key);
            }
            keep
        });
    }

    /// Enqueue a tile render request if not already cached or in flight.
    pub fn enqueue(&self, req: RenderRequest) {
        if self.cache.get(&req.key).is_some() {
            return;
        }
        let (lock, cvar) = &*self.state;
        let mut q = lock.lock();
        if q.shutdown || !q.in_flight.insert(req.key) {
            return;
        }
        // Keep queue ordered by priority (highest priority near front).
        let pos = q
            .pending
            .iter()
            .position(|existing| req.priority < existing.priority)
            .unwrap_or(q.pending.len());
        q.pending.insert(pos, req);
        // Cap backlog so fast scrolling never accumulates thousands of stale tasks.
        while q.pending.len() > 256 {
            if let Some(dropped) = q.pending.pop_back() {
                q.in_flight.remove(&dropped.key);
            }
        }
        cvar.notify_one();
    }

    /// Non-blocking drain of all completed responses (safe to call once per UI frame).
    #[must_use]
    pub fn poll_ready(&self) -> Vec<RenderResponse> {
        let rx = self.receiver.lock();
        let mut out = Vec::new();
        while let Ok(resp) = rx.try_recv() {
            out.push(resp);
        }
        out
    }

    /// Returns `true` when no render requests are queued or executing on workers.
    #[must_use]
    pub fn is_idle(&self) -> bool {
        let (lock, _) = &*self.state;
        let q = lock.lock();
        q.pending.is_empty() && q.in_flight.is_empty()
    }
}

impl Drop for RenderScheduler {
    fn drop(&mut self) {
        if self.stopped.swap(true, Ordering::AcqRel) {
            return;
        }
        let (lock, cvar) = &*self.state;
        {
            let mut q = lock.lock();
            q.shutdown = true;
            q.pending.clear();
            q.in_flight.clear();
        }
        cvar.notify_all();
        for handle in self.workers.drain(..) {
            let _ = handle.join();
        }
    }
}

fn worker_loop(
    state: Arc<(Mutex<QueueState>, Condvar)>,
    cache: Arc<ByteBudgetCache>,
    active_gen: Arc<AtomicU64>,
    limits: ResourceLimits,
    tx: mpsc::Sender<RenderResponse>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
) {
    loop {
        let req = {
            let (lock, cvar) = &*state;
            let mut q = lock.lock();
            while q.pending.is_empty() && !q.shutdown {
                cvar.wait(&mut q);
            }
            if q.shutdown {
                return;
            }
            q.pending.pop_front()
        };

        let Some(req) = req else {
            continue;
        };

        let cur_gen = active_gen.load(Ordering::Acquire);
        if req.priority != RenderPriority::Thumbnail && req.generation < cur_gen {
            let (lock, _) = &*state;
            lock.lock().in_flight.remove(&req.key);
            continue;
        }

        let result = match cache.get(&req.key) {
            Some(hit) => Ok(hit),
            None => match rasterize_tile(
                &req.doc,
                req.key,
                req.pixel_rect,
                req.include_annotations,
                &limits,
            ) {
                Ok(bitmap) => {
                    cache.insert(bitmap.clone());
                    Ok(bitmap)
                }
                Err(err) => Err(err.to_string()),
            },
        };

        {
            let (lock, _) = &*state;
            lock.lock().in_flight.remove(&req.key);
        }

        let _ = tx.send(RenderResponse {
            generation: req.generation,
            key: req.key,
            result,
        });
        if let Some(cb) = &wake {
            cb();
        }
    }
}
