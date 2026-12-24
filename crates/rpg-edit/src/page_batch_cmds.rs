//! Atomic multi-page Page Organizer commands: block move/reorder, duplication,
//! and batch CropBox updates (each reversible in a single `Ctrl+Z`).

use crate::history::EditCommand;
use crate::overlay::DocumentOverlay;
use rpg_model::{PagePlanEntry, PdfRect};
use std::ops::Range;

/// Compute the contiguous final index range occupied by `indices` after moving them to `drop_target`.
#[must_use]
pub fn compute_moved_page_range(
    orig_len: usize,
    indices: &[usize],
    drop_target: usize,
) -> Range<usize> {
    let mut valid: Vec<usize> = indices.iter().copied().filter(|&i| i < orig_len).collect();
    valid.sort_unstable();
    valid.dedup();
    if valid.is_empty() || valid.len() >= orig_len {
        return 0..valid.len();
    }
    let remaining_len = orig_len - valid.len();
    let target = drop_target.min(orig_len.saturating_sub(1));
    let first = valid[0];
    let last = valid[valid.len() - 1];
    let insert_pos = if target <= first {
        target.min(remaining_len)
    } else if target >= last {
        (target + 1).saturating_sub(valid.len()).min(remaining_len)
    } else {
        let before = valid.iter().filter(|&&i| i < target).count();
        target.saturating_sub(before).min(remaining_len)
    };
    insert_pos..(insert_pos + valid.len())
}

/// Compute the newly inserted duplicate range for `indices` (placed right after the last selected page).
#[must_use]
pub fn compute_duplicate_page_range(orig_len: usize, indices: &[usize]) -> Range<usize> {
    let mut valid: Vec<usize> = indices.iter().copied().filter(|&i| i < orig_len).collect();
    valid.sort_unstable();
    valid.dedup();
    if valid.is_empty() {
        return 0..0;
    }
    let insert_at = (valid[valid.len() - 1] + 1).min(orig_len);
    insert_at..(insert_at + valid.len())
}

/// Atomic multi-page drag/reorder command moving all selected indices together as one
/// contiguous block while preserving their relative order.
pub struct MovePagesCmd {
    indices: Vec<usize>,
    drop_target: usize,
    total_pages: usize,
    prev_entries: Option<Vec<PagePlanEntry>>,
    label: String,
}

impl MovePagesCmd {
    /// Create a reversible multi-page block move command.
    #[must_use]
    pub fn new(mut indices: Vec<usize>, drop_target: usize, total_pages: usize) -> Self {
        indices.sort_unstable();
        indices.dedup();
        let label = format!("Move {} page(s)", indices.len());
        Self {
            indices,
            drop_target,
            total_pages,
            prev_entries: None,
            label,
        }
    }
}

impl EditCommand for MovePagesCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, overlay: &mut DocumentOverlay) {
        let plan = overlay.page_plan_mut(self.total_pages);
        let orig_len = plan.len();
        let valid: Vec<usize> = self
            .indices
            .iter()
            .copied()
            .filter(|&i| i < orig_len)
            .collect();
        if valid.is_empty() || valid.len() >= orig_len {
            return;
        }
        let range = compute_moved_page_range(orig_len, &valid, self.drop_target);
        self.prev_entries = Some(plan.entries().to_vec());

        let mut moved = Vec::with_capacity(valid.len());
        let mut remaining = Vec::with_capacity(orig_len - valid.len());
        let mut cursor = 0usize;
        for (i, entry) in plan.entries().iter().cloned().enumerate() {
            if valid.get(cursor) == Some(&i) {
                moved.push(entry);
                cursor += 1;
            } else {
                remaining.push(entry);
            }
        }
        remaining.splice(range.start..range.start, moved);
        *plan.entries_mut() = remaining;
        overlay.mark_plan_changed();
    }

    fn undo(&mut self, overlay: &mut DocumentOverlay) {
        if let Some(prev) = self.prev_entries.take() {
            *overlay.page_plan_mut(self.total_pages).entries_mut() = prev;
            overlay.mark_plan_changed();
        }
    }
}

/// Atomic multi-page duplication command inserting copies immediately after the last selected page.
pub struct DuplicatePagesCmd {
    indices: Vec<usize>,
    total_pages: usize,
    prev_entries: Option<Vec<PagePlanEntry>>,
    label: String,
}

impl DuplicatePagesCmd {
    /// Create a reversible multi-page duplication command.
    #[must_use]
    pub fn new(mut indices: Vec<usize>, total_pages: usize) -> Self {
        indices.sort_unstable();
        indices.dedup();
        let label = format!("Duplicate {} page(s)", indices.len());
        Self {
            indices,
            total_pages,
            prev_entries: None,
            label,
        }
    }
}

impl EditCommand for DuplicatePagesCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, overlay: &mut DocumentOverlay) {
        let plan = overlay.page_plan_mut(self.total_pages);
        let orig_len = plan.len();
        let valid: Vec<usize> = self
            .indices
            .iter()
            .copied()
            .filter(|&i| i < orig_len)
            .collect();
        if valid.is_empty() {
            return;
        }
        let range = compute_duplicate_page_range(orig_len, &valid);
        self.prev_entries = Some(plan.entries().to_vec());
        let clones: Vec<PagePlanEntry> = valid
            .iter()
            .filter_map(|&i| plan.entries().get(i).cloned())
            .collect();
        plan.entries_mut().splice(range.start..range.start, clones);
        overlay.mark_plan_changed();
    }

    fn undo(&mut self, overlay: &mut DocumentOverlay) {
        if let Some(prev) = self.prev_entries.take() {
            *overlay.page_plan_mut(self.total_pages).entries_mut() = prev;
            overlay.mark_plan_changed();
        }
    }
}

/// Atomic batch CropBox command updating or clearing crops across multiple selected pages at once.
pub struct CropPagesCmd {
    updates: Vec<(usize, Option<PdfRect>)>,
    total_pages: usize,
    prev_entries: Option<Vec<PagePlanEntry>>,
    label: String,
}

impl CropPagesCmd {
    /// Create a reversible multi-page crop command (`None` clears CropBox override).
    #[must_use]
    pub fn new(updates: Vec<(usize, Option<PdfRect>)>, total_pages: usize) -> Self {
        let label = format!("Crop {} page(s)", updates.len());
        Self {
            updates,
            total_pages,
            prev_entries: None,
            label,
        }
    }
}

impl EditCommand for CropPagesCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, overlay: &mut DocumentOverlay) {
        let plan = overlay.page_plan_mut(self.total_pages);
        self.prev_entries = Some(plan.entries().to_vec());
        for &(pos, crop) in &self.updates {
            plan.set_crop_at(pos, crop);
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
