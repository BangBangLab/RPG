//! Navigation history, pointer-anchored zoom, view-mode/rotation transforms,
//! OCR promotion, and search scrolling helpers for [`DocumentTab`].

use crate::canvas::layout::{FitMode, ViewMode};
use crate::tab::DocumentTab;
use eframe::egui::{Pos2, Rect};
use rpg_edit::{AttachOcrPageCmd, CompositeCmd, EditCommand};
use rpg_model::{OcrPageResult, PageIndex, PageLink, PageTextLayer, Rotation};
use std::sync::Arc;

const MAX_NAV_HISTORY: usize = 64;

impl DocumentTab {
    /// Navigate viewport smoothly to `page`, recording history for `Alt+Left` / `Alt+Right`.
    pub fn jump_to(&mut self, page: PageIndex, top_y: Option<f32>) {
        self.jump_to_inner(page, top_y, true);
    }

    fn jump_to_inner(&mut self, page: PageIndex, top_y: Option<f32>, record_history: bool) {
        let max_idx = self.doc.page_count().saturating_sub(1) as u32;
        let clamped = PageIndex(page.0.min(max_idx));
        if record_history && (clamped != self.current_page || top_y.is_some()) {
            if self.nav_history.get(self.nav_cursor).map(|h| h.0) != Some(self.current_page) {
                self.push_nav_entry((self.current_page, None));
            }
            self.push_nav_entry((clamped, top_y));
        }
        self.current_page = clamped;
        self.page_jump_input = clamped.to_number().to_string();
        let pm = self.doc.page_metrics(clamped).ok();
        self.scroll.y = self
            .layout
            .scroll_y_for_page(clamped, top_y, pm, self.last_canvas_size.y);
        self.thumb_follow_page = Some(clamped);
    }

    fn push_nav_entry(&mut self, entry: (PageIndex, Option<f32>)) {
        if self.nav_cursor + 1 < self.nav_history.len() {
            self.nav_history.truncate(self.nav_cursor + 1);
        }
        if self.nav_history.last() != Some(&entry) {
            self.nav_history.push(entry);
            if self.nav_history.len() > MAX_NAV_HISTORY {
                self.nav_history.remove(0);
            }
            self.nav_cursor = self.nav_history.len().saturating_sub(1);
        }
    }

    /// Step backward in per-tab navigation history (`Alt+Left`).
    pub fn nav_back(&mut self) -> bool {
        if self.nav_cursor == 0 {
            return false;
        }
        self.nav_cursor -= 1;
        if let Some(&(page, top)) = self.nav_history.get(self.nav_cursor) {
            self.jump_to_inner(page, top, false);
            return true;
        }
        false
    }

    /// Step forward in per-tab navigation history (`Alt+Right`).
    pub fn nav_forward(&mut self) -> bool {
        if self.nav_cursor + 1 >= self.nav_history.len() {
            return false;
        }
        self.nav_cursor += 1;
        if let Some(&(page, top)) = self.nav_history.get(self.nav_cursor) {
            self.jump_to_inner(page, top, false);
            return true;
        }
        false
    }

    /// Set manual zoom clamped to `[0.25, 8.0]`, anchored at the viewport center.
    pub fn set_zoom(&mut self, new_zoom: f32) {
        let vp = self.last_canvas_size;
        let center_area = Rect::from_min_size(Pos2::ZERO, vp);
        self.zoom_at_screen_pos(new_zoom, center_area, center_area.center());
    }

    /// Pointer- or center-anchored zoom updating both `scroll.x` and `scroll.y` so
    /// the document point under `anchor_screen` stays stationary on screen.
    pub fn zoom_at_screen_pos(&mut self, new_zoom: f32, area: Rect, anchor_screen: Pos2) {
        let old_zoom = self.layout.zoom.max(0.1);
        let clamped = new_zoom.clamp(0.25, 8.0);
        if (clamped - old_zoom).abs() < 1e-4 {
            return;
        }
        let rel_anchor = anchor_screen - area.min;
        let doc_x = self.scroll.x + rel_anchor.x;
        let doc_y = self.scroll.y + rel_anchor.y;
        let page_anchor = self.layout.page_rect(self.current_page).map(|r| {
            let target_page = self
                .layout
                .visible_pages(self.scroll.y, area.height(), self.current_page)
                .into_iter()
                .find(|p| p.rect.contains(Pos2::new(doc_x, doc_y)))
                .map(|p| (p.page, p.rect))
                .unwrap_or((self.current_page, r));
            (
                target_page.0,
                (doc_x - target_page.1.min.x) / target_page.1.width().max(1.0),
                (doc_y - target_page.1.min.y) / target_page.1.height().max(1.0),
            )
        });

        let ratio = clamped / old_zoom;
        self.layout.fit = FitMode::Manual;
        self.layout.zoom = clamped;
        self.layout.invalidate();
        self.layout
            .ensure_layout(self.doc.all_page_metrics(), area.size());

        let max_x = (self.layout.content_width - area.width()).max(0.0);
        let (min_y, max_y) = self
            .layout
            .vertical_scroll_bounds(self.current_page, area.height());
        if let Some((page, rx, ry)) = page_anchor
            && let Some(nr) = self.layout.page_rect(page)
        {
            self.scroll.x = (nr.min.x + rx * nr.width() - rel_anchor.x).clamp(0.0, max_x);
            self.scroll.y = (nr.min.y + ry * nr.height() - rel_anchor.y).clamp(min_y, max_y);
        } else {
            self.scroll.x = (doc_x * ratio - rel_anchor.x).clamp(0.0, max_x);
            self.scroll.y = (doc_y * ratio - rel_anchor.y).clamp(min_y, max_y);
        }
    }

    /// Switch automatic fit mode (`FitWidth` or `FitPage`), preserving reading anchor.
    pub fn set_fit(&mut self, fit: FitMode) {
        let anchor =
            self.layout
                .capture_anchor(self.scroll, self.last_canvas_size, self.current_page);
        self.layout.fit = fit;
        self.layout.invalidate();
        self.layout
            .ensure_layout(self.doc.all_page_metrics(), self.last_canvas_size);
        if let Some(a) = anchor {
            self.scroll = self.layout.restore_anchor(a, self.last_canvas_size);
        }
    }

    /// Set viewing mode while preserving the active reading page anchor.
    pub fn set_view_mode(&mut self, mode: ViewMode) {
        let anchor =
            self.layout
                .capture_anchor(self.scroll, self.last_canvas_size, self.current_page);
        self.layout.view_mode = mode;
        self.layout.invalidate();
        self.layout
            .ensure_layout(self.doc.all_page_metrics(), self.last_canvas_size);
        if let Some(a) = anchor {
            self.scroll = self.layout.restore_anchor(a, self.last_canvas_size);
        }
    }

    /// Cycle reading-view rotation (non-destructive) while preserving the active page anchor.
    pub fn rotate_view(&mut self, delta_deg: i32) {
        let anchor =
            self.layout
                .capture_anchor(self.scroll, self.last_canvas_size, self.current_page);
        let cur = self.layout.view_rotation.degrees() as i32;
        self.layout.view_rotation = Rotation::from_pdf_degrees(cur + delta_deg);
        self.layout.invalidate();
        self.layout
            .ensure_layout(self.doc.all_page_metrics(), self.last_canvas_size);
        if let Some(a) = anchor {
            self.scroll = self.layout.restore_anchor(a, self.last_canvas_size);
        }
    }

    /// Cycle through ContinuousSingle -> ContinuousFacing -> ContinuousFacingCover -> SinglePage.
    pub fn toggle_facing(&mut self) {
        let next = self.layout.view_mode.next();
        self.set_view_mode(next);
    }

    /// Install a completed OCR result.
    pub fn install_ocr_result(&mut self, result: OcrPageResult) {
        let page = result.page;
        self.text_index.install_ocr_layer(result.layer.clone());
        if self.ocr_explicit_pages.remove(&page) {
            self.session_ocr_pages.remove(&page);
            self.history
                .execute(Box::new(AttachOcrPageCmd::new(result)), &mut self.overlay);
        } else if self.overlay.ocr_page(page).is_none() {
            self.session_ocr_pages.insert(page, result);
        }
        self.ocr_requested.remove(&page);
        self.ocr_failed.remove(&page);
        self.ocr_completed.insert(page);
    }

    /// Returns `true` when Auto-OCR produced session search layers not yet embedded in `overlay`.
    #[must_use]
    pub fn has_unpromoted_ocr(&self) -> bool {
        !self.session_ocr_pages.is_empty()
    }

    /// Promote a single page's session Auto-OCR layer into `overlay` if present.
    pub fn promote_session_ocr_page(&mut self, page: PageIndex) -> bool {
        let Some(res) = self.session_ocr_pages.remove(&page) else {
            return false;
        };
        self.history
            .execute(Box::new(AttachOcrPageCmd::new(res)), &mut self.overlay);
        true
    }

    /// Promote all session Auto-OCR pages into `overlay` as ONE atomic Undo step.
    pub fn promote_session_ocr_to_overlay(&mut self) -> usize {
        let mut results: Vec<OcrPageResult> =
            self.session_ocr_pages.drain().map(|(_, r)| r).collect();
        results.sort_by_key(|r| r.page);
        let count = results.len();
        if count == 0 {
            return 0;
        }
        let cmds: Vec<Box<dyn EditCommand>> = results
            .into_iter()
            .map(|res| -> Box<dyn EditCommand> { Box::new(AttachOcrPageCmd::new(res)) })
            .collect();
        self.history.execute(
            Box::new(CompositeCmd::new("Embed OCR text layers", cmds)),
            &mut self.overlay,
        );
        count
    }

    /// Lazily fetch interactive links for `page`, caching per tab.
    pub fn page_links(&mut self, page: PageIndex) -> &[PageLink] {
        let doc = &self.doc;
        self.links_cache
            .entry(page)
            .or_insert_with(|| doc.page_links(page).unwrap_or_default())
    }

    /// Retrieve the active text layer (native or live OCR) for `page` on demand.
    #[must_use]
    pub fn page_text(&self, page: PageIndex) -> Option<Arc<PageTextLayer>> {
        self.text_index.page_layer(page).ok()
    }

    /// Scroll vertically AND horizontally to bring the active search hit cleanly into view.
    pub fn scroll_to_active_search_hit(&mut self) {
        let Some(hit) = self.search.hits.get(self.search.active_hit).cloned() else {
            return;
        };
        self.current_page = hit.page;
        self.page_jump_input = hit.page.to_number().to_string();
        self.thumb_follow_page = Some(hit.page);
        if let Some(first_rect) = hit.rects.first().copied()
            && let Ok(pm) = self.doc.page_metrics(hit.page)
        {
            self.scroll = self.layout.scroll_xy_for_rect(
                hit.page,
                first_rect,
                pm,
                self.scroll,
                self.last_canvas_size,
            );
        } else {
            let pm = self.doc.page_metrics(hit.page).ok();
            self.scroll.y =
                self.layout
                    .scroll_y_for_page(hit.page, None, pm, self.last_canvas_size.y);
        }
    }

    /// Synchronous full-document search helper (used by deterministic headless tests).
    #[cfg(test)]
    pub fn run_search(&mut self) {
        let query = self.search.query.clone();
        self.search.last_executed_query = query.clone();
        self.search.error = None;
        self.search.dirty_since = None;
        self.search.in_progress = false;
        if query.is_empty() {
            self.search.hits.clear();
            self.search.active_hit = 0;
            return;
        }
        match self.text_index.search_document(
            &query,
            self.search.options,
            &rpg_model::JobToken::new(),
        ) {
            Ok(res) => {
                self.search.hits = res.hits;
                self.search.active_hit = 0;
                self.scroll_to_active_search_hit();
            }
            Err(err) => {
                self.search.hits.clear();
                self.search.error = Some(err.to_string());
            }
        }
    }

    /// Jump to next (`delta = 1`) or previous (`delta = -1`) search hit.
    pub fn step_search_hit(&mut self, delta: isize) {
        let n = self.search.hits.len();
        if n == 0 {
            return;
        }
        let next = (self.search.active_hit as isize + delta).rem_euclid(n as isize) as usize;
        self.search.active_hit = next;
        self.scroll_to_active_search_hit();
    }

    /// Cache a pre-decoded downscaled CPU preview in a 64-entry LRU (`None` caches
    /// decode failure so corrupt images never trigger a 60 FPS retry storm).
    pub fn cache_edit_image_preview(
        &mut self,
        id: rpg_model::ContentEditId,
        replacement_bytes: Option<&std::sync::Arc<[u8]>>,
        preview: Option<std::sync::Arc<eframe::egui::ColorImage>>,
    ) {
        let fp = bytes_fingerprint(replacement_bytes.map(|b| b.as_ref()));
        self.edit_image_previews.put((id, fp), preview);
    }

    /// Cache an edit image preview texture in a 32-entry GPU LRU keyed by content fingerprint
    /// (avoiding both VRAM growth and `Arc::as_ptr` reuse collisions).
    pub fn cache_edit_image_texture(
        &mut self,
        id: rpg_model::ContentEditId,
        replacement_bytes: Option<&std::sync::Arc<[u8]>>,
        tex: eframe::egui::TextureHandle,
    ) {
        let fp = bytes_fingerprint(replacement_bytes.map(|b| b.as_ref()));
        self.edit_image_textures.put((id, fp), tex);
    }

    /// Look up (or lazily upload from an already-decoded CPU preview) an edit image texture.
    /// Never decodes or resizes image bytes synchronously on the UI thread; on a CPU preview
    /// miss for replacement bytes, queues a bounded off-thread decode instead.
    pub fn get_edit_image_texture(
        &mut self,
        ctx: &eframe::egui::Context,
        id: rpg_model::ContentEditId,
        replacement_bytes: Option<&std::sync::Arc<[u8]>>,
    ) -> Option<eframe::egui::TextureHandle> {
        let fp = bytes_fingerprint(replacement_bytes.map(|b| b.as_ref()));
        if let Some(tex) = self.edit_image_textures.get(&(id, fp)) {
            return Some(tex.clone());
        }
        if let Some(entry) = self.edit_image_previews.get(&(id, fp)) {
            let color_img = entry.as_ref()?;
            let tex = ctx.load_texture(
                format!("rpg_edit_img_{}_{fp:x}", id.0),
                (**color_img).clone(),
                eframe::egui::TextureOptions::LINEAR,
            );
            self.edit_image_textures.put((id, fp), tex.clone());
            return Some(tex);
        }
        if let Some(bytes) = replacement_bytes
            && self.edit_image_decode_pending.insert((id, fp))
        {
            self.edit_image_decode_queue
                .push((id, fp, std::sync::Arc::clone(bytes)));
        }
        None
    }

    /// Cache an organizer inserted-image thumbnail texture in a bounded 64-entry LRU
    /// keyed by strided content fingerprint (safe across clones/Undo, zero VRAM leak).
    pub fn cache_org_image_texture(&mut self, bytes: &[u8], tex: eframe::egui::TextureHandle) {
        let fp = bytes_fingerprint(Some(bytes));
        self.inserted_img_textures.put(fp, tex);
    }

    /// Look up a cached organizer inserted-image thumbnail texture by content fingerprint.
    pub fn get_org_image_texture(&mut self, bytes: &[u8]) -> Option<eframe::egui::TextureHandle> {
        let fp = bytes_fingerprint(Some(bytes));
        self.inserted_img_textures.get(&fp).cloned()
    }
}

/// Fast strided content fingerprint avoiding `Arc::as_ptr` reuse and interior collisions.
pub(crate) fn bytes_fingerprint(bytes: Option<&[u8]>) -> u64 {
    let Some(b) = bytes else {
        return 0;
    };
    let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ (b.len() as u64);
    let head = &b[..b.len().min(48)];
    let tail = &b[b.len().saturating_sub(48)..];
    for &byte in head.iter().chain(tail.iter()) {
        h ^= u64::from(byte);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    if b.len() > 96 {
        let stride = (b.len() / 16).max(1);
        for i in (0..b.len()).step_by(stride).take(16) {
            h ^= u64::from(b[i]);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    if h == 0 { 1 } else { h }
}
