//! Document, page, outline, link, and page-range domain types.

use crate::coords::{PageRect, PageTransform, PdfRect, Rotation};
use crate::error::ModelError;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::num::NonZeroU32;

/// Unique runtime identifier for an open document/tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct DocumentId(pub u64);

/// Monotonically increasing revision counter incremented on every logical edit/overlay update.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub struct DocRevision(pub u64);

impl DocRevision {
    /// Return the next revision number.
    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

/// Zero-based internal page index.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub struct PageIndex(pub u32);

impl PageIndex {
    /// Convert to `usize` for slice indexing.
    #[must_use]
    pub const fn as_usize(self) -> usize {
        self.0 as usize
    }

    /// Convert to 1-based user-facing [`PageNumber`].
    #[must_use]
    pub fn to_number(self) -> PageNumber {
        // Adding 1 to u32::MAX saturates to u32::MAX, which is non-zero.
        let one_based = self.0.saturating_add(1).max(1);
        PageNumber(NonZeroU32::new(one_based).unwrap_or(NonZeroU32::MIN))
    }
}

impl fmt::Display for PageIndex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.to_number())
    }
}

/// One-based user-facing page number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PageNumber(pub NonZeroU32);

impl PageNumber {
    /// Construct from a 1-based `u32`, returning `None` for `0`.
    #[must_use]
    pub fn new(value: u32) -> Option<Self> {
        NonZeroU32::new(value).map(Self)
    }

    /// Convert to 0-based internal [`PageIndex`].
    #[must_use]
    pub const fn to_index(self) -> PageIndex {
        PageIndex(self.0.get() - 1)
    }

    /// Underlying 1-based integer value.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0.get()
    }
}

impl fmt::Display for PageNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Compact per-page geometry metadata kept in memory for virtualized scrolling.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PageMetrics {
    /// Zero-based page index.
    pub index: PageIndex,
    /// Uncropped MediaBox in PDF user space.
    pub media_box: PdfRect,
    /// Effective CropBox (intersected with MediaBox) in PDF user space.
    pub crop_box: PdfRect,
    /// Clockwise display rotation.
    pub rotation: Rotation,
    /// Display width in points after rotation.
    pub width_pt: f32,
    /// Display height in points after rotation.
    pub height_pt: f32,
}

impl PageMetrics {
    /// Build a [`PageTransform`] matching this page's effective CropBox and rotation.
    #[must_use]
    pub const fn transform(&self) -> PageTransform {
        PageTransform::new(self.crop_box, self.rotation)
    }
}

/// Top-level document metadata parsed lazily on open.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DocumentMetadata {
    /// Document title (`/Title`).
    pub title: Option<String>,
    /// Document author (`/Author`).
    pub author: Option<String>,
    /// Document subject (`/Subject`).
    pub subject: Option<String>,
    /// Document keywords (`/Keywords`).
    pub keywords: Option<String>,
    /// Creating application (`/Creator`).
    pub creator: Option<String>,
    /// PDF producer (`/Producer`).
    pub producer: Option<String>,
    /// PDF specification version string (e.g., `"1.7"`, `"2.0"`).
    pub pdf_version: String,
    /// Total page count.
    pub page_count: usize,
    /// Raw file size in bytes.
    pub file_size_bytes: u64,
    /// Whether the file had an `/Encrypt` dictionary.
    pub encrypted: bool,
}

/// Bookmark / Table of Contents tree node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutlineNode {
    /// Visible bookmark label.
    pub title: String,
    /// Target page index, if resolvable within this document.
    pub target_page: Option<PageIndex>,
    /// Optional target vertical offset in display page space (points from top).
    pub target_y: Option<f32>,
    /// Nested child bookmarks.
    pub children: Vec<OutlineNode>,
}

/// Destination of an interactive link annotation on a PDF page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum LinkTarget {
    /// Internal jump to another page in the same document.
    Page {
        /// Target 0-based page index.
        page: PageIndex,
        /// Optional vertical position from top in page points.
        top: Option<f32>,
    },
    /// External URI (never auto-fetched; opened only on explicit user click).
    Uri(String),
}

/// Clickable link region in normalized display page space.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PageLink {
    /// Hit rectangle in display page space.
    pub rect: PageRect,
    /// Target destination.
    pub target: LinkTarget,
}

/// Parsed user page-range expression such as `"1,3-6,8"` or `""` (all pages).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageRangeSpec {
    pages: Vec<PageIndex>,
}

impl PageRangeSpec {
    /// Parse a 1-based page range specification bounded by `total_pages`.
    /// An empty or whitespace-only specification selects all pages `0..total_pages`.
    pub fn parse(expr: &str, total_pages: usize) -> Result<Self, ModelError> {
        if total_pages == 0 {
            return Err(ModelError::InvalidPageRange(
                "document has no pages".to_owned(),
            ));
        }
        let trimmed = expr.trim();
        if trimmed.len() > 4096 {
            return Err(ModelError::InvalidPageRange(
                "page range expression exceeds 4096 bytes".to_owned(),
            ));
        }
        if trimmed.is_empty() {
            let pages = (0..total_pages).map(|i| PageIndex(i as u32)).collect();
            return Ok(Self { pages });
        }

        let mut selected = vec![false; total_pages];
        let parse_one = |s: &str| -> Result<usize, ModelError> {
            let n = s.trim().parse::<usize>().map_err(|_| {
                ModelError::InvalidPageRange(format!("expected page number, got `{s}`"))
            })?;
            if n == 0 || n > total_pages {
                return Err(ModelError::InvalidPageRange(format!(
                    "page {n} out of range 1..={total_pages}"
                )));
            }
            Ok(n)
        };

        for part in trimmed.split([',', '，', '、']) {
            let part = part.trim();
            if part.is_empty() {
                return Err(ModelError::InvalidPageRange(
                    "empty segment in page list".to_owned(),
                ));
            }
            let (first, last) =
                if let Some((from, to)) = part.split_once(['-', '–', '—', ':', '：']) {
                    if from.trim().is_empty() && to.trim().is_empty() {
                        return Err(ModelError::InvalidPageRange(
                            "range missing both start and end".to_owned(),
                        ));
                    }
                    let first = if from.trim().is_empty() {
                        1
                    } else {
                        parse_one(from)?
                    };
                    let last = if to.trim().is_empty() {
                        total_pages
                    } else {
                        parse_one(to)?
                    };
                    (first, last)
                } else {
                    let n = parse_one(part)?;
                    (n, n)
                };
            if first > last {
                return Err(ModelError::InvalidPageRange(format!(
                    "range start {first} exceeds end {last}"
                )));
            }
            for flag in &mut selected[first - 1..last] {
                *flag = true;
            }
        }

        let pages = selected
            .into_iter()
            .enumerate()
            .filter_map(|(i, yes)| yes.then_some(PageIndex(i as u32)))
            .collect();
        Ok(Self { pages })
    }

    /// Sorted, deduplicated 0-based selected page indices.
    #[must_use]
    pub fn pages(&self) -> &[PageIndex] {
        &self.pages
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_range_parsing_handles_mixed_delimiters_and_errors() {
        let spec = PageRangeSpec::parse(" 9, 2-4，4、6:7 ", 10).unwrap();
        let nums: Vec<u32> = spec.pages().iter().map(|p| p.to_number().get()).collect();
        assert_eq!(nums, vec![2, 3, 4, 6, 7, 9]);

        let open = PageRangeSpec::parse("-2,9-", 10).unwrap();
        let nums: Vec<u32> = open.pages().iter().map(|p| p.to_number().get()).collect();
        assert_eq!(nums, vec![1, 2, 9, 10]);

        let all = PageRangeSpec::parse("", 5).unwrap();
        assert_eq!(all.pages().len(), 5);

        for bad in ["0", "11", "5-3", "1,,2", "-", "abc"] {
            assert!(
                PageRangeSpec::parse(bad, 10).is_err(),
                "expected err for {bad}"
            );
        }
    }
}
