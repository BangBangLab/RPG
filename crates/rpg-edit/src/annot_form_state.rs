//! Per-page indexed annotation & AcroForm state methods on [`DocumentOverlay`].
//!
//! Maintains per-page secondary indexes (`page_annot_index`, `page_form_index`,
//! `dirty_native_annot_pages`, `dirty_native_form_pages`) so every canvas frame
//! query runs in `O(log P + K_page)` instead of full-document scans.

use crate::overlay::{DocumentOverlay, OrigWidgetKey};
use rpg_model::{AnnotId, Annotation, FormWidget, PageIndex};

impl DocumentOverlay {
    // ── Annotations ───────────────────────────────────────────────────────

    /// All annotations currently live in the overlay.
    pub fn annotations(&self) -> impl Iterator<Item = &Annotation> {
        self.annotations.values()
    }

    /// Annotations belonging to a specific `page` (`O(log P + K_page)`).
    pub fn page_annotations(&self, page: PageIndex) -> Vec<&Annotation> {
        let Some(ids) = self.page_annot_index.get(&page) else {
            return Vec::new();
        };
        ids.iter()
            .filter_map(|id| self.annotations.get(id))
            .collect()
    }

    /// Retrieve one annotation by ID.
    #[must_use]
    pub fn annotation(&self, id: AnnotId) -> Option<&Annotation> {
        self.annotations.get(&id)
    }

    /// Whether `id` is currently marked as modified in this session.
    #[must_use]
    pub fn is_annot_modified(&self, id: AnnotId) -> bool {
        self.modified_annot_ids.contains(&id)
    }

    /// Number of pending redaction markers awaiting irreversible apply.
    #[must_use]
    pub fn pending_redaction_count(&self) -> usize {
        self.annotations
            .values()
            .filter(|a| a.is_redaction())
            .count()
    }

    /// Insert or update an annotation, marking it dirty for persistence.
    pub fn upsert_annotation(&mut self, annot: Annotation) -> Option<Annotation> {
        let id = annot.id;
        let page = annot.page;
        let is_native = annot.pdf_obj_num.is_some();
        if let Some(obj_num) = annot.pdf_obj_num {
            self.deleted_pdf_annots.remove(&(page, obj_num));
        }
        let prev = self.annotations.insert(id, annot);
        if let Some(ref old) = prev
            && old.page != page
        {
            self.unindex_annot(old.page, id);
        }
        self.page_annot_index.entry(page).or_default().insert(id);
        self.modified_annot_ids.insert(id);
        if is_native {
            self.dirty_native_annot_pages
                .entry(page)
                .or_default()
                .insert(id);
        }
        self.bump_dirty();
        prev
    }

    /// Restore an annotation during undo, accurately restoring its dirty status.
    pub fn restore_annotation(&mut self, annot: Annotation, was_modified: bool) {
        let id = annot.id;
        let page = annot.page;
        let is_native = annot.pdf_obj_num.is_some();
        if let Some(obj_num) = annot.pdf_obj_num {
            self.deleted_pdf_annots.remove(&(page, obj_num));
        }
        if let Some(old) = self.annotations.insert(id, annot)
            && old.page != page
        {
            self.unindex_annot(old.page, id);
        }
        self.page_annot_index.entry(page).or_default().insert(id);
        if was_modified {
            self.modified_annot_ids.insert(id);
            if is_native {
                self.dirty_native_annot_pages
                    .entry(page)
                    .or_default()
                    .insert(id);
            }
        } else {
            self.modified_annot_ids.remove(&id);
            self.remove_dirty_native_annot(page, id);
        }
        self.recompute_dirty();
    }

    /// Delete an annotation by ID.
    pub fn remove_annotation(&mut self, id: AnnotId) -> Option<Annotation> {
        let removed = self.annotations.remove(&id)?;
        self.unindex_annot(removed.page, id);
        self.modified_annot_ids.remove(&id);
        if let Some(obj_num) = removed.pdf_obj_num {
            self.deleted_pdf_annots.insert((removed.page, obj_num));
        }
        self.recompute_dirty();
        Some(removed)
    }

    pub(crate) fn remove_all_redactions(&mut self) {
        let redact_ids: Vec<(PageIndex, AnnotId)> = self
            .annotations
            .values()
            .filter(|a| a.is_redaction())
            .map(|a| (a.page, a.id))
            .collect();
        for (page, id) in redact_ids {
            self.annotations.remove(&id);
            self.modified_annot_ids.remove(&id);
            self.unindex_annot(page, id);
        }
    }

    fn unindex_annot(&mut self, page: PageIndex, id: AnnotId) {
        if let Some(set) = self.page_annot_index.get_mut(&page) {
            set.remove(&id);
            if set.is_empty() {
                self.page_annot_index.remove(&page);
            }
        }
        self.remove_dirty_native_annot(page, id);
    }

    fn remove_dirty_native_annot(&mut self, page: PageIndex, id: AnnotId) {
        if let Some(set) = self.dirty_native_annot_pages.get_mut(&page) {
            set.remove(&id);
            if set.is_empty() {
                self.dirty_native_annot_pages.remove(&page);
            }
        }
    }

    // ── AcroForms (Interactive Fill + Visual Form Designer) ──────────────

    /// All interactive AcroForm widgets tracked in this document.
    pub fn form_widgets(&self) -> impl Iterator<Item = &FormWidget> {
        self.form_widgets.values()
    }

    /// Total number of interactive AcroForm widgets in this document (`O(1)`).
    #[must_use]
    pub fn form_widget_count(&self) -> usize {
        self.form_widgets.len()
    }

    /// Whether `page` has at least one AcroForm widget (`O(log P)`).
    #[must_use]
    pub fn page_has_form_widgets(&self, page: PageIndex) -> bool {
        self.page_form_index
            .get(&page)
            .is_some_and(|s| !s.is_empty())
    }

    /// Form widgets located on `page` (`O(log P + K_page)`).
    pub fn page_form_widgets(&self, page: PageIndex) -> Vec<&FormWidget> {
        let Some(keys) = self.page_form_index.get(&page) else {
            return Vec::new();
        };
        keys.iter()
            .filter_map(|k| self.form_widgets.get(k))
            .collect()
    }

    /// Retrieve a form widget by its session key (`widget.session_key()`).
    #[must_use]
    pub fn form_widget(&self, session_key: u64) -> Option<&FormWidget> {
        self.form_widgets.get(&session_key)
    }

    /// Whether a form widget has uncommitted edits in this session.
    #[must_use]
    pub fn is_form_widget_dirty(&self, session_key: u64) -> bool {
        self.dirty_form_widgets.contains(&session_key)
    }

    /// Insert or update a form widget (existing or newly designed) and mark dirty.
    pub fn set_form_widget(&mut self, widget: FormWidget) -> Option<FormWidget> {
        let key = widget.session_key();
        let page = widget.page;
        let is_native = !widget.is_new();
        if is_native {
            self.deleted_form_widgets
                .remove(&(page, widget.widget_obj_num));
            if let Some(orig) = self.orig_widget_keys.get(&key) {
                self.deleted_orig_widgets.remove(orig);
            }
        }
        let prev = self.form_widgets.insert(key, widget);
        if let Some(ref old) = prev
            && old.page != page
        {
            self.unindex_form(old.page, key);
        }
        self.page_form_index.entry(page).or_default().insert(key);
        self.dirty_form_widgets.insert(key);
        if is_native {
            self.dirty_native_form_pages
                .entry(page)
                .or_default()
                .insert(key);
        }
        self.bump_dirty();
        prev
    }

    /// Restore a form widget during undo, preserving its original dirty status.
    pub fn restore_form_widget(&mut self, widget: FormWidget, was_dirty: bool) {
        let key = widget.session_key();
        let page = widget.page;
        let is_native = !widget.is_new();
        if is_native {
            self.deleted_form_widgets
                .remove(&(page, widget.widget_obj_num));
            if let Some(orig) = self.orig_widget_keys.get(&key) {
                self.deleted_orig_widgets.remove(orig);
            }
        }
        if let Some(old) = self.form_widgets.insert(key, widget)
            && old.page != page
        {
            self.unindex_form(old.page, key);
        }
        self.page_form_index.entry(page).or_default().insert(key);
        if was_dirty {
            self.dirty_form_widgets.insert(key);
            if is_native {
                self.dirty_native_form_pages
                    .entry(page)
                    .or_default()
                    .insert(key);
            }
        } else {
            self.dirty_form_widgets.remove(&key);
            self.remove_dirty_native_form(page, key);
        }
        self.recompute_dirty();
    }

    /// Delete an existing or newly designed form widget by session key.
    pub fn remove_form_widget(&mut self, session_key: u64) -> Option<FormWidget> {
        let removed = self.form_widgets.remove(&session_key)?;
        self.unindex_form(removed.page, session_key);
        self.dirty_form_widgets.remove(&session_key);
        if !removed.is_new() {
            self.deleted_form_widgets
                .insert((removed.page, removed.widget_obj_num));
            let orig = self
                .orig_widget_keys
                .get(&session_key)
                .cloned()
                .unwrap_or_else(|| OrigWidgetKey::from_widget(&removed));
            self.deleted_orig_widgets.insert(orig);
        }
        self.recompute_dirty();
        Some(removed)
    }

    fn unindex_form(&mut self, page: PageIndex, key: u64) {
        if let Some(set) = self.page_form_index.get_mut(&page) {
            set.remove(&key);
            if set.is_empty() {
                self.page_form_index.remove(&page);
            }
        }
        self.remove_dirty_native_form(page, key);
    }

    fn remove_dirty_native_form(&mut self, page: PageIndex, key: u64) {
        if let Some(set) = self.dirty_native_form_pages.get_mut(&page) {
            set.remove(&key);
            if set.is_empty() {
                self.dirty_native_form_pages.remove(&page);
            }
        }
    }

    /// Returns `true` when `page` has any modified or deleted pre-existing PDF annotation
    /// or native AcroForm widget (`O(log P + log D)`), signaling the canvas renderer to switch
    /// that page's base tile once to `RenderContent::PAGE` (`include_annotations = false`).
    #[must_use]
    pub fn page_has_native_annot_or_form_edits(&self, page: PageIndex) -> bool {
        if self
            .dirty_native_annot_pages
            .get(&page)
            .is_some_and(|s| !s.is_empty())
        {
            return true;
        }
        if self
            .dirty_native_form_pages
            .get(&page)
            .is_some_and(|s| !s.is_empty())
        {
            return true;
        }
        if self
            .deleted_pdf_annots
            .range((page, 0)..=(page, u32::MAX))
            .next()
            .is_some()
        {
            return true;
        }
        self.deleted_form_widgets
            .range((page, 0)..=(page, u32::MAX))
            .next()
            .is_some()
    }
}
