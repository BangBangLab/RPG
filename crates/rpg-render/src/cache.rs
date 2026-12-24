//! Strictly byte-budgeted LRU cache for rendered PDF tiles.

use crate::tile::{TileBitmap, TileKey};
use lru::LruCache;
use parking_lot::Mutex;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicU64, Ordering};

/// Snapshot of tile cache residency and hit rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CacheStats {
    /// Number of tiles currently cached.
    pub entries: usize,
    /// Exact RGBA pixel bytes currently resident.
    pub bytes_used: usize,
    /// Configured byte budget ceiling.
    pub byte_budget: usize,
    /// Cumulative cache hits.
    pub hits: u64,
    /// Cumulative cache misses.
    pub misses: u64,
}

struct Inner {
    lru: LruCache<TileKey, TileBitmap>,
    bytes_used: usize,
}

/// Thread-safe LRU cache bounded strictly by total pixel bytes.
pub struct ByteBudgetCache {
    budget: usize,
    inner: Mutex<Inner>,
    hits: AtomicU64,
    misses: AtomicU64,
}

impl ByteBudgetCache {
    /// Create a cache with the specified hard byte budget (minimum 4 MiB).
    #[must_use]
    pub fn new(byte_budget: usize) -> Self {
        let budget = byte_budget.max(4 * 1024 * 1024);
        // Entry cap is only a safeguard; byte eviction is the primary bound.
        let cap = NonZeroUsize::new(8192).unwrap_or(NonZeroUsize::MIN);
        Self {
            budget,
            inner: Mutex::new(Inner {
                lru: LruCache::new(cap),
                bytes_used: 0,
            }),
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
        }
    }

    /// Look up a cached tile, promoting it to MRU on hit.
    #[must_use]
    pub fn get(&self, key: &TileKey) -> Option<TileBitmap> {
        let mut inner = self.inner.lock();
        if let Some(hit) = inner.lru.get(key) {
            self.hits.fetch_add(1, Ordering::Relaxed);
            Some(hit.clone())
        } else {
            self.misses.fetch_add(1, Ordering::Relaxed);
            None
        }
    }

    /// Insert a rendered tile, evicting least-recently-used tiles until within byte budget.
    pub fn insert(&self, tile: TileBitmap) {
        let size = tile.byte_len();
        if size > self.budget {
            return;
        }
        let mut inner = self.inner.lock();
        if let Some(prev) = inner.lru.pop(&tile.key) {
            inner.bytes_used = inner.bytes_used.saturating_sub(prev.byte_len());
        }
        while inner.bytes_used.saturating_add(size) > self.budget {
            let Some((_, evicted)) = inner.lru.pop_lru() else {
                break;
            };
            inner.bytes_used = inner.bytes_used.saturating_sub(evicted.byte_len());
        }
        inner.bytes_used = inner.bytes_used.saturating_add(size);
        if let Some((_, evicted)) = inner.lru.push(tile.key, tile) {
            inner.bytes_used = inner.bytes_used.saturating_sub(evicted.byte_len());
        }
    }

    /// Remove all cached tiles.
    pub fn clear(&self) {
        let mut inner = self.inner.lock();
        inner.lru.clear();
        inner.bytes_used = 0;
    }

    /// Return current occupancy and hit-rate metrics.
    #[must_use]
    pub fn stats(&self) -> CacheStats {
        let inner = self.inner.lock();
        CacheStats {
            entries: inner.lru.len(),
            bytes_used: inner.bytes_used,
            byte_budget: self.budget,
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tile::RenderTheme;
    use rpg_model::{DocRevision, PageIndex};
    use std::sync::Arc;

    #[test]
    fn byte_budget_cache_enforces_hard_byte_ceiling() {
        let budget = 4 * 1024 * 1024;
        let cache = ByteBudgetCache::new(budget);
        let tile_bytes = 1024 * 1024; // 1 MiB each
        for i in 0..8u32 {
            let key = TileKey {
                doc_id: 1,
                revision: DocRevision(0),
                page: PageIndex(i),
                scale_milli: 1000,
                tile_x: 0,
                tile_y: 0,
                tile_size: 512,
                theme: RenderTheme::Normal,
                include_annotations: true,
            };
            cache.insert(TileBitmap {
                key,
                width: 512,
                height: 512,
                rgba: Arc::from(vec![0u8; tile_bytes]),
            });
        }
        let stats = cache.stats();
        assert!(stats.bytes_used <= budget);
        assert_eq!(stats.entries, 4);
    }
}
