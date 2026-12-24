//! Pure domain models for multi-document PDF comparison (semantic text diff,
//! smart page alignment, pixel visual diff heatmaps, and metadata diff).

use crate::coords::PageRect;
use crate::limits::ResourceLimits;
use crate::page::PageIndex;
use serde::{Deserialize, Serialize};

/// Strategy for pairing pages between Document A (base) and Document B (target).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PageAlignMode {
    /// Content-fingerprint LCS alignment that detects inserted, deleted, and shifted pages.
    #[default]
    SmartContent,
    /// Strict 1:1 positional pairing (`Page 1 <-> Page 1`, `Page 2 <-> Page 2`, ...).
    Positional,
}

/// Configuration options for comparing two or more PDF documents.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffOptions {
    /// Page pairing algorithm (`SmartContent` or `Positional`).
    pub align_mode: PageAlignMode,
    /// Collapse whitespace differences when comparing text tokens.
    pub ignore_whitespace: bool,
    /// Perform case-insensitive text comparison.
    pub ignore_case: bool,
    /// Enable pixel-level visual diff and diff-region clustering.
    pub visual_diff: bool,
    /// DPI used for visual diff rasterization (default `120.0`).
    pub visual_dpi: f32,
    /// Per-channel RGB delta threshold (`0..=255`, default `18`) to ignore subpixel AA jitter.
    pub pixel_threshold: u8,
    /// Run offline OCR fallback on scanned pages with empty native text layers.
    pub auto_ocr: bool,
    /// Safety budgets applied during rasterization and parsing.
    #[serde(skip)]
    pub limits: ResourceLimits,
}

impl Default for DiffOptions {
    fn default() -> Self {
        Self {
            align_mode: PageAlignMode::SmartContent,
            ignore_whitespace: true,
            ignore_case: false,
            visual_diff: true,
            visual_dpi: 120.0,
            pixel_threshold: 18,
            auto_ocr: false,
            limits: ResourceLimits::default(),
        }
    }
}

/// High-level change classification for a paired page entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PageDiffStatus {
    /// Pages match in both text and visual appearance (within threshold).
    Identical,
    /// Page exists in both documents with text and/or visual modifications.
    Modified,
    /// Page exists only in Document B (inserted page).
    AddedInB,
    /// Page exists only in Document A (deleted page).
    RemovedFromA,
}

/// Atomic diff edit operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextDiffOp {
    /// Unchanged token or run.
    Equal,
    /// Present in Document A only.
    Delete,
    /// Present in Document B only.
    Insert,
}

/// Fine-grained text diff span carrying bounding rectangles on Document A and/or B.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextDiffSpan {
    /// Edit operation (`Equal`, `Delete`, `Insert`).
    pub op: TextDiffOp,
    /// Text content of this span.
    pub text: String,
    /// Display-space bounding boxes on Document A (for `Delete` / `Equal`).
    pub rects_a: Vec<PageRect>,
    /// Display-space bounding boxes on Document B (for `Insert` / `Equal`).
    pub rects_b: Vec<PageRect>,
}

/// Grouped semantic text diff hunk suitable for UI change lists and highlighted overlays.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextDiffHunk {
    /// Zero-based page index in Document A, if present.
    pub page_a: Option<PageIndex>,
    /// Zero-based page index in Document B, if present.
    pub page_b: Option<PageIndex>,
    /// Short preceding unchanged context snippet for orientation.
    pub context_before: String,
    /// Deleted words from Document A (empty for pure insertions).
    pub deleted_text: String,
    /// Inserted words in Document B (empty for pure deletions).
    pub inserted_text: String,
    /// Exact display-space highlight rectangles on Document A.
    pub rects_a: Vec<PageRect>,
    /// Exact display-space highlight rectangles on Document B.
    pub rects_b: Vec<PageRect>,
}

/// Clustered bounding box of visually changed pixels in display `PageRect` coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VisualDiffRegion {
    /// Bounding box in display-space PDF points (top-left origin).
    pub rect: PageRect,
    /// Count of changed pixels within this cluster.
    pub changed_pixels: u64,
    /// Mean normalized perceptual RGB delta (`0.0..=1.0`) inside this cluster.
    pub mean_delta: f32,
}

/// Single document-level metadata, structural, form, or security difference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetadataDiffEntry {
    /// Field name (e.g. `"Title"`, `"Pages"`, `"Encryption"`, `"Form: Total"`).
    pub field: String,
    /// Value in Document A.
    pub value_a: String,
    /// Value in Document B.
    pub value_b: String,
}

/// Complete comparison outcome for one aligned page slot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PageDiff {
    /// Zero-based slot index in the aligned diff timeline.
    pub pair_index: usize,
    /// Page index in Document A (none if added in B).
    pub page_a: Option<PageIndex>,
    /// Page index in Document B (none if removed from A).
    pub page_b: Option<PageIndex>,
    /// Overall status of this page pair.
    pub status: PageDiffStatus,
    /// Grouped semantic word/line text hunks.
    pub text_hunks: Vec<TextDiffHunk>,
    /// Clustered visual difference boxes (when visual diff is enabled).
    pub visual_regions: Vec<VisualDiffRegion>,
    /// Visual pixel similarity percentage (`0.0..=100.0`).
    pub visual_similarity: Option<f32>,
    /// Fraction of pixels exceeding `pixel_threshold` (`0.0..=1.0`).
    pub changed_pixel_ratio: Option<f32>,
}

/// Aggregate KPI metrics for a pairwise document diff.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiffSummary {
    /// Total aligned page slots.
    pub total_pairs: usize,
    /// Number of identical paired pages.
    pub identical_pages: usize,
    /// Number of modified paired pages.
    pub modified_pages: usize,
    /// Number of pages present only in Document B.
    pub added_pages: usize,
    /// Number of pages present only in Document A.
    pub removed_pages: usize,
    /// Total semantic text hunks across all pages.
    pub total_text_hunks: usize,
    /// Total clustered visual change regions across all pages.
    pub total_visual_regions: usize,
    /// Number of metadata/structure/form/security differences.
    pub metadata_changes: usize,
    /// Mean visual similarity (`0.0..=100.0`) across paired pages, if visual diff ran.
    pub overall_visual_similarity: Option<f32>,
    /// True if any text, visual, page-count, or metadata difference exists.
    pub has_differences: bool,
}

/// Complete pairwise PDF diff report (`Document A` vs `Document B`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiffReport {
    /// Display name or file path of Document A (base).
    pub doc_a_label: String,
    /// Display name or file path of Document B (revised/target).
    pub doc_b_label: String,
    /// Total page count of Document A.
    pub doc_a_pages: usize,
    /// Total page count of Document B.
    pub doc_b_pages: usize,
    /// Alignment mode used to build this report.
    pub align_mode: PageAlignMode,
    /// Metadata, outline, AcroForm, annotation, encryption, and signature differences.
    pub metadata_diffs: Vec<MetadataDiffEntry>,
    /// Ordered aligned page diffs.
    pub pages: Vec<PageDiff>,
    /// Aggregate summary statistics.
    pub summary: DiffSummary,
}

/// Multi-document comparison report (`Base PDF` against `N` revision PDFs).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MultiDocDiffReport {
    /// Display name or path of the baseline PDF.
    pub base_label: String,
    /// Pairwise comparison report for each target revision against the base.
    pub comparisons: Vec<DiffReport>,
}
