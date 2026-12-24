//! Reversible command implementations for OCR, annotations, AcroForms, and page organization.

use crate::history::EditCommand;
use crate::overlay::DocumentOverlay;
use rpg_model::{
    AnnotId, Annotation, FormWidget, OcrPageResult, PageIndex, PagePlanEntry, PdfRect,
};

/// Command attaching an offline OCR text layer to a page.
pub struct AttachOcrPageCmd {
    page: PageIndex,
    next: Option<OcrPageResult>,
    prev: Option<OcrPageResult>,
    label: String,
}

impl AttachOcrPageCmd {
    /// Construct a reversible OCR attachment command for `result.page`.
    #[must_use]
    pub fn new(result: OcrPageResult) -> Self {
        let page = result.page;
        let label = format!("Attach OCR layer (page {})", page.to_number());
        Self {
            page,
            next: Some(result),
            prev: None,
            label,
        }
    }
}

impl EditCommand for AttachOcrPageCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, overlay: &mut DocumentOverlay) {
        if let Some(res) = self.next.clone() {
            self.prev = overlay.set_ocr_page(res);
        }
    }

    fn undo(&mut self, overlay: &mut DocumentOverlay) {
        if let Some(prev) = self.prev.take() {
            overlay.set_ocr_page(prev);
        } else {
            overlay.remove_ocr_page(self.page);
        }
    }
}

/// Command adding a new annotation.
pub struct AddAnnotationCmd {
    annot: Annotation,
    label: String,
}

impl AddAnnotationCmd {
    /// Create a reversible add-annotation command.
    #[must_use]
    pub fn new(annot: Annotation) -> Self {
        let label = format!("Add {} (P.{})", annot.kind_name(), annot.page.to_number());
        Self { annot, label }
    }
}

impl EditCommand for AddAnnotationCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, overlay: &mut DocumentOverlay) {
        overlay.upsert_annotation(self.annot.clone());
    }

    fn undo(&mut self, overlay: &mut DocumentOverlay) {
        overlay.remove_annotation(self.annot.id);
    }
}

/// Command modifying an existing annotation's body, color, or geometry.
pub struct UpdateAnnotationCmd {
    next: Annotation,
    prev: Option<(Annotation, bool)>,
    label: String,
}

impl UpdateAnnotationCmd {
    /// Create a reversible annotation update command.
    #[must_use]
    pub fn new(next: Annotation) -> Self {
        let label = format!("Edit {} (P.{})", next.kind_name(), next.page.to_number());
        Self {
            next,
            prev: None,
            label,
        }
    }
}

impl EditCommand for UpdateAnnotationCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, overlay: &mut DocumentOverlay) {
        let was_mod = overlay.is_annot_modified(self.next.id);
        self.prev = overlay
            .upsert_annotation(self.next.clone())
            .map(|old| (old, was_mod));
    }

    fn undo(&mut self, overlay: &mut DocumentOverlay) {
        if let Some((prev, was_mod)) = self.prev.clone() {
            overlay.restore_annotation(prev, was_mod);
        } else {
            overlay.remove_annotation(self.next.id);
        }
    }
}

/// Command deleting an annotation.
pub struct DeleteAnnotationCmd {
    id: AnnotId,
    removed: Option<(Annotation, bool)>,
    label: String,
}

impl DeleteAnnotationCmd {
    /// Create a reversible delete-annotation command.
    #[must_use]
    pub fn new(id: AnnotId) -> Self {
        Self {
            id,
            removed: None,
            label: "Delete annotation".to_owned(),
        }
    }
}

impl EditCommand for DeleteAnnotationCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, overlay: &mut DocumentOverlay) {
        let was_mod = overlay.is_annot_modified(self.id);
        self.removed = overlay.remove_annotation(self.id).map(|a| (a, was_mod));
    }

    fn undo(&mut self, overlay: &mut DocumentOverlay) {
        if let Some((a, was_mod)) = self.removed.clone() {
            overlay.restore_annotation(a, was_mod);
        }
    }
}

/// Command updating an interactive AcroForm widget value.
pub struct SetFormFieldCmd {
    next: FormWidget,
    prev: Option<(FormWidget, bool)>,
    label: String,
}

impl SetFormFieldCmd {
    /// Create a reversible form field update command.
    #[must_use]
    pub fn new(next: FormWidget) -> Self {
        let label = format!("Update form field `{}`", next.field_id.0);
        Self {
            next,
            prev: None,
            label,
        }
    }
}

impl EditCommand for SetFormFieldCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, overlay: &mut DocumentOverlay) {
        let was_dirty = overlay.is_form_widget_dirty(self.next.session_key());
        self.prev = overlay
            .set_form_widget(self.next.clone())
            .map(|old| (old, was_dirty));
    }

    fn undo(&mut self, overlay: &mut DocumentOverlay) {
        if let Some((prev, was_dirty)) = self.prev.clone() {
            overlay.restore_form_widget(prev, was_dirty);
        }
    }

    fn coalesce_with(&mut self, next: &dyn EditCommand) -> bool {
        if let Some(other) = next.as_any().downcast_ref::<Self>()
            && other.next.session_key() == self.next.session_key()
        {
            self.next = other.next.clone();
            return true;
        }
        false
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// Command updating multiple related AcroForm widgets (e.g. a radio button group) as one undo step.
pub struct SetFormBatchCmd {
    next: Vec<FormWidget>,
    prev: Vec<(FormWidget, bool)>,
    label: String,
}

impl SetFormBatchCmd {
    /// Create a single undoable command covering `widgets`.
    #[must_use]
    pub fn new(widgets: Vec<FormWidget>) -> Self {
        let name = widgets
            .first()
            .map_or("form group", |w| w.field_id.0.as_str());
        let label = format!("Update form field `{name}`");
        Self {
            next: widgets,
            prev: Vec::new(),
            label,
        }
    }
}

impl EditCommand for SetFormBatchCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, overlay: &mut DocumentOverlay) {
        self.prev.clear();
        for w in &self.next {
            let was_dirty = overlay.is_form_widget_dirty(w.session_key());
            if let Some(old) = overlay.set_form_widget(w.clone()) {
                self.prev.push((old, was_dirty));
            }
        }
    }

    fn undo(&mut self, overlay: &mut DocumentOverlay) {
        for (old, was_dirty) in self.prev.iter().rev() {
            overlay.restore_form_widget(old.clone(), *was_dirty);
        }
    }
}

/// Command rotating a page by `delta_deg` (`90`, `-90`, or `180`).
pub struct RotatePageCmd {
    pos: usize,
    total_pages: usize,
    delta_deg: i32,
    label: String,
}

impl RotatePageCmd {
    /// Create a reversible page rotation command.
    #[must_use]
    pub fn new(pos: usize, total_pages: usize, delta_deg: i32) -> Self {
        let label = format!("Rotate page {} by {delta_deg}°", pos + 1);
        Self {
            pos,
            total_pages,
            delta_deg,
            label,
        }
    }
}

impl EditCommand for RotatePageCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, overlay: &mut DocumentOverlay) {
        overlay
            .page_plan_mut(self.total_pages)
            .rotate_at(self.pos, self.delta_deg);
        overlay.mark_plan_changed();
    }

    fn undo(&mut self, overlay: &mut DocumentOverlay) {
        overlay
            .page_plan_mut(self.total_pages)
            .rotate_at(self.pos, -self.delta_deg);
        overlay.mark_plan_changed();
    }
}

/// Command setting or clearing a page's CropBox override.
pub struct CropPageCmd {
    pos: usize,
    total_pages: usize,
    next: Option<PdfRect>,
    prev: Option<PdfRect>,
    label: String,
}

impl CropPageCmd {
    /// Create a reversible page crop command.
    #[must_use]
    pub fn new(pos: usize, total_pages: usize, next: Option<PdfRect>) -> Self {
        let label = format!("Crop page {}", pos + 1);
        Self {
            pos,
            total_pages,
            next,
            prev: None,
            label,
        }
    }
}

impl EditCommand for CropPageCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, overlay: &mut DocumentOverlay) {
        let plan = overlay.page_plan_mut(self.total_pages);
        if let Some(
            PagePlanEntry::Source { crop_override, .. }
            | PagePlanEntry::ExternalPdfPage { crop_override, .. },
        ) = plan.entries().get(self.pos)
        {
            self.prev = *crop_override;
        }
        plan.set_crop_at(self.pos, self.next);
        overlay.mark_plan_changed();
    }

    fn undo(&mut self, overlay: &mut DocumentOverlay) {
        overlay
            .page_plan_mut(self.total_pages)
            .set_crop_at(self.pos, self.prev);
        overlay.mark_plan_changed();
    }
}

/// Command moving a page in the organizer from `from` to `to`.
pub struct MovePageCmd {
    from: usize,
    to: usize,
    total_pages: usize,
    label: String,
}

impl MovePageCmd {
    /// Create a reversible page reorder command.
    #[must_use]
    pub fn new(from: usize, to: usize, total_pages: usize) -> Self {
        let label = format!("Move page {} -> {}", from + 1, to + 1);
        Self {
            from,
            to,
            total_pages,
            label,
        }
    }
}

impl EditCommand for MovePageCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, overlay: &mut DocumentOverlay) {
        overlay
            .page_plan_mut(self.total_pages)
            .move_page(self.from, self.to);
        overlay.mark_plan_changed();
    }

    fn undo(&mut self, overlay: &mut DocumentOverlay) {
        overlay
            .page_plan_mut(self.total_pages)
            .move_page(self.to, self.from);
        overlay.mark_plan_changed();
    }
}

/// Command deleting a page at `pos` (preserving at least one page).
pub struct DeletePageCmd {
    pos: usize,
    total_pages: usize,
    removed: Option<PagePlanEntry>,
    label: String,
}

impl DeletePageCmd {
    /// Create a reversible page deletion command.
    #[must_use]
    pub fn new(pos: usize, total_pages: usize) -> Self {
        let label = format!("Delete page {}", pos + 1);
        Self {
            pos,
            total_pages,
            removed: None,
            label,
        }
    }
}

impl EditCommand for DeletePageCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, overlay: &mut DocumentOverlay) {
        self.removed = overlay.page_plan_mut(self.total_pages).delete_at(self.pos);
        overlay.mark_plan_changed();
    }

    fn undo(&mut self, overlay: &mut DocumentOverlay) {
        if let Some(entry) = self.removed.take() {
            let plan = overlay.page_plan_mut(self.total_pages);
            let at = self.pos.min(plan.len());
            plan.entries_mut().insert(at, entry);
            overlay.mark_plan_changed();
        }
    }
}

/// Command inserting a blank page at `pos`.
pub struct InsertBlankPageCmd {
    pos: usize,
    total_pages: usize,
    width_pt: f32,
    height_pt: f32,
    label: String,
}

impl InsertBlankPageCmd {
    /// Create a reversible blank-page insertion command.
    #[must_use]
    pub fn new(pos: usize, total_pages: usize, width_pt: f32, height_pt: f32) -> Self {
        let label = format!("Insert blank page at {}", pos + 1);
        Self {
            pos,
            total_pages,
            width_pt,
            height_pt,
            label,
        }
    }
}

impl EditCommand for InsertBlankPageCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, overlay: &mut DocumentOverlay) {
        overlay.page_plan_mut(self.total_pages).insert_blank(
            self.pos,
            self.width_pt,
            self.height_pt,
        );
        overlay.mark_plan_changed();
    }

    fn undo(&mut self, overlay: &mut DocumentOverlay) {
        let _ = overlay.page_plan_mut(self.total_pages).delete_at(self.pos);
        overlay.mark_plan_changed();
    }
}
