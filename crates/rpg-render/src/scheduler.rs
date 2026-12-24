//! Prioritized multi-threaded PDF tile rendering scheduler with global monotonic
//! generation preemption, bounded failed-tile caching, and RAII in-flight guards.

use crate::cache::ByteBudgetCache;
use crate::raster::rasterize_tile;
use crate::tile::{TileBitmap, TileKey};
use lru::LruCache;
use parking_lot::{Condvar, Mutex};
use rpg_model::{PixelRect, ResourceLimits};
use rpg_pdf::PdfDocument;
use std::collections::{HashMap, VecDeque};
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};

/// Maximum number of failed tile keys remembered to prevent 100% CPU retry storms.
const MAX_FAILED_TILES: usize = 1024;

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
    /// Maps each queued or actively rendering `TileKey` to the newest generation that requested it.
    in_flight: HashMap<TileKey, u64>,
    failed: LruCache<TileKey, String>,
    shutdown: bool,
}

/// Background tile rasterizer pool with shared [`ByteBudgetCache`] and instant
/// viewport-generation preemption.
pub struct RenderScheduler {
    cache: Arc<ByteBudgetCache>,
    state: Arc<(Mutex<QueueState>, Condvar)>,
    active_generation: Arc<AtomicU64>,
    failed_count: Arc<AtomicUsize>,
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
        let failed_cap = NonZeroUsize::new(MAX_FAILED_TILES).unwrap_or(NonZeroUsize::MIN);
        let state = Arc::new((
            Mutex::new(QueueState {
                pending: VecDeque::new(),
                in_flight: HashMap::new(),
                failed: LruCache::new(failed_cap),
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let active_generation = Arc::new(AtomicU64::new(1));
        let failed_count = Arc::new(AtomicUsize::new(0));
        let (tx, rx) = mpsc::channel();

        let mut workers = Vec::with_capacity(workers_n);
        for idx in 0..workers_n {
            let state_c = Arc::clone(&state);
            let cache_c = Arc::clone(&cache);
            let gen_c = Arc::clone(&active_generation);
            let fail_c = Arc::clone(&failed_count);
            let tx_c = tx.clone();
            let wake = on_complete.clone();
            if let Ok(handle) = thread::Builder::new()
                .name(format!("rpg-render-{idx}"))
                .stack_size(16 * 1024 * 1024)
                .spawn(move || {
                    worker_loop(state_c, cache_c, gen_c, fail_c, limits, tx_c, wake);
                })
            {
                workers.push(handle);
            }
        }

        Self {
            cache,
            state,
            active_generation,
            failed_count,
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

    /// Current active global viewport generation.
    #[must_use]
    pub fn current_generation(&self) -> u64 {
        self.active_generation.load(Ordering::Acquire)
    }

    /// Atomically increment the global viewport generation and prune obsolete queued requests.
    pub fn advance_generation(&self) -> u64 {
        let next = self.active_generation.fetch_add(1, Ordering::AcqRel) + 1;
        self.prune_obsolete_pending(next);
        next
    }

    /// Advance the viewport generation to at least `generation`, pruning stale queued requests.
    pub fn set_generation(&self, generation: u64) {
        let current = self
            .active_generation
            .fetch_max(generation, Ordering::AcqRel);
        let effective = current.max(generation);
        self.prune_obsolete_pending(effective);
    }

    fn prune_obsolete_pending(&self, min_generation: u64) {
        let (lock, _) = &*self.state;
        let mut q = lock.lock();
        let QueueState {
            pending, in_flight, ..
        } = &mut *q;
        pending.retain(|req| {
            let latest_gen = in_flight
                .get(&req.key)
                .copied()
                .unwrap_or(req.generation)
                .max(req.generation);
            let keep = req.priority == RenderPriority::Thumbnail || latest_gen >= min_generation;
            if !keep {
                in_flight.remove(&req.key);
            }
            keep
        });
    }

    /// Enqueue a tile render request if not already cached, failed, or in flight.
    pub fn enqueue(&self, req: RenderRequest) {
        if self.is_failed(&req.key) || self.cache.get(&req.key).is_some() {
            return;
        }
        let (lock, cvar) = &*self.state;
        let mut q = lock.lock();
        if q.shutdown || q.failed.contains(&req.key) {
            return;
        }
        if let Some(existing_gen) = q.in_flight.get_mut(&req.key) {
            *existing_gen = (*existing_gen).max(req.generation);
            return;
        }
        q.in_flight.insert(req.key, req.generation);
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

    /// Cancel all pending queued requests belonging to `doc_id` (e.g. when a tab closes).
    pub fn cancel_doc(&self, doc_id: u64) {
        let (lock, _) = &*self.state;
        let mut q = lock.lock();
        let QueueState {
            pending, in_flight, ..
        } = &mut *q;
        pending.retain(|req| {
            let keep = req.key.doc_id != doc_id;
            if !keep {
                in_flight.remove(&req.key);
            }
            keep
        });
    }

    /// Fast lock-free-when-empty check whether `key` has a cached rasterization failure marker.
    #[must_use]
    pub fn is_failed(&self, key: &TileKey) -> bool {
        if self.failed_count.load(Ordering::Acquire) == 0 {
            return false;
        }
        let (lock, _) = &*self.state;
        lock.lock().failed.contains(key)
    }

    /// Look up a cached rasterization failure message for `key`, if any.
    #[must_use]
    pub fn failed_error(&self, key: &TileKey) -> Option<String> {
        if self.failed_count.load(Ordering::Acquire) == 0 {
            return None;
        }
        let (lock, _) = &*self.state;
        lock.lock().failed.peek(key).cloned()
    }

    /// Clear cached tile failure markers belonging to `doc_id` (e.g. on close or reload).
    pub fn clear_failed_for_doc(&self, doc_id: u64) {
        if self.failed_count.load(Ordering::Acquire) == 0 {
            return;
        }
        let (lock, _) = &*self.state;
        let mut q = lock.lock();
        let to_remove: Vec<TileKey> = q
            .failed
            .iter()
            .filter_map(|(k, _)| (k.doc_id == doc_id).then_some(*k))
            .collect();
        for key in to_remove {
            q.failed.pop(&key);
        }
        self.failed_count.store(q.failed.len(), Ordering::Release);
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

struct InFlightGuard<'a> {
    state: &'a (Mutex<QueueState>, Condvar),
    key: TileKey,
    armed: bool,
}

impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.state.0.lock().in_flight.remove(&self.key);
        }
    }
}

fn worker_loop(
    state: Arc<(Mutex<QueueState>, Condvar)>,
    cache: Arc<ByteBudgetCache>,
    active_gen: Arc<AtomicU64>,
    failed_count: Arc<AtomicUsize>,
    limits: ResourceLimits,
    tx: mpsc::Sender<RenderResponse>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
) {
    loop {
        let Some(mut req) = pop_next_valid_request(&state, &active_gen) else {
            return;
        };
        let mut guard = InFlightGuard {
            state: &state,
            key: req.key,
            armed: true,
        };

        let result = match cache.get(&req.key) {
            Some(hit) => Ok(hit),
            None => match rasterize_tile(&req.doc, req.key, req.pixel_rect, &limits) {
                Ok(bitmap) => {
                    cache.insert(bitmap.clone());
                    Ok(bitmap)
                }
                Err(err) => Err(err.to_string()),
            },
        };

        {
            let mut q = state.0.lock();
            if let Err(err) = &result {
                q.failed.put(req.key, err.clone());
                failed_count.store(q.failed.len(), Ordering::Release);
            }
            if let Some(latest) = q.in_flight.remove(&req.key) {
                req.generation = req.generation.max(latest);
            }
            guard.armed = false;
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

fn pop_next_valid_request(
    state: &(Mutex<QueueState>, Condvar),
    active_gen: &AtomicU64,
) -> Option<RenderRequest> {
    let (lock, cvar) = state;
    let mut q = lock.lock();
    loop {
        while q.pending.is_empty() && !q.shutdown {
            cvar.wait(&mut q);
        }
        if q.shutdown {
            return None;
        }
        let Some(mut req) = q.pending.pop_front() else {
            continue;
        };
        let cur_gen = active_gen.load(Ordering::Acquire);
        let latest_gen = q
            .in_flight
            .get(&req.key)
            .copied()
            .unwrap_or(req.generation)
            .max(req.generation);
        if req.priority != RenderPriority::Thumbnail && latest_gen < cur_gen {
            q.in_flight.remove(&req.key);
            continue;
        }
        req.generation = latest_gen;
        return Some(req);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tile::RenderTheme;
    use rpg_model::{DocRevision, PageIndex};

    #[test]
    fn failed_tile_cache_enforces_hard_entry_cap() {
        let scheduler = RenderScheduler::new(ResourceLimits::default(), 1, None);
        let mut q = scheduler.state.0.lock();
        for i in 0..(MAX_FAILED_TILES as u32 + 50) {
            let k = TileKey {
                doc_id: 1,
                revision: DocRevision(0),
                page: PageIndex(i),
                scale_milli: 1000,
                tile_x: 0,
                tile_y: 0,
                tile_size: 0,
                theme: RenderTheme::Normal,
                include_annotations: true,
            };
            q.failed.put(k, "err".to_owned());
        }
        assert_eq!(q.failed.len(), MAX_FAILED_TILES);
    }
}
