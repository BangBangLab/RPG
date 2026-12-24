//! Pure domain models for Acrobat-grade direct in-place PDF text & image editing.
//!
//! Editing operates on logical rich-text paragraph blocks (preserving per-run font
//! family, weight, italic, underline, size, RGB color, tracking, and baseline shift)
//! and image placements in display page space ([`PageRect`]).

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
    /// Traditional serif typeface (Times, Songti, Noto Serif CJK).
    Serif,
    /// Fixed-pitch monospace typeface (Courier, DejaVu Sans Mono).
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

/// Horizontal paragraph alignment inside an [`EditableTextBlock`] bounding box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum TextAlign {
    /// Flush left.
    #[default]
    Left,
    /// Horizontally centered.
    Center,
    /// Flush right.
    Right,
    /// Justified across box width on non-final soft-wrapped lines.
    Justify,
}

impl TextAlign {
    /// Parse a CLI alignment token (`left`, `center`, `right`, `justify`).
    #[must_use]
    pub fn parse_label(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "left" | "l" => Some(Self::Left),
            "center" | "centre" | "c" => Some(Self::Center),
            "right" | "r" => Some(Self::Right),
            "justify" | "justified" | "j" => Some(Self::Justify),
            _ => None,
        }
    }
}

/// Paragraph-level dominant typography styling attached to an [`EditableTextBlock`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TextBlockStyle {
    /// Dominant logical typeface family.
    pub family: TextFontFamily,
    /// Dominant font size in PDF points (`6.0..=144.0`).
    pub font_size_pt: f32,
    /// Dominant bold weight flag.
    pub bold: bool,
    /// Dominant italic / oblique posture flag.
    pub italic: bool,
    /// Dominant foreground text color.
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

/// Inline typography style attached to one contiguous [`RichTextRun`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunStyle {
    /// Original PDF `/Resources /Font` resource key (e.g. `Some("F1")`) for Tier-1 reuse.
    #[serde(default)]
    pub source_font_key: Option<String>,
    /// Original PDF `/BaseFont` name (e.g. `"TimesNewRomanPS-BoldMT"`).
    #[serde(default)]
    pub source_base_font: Option<String>,
    /// Logical typeface family (`Sans` / `Serif` / `Mono`).
    pub family: TextFontFamily,
    /// CSS-like weight (`100..=900`; `>= 600` counts as bold).
    pub weight: u16,
    /// Italic / oblique posture flag.
    pub italic: bool,
    /// Underline decoration flag.
    #[serde(default)]
    pub underline: bool,
    /// Font size in PDF points (`6.0..=144.0`).
    pub font_size_pt: f32,
    /// Foreground sRGB text color.
    pub color: AnnotColor,
    /// Extra character tracking (`Tc`) in PDF points.
    #[serde(default)]
    pub char_spacing_pt: f32,
    /// Vertical baseline shift (`Ts`) in PDF points (superscript / subscript).
    #[serde(default)]
    pub baseline_shift_pt: f32,
}

impl Default for RunStyle {
    fn default() -> Self {
        Self::from_block_style(TextBlockStyle::default())
    }
}

impl RunStyle {
    /// Construct a [`RunStyle`] from paragraph-level [`TextBlockStyle`].
    #[must_use]
    pub const fn from_block_style(s: TextBlockStyle) -> Self {
        Self {
            source_font_key: None,
            source_base_font: None,
            family: s.family,
            weight: if s.bold { 700 } else { 400 },
            italic: s.italic,
            underline: false,
            font_size_pt: s.font_size_pt,
            color: s.color,
            char_spacing_pt: 0.0,
            baseline_shift_pt: 0.0,
        }
    }

    /// Returns `true` when this run's weight is bold (`>= 600`).
    #[must_use]
    pub const fn is_bold(&self) -> bool {
        self.weight >= 600
    }

    /// Toggle or set bold weight (`700` vs `400`), clearing source font reuse key when changed.
    pub fn set_bold(&mut self, bold: bool) {
        if self.is_bold() != bold {
            self.weight = if bold { 700 } else { 400 };
            self.source_font_key = None;
        }
    }

    /// Set italic posture, clearing source font reuse key when changed.
    pub fn set_italic(&mut self, italic: bool) {
        if self.italic != italic {
            self.italic = italic;
            self.source_font_key = None;
        }
    }

    /// Set font family, clearing source font reuse key when changed.
    pub fn set_family(&mut self, family: TextFontFamily) {
        if self.family != family {
            self.family = family;
            self.source_font_key = None;
            self.source_base_font = None;
        }
    }

    /// Returns `true` when two runs share identical visual and PDF-font formatting.
    #[must_use]
    pub fn same_visual_style(&self, other: &Self) -> bool {
        self.source_font_key == other.source_font_key
            && self.family == other.family
            && self.weight == other.weight
            && self.italic == other.italic
            && self.underline == other.underline
            && (self.font_size_pt - other.font_size_pt).abs() <= 0.15
            && self.color == other.color
            && (self.char_spacing_pt - other.char_spacing_pt).abs() <= 0.05
            && (self.baseline_shift_pt - other.baseline_shift_pt).abs() <= 0.05
    }
}

/// Contiguous UTF-8 text segment carrying a single [`RunStyle`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RichTextRun {
    /// UTF-8 text content of this run (may contain `\n` hard breaks).
    pub text: String,
    /// Inline typography style for this run.
    pub style: RunStyle,
}

impl RichTextRun {
    /// Construct a new styled text run.
    #[must_use]
    pub fn new(text: impl Into<String>, style: RunStyle) -> Self {
        Self {
            text: text.into(),
            style,
        }
    }
}

/// Editable native or newly added rich-text paragraph block on a PDF page.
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
    /// Plain UTF-8 text mirror synchronized with `runs` (authoritative when `runs` is empty).
    pub text: String,
    /// Dominant paragraph-level typography styling (plus `align` & `line_height_ratio`).
    pub style: TextBlockStyle,
    /// Inline rich-text runs preserving mixed bold/italic/font/color/size inside one paragraph.
    #[serde(default)]
    pub runs: Vec<RichTextRun>,
    /// Exact display-space Y coordinate of the first line's baseline (`None` for new blocks).
    #[serde(default)]
    pub first_baseline_y: Option<f32>,
    /// Detected paragraph first-line indent in PDF points (`>= 0.0`).
    #[serde(default)]
    pub first_line_indent_pt: f32,
    /// Per-line tight stripping rectangles from the original PDF (avoids collateral neighbor loss).
    #[serde(default)]
    pub orig_line_rects: Vec<PageRect>,
    /// Whether non-text vector paths/small icons overlap this paragraph's interior.
    #[serde(default)]
    pub has_embedded_non_text: bool,
    /// Whether this block was deleted by the user (strips `orig_rect`/`orig_line_rects` on save).
    pub deleted: bool,
}

impl EditableTextBlock {
    /// Construct a clean single-style text block (used for new boxes, CLI, and tests).
    #[must_use]
    pub fn new_plain(
        id: ContentEditId,
        page: PageIndex,
        rect: PageRect,
        orig_rect: Option<PageRect>,
        text: impl Into<String>,
        style: TextBlockStyle,
    ) -> Self {
        let text = text.into();
        let runs = if text.is_empty() {
            Vec::new()
        } else {
            vec![RichTextRun::new(
                text.clone(),
                RunStyle::from_block_style(style),
            )]
        };
        Self {
            id,
            page,
            rect,
            orig_rect,
            text,
            style,
            runs,
            first_baseline_y: None,
            first_line_indent_pt: 0.0,
            orig_line_rects: orig_rect.into_iter().collect(),
            has_embedded_non_text: false,
            deleted: false,
        }
    }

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
