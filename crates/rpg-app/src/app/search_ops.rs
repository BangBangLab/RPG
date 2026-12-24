//! Dedicated background worker & 150ms debounced scheduling for full-document search,
//! with per-tab coalescing, panic firewall, top-of-frame draining, and non-blocking UI typing.

use super::RpgApp;
use rpg_model::{JobToken, SearchHit, SearchOptions};
use rpg_pdf::PdfDocument;
use rpg_text::TextIndex;
use std::collections::{HashMap, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Weak, mpsc};
use std::time::Duration;

const SEARCH_DEBOUNCE_MS: u64 = 150;

pub(in crate::app) struct SearchReq {
    pub doc_id: u64,
    pub doc_weak: Weak<PdfDocument>,
    pub text_index: Arc<TextIndex>,
    pub search_gen: u64,
    pub query: String,
    pub options: SearchOptions,
    pub cancel: JobToken,
}

pub(in crate::app) struct SearchMsg {
    pub doc_id: u64,
    pub search_gen: u64,
    pub result: Result<Vec<SearchHit>, String>,
}

/// Spawn one lightweight persistent background worker coalescing queued searches **per `doc_id`**.
pub(super) fn spawn_search_worker(
    wake_ui: Arc<dyn Fn() + Send + Sync>,
) -> (mpsc::Sender<SearchReq>, mpsc::Receiver<SearchMsg>) {
    let (req_tx, req_rx) = mpsc::channel::<SearchReq>();
    let (res_tx, res_rx) = mpsc::channel::<SearchMsg>();
    let _ = std::thread::Builder::new()
        .name("rpg-async-search".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            let mut order: VecDeque<u64> = VecDeque::new();
            let mut latest_by_doc: HashMap<u64, SearchReq> = HashMap::new();
            loop {
                if order.is_empty() {
                    let Ok(first) = req_rx.recv() else {
                        break;
                    };
                    enqueue_coalesced(first, &mut order, &mut latest_by_doc);
                }
                while let Ok(more) = req_rx.try_recv() {
                    enqueue_coalesced(more, &mut order, &mut latest_by_doc);
                }
                let Some(doc_id) = order.pop_front() else {
                    continue;
                };
                let Some(req) = latest_by_doc.remove(&doc_id) else {
                    continue;
                };
                if req.cancel.is_cancelled() || req.doc_weak.upgrade().is_none() {
                    continue;
                }
                let result = catch_unwind(AssertUnwindSafe(|| {
                    req.text_index
                        .search_document(&req.query, req.options, &req.cancel)
                        .map(|r| r.hits)
                        .map_err(|e| e.to_string())
                }))
                .unwrap_or_else(|_| Err("search worker encountered an internal error".to_owned()));
                if req.cancel.is_cancelled() {
                    continue;
                }
                if res_tx
                    .send(SearchMsg {
                        doc_id: req.doc_id,
                        search_gen: req.search_gen,
                        result,
                    })
                    .is_err()
                {
                    break;
                }
                wake_ui();
            }
        });
    (req_tx, res_rx)
}

fn enqueue_coalesced(
    req: SearchReq,
    order: &mut VecDeque<u64>,
    latest_by_doc: &mut HashMap<u64, SearchReq>,
) {
    let id = req.doc_id;
    if !latest_by_doc.contains_key(&id) {
        order.push_back(id);
    }
    latest_by_doc.insert(id, req);
}

impl RpgApp {
    /// Drain completed background search results at the TOP of `frame()` before painting.
    pub(super) fn drain_async_search_results(&mut self) {
        while let Ok(msg) = self.search_rx.try_recv() {
            if let Some(tab) = self.tabs.iter_mut().find(|t| t.doc.doc_id() == msg.doc_id)
                && tab.search.search_gen == msg.search_gen
            {
                tab.search.in_progress = false;
                tab.search.active_token = None;
                match msg.result {
                    Ok(hits) => {
                        tab.search.error = None;
                        tab.search.hits = hits;
                        tab.search.active_hit = 0;
                        tab.scroll_to_active_search_hit();
                    }
                    Err(err) => {
                        tab.search.hits.clear();
                        tab.search.active_hit = 0;
                        tab.search.error = Some(err);
                    }
                }
                self.scheduler.advance_generation();
            }
        }
    }

    /// Dispatch any tab whose 150ms search debounce timer elapsed (called at end of `frame()`).
    pub(super) fn dispatch_debounced_searches(&mut self) -> Option<Duration> {
        let mut soonest_wait: Option<Duration> = None;
        let mut mutated_visible_state = false;
        let target = Duration::from_millis(SEARCH_DEBOUNCE_MS);
        for tab in &mut self.tabs {
            let Some(since) = tab.search.dirty_since else {
                continue;
            };
            let elapsed = since.elapsed();
            if !tab.search.immediate_requested && elapsed < target {
                let rem = target.saturating_sub(elapsed);
                soonest_wait = Some(soonest_wait.map_or(rem, |cur| cur.min(rem)));
                continue;
            }
            tab.search.dirty_since = None;
            tab.search.immediate_requested = false;
            if let Some(old) = tab.search.active_token.take() {
                old.cancel();
            }
            let query = tab.search.query.clone();
            tab.search.last_executed_query = query.clone();
            tab.search.search_gen = tab.search.search_gen.wrapping_add(1);
            if query.is_empty() {
                if !tab.search.hits.is_empty()
                    || tab.search.error.is_some()
                    || tab.search.in_progress
                {
                    mutated_visible_state = true;
                }
                tab.search.hits.clear();
                tab.search.active_hit = 0;
                tab.search.error = None;
                tab.search.in_progress = false;
                continue;
            }
            let token = JobToken::new();
            let req = SearchReq {
                doc_id: tab.doc.doc_id(),
                doc_weak: Arc::downgrade(&tab.doc),
                text_index: Arc::clone(&tab.text_index),
                search_gen: tab.search.search_gen,
                query,
                options: tab.search.options,
                cancel: token.clone(),
            };
            match self.search_tx.send(req) {
                Ok(()) => {
                    tab.search.active_token = Some(token);
                    tab.search.in_progress = true;
                    mutated_visible_state = true;
                }
                Err(_) => {
                    tab.search.in_progress = false;
                    tab.search.error = Some(
                        self.locale
                            .pick("后台搜索线程已停止", "Search worker unavailable")
                            .to_owned(),
                    );
                    mutated_visible_state = true;
                }
            }
        }
        if mutated_visible_state {
            self.ctx.request_repaint();
        }
        soonest_wait
    }
}
