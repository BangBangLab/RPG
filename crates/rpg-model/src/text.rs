//! Unified per-page text geometry shared by native PDF text extraction and OCR.

use crate::coords::PageRect;
use crate::page::PageIndex;
use serde::{Deserialize, Serialize};

/// Origin of a page's extracted text layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum TextSource {
    /// Extracted directly from the PDF content stream / embedded text layer.
    #[default]
    Native,
    /// Produced by offline OCR (`rpg-ocr`).
    Ocr,
    /// Native text augmented with OCR on image-only regions.
    Hybrid,
}

/// Primary writing direction of a text line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum WritingDirection {
    /// Standard left-to-right horizontal line.
    #[default]
    Horizontal,
    /// Top-to-bottom vertical text (common in CJK documents).
    Vertical,
}

/// A single logical character with its normalized display-space bounding box.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CharBox {
    /// Unicode scalar value.
    pub ch: char,
    /// Tight display-space bounding rectangle in points.
    pub rect: PageRect,
    /// Optional OCR confidence in `[0.0, 1.0]` (`None` for native PDF text).
    pub confidence: Option<f32>,
}

/// A visually and logically grouped line of text in reading order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextLine {
    /// Concatenated UTF-8 line text (matches `chars` length in Unicode scalar count).
    pub text: String,
    /// Enclosing bounding box in display page space.
    pub rect: PageRect,
    /// Per-character boxes aligned with `text.chars()`.
    pub chars: Vec<CharBox>,
    /// Estimated nominal font size in PDF points.
    pub font_size_pt: f32,
    /// Writing direction of this line.
    pub direction: WritingDirection,
    /// Detected text orientation in degrees (`0`, `90`, `180`, `270`).
    pub rotation_deg: u16,
    /// Line-level OCR confidence (`None` for native PDF text).
    pub confidence: Option<f32>,
}

/// Complete extracted text geometry for a single PDF page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PageTextLayer {
    /// Zero-based page index.
    pub page: PageIndex,
    /// Source of this text layer.
    pub source: TextSource,
    /// Lines ordered in logical reading order.
    pub lines: Vec<TextLine>,
    /// Whether the page drew at least one raster image.
    pub has_images: bool,
    /// Approximate fraction `[0.0, 1.0]` of the page area covered by raster images.
    pub image_coverage: f32,
}

impl PageTextLayer {
    /// Create an empty text layer for `page`.
    #[must_use]
    pub fn empty(page: PageIndex, source: TextSource) -> Self {
        Self {
            page,
            source,
            lines: Vec::new(),
            has_images: false,
            image_coverage: 0.0,
        }
    }

    /// Join all lines into plain UTF-8 text separated by newlines.
    #[must_use]
    pub fn plain_text(&self) -> String {
        let mut out = String::new();
        for (i, line) in self.lines.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            out.push_str(&line.text);
        }
        out
    }

    /// Total non-whitespace character count on this page.
    #[must_use]
    pub fn non_whitespace_chars(&self) -> usize {
        self.lines
            .iter()
            .flat_map(|l| l.text.chars())
            .filter(|c| !c.is_whitespace())
            .count()
    }

    /// Heuristic determining whether a page appears to be a scanned image page
    /// lacking a usable native text layer.
    #[must_use]
    pub fn is_likely_scanned(&self) -> bool {
        self.source == TextSource::Native
            && self.has_images
            && self.image_coverage >= 0.35
            && self.non_whitespace_chars() < 12
    }
}
