//! Reversible `EditCommand` implementations for external PDF page insertion,
//! in-place page replacement, image-page insertion, and multi-page deletion.

use crate::history::EditCommand;
use crate::overlay::DocumentOverlay;
use rpg_model::PagePlanEntry;
use std::sync::Arc;

/// Command inserting one or more external PDF pages at exact position `pos`.
pub struct InsertExternalPagesCmd {
    pos: usize,
    total_pages: usize,
    entries: Vec<PagePlanEntry>,
    inserted_at: usize,
    label: String,
}

impl InsertExternalPagesCmd {
    /// Create a reversible external-PDF page insertion command.
    #[must_use]
    pub fn new(pos: usize, total_pages: usize, entries: Vec<PagePlanEntry>) -> Self {
        let label = format!("Insert {} external page(s) at {}", entries.len(), pos + 1);
        Self {
            pos,
            total_pages,
            entries,
            inserted_at: pos,
            label,
        }
    }
}

impl EditCommand for InsertExternalPagesCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, overlay: &mut DocumentOverlay) {
        let plan = overlay.page_plan_mut(self.total_pages);
        self.inserted_at = self.pos.min(plan.len());
        plan.insert_external_pages(self.inserted_at, self.entries.clone());
        overlay.mark_plan_changed();
    }

    fn undo(&mut self, overlay: &mut DocumentOverlay) {
        let plan = overlay.page_plan_mut(self.total_pages);
        let end = (self.inserted_at + self.entries.len()).min(plan.len());
        if self.inserted_at < end && plan.len() > (end - self.inserted_at) {
            plan.entries_mut().drain(self.inserted_at..end);
            overlay.mark_plan_changed();
        }
    }
}

/// Command replacing selected page indices with pages from an external PDF (or images).
pub struct ReplacePagesCmd {
    targets: Vec<usize>,
    total_pages: usize,
    replacement: Vec<PagePlanEntry>,
    prev_entries: Option<Vec<PagePlanEntry>>,
    label: String,
}

impl ReplacePagesCmd {
    /// Create a reversible page replacement command.
    #[must_use]
    pub fn new(targets: Vec<usize>, total_pages: usize, replacement: Vec<PagePlanEntry>) -> Self {
        let label = format!(
            "Replace {} page(s) with {} page(s)",
            targets.len(),
            replacement.len()
        );
        Self {
            targets,
            total_pages,
            replacement,
            prev_entries: None,
            label,
        }
    }
}

impl EditCommand for ReplacePagesCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, overlay: &mut DocumentOverlay) {
        let plan = overlay.page_plan_mut(self.total_pages);
        self.prev_entries = Some(plan.entries().to_vec());
        if plan.replace_pages(&self.targets, self.replacement.clone()) {
            overlay.mark_plan_changed();
        }
    }

    fn undo(&mut self, overlay: &mut DocumentOverlay) {
        if let Some(prev) = self.prev_entries.take() {
            let plan = overlay.page_plan_mut(self.total_pages);
            *plan.entries_mut() = prev;
            overlay.mark_plan_changed();
        }
    }
}

/// Command inserting a raster image as a full page at `pos`.
pub struct InsertImagePageCmd {
    pos: usize,
    total_pages: usize,
    width_pt: f32,
    height_pt: f32,
    bytes: Arc<[u8]>,
    inserted_at: usize,
    label: String,
}

impl InsertImagePageCmd {
    /// Create a reversible image-page insertion command.
    #[must_use]
    pub fn new(
        pos: usize,
        total_pages: usize,
        width_pt: f32,
        height_pt: f32,
        bytes: Arc<[u8]>,
    ) -> Self {
        let label = format!("Insert image page at {}", pos + 1);
        Self {
            pos,
            total_pages,
            width_pt,
            height_pt,
            bytes,
            inserted_at: pos,
            label,
        }
    }
}

impl EditCommand for InsertImagePageCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, overlay: &mut DocumentOverlay) {
        let plan = overlay.page_plan_mut(self.total_pages);
        self.inserted_at = self.pos.min(plan.len());
        plan.insert_image(
            self.inserted_at,
            self.width_pt,
            self.height_pt,
            Arc::clone(&self.bytes),
        );
        overlay.mark_plan_changed();
    }

    fn undo(&mut self, overlay: &mut DocumentOverlay) {
        let _ = overlay
            .page_plan_mut(self.total_pages)
            .delete_at(self.inserted_at);
        overlay.mark_plan_changed();
    }
}

/// Atomic multi-page deletion command (undoes all deleted pages in one Ctrl+Z).
pub struct DeletePagesCmd {
    indices: Vec<usize>,
    total_pages: usize,
    prev_entries: Option<Vec<PagePlanEntry>>,
    label: String,
}

impl DeletePagesCmd {
    /// Create an atomic multi-page deletion command (preserving at least 1 page).
    #[must_use]
    pub fn new(mut indices: Vec<usize>, total_pages: usize) -> Self {
        indices.sort_unstable();
        indices.dedup();
        let label = format!("Delete {} page(s)", indices.len());
        Self {
            indices,
            total_pages,
            prev_entries: None,
            label,
        }
    }
}

impl EditCommand for DeletePagesCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, overlay: &mut DocumentOverlay) {
        let plan = overlay.page_plan_mut(self.total_pages);
        self.prev_entries = Some(plan.entries().to_vec());
        for &idx in self.indices.iter().rev() {
            if plan.len() <= 1 {
                break;
            }
            let _ = plan.delete_at(idx);
        }
        overlay.mark_plan_changed();
    }

    fn undo(&mut self, overlay: &mut DocumentOverlay) {
        if let Some(prev) = self.prev_entries.take() {
            *overlay.page_plan_mut(self.total_pages).entries_mut() = prev;
            overlay.mark_plan_changed();
        }
    }
}

/// Atomic multi-page rotation command (undoes all rotated pages in one Ctrl+Z).
pub struct RotatePagesCmd {
    indices: Vec<usize>,
    total_pages: usize,
    delta_deg: i32,
    label: String,
}

impl RotatePagesCmd {
    /// Create an atomic multi-page rotation command.
    #[must_use]
    pub fn new(indices: Vec<usize>, total_pages: usize, delta_deg: i32) -> Self {
        let label = format!("Rotate {} page(s) by {delta_deg}°", indices.len());
        Self {
            indices,
            total_pages,
            delta_deg,
            label,
        }
    }
}

impl EditCommand for RotatePagesCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, overlay: &mut DocumentOverlay) {
        let plan = overlay.page_plan_mut(self.total_pages);
        for &idx in &self.indices {
            plan.rotate_at(idx, self.delta_deg);
        }
        overlay.mark_plan_changed();
    }

    fn undo(&mut self, overlay: &mut DocumentOverlay) {
        let plan = overlay.page_plan_mut(self.total_pages);
        for &idx in &self.indices {
            plan.rotate_at(idx, -self.delta_deg);
        }
        overlay.mark_plan_changed();
    }
}

/// Atomic batch image-page insertion command (undoes all inserted images in one Ctrl+Z).
pub struct InsertImagePagesCmd {
    pos: usize,
    total_pages: usize,
    pages: Vec<(f32, f32, Arc<[u8]>)>,
    prev_entries: Option<Vec<PagePlanEntry>>,
    label: String,
}

impl InsertImagePagesCmd {
    /// Create an atomic multi-image page insertion command.
    #[must_use]
    pub fn new(pos: usize, total_pages: usize, pages: Vec<(f32, f32, Arc<[u8]>)>) -> Self {
        let label = format!("Insert {} image page(s)", pages.len());
        Self {
            pos,
            total_pages,
            pages,
            prev_entries: None,
            label,
        }
    }
}

impl EditCommand for InsertImagePagesCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, overlay: &mut DocumentOverlay) {
        let plan = overlay.page_plan_mut(self.total_pages);
        self.prev_entries = Some(plan.entries().to_vec());
        for (at, (w, h, bytes)) in (self.pos.min(plan.len())..).zip(self.pages.iter()) {
            plan.insert_image(at, *w, *h, Arc::clone(bytes));
        }
        overlay.mark_plan_changed();
    }

    fn undo(&mut self, overlay: &mut DocumentOverlay) {
        if let Some(prev) = self.prev_entries.take() {
            *overlay.page_plan_mut(self.total_pages).entries_mut() = prev;
            overlay.mark_plan_changed();
        }
    }
}
