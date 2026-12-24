//! PDF annotation domain models covering markup, notes, free text, ink,
//! shapes, stamps, and redaction markers.

use crate::coords::{PagePoint, PageRect};
use crate::page::PageIndex;
use serde::{Deserialize, Serialize};

/// Unique runtime identifier for an annotation within a session.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub struct AnnotId(pub u64);

/// RGBA color used for annotation strokes, fills, and markup opacity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AnnotColor {
    /// Red channel `0..=255`.
    pub r: u8,
    /// Green channel `0..=255`.
    pub g: u8,
    /// Blue channel `0..=255`.
    pub b: u8,
    /// Alpha opacity `0..=255`.
    pub a: u8,
}

impl AnnotColor {
    /// Classic translucent yellow highlight.
    pub const HIGHLIGHT_YELLOW: Self = Self::rgba(255, 232, 76, 115);
    /// Mint green markup.
    pub const GREEN: Self = Self::rgba(72, 199, 116, 120);
    /// Sky blue markup.
    pub const BLUE: Self = Self::rgba(74, 152, 247, 120);
    /// Rose pink markup.
    pub const PINK: Self = Self::rgba(244, 114, 182, 120);
    /// High-visibility red (notes, arrows, redaction outlines).
    pub const RED: Self = Self::rgba(220, 56, 48, 220);
    /// Solid opaque black (redaction burn fill).
    pub const BLACK: Self = Self::rgba(16, 18, 22, 255);
    /// Warm amber sticky note icon.
    pub const NOTE_AMBER: Self = Self::rgba(245, 176, 36, 235);

    /// Construct a new [`AnnotColor`].
    #[must_use]
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// Parse `#RRGGBB` or `#RRGGBBAA` hexadecimal color string.
    #[must_use]
    pub fn from_hex(hex: &str) -> Option<Self> {
        let s = hex.trim().strip_prefix('#').unwrap_or(hex.trim());
        match s.len() {
            6 => Some(Self {
                r: u8::from_str_radix(&s[0..2], 16).ok()?,
                g: u8::from_str_radix(&s[2..4], 16).ok()?,
                b: u8::from_str_radix(&s[4..6], 16).ok()?,
                a: 255,
            }),
            8 => Some(Self {
                r: u8::from_str_radix(&s[0..2], 16).ok()?,
                g: u8::from_str_radix(&s[2..4], 16).ok()?,
                b: u8::from_str_radix(&s[4..6], 16).ok()?,
                a: u8::from_str_radix(&s[6..8], 16).ok()?,
            }),
            _ => None,
        }
    }

    /// Normalized `[0.0, 1.0]` RGB tuple for PDF graphics operators.
    #[must_use]
    pub fn rgb_f32(self) -> [f32; 3] {
        [
            f32::from(self.r) / 255.0,
            f32::from(self.g) / 255.0,
            f32::from(self.b) / 255.0,
        ]
    }

    /// Normalized `[0.0, 1.0]` alpha value for PDF `/CA` / `/ca`.
    #[must_use]
    pub fn alpha_f32(self) -> f32 {
        f32::from(self.a) / 255.0
    }
}

impl Default for AnnotColor {
    fn default() -> Self {
        Self::HIGHLIGHT_YELLOW
    }
}

/// Standard and custom PDF rubber stamp labels.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StampKind {
    /// Approved stamp.
    Approved,
    /// Draft stamp.
    Draft,
    /// Confidential stamp.
    Confidential,
    /// Reviewed stamp.
    Reviewed,
    /// User-defined stamp text.
    Custom(String),
}

impl StampKind {
    /// Display text burned into the stamp appearance.
    #[must_use]
    pub fn label(&self) -> &str {
        match self {
            Self::Approved => "APPROVED",
            Self::Draft => "DRAFT",
            Self::Confidential => "CONFIDENTIAL",
            Self::Reviewed => "REVIEWED",
            Self::Custom(s) => s.as_str(),
        }
    }

    /// Standard PDF `/Name` value for `/Subtype /Stamp`.
    #[must_use]
    pub fn pdf_name(&self) -> &str {
        match self {
            Self::Approved => "Approved",
            Self::Draft => "Draft",
            Self::Confidential => "Confidential",
            Self::Reviewed => "Final",
            Self::Custom(_) => "Draft",
        }
    }
}

/// Variant-specific geometry and styling of a PDF annotation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum AnnotationKind {
    /// Text highlight across one or more line rectangles.
    Highlight {
        /// Line rectangles in display page space.
        quads: Vec<PageRect>,
    },
    /// Text underline across one or more line rectangles.
    Underline {
        /// Line rectangles in display page space.
        quads: Vec<PageRect>,
    },
    /// Text strike-out across one or more line rectangles.
    StrikeOut {
        /// Line rectangles in display page space.
        quads: Vec<PageRect>,
    },
    /// Anchored sticky note comment (`/Subtype /Text`).
    StickyNote,
    /// Direct visible text box (`/Subtype /FreeText`).
    FreeText {
        /// Visible text body.
        text: String,
        /// Nominal font size in points.
        font_size_pt: f32,
    },
    /// Freehand ink strokes (`/Subtype /Ink`).
    Ink {
        /// One or more polylines in display page space.
        strokes: Vec<Vec<PagePoint>>,
        /// Stroke width in points.
        stroke_width: f32,
    },
    /// Axis-aligned rectangle shape (`/Subtype /Square`).
    Rectangle {
        /// Border thickness in points.
        stroke_width: f32,
        /// Optional interior fill color.
        fill: Option<AnnotColor>,
    },
    /// Inscribed ellipse shape (`/Subtype /Circle`).
    Ellipse {
        /// Border thickness in points.
        stroke_width: f32,
        /// Optional interior fill color.
        fill: Option<AnnotColor>,
    },
    /// Directed line/arrow (`/Subtype /Line` with `/LE [/None /OpenArrow]`).
    Arrow {
        /// Tail point in display page space.
        start: PagePoint,
        /// Head point in display page space.
        end: PagePoint,
        /// Stroke width in points.
        stroke_width: f32,
    },
    /// Rubber stamp (`/Subtype /Stamp`).
    Stamp {
        /// Stamp preset or custom text.
        kind: StampKind,
    },
    /// Marked redaction box (`/Subtype /Redact`) pending irreversible apply.
    Redaction {
        /// Optional overlay label burned after apply (e.g., `"REDACTED"`).
        overlay_text: Option<String>,
        /// Opaque fill color used when permanently applied.
        fill_color: AnnotColor,
    },
}

/// Complete domain representation of one PDF annotation (pre-existing or newly authored).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Annotation {
    /// Session-unique identifier.
    pub id: AnnotId,
    /// Zero-based page index.
    pub page: PageIndex,
    /// Enclosing bounding box in display page space.
    pub rect: PageRect,
    /// Primary stroke or highlight color.
    pub color: AnnotColor,
    /// Comment / popup text body (`/Contents`).
    pub contents: String,
    /// Author name (`/T`).
    pub author: String,
    /// Modification timestamp string (`/M`).
    pub modified: String,
    /// Geometry & subtype details.
    pub kind: AnnotationKind,
    /// Original PDF indirect object number if loaded from an existing PDF.
    pub pdf_obj_num: Option<u32>,
}

impl Annotation {
    /// Returns `true` if this annotation is a pending redaction marker.
    #[must_use]
    pub fn is_redaction(&self) -> bool {
        matches!(self.kind, AnnotationKind::Redaction { .. })
    }

    /// Language-neutral canonical type identifier (UI localization lives in `rpg-app::i18n`).
    #[must_use]
    pub fn kind_name(&self) -> &'static str {
        match &self.kind {
            AnnotationKind::Highlight { .. } => "Highlight",
            AnnotationKind::Underline { .. } => "Underline",
            AnnotationKind::StrikeOut { .. } => "StrikeOut",
            AnnotationKind::StickyNote => "StickyNote",
            AnnotationKind::FreeText { .. } => "FreeText",
            AnnotationKind::Ink { .. } => "Ink",
            AnnotationKind::Rectangle { .. } => "Rectangle",
            AnnotationKind::Ellipse { .. } => "Ellipse",
            AnnotationKind::Arrow { .. } => "Arrow",
            AnnotationKind::Stamp { .. } => "Stamp",
            AnnotationKind::Redaction { .. } => "Redaction",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_color_parsing_handles_rgb_and_rgba() {
        assert_eq!(
            AnnotColor::from_hex("#FFE84C"),
            Some(AnnotColor::rgba(255, 232, 76, 255))
        );
        assert_eq!(
            AnnotColor::from_hex("10203080"),
            Some(AnnotColor::rgba(16, 32, 48, 128))
        );
        assert_eq!(AnnotColor::from_hex("bad"), None);
    }
}
