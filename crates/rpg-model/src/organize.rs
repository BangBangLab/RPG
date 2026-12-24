//! Page organization plan supporting reorder, delete, rotate, crop, and
//! blank/image page insertion while detecting when O(1) incremental save suffices.

use crate::coords::{PdfRect, Rotation};
use crate::page::PageIndex;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;

/// One logical page entry inside a [`PagePlan`].
#[derive(Debug, Clone, PartialEq)]
pub enum PagePlanEntry {
    /// Existing page taken from the opened PDF with optional incremental rotation/crop delta.
    Source {
        /// Original 0-based page index in the base document.
        source_page: PageIndex,
        /// Additional clockwise rotation delta (`0`, `90`, `180`, or `270`).
        extra_rotation: Rotation,
        /// Optional explicit CropBox override in unrotated PDF user space.
        crop_override: Option<PdfRect>,
    },
    /// Newly inserted blank white page.
    Blank {
        /// Page width in PDF points (e.g. `595.28` for A4).
        width_pt: f32,
        /// Page height in PDF points (e.g. `841.89` for A4).
        height_pt: f32,
    },
    /// Newly inserted single-image page (PNG or JPEG bytes decoded on save).
    InsertedImage {
        /// Target page width in PDF points.
        width_pt: f32,
        /// Target page height in PDF points.
        height_pt: f32,
        /// Encoded PNG/JPEG image bytes.
        image_bytes: Arc<[u8]>,
    },
    /// Page imported from an external PDF file at any exact position inside the document.
    ExternalPdfPage {
        /// Filesystem path to the external source PDF.
        source_path: PathBuf,
        /// Zero-based page index inside the external source PDF.
        source_page: PageIndex,
        /// Display width in PDF points (used for thumbnail layout prior to save).
        width_pt: f32,
        /// Display height in PDF points (used for thumbnail layout prior to save).
        height_pt: f32,
        /// Additional clockwise rotation delta (`0`, `90`, `180`, or `270`).
        extra_rotation: Rotation,
        /// Optional explicit CropBox override in unrotated PDF user space.
        crop_override: Option<PdfRect>,
    },
}

/// Summary of how a [`PagePlan`] relates to the original document structure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlanSaveKind {
    /// Plan matches original document with zero modifications.
    Unchanged,
    /// Only `/Rotate` or `/CropBox` changed — eligible for O(1) incremental save!
    IncrementalOnly,
    /// Pages were reordered, deleted, or inserted — requires structural rewrite.
    StructuralRewrite,
}

/// Ordered sequence of pages representing pending page-organizer edits.
#[derive(Debug, Clone, PartialEq)]
pub struct PagePlan {
    entries: Vec<PagePlanEntry>,
    original_count: usize,
}

impl PagePlan {
    /// Build an identity plan covering `0..page_count`.
    #[must_use]
    pub fn identity(page_count: usize) -> Self {
        let entries = (0..page_count)
            .map(|i| PagePlanEntry::Source {
                source_page: PageIndex(i as u32),
                extra_rotation: Rotation::Deg0,
                crop_override: None,
            })
            .collect();
        Self {
            entries,
            original_count: page_count,
        }
    }

    /// Build a custom page plan directly from explicit entries (always commits via structural rewrite).
    #[must_use]
    pub fn from_entries(entries: Vec<PagePlanEntry>) -> Self {
        Self {
            entries,
            original_count: 0,
        }
    }

    /// Current logical page entries.
    #[must_use]
    pub fn entries(&self) -> &[PagePlanEntry] {
        &self.entries
    }

    /// Mutable access to entries (used by reversible commands).
    pub fn entries_mut(&mut self) -> &mut Vec<PagePlanEntry> {
        &mut self.entries
    }

    /// Current logical page count.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the plan has zero pages.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Add `delta_deg` clockwise degrees (`90`, `-90`, `180`, `270`) to logical page `pos`.
    pub fn rotate_at(&mut self, pos: usize, delta_deg: i32) -> bool {
        match self.entries.get_mut(pos) {
            Some(
                PagePlanEntry::Source { extra_rotation, .. }
                | PagePlanEntry::ExternalPdfPage { extra_rotation, .. },
            ) => {
                let next = i32::from(extra_rotation.degrees()) + delta_deg;
                *extra_rotation = Rotation::from_pdf_degrees(next);
                true
            }
            _ => false,
        }
    }

    /// Override CropBox on logical page `pos`.
    pub fn set_crop_at(&mut self, pos: usize, crop: Option<PdfRect>) -> bool {
        match self.entries.get_mut(pos) {
            Some(
                PagePlanEntry::Source { crop_override, .. }
                | PagePlanEntry::ExternalPdfPage { crop_override, .. },
            ) => {
                *crop_override = crop;
                true
            }
            _ => false,
        }
    }

    /// Move page from `from` index to `to` index.
    pub fn move_page(&mut self, from: usize, to: usize) -> bool {
        if from >= self.entries.len() || to >= self.entries.len() || from == to {
            return false;
        }
        let item = self.entries.remove(from);
        self.entries.insert(to, item);
        true
    }

    /// Delete logical page at `pos`, preventing deleting the last remaining page.
    pub fn delete_at(&mut self, pos: usize) -> Option<PagePlanEntry> {
        if self.entries.len() <= 1 || pos >= self.entries.len() {
            return None;
        }
        Some(self.entries.remove(pos))
    }

    /// Insert a new blank page at `pos` (clamped to `0..=len`).
    pub fn insert_blank(&mut self, pos: usize, width_pt: f32, height_pt: f32) {
        let at = pos.min(self.entries.len());
        self.entries.insert(
            at,
            PagePlanEntry::Blank {
                width_pt: width_pt.max(72.0),
                height_pt: height_pt.max(72.0),
            },
        );
    }

    /// Insert an image page at `pos` (preserves caller's exact aspect ratio down to ISO 32000 3pt min).
    pub fn insert_image(&mut self, pos: usize, width_pt: f32, height_pt: f32, bytes: Arc<[u8]>) {
        let at = pos.min(self.entries.len());
        self.entries.insert(
            at,
            PagePlanEntry::InsertedImage {
                width_pt: if width_pt.is_finite() {
                    width_pt.max(3.0)
                } else {
                    595.28
                },
                height_pt: if height_pt.is_finite() {
                    height_pt.max(3.0)
                } else {
                    841.89
                },
                image_bytes: bytes,
            },
        );
    }

    /// Insert one or more external PDF pages starting at `pos` (clamped to `0..=len`).
    pub fn insert_external_pages(&mut self, pos: usize, pages: Vec<PagePlanEntry>) {
        let at = pos.min(self.entries.len());
        self.entries.splice(at..at, pages);
    }

    /// Replace the contiguous or non-contiguous sorted indices in `targets` with `replacement`.
    /// Removes all indices in `targets` and inserts `replacement` at the earliest removed slot.
    /// Returns `false` if `targets` is empty, out of bounds, or would leave zero pages.
    pub fn replace_pages(&mut self, targets: &[usize], replacement: Vec<PagePlanEntry>) -> bool {
        if targets.is_empty() || targets.iter().any(|&i| i >= self.entries.len()) {
            return false;
        }
        let mut sorted: Vec<usize> = targets.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        if self.entries.len() - sorted.len() + replacement.len() == 0 {
            return false;
        }
        let insert_at = sorted[0];
        for &idx in sorted.iter().rev() {
            self.entries.remove(idx);
        }
        self.entries.splice(insert_at..insert_at, replacement);
        true
    }

    /// Determine whether this plan can be saved via O(1) incremental update or needs rewrite.
    #[must_use]
    pub fn save_kind(&self) -> PlanSaveKind {
        if self.entries.len() != self.original_count {
            return PlanSaveKind::StructuralRewrite;
        }
        let mut any_delta = false;
        for (idx, entry) in self.entries.iter().enumerate() {
            match entry {
                PagePlanEntry::Source {
                    source_page,
                    extra_rotation,
                    crop_override,
                } => {
                    if source_page.as_usize() != idx {
                        return PlanSaveKind::StructuralRewrite;
                    }
                    if *extra_rotation != Rotation::Deg0 || crop_override.is_some() {
                        any_delta = true;
                    }
                }
                PagePlanEntry::Blank { .. }
                | PagePlanEntry::InsertedImage { .. }
                | PagePlanEntry::ExternalPdfPage { .. } => {
                    return PlanSaveKind::StructuralRewrite;
                }
            }
        }
        if any_delta {
            PlanSaveKind::IncrementalOnly
        } else {
            PlanSaveKind::Unchanged
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_plan_classifies_incremental_vs_structural_rewrite() {
        let mut plan = PagePlan::identity(3);
        assert_eq!(plan.save_kind(), PlanSaveKind::Unchanged);

        assert!(plan.rotate_at(1, 90));
        assert_eq!(plan.save_kind(), PlanSaveKind::IncrementalOnly);

        assert!(plan.move_page(0, 2));
        assert_eq!(plan.save_kind(), PlanSaveKind::StructuralRewrite);

        // Cannot delete down to zero pages.
        let mut tiny = PagePlan::identity(1);
        assert!(tiny.delete_at(0).is_none());
    }
}
