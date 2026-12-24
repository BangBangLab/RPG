//! Pure domain models for Acrobat-style direct in-place PDF text & image editing.
//!
//! Editing operates on logical text blocks and image placements in display page
//! space ([`PageRect`]); `rpg-pdf::content_edit` translates them cleanly to PDF
//! content streams, subsetted Unicode Type0 fonts, and image XObjects on save.

use crate::annot::AnnotColor;
use crate::coords::PageRect;
use crate::page::PageIndex;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Stable identifier for an editable content object inside a document editing session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ContentEditId(pub u64);

/// Portable font family category mapped cleanly to Latin/CJK system or bundled fonts.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum TextFontFamily {
    /// Clean sans-serif typeface (default for UI and modern PDFs).
    #[default]
    Sans,
    /// Traditional serif typeface.
    Serif,
    /// Fixed-pitch monospace typeface.
    Mono,
}

impl TextFontFamily {
    /// Human-readable label for UI pickers and CLI flags.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Sans => "Sans",
            Self::Serif => "Serif",
            Self::Mono => "Mono",
        }
    }

    /// Parse a CLI font family token (`sans`, `serif`, `mono`).
    #[must_use]
    pub fn parse_label(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "sans" | "helvetica" | "arial" | "hei" => Some(Self::Sans),
            "serif" | "times" | "song" => Some(Self::Serif),
            "mono" | "monospace" | "courier" | "code" => Some(Self::Mono),
            _ => None,
        }
    }
}

/// Horizontal text alignment inside an [`EditableTextBlock`] bounding box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum TextAlign {
    /// Flush left.
    #[default]
    Left,
    /// Horizontally centered.
    Center,
    /// Flush right.
    Right,
}

impl TextAlign {
    /// Parse a CLI alignment token (`left`, `center`, `right`).
    #[must_use]
    pub fn parse_label(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "left" | "l" => Some(Self::Left),
            "center" | "centre" | "c" => Some(Self::Center),
            "right" | "r" => Some(Self::Right),
            _ => None,
        }
    }
}

/// Typography styling attached to an [`EditableTextBlock`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TextBlockStyle {
    /// Logical typeface family.
    pub family: TextFontFamily,
    /// Font size in PDF points (`6.0..=144.0`).
    pub font_size_pt: f32,
    /// Bold weight flag.
    pub bold: bool,
    /// Italic / oblique posture flag.
    pub italic: bool,
    /// Foreground text color.
    pub color: AnnotColor,
    /// Horizontal paragraph alignment.
    pub align: TextAlign,
    /// Line leading multiplier relative to `font_size_pt` (typically `1.25`).
    pub line_height_ratio: f32,
}

impl Default for TextBlockStyle {
    fn default() -> Self {
        Self {
            family: TextFontFamily::Sans,
            font_size_pt: 12.0,
            bold: false,
            italic: false,
            color: AnnotColor::BLACK,
            align: TextAlign::Left,
            line_height_ratio: 1.25,
        }
    }
}

/// Editable native or newly added text block on a PDF page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EditableTextBlock {
    /// Session-unique stable identifier.
    pub id: ContentEditId,
    /// Zero-based page index containing this block.
    pub page: PageIndex,
    /// Current bounding rectangle in display page space.
    pub rect: PageRect,
    /// Original bounding rectangle in the source PDF (`None` for newly added blocks).
    pub orig_rect: Option<PageRect>,
    /// Current UTF-8 text content (may contain `\n` paragraph breaks and CJK/Unicode).
    pub text: String,
    /// Typography styling.
    pub style: TextBlockStyle,
    /// Whether this block was deleted by the user (strips `orig_rect` on save without redraw).
    pub deleted: bool,
}

impl EditableTextBlock {
    /// Returns `true` when this block was created fresh rather than extracted from source PDF.
    #[must_use]
    pub const fn is_new(&self) -> bool {
        self.orig_rect.is_none()
    }
}

/// Editable embedded or newly inserted raster image object on a PDF page.
#[derive(Debug, Clone, PartialEq)]
pub struct EditableImage {
    /// Session-unique stable identifier.
    pub id: ContentEditId,
    /// Zero-based page index containing this image.
    pub page: PageIndex,
    /// Current placement rectangle in display page space.
    pub rect: PageRect,
    /// Original placement rectangle in source PDF (`None` for newly inserted images).
    pub orig_rect: Option<PageRect>,
    /// Source PDF `/XObject` resource name (e.g. `b"Im0"`), enabling lossless move/resize.
    pub orig_xobj_name: Option<Vec<u8>>,
    /// Encoded PNG/JPEG/WebP/BMP/TIFF bytes for newly inserted or replaced images.
    pub replacement_bytes: Option<Arc<[u8]>>,
    /// Additional clockwise rotation in degrees (`0`, `90`, `180`, `270`).
    pub rotation_deg: i16,
    /// Opacity multiplier in `[0.05, 1.0]`.
    pub opacity: f32,
    /// Whether this image was deleted by the user.
    pub deleted: bool,
}

impl EditableImage {
    /// Returns `true` when this image was newly inserted rather than extracted from source PDF.
    #[must_use]
    pub const fn is_new(&self) -> bool {
        self.orig_rect.is_none()
    }
}

/// Immutable batch of pending direct content edits committed to `rpg-pdf::content_edit`.
#[derive(Debug, Clone, Default)]
pub struct PageContentEdits {
    /// Modified, added, or deleted text blocks.
    pub text_blocks: Vec<EditableTextBlock>,
    /// Moved, resized, replaced, inserted, or deleted images.
    pub images: Vec<EditableImage>,
}

impl PageContentEdits {
    /// Returns `true` when no content edits are queued.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.text_blocks.is_empty() && self.images.is_empty()
    }
}
