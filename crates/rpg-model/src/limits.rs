//! Security and memory budgets enforced across untrusted PDF inputs and caches.

use serde::{Deserialize, Serialize};

/// Hard resource caps protecting RPG against hostile PDF bombs and unbounded memory growth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceLimits {
    /// Files strictly larger than this threshold (in bytes) use memory-mapped IO in `Auto` mode.
    pub mmap_threshold_bytes: u64,
    /// Maximum decoded bytes allowed for any single PDF stream.
    pub max_decoded_stream_bytes: usize,
    /// Maximum pixel count (`width * height`) allowed for a single rasterized page/image.
    pub max_page_pixels: u64,
    /// Maximum object reference / page-tree / outline nesting depth.
    pub max_nesting_depth: usize,
    /// Byte budget for the in-memory raster tile LRU cache.
    pub max_tile_cache_bytes: usize,
    /// Maximum number of cached extracted `PageTextLayer` entries in memory.
    pub max_text_cache_pages: usize,
    /// Maximum number of pages accepted from a single document.
    pub max_pages: usize,
}

impl Default for ResourceLimits {
    fn default() -> Self {
        Self {
            mmap_threshold_bytes: 64 * 1024 * 1024,
            max_decoded_stream_bytes: 128 * 1024 * 1024,
            max_page_pixels: 36_000_000,
            max_nesting_depth: 64,
            max_tile_cache_bytes: 192 * 1024 * 1024,
            max_text_cache_pages: 256,
            max_pages: 200_000,
        }
    }
}
