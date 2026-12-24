//! Bounded per-page text cache and progressive background full-document search index.
//!
//! Background indexing holds only a `Weak<PdfDocument>`, so closing a tab stops
//! indexing automatically without leaking worker threads.

use crate::device::extract_page_text;
use crate::error::TextError;
use crate::search::{compile_search_regex, search_page_compiled};
use lru::LruCache;

/// Hard upper bound on total search hits per document query to prevent OOM on broad queries.
const MAX_SEARCH_HITS: usize = 10_000;
use parking_lot::{Mutex, RwLock};
use rpg_model::{JobToken, PageIndex, PageTextLayer, ResourceLimits, SearchHit, SearchOptions};
use rpg_pdf::PdfDocument;
use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Weak};
use std::thread;

/// Snapshot of progressive background text indexing progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IndexProgress {
    /// Pages indexed so far.
    pub indexed_pages: usize,
    /// Total pages in the document.
    pub total_pages: usize,
}

impl IndexProgress {
    /// Progress fraction in `[0.0, 1.0]`.
    #[must_use]
    pub fn fraction(self) -> f32 {
        if self.total_pages == 0 {
            1.0
        } else {
            (self.indexed_pages as f32 / self.total_pages as f32).clamp(0.0, 1.0)
        }
    }
}

/// Aggregated search matches across a document.
#[derive(Debug, Clone, Default)]
pub struct SearchResults {
    /// Ordered search hits across matched pages.
    pub hits: Vec<SearchHit>,
    /// Number of pages scanned to produce these results.
    pub pages_scanned: usize,
}

/// Manages bounded-memory per-page text layers, live OCR overlays, and background search.
pub struct TextIndex {
    doc: Weak<PdfDocument>,
    total_pages: usize,
    cache: Mutex<LruCache<PageIndex, Arc<PageTextLayer>>>,
    ocr_overrides: RwLock<HashMap<PageIndex, Arc<PageTextLayer>>>,
    plain_pages: RwLock<Vec<Option<String>>>,
    indexed_count: AtomicUsize,
}

impl TextIndex {
    /// Create a new text index bound weakly to `doc`.
    #[must_use]
    pub fn new(doc: &Arc<PdfDocument>, limits: &ResourceLimits) -> Arc<Self> {
        let total_pages = doc.page_count();
        let cap =
            NonZeroUsize::new(limits.max_text_cache_pages.max(16)).unwrap_or(NonZeroUsize::MIN);
        Arc::new(Self {
            doc: Arc::downgrade(doc),
            total_pages,
            cache: Mutex::new(LruCache::new(cap)),
            ocr_overrides: RwLock::new(HashMap::new()),
            plain_pages: RwLock::new(vec![None; total_pages]),
            indexed_count: AtomicUsize::new(0),
        })
    }

    /// Launch a low-priority background thread that progressively indexes plain page text.
    /// Terminates automatically if the document is dropped or `cancel` is triggered.
    pub fn start_background_indexing(
        self: &Arc<Self>,
        cancel: JobToken,
        on_step: Option<Arc<dyn Fn() + Send + Sync>>,
    ) {
        let weak_self = Arc::downgrade(self);
        let _ = thread::Builder::new()
            .name("rpg-text-index".into())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                let Some(idx) = weak_self.upgrade() else {
                    return;
                };
                let total = idx.total_pages;
                drop(idx);

                for i in 0..total {
                    if cancel.is_cancelled() {
                        break;
                    }
                    let Some(idx) = weak_self.upgrade() else {
                        break;
                    };
                    let page = PageIndex(i as u32);
                    let already = idx.plain_pages.read().get(i).is_some_and(Option::is_some);
                    if !already
                        && let Some(doc) = idx.doc.upgrade()
                        && let Ok(layer) = extract_page_text(&doc, page)
                    {
                        let plain = layer.plain_text();
                        if let Some(slot) = idx.plain_pages.write().get_mut(i)
                            && slot.is_none()
                        {
                            *slot = Some(plain);
                            idx.indexed_count.fetch_add(1, Ordering::Release);
                        }
                    }
                    drop(idx);
                    if i % 16 == 15 {
                        if let Some(cb) = &on_step {
                            cb();
                        }
                        thread::yield_now();
                    }
                }
                if let Some(cb) = &on_step {
                    cb();
                }
            });
    }

    /// Install a live OCR text layer for `layer.page`, immediately overriding selection & search.
    pub fn install_ocr_layer(&self, layer: PageTextLayer) {
        let page = layer.page;
        let plain = layer.plain_text();
        let arc = Arc::new(layer);
        self.ocr_overrides.write().insert(page, Arc::clone(&arc));
        self.cache.lock().put(page, arc);
        let mut pages = self.plain_pages.write();
        if let Some(slot) = pages.get_mut(page.as_usize()) {
            let was_none = slot.is_none();
            *slot = Some(plain);
            if was_none {
                self.indexed_count.fetch_add(1, Ordering::Release);
            }
        }
    }

    /// Retrieve the effective [`PageTextLayer`] (preferring live OCR override over native layer).
    pub fn page_layer(&self, page: PageIndex) -> Result<Arc<PageTextLayer>, TextError> {
        if let Some(ocr) = self.ocr_overrides.read().get(&page) {
            return Ok(Arc::clone(ocr));
        }
        if let Some(hit) = self.cache.lock().get(&page) {
            return Ok(Arc::clone(hit));
        }
        let Some(doc) = self.doc.upgrade() else {
            return Ok(Arc::new(PageTextLayer::empty(
                page,
                rpg_model::TextSource::Native,
            )));
        };
        let layer = match extract_page_text(&doc, page) {
            Ok(layer) => Arc::new(layer),
            Err(err) => {
                // Cache empty fallback layer on corrupt pages so UI frames never re-parse every frame.
                let empty = Arc::new(PageTextLayer::empty(page, rpg_model::TextSource::Native));
                self.cache.lock().put(page, Arc::clone(&empty));
                let mut pages = self.plain_pages.write();
                if let Some(slot) = pages.get_mut(page.as_usize())
                    && slot.is_none()
                {
                    *slot = Some(String::new());
                    self.indexed_count.fetch_add(1, Ordering::Release);
                }
                return Err(err);
            }
        };
        let plain = layer.plain_text();
        self.cache.lock().put(page, Arc::clone(&layer));
        let mut pages = self.plain_pages.write();
        if let Some(slot) = pages.get_mut(page.as_usize())
            && slot.is_none()
        {
            *slot = Some(plain);
            self.indexed_count.fetch_add(1, Ordering::Release);
        }
        Ok(layer)
    }

    /// Current background indexing progress.
    #[must_use]
    pub fn progress(&self) -> IndexProgress {
        IndexProgress {
            indexed_pages: self.indexed_count.load(Ordering::Acquire),
            total_pages: self.total_pages,
        }
    }

    /// Search across all document pages using one precompiled `Regex`, fast pre-indexed plain
    /// text filtering for both literal and regex queries, and a hard `MAX_SEARCH_HITS` cap.
    pub fn search_document(
        &self,
        query: &str,
        options: SearchOptions,
        cancel: &JobToken,
    ) -> Result<SearchResults, TextError> {
        if query.is_empty() {
            return Ok(SearchResults::default());
        }
        let compiled = compile_search_regex(query, options)?;
        let mut hits = Vec::new();
        let mut scanned = 0usize;

        for i in 0..self.total_pages {
            if cancel.is_cancelled() || hits.len() >= MAX_SEARCH_HITS {
                break;
            }
            scanned += 1;
            let page = PageIndex(i as u32);

            // Fast pre-filter against already-indexed plain text (works for literal & regex alike).
            let may_match = {
                let guard = self.plain_pages.read();
                match guard.get(i).and_then(Option::as_deref) {
                    Some(text) => compiled.is_match(text),
                    None => true,
                }
            };
            if !may_match {
                continue;
            }

            let Ok(layer) = self.page_layer(page) else {
                continue;
            };
            let remaining = MAX_SEARCH_HITS.saturating_sub(hits.len());
            hits.extend(search_page_compiled(&layer, &compiled, remaining));
        }

        Ok(SearchResults {
            hits,
            pages_scanned: scanned,
        })
    }
}
