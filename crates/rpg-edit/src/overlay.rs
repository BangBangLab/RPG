//! In-memory pending document mutations layered above an immutable [`PdfDocument`].
//!
//! Tracks OCR layers, annotations, interactive & newly designed AcroForm widgets,
//! direct PDF text/image edits, and page organization plans cleanly without
//! mutating the underlying immutable document. Save orchestration lives in
//! [`crate::commit`].

use rpg_model::{
    AnnotId, Annotation, ContentEditId, DocRevision, EditableImage, EditableTextBlock,
    FormFieldKind, FormWidget, OcrPageResult, PageIndex, PagePlan, PageRect, PlanSaveKind,
};
use rpg_pdf::PdfDocument;
use std::collections::{BTreeMap, BTreeSet};

/// Immutable original widget identity captured at document open so radio siblings,
/// renamed fields, and single-option deletions match 1-to-1 across object renumbering.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct OrigWidgetKey {
    pub orig_page: PageIndex,
    pub orig_field_id: String,
    pub orig_option_value: Option<String>,
    /// Rounded tenths of points `[x0, y0, x1, y1]` in original page display space.
    pub orig_rect_tenths: [i32; 4],
}

impl OrigWidgetKey {
    pub(crate) fn from_widget(w: &FormWidget) -> Self {
        let opt = match &w.kind {
            FormFieldKind::Radio { option_value, .. } => Some(option_value.clone()),
            _ => None,
        };
        Self {
            orig_page: w.page,
            orig_field_id: w.field_id.0.clone(),
            orig_option_value: opt,
            orig_rect_tenths: quantize_rect(w.rect),
        }
    }
}

pub(crate) fn quantize_rect(r: PageRect) -> [i32; 4] {
    [
        (r.x0 * 10.0).round() as i32,
        (r.y0 * 10.0).round() as i32,
        (r.x1 * 10.0).round() as i32,
        (r.y1 * 10.0).round() as i32,
    ]
}

/// High-bit namespace for newly authored session annotations (disjoint from u32 PDF obj nums).
const AUTHORED_ANNOT_ID_START: u64 = 1u64 << 63;
/// High-bit namespace for newly authored direct content blocks/images.
const AUTHORED_CONTENT_ID_START: u64 = 1u64 << 62;

/// Describes which write path [`DocumentOverlay::commit_save`] took.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveOutcome {
    /// Committed via O(1) incremental PDF update (original streams untouched).
    Incremental(rpg_io::FileStamp),
    /// Committed via structural/content rewrite + object GC (page or content-stream edits).
    StructuralRewrite(rpg_io::FileStamp),
}

impl SaveOutcome {
    /// Resulting file metadata stamp on disk.
    #[must_use]
    pub const fn stamp(self) -> rpg_io::FileStamp {
        match self {
            Self::Incremental(s) | Self::StructuralRewrite(s) => s,
        }
    }
}

/// Uncommitted logical edits layered over an immutable [`PdfDocument`].
#[derive(Debug, Clone, Default)]
pub struct DocumentOverlay {
    pub(crate) revision: DocRevision,
    pub(crate) dirty: bool,
    next_annot_id: u64,
    next_form_draft_id: u64,
    next_content_edit_id: u64,
    loaded_annot_pages: BTreeSet<PageIndex>,
    pub(crate) inspected_edit_pages: BTreeSet<PageIndex>,
    pub(crate) ocr_pages: BTreeMap<PageIndex, OcrPageResult>,
    pub(crate) annotations: BTreeMap<AnnotId, Annotation>,
    pub(crate) modified_annot_ids: BTreeSet<AnnotId>,
    pub(crate) deleted_pdf_annots: BTreeSet<(PageIndex, u32)>,
    pub(crate) form_widgets: BTreeMap<u64, FormWidget>,
    pub(crate) orig_widget_keys: BTreeMap<u64, OrigWidgetKey>,
    pub(crate) dirty_form_widgets: BTreeSet<u64>,
    pub(crate) deleted_form_widgets: BTreeSet<(PageIndex, u32)>,
    pub(crate) deleted_orig_widgets: BTreeSet<OrigWidgetKey>,
    pub(crate) text_blocks: BTreeMap<ContentEditId, EditableTextBlock>,
    pub(crate) dirty_text_blocks: BTreeSet<ContentEditId>,
    pub(crate) editable_images: BTreeMap<ContentEditId, EditableImage>,
    pub(crate) dirty_editable_images: BTreeSet<ContentEditId>,
    pub(crate) page_plan: Option<PagePlan>,
}

impl DocumentOverlay {
    /// Create an empty, clean overlay at revision 0.
    #[must_use]
    pub fn new() -> Self {
        Self {
            next_annot_id: AUTHORED_ANNOT_ID_START,
            next_form_draft_id: 1,
            next_content_edit_id: AUTHORED_CONTENT_ID_START,
            ..Self::default()
        }
    }

    /// Initialize overlay with identity page plan and O(1) AcroForm check.
    #[must_use]
    pub fn from_document(doc: &PdfDocument) -> Self {
        let mut overlay = Self::new();
        overlay.page_plan = Some(PagePlan::identity(doc.page_count()));
        for w in doc.form_widgets() {
            let key = w.session_key();
            overlay
                .orig_widget_keys
                .insert(key, OrigWidgetKey::from_widget(&w));
            overlay.form_widgets.insert(key, w);
        }
        if doc.page_count() > 0 {
            overlay.ensure_page_annotations(doc, PageIndex(0));
        }
        overlay
    }

    /// Lazily load pre-existing PDF annotations for `page` once if not yet loaded.
    pub fn ensure_page_annotations(&mut self, doc: &PdfDocument, page: PageIndex) {
        if !self.loaded_annot_pages.insert(page) {
            return;
        }
        if let Ok(annots) = doc.page_annotations(page) {
            for a in annots {
                if let Some(obj_num) = a.pdf_obj_num
                    && self.deleted_pdf_annots.contains(&(page, obj_num))
                {
                    continue;
                }
                self.annotations.entry(a.id).or_insert(a);
            }
        }
    }

    /// Progressively load up to `max_pages` unvisited pages' existing annotations.
    pub fn ensure_annotations_batch(&mut self, doc: &PdfDocument, max_pages: usize) -> bool {
        let total = doc.page_count();
        if self.loaded_annot_pages.len() >= total {
            return true;
        }
        let mut loaded_now = 0usize;
        for idx in 0..total {
            let p = PageIndex(idx as u32);
            if !self.loaded_annot_pages.contains(&p) {
                self.ensure_page_annotations(doc, p);
                loaded_now += 1;
                if loaded_now >= max_pages {
                    break;
                }
            }
        }
        self.loaded_annot_pages.len() >= total
    }

    /// Load existing annotations for every page in `doc`.
    pub fn ensure_all_page_annotations(&mut self, doc: &PdfDocument) {
        let _ = self.ensure_annotations_batch(doc, doc.page_count());
    }

    /// Clear the dirty indicator if no further edits occurred since `saved_rev`.
    pub fn mark_clean_at(&mut self, saved_rev: DocRevision) {
        if self.revision == saved_rev {
            self.dirty = false;
        }
    }

    /// Clear pending redaction markers if no further edits occurred since `saved_rev`.
    pub fn clear_redactions_if_matching(&mut self, saved_rev: DocRevision) {
        if self.revision == saved_rev {
            self.annotations.retain(|_, a| !a.is_redaction());
            self.modified_annot_ids
                .retain(|id| self.annotations.contains_key(id));
            self.recompute_dirty();
        }
    }

    /// Allocate a fresh session-unique [`AnnotId`].
    pub fn alloc_annot_id(&mut self) -> AnnotId {
        let id = AnnotId(self.next_annot_id);
        self.next_annot_id = self.next_annot_id.saturating_add(1);
        id
    }

    /// Allocate a fresh session-unique draft ID for a newly designed AcroForm widget.
    pub fn alloc_form_draft_id(&mut self) -> u64 {
        let id = self.next_form_draft_id;
        self.next_form_draft_id = self.next_form_draft_id.saturating_add(1);
        id
    }

    /// Allocate a fresh session-unique [`ContentEditId`] for a new text block or image.
    pub fn alloc_content_edit_id(&mut self) -> ContentEditId {
        let id = ContentEditId(self.next_content_edit_id);
        self.next_content_edit_id = self.next_content_edit_id.saturating_add(1);
        id
    }

    /// Current logical revision counter.
    #[must_use]
    pub const fn revision(&self) -> DocRevision {
        self.revision
    }

    /// Whether there are uncommitted changes pending save.
    #[must_use]
    pub const fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Whether saving requires rewriting content streams or document structure (invalidating existing signatures).
    #[must_use]
    pub fn requires_content_or_structural_rewrite(&self) -> bool {
        let plan_rewrite = self
            .page_plan
            .as_ref()
            .is_some_and(|p| p.save_kind() == PlanSaveKind::StructuralRewrite);
        plan_rewrite || !self.dirty_text_blocks.is_empty() || !self.dirty_editable_images.is_empty()
    }

    // ── OCR ───────────────────────────────────────────────────────────────

    /// Number of pages holding pending OCR text layers.
    #[must_use]
    pub fn ocr_page_count(&self) -> usize {
        self.ocr_pages.len()
    }

    /// Look up a pending OCR result for `page`.
    #[must_use]
    pub fn ocr_page(&self, page: PageIndex) -> Option<&OcrPageResult> {
        self.ocr_pages.get(&page)
    }

    /// Insert or replace an OCR result for a page, advancing revision and marking dirty.
    pub fn set_ocr_page(&mut self, result: OcrPageResult) -> Option<OcrPageResult> {
        let prev = self.ocr_pages.insert(result.page, result);
        self.bump_dirty();
        prev
    }

    /// Remove a pending OCR result for a page (used by undo).
    pub fn remove_ocr_page(&mut self, page: PageIndex) -> Option<OcrPageResult> {
        let prev = self.ocr_pages.remove(&page);
        if prev.is_some() {
            self.recompute_dirty();
        }
        prev
    }

    // ── Annotations ───────────────────────────────────────────────────────

    /// All annotations currently live in the overlay.
    pub fn annotations(&self) -> impl Iterator<Item = &Annotation> {
        self.annotations.values()
    }

    /// Annotations belonging to a specific `page`.
    pub fn page_annotations(&self, page: PageIndex) -> Vec<&Annotation> {
        self.annotations
            .values()
            .filter(|a| a.page == page)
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
        if let Some(obj_num) = annot.pdf_obj_num {
            self.deleted_pdf_annots.remove(&(annot.page, obj_num));
        }
        let prev = self.annotations.insert(id, annot);
        self.modified_annot_ids.insert(id);
        self.bump_dirty();
        prev
    }

    /// Restore an annotation during undo, accurately restoring its dirty status.
    pub fn restore_annotation(&mut self, annot: Annotation, was_modified: bool) {
        let id = annot.id;
        if let Some(obj_num) = annot.pdf_obj_num {
            self.deleted_pdf_annots.remove(&(annot.page, obj_num));
        }
        self.annotations.insert(id, annot);
        if was_modified {
            self.modified_annot_ids.insert(id);
        } else {
            self.modified_annot_ids.remove(&id);
        }
        self.recompute_dirty();
    }

    /// Delete an annotation by ID.
    pub fn remove_annotation(&mut self, id: AnnotId) -> Option<Annotation> {
        let removed = self.annotations.remove(&id)?;
        self.modified_annot_ids.remove(&id);
        if let Some(obj_num) = removed.pdf_obj_num {
            self.deleted_pdf_annots.insert((removed.page, obj_num));
        }
        self.recompute_dirty();
        Some(removed)
    }

    // ── AcroForms (Interactive Fill + Visual Form Designer) ──────────────

    /// All interactive AcroForm widgets tracked in this document.
    pub fn form_widgets(&self) -> impl Iterator<Item = &FormWidget> {
        self.form_widgets.values()
    }

    /// Form widgets located on `page`.
    pub fn page_form_widgets(&self, page: PageIndex) -> Vec<&FormWidget> {
        self.form_widgets
            .values()
            .filter(|w| w.page == page)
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
        if !widget.is_new() {
            self.deleted_form_widgets
                .remove(&(widget.page, widget.widget_obj_num));
            if let Some(orig) = self.orig_widget_keys.get(&key) {
                self.deleted_orig_widgets.remove(orig);
            }
        }
        let prev = self.form_widgets.insert(key, widget);
        self.dirty_form_widgets.insert(key);
        self.bump_dirty();
        prev
    }

    /// Restore a form widget during undo, preserving its original dirty status.
    pub fn restore_form_widget(&mut self, widget: FormWidget, was_dirty: bool) {
        let key = widget.session_key();
        if !widget.is_new() {
            self.deleted_form_widgets
                .remove(&(widget.page, widget.widget_obj_num));
            if let Some(orig) = self.orig_widget_keys.get(&key) {
                self.deleted_orig_widgets.remove(orig);
            }
        }
        self.form_widgets.insert(key, widget);
        if was_dirty {
            self.dirty_form_widgets.insert(key);
        } else {
            self.dirty_form_widgets.remove(&key);
        }
        self.recompute_dirty();
    }

    /// Delete an existing or newly designed form widget by session key.
    pub fn remove_form_widget(&mut self, session_key: u64) -> Option<FormWidget> {
        let removed = self.form_widgets.remove(&session_key)?;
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

    // ── Page Plan ─────────────────────────────────────────────────────────

    /// Access the active page organization plan, initializing identity plan if needed.
    pub fn page_plan_mut(&mut self, total_pages: usize) -> &mut PagePlan {
        self.page_plan
            .get_or_insert_with(|| PagePlan::identity(total_pages))
    }

    /// Current page organization plan, if initialized.
    #[must_use]
    pub fn page_plan(&self) -> Option<&PagePlan> {
        self.page_plan.as_ref()
    }

    /// Notify the overlay after mutating `page_plan` directly inside a command.
    pub fn mark_plan_changed(&mut self) {
        self.recompute_dirty();
    }

    pub(crate) fn bump_dirty(&mut self) {
        self.revision = self.revision.next();
        self.dirty = true;
    }

    pub(crate) fn recompute_dirty(&mut self) {
        self.revision = self.revision.next();
        let plan_dirty = self
            .page_plan
            .as_ref()
            .is_some_and(|p| p.save_kind() != PlanSaveKind::Unchanged);
        self.dirty = !self.ocr_pages.is_empty()
            || !self.modified_annot_ids.is_empty()
            || !self.deleted_pdf_annots.is_empty()
            || !self.dirty_form_widgets.is_empty()
            || !self.deleted_form_widgets.is_empty()
            || !self.dirty_text_blocks.is_empty()
            || !self.dirty_editable_images.is_empty()
            || plan_dirty;
    }
}
