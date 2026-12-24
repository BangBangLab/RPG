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
use std::collections::{BTreeMap, BTreeSet, VecDeque};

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
    next_annot_load_page: usize,
    loaded_annot_pages: BTreeSet<PageIndex>,
    pub(crate) inspected_edit_pages: BTreeSet<PageIndex>,
    pub(crate) clean_inspected_order: VecDeque<PageIndex>,
    pub(crate) page_text_index: BTreeMap<PageIndex, BTreeSet<ContentEditId>>,
    pub(crate) page_image_index: BTreeMap<PageIndex, BTreeSet<ContentEditId>>,
    pub(crate) ocr_pages: BTreeMap<PageIndex, OcrPageResult>,
    pub(crate) annotations: BTreeMap<AnnotId, Annotation>,
    pub(crate) page_annot_index: BTreeMap<PageIndex, BTreeSet<AnnotId>>,
    pub(crate) dirty_native_annot_pages: BTreeMap<PageIndex, BTreeSet<AnnotId>>,
    pub(crate) modified_annot_ids: BTreeSet<AnnotId>,
    pub(crate) deleted_pdf_annots: BTreeSet<(PageIndex, u32)>,
    pub(crate) form_widgets: BTreeMap<u64, FormWidget>,
    pub(crate) page_form_index: BTreeMap<PageIndex, BTreeSet<u64>>,
    pub(crate) dirty_native_form_pages: BTreeMap<PageIndex, BTreeSet<u64>>,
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

    /// Initialize overlay with identity page plan and pre-extracted AcroForm widgets
    /// (allowing background workers to avoid UI-thread full-document `/AcroForm` scans).
    #[must_use]
    pub fn from_document_with_forms(doc: &PdfDocument, widgets: Vec<FormWidget>) -> Self {
        let mut overlay = Self::new();
        overlay.page_plan = Some(PagePlan::identity(doc.page_count()));
        for w in widgets {
            let key = w.session_key();
            let page = w.page;
            overlay
                .orig_widget_keys
                .insert(key, OrigWidgetKey::from_widget(&w));
            overlay.form_widgets.insert(key, w);
            overlay.page_form_index.entry(page).or_default().insert(key);
        }
        if doc.page_count() > 0 {
            overlay.ensure_page_annotations(doc, PageIndex(0));
        }
        overlay
    }

    /// Initialize overlay with identity page plan and AcroForm widget preload.
    #[must_use]
    pub fn from_document(doc: &PdfDocument) -> Self {
        Self::from_document_with_forms(doc, doc.form_widgets())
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
                let id = a.id;
                let apage = a.page;
                self.annotations.entry(id).or_insert(a);
                self.page_annot_index.entry(apage).or_default().insert(id);
            }
        }
    }

    /// Number of pages whose native annotations have been lazily loaded into the overlay.
    #[must_use]
    pub fn loaded_annot_page_count(&self) -> usize {
        self.loaded_annot_pages.len()
    }

    /// Progressively load up to `max_pages` unvisited pages' existing annotations.
    pub fn ensure_annotations_batch(&mut self, doc: &PdfDocument, max_pages: usize) -> bool {
        let total = doc.page_count();
        if self.loaded_annot_pages.len() >= total {
            return true;
        }
        let mut loaded_now = 0usize;
        while self.next_annot_load_page < total && loaded_now < max_pages {
            let p = PageIndex(self.next_annot_load_page as u32);
            self.next_annot_load_page += 1;
            if !self.loaded_annot_pages.contains(&p) {
                self.ensure_page_annotations(doc, p);
                loaded_now += 1;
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
            self.remove_all_redactions();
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

    /// Whether there are uncommitted changes OTHER than pending redaction markers,
    /// so applying permanent redactions can commit those edits first instead of dropping them.
    #[must_use]
    pub fn has_non_redaction_edits(&self) -> bool {
        let plan_dirty = self
            .page_plan
            .as_ref()
            .is_some_and(|p| p.save_kind() != PlanSaveKind::Unchanged);
        let non_redact_annot = self
            .modified_annot_ids
            .iter()
            .any(|id| self.annotations.get(id).is_some_and(|a| !a.is_redaction()));
        !self.ocr_pages.is_empty()
            || non_redact_annot
            || !self.deleted_pdf_annots.is_empty()
            || !self.dirty_form_widgets.is_empty()
            || !self.deleted_form_widgets.is_empty()
            || !self.dirty_text_blocks.is_empty()
            || !self.dirty_editable_images.is_empty()
            || plan_dirty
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
