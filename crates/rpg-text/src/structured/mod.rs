//! Rich structured per-page extraction for format conversion (`rpg-convert`).
//!
//! Captures font style (bold, italic, monospace, size, RGB color), vector rules
//! (table borders and horizontal dividers), embedded raster images, and links
//! without slowing down the fast [`crate::extract_page_text`] reading/search path.

mod collector;
mod lines;

use crate::error::TextError;
use collector::StructuredCollector;
use hayro_interpret::{
    Context, InterpreterCache, InterpreterSettings, RenderContent, interpret_page,
};
use kurbo::{Affine, Rect};
use lines::assemble_styled_lines;
use rpg_model::{PageIndex, PageLink, PageRect, ResourceLimits};
use rpg_pdf::PdfDocument;
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

/// Visual typography style of a [`StyledSpan`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpanStyle {
    /// Bold weight or synthetic bold stroke.
    pub bold: bool,
    /// Italic / oblique posture.
    pub italic: bool,
    /// Fixed-pitch / monospace typeface.
    pub monospace: bool,
    /// Effective font size in PDF points.
    pub font_size_pt: f32,
    /// Foreground sRGB color `[r, g, b]`.
    pub color_rgb: [u8; 3],
}

impl Default for SpanStyle {
    fn default() -> Self {
        Self {
            bold: false,
            italic: false,
            monospace: false,
            font_size_pt: 11.0,
            color_rgb: [0, 0, 0],
        }
    }
}

impl SpanStyle {
    pub(super) fn compatible_with(&self, other: &Self) -> bool {
        self.bold == other.bold
            && self.italic == other.italic
            && self.monospace == other.monospace
            && (self.font_size_pt - other.font_size_pt).abs() <= 0.75
            && self.color_rgb == other.color_rgb
    }
}

/// Contiguous run of characters sharing a single [`SpanStyle`] inside a [`StyledLine`].
#[derive(Debug, Clone)]
pub struct StyledSpan {
    /// UTF-8 text content.
    pub text: String,
    /// Display-space bounding rectangle in points.
    pub rect: PageRect,
    /// Resolved typography style.
    pub style: SpanStyle,
}

/// Logical text line composed of one or more styled spans.
#[derive(Debug, Clone)]
pub struct StyledLine {
    /// Display-space bounding rectangle covering all spans.
    pub rect: PageRect,
    /// Baseline Y coordinate in display space.
    pub baseline_y: f32,
    /// Ordered styled spans along the reading axis (split on large column gaps).
    pub spans: Vec<StyledSpan>,
    /// Representative maximum font size on this line.
    pub font_size_pt: f32,
    /// Whether this line runs vertically.
    pub is_vertical: bool,
}

impl StyledLine {
    /// Plain concatenated text of all spans in this line.
    #[must_use]
    pub fn plain_text(&self) -> String {
        let mut out = String::new();
        for (i, s) in self.spans.iter().enumerate() {
            if i > 0
                && !out.ends_with(char::is_whitespace)
                && !s.text.starts_with(char::is_whitespace)
            {
                out.push(' ');
            }
            out.push_str(&s.text);
        }
        out
    }
}

/// Thin axis-aligned vector line or filled bar used to detect table grids and horizontal rules.
#[derive(Debug, Clone, Copy)]
pub struct PageRule {
    /// Bounding box of the rule in display space (points).
    pub rect: PageRect,
    /// `true` for horizontal rules, `false` for vertical rules.
    pub is_horizontal: bool,
}

/// Embedded raster image extracted from a PDF page in packed RGB8 format (composited on white).
#[derive(Debug, Clone)]
pub struct ExtractedImage {
    /// Placement rectangle on the page in display-space points.
    pub rect: PageRect,
    /// Pixel width.
    pub width: u32,
    /// Pixel height.
    pub height: u32,
    /// Packed RGB8 pixel bytes (`width * height * 3`).
    pub rgb: Vec<u8>,
}

/// Structured page snapshot bridging raw PDF drawing operators to high-level document IR.
#[derive(Debug, Clone)]
pub struct StructuredPage {
    /// Zero-based page index.
    pub page: PageIndex,
    /// Page display width in points.
    pub width_pt: f32,
    /// Page display height in points.
    pub height_pt: f32,
    /// Ordered styled text lines.
    pub lines: Vec<StyledLine>,
    /// Axis-aligned horizontal and vertical vector rules.
    pub rules: Vec<PageRule>,
    /// Extracted embedded raster images (populated when `extract_images` is true).
    pub images: Vec<ExtractedImage>,
    /// Interactive page link annotations.
    pub links: Vec<PageLink>,
    /// Heuristic flag indicating a scanned/image-only page with minimal native text.
    pub is_likely_scanned: bool,
}

/// Extract styled text lines, vector rules, optional embedded images, and links from one page.
pub fn extract_page_structured(
    doc: &PdfDocument,
    page: PageIndex,
    extract_images: bool,
    limits: &ResourceLimits,
) -> Result<StructuredPage, TextError> {
    let metrics = doc.page_metrics(page)?;
    let links = doc.page_links(page).unwrap_or_default();
    let pdf = doc.syntax();
    let Some(raw_page) = pdf.pages().get(page.as_usize()) else {
        return Err(TextError::Pdf(rpg_pdf::PdfError::PageOutOfRange {
            page,
            total: doc.page_count(),
        }));
    };
    let max_pixels = limits.max_page_pixels.min(4_000_000);

    let (glyphs, rules, images, has_images, image_area) = catch_unwind(AssertUnwindSafe(|| {
        let settings = InterpreterSettings {
            render_content: RenderContent::PAGE,
            cmap_resolver: Arc::new(hayro_cmap::load_embedded),
            ..InterpreterSettings::default()
        };
        let cache = InterpreterCache::new();
        let init = raw_page.initial_transform(true);
        let [a, b, c, d, e, f] = init.as_coeffs();
        let target = Rect::new(
            0.0,
            0.0,
            f64::from(metrics.width_pt.max(1.0)),
            f64::from(metrics.height_pt.max(1.0)),
        );
        let mut context = Context::new(
            Affine::new([a, b, c, d, e, f]),
            target,
            &cache,
            pdf.xref(),
            settings,
        );
        let mut collector = StructuredCollector {
            page_bounds: PageRect::new(0.0, 0.0, metrics.width_pt, metrics.height_pt),
            extract_images,
            max_pixels,
            glyphs: Vec::new(),
            rules: Vec::new(),
            images: Vec::new(),
            image_bytes_used: 0,
            has_images: false,
            image_area: 0.0,
            font_style_cache: HashMap::new(),
        };
        interpret_page(raw_page, &mut context, &mut collector);
        (
            collector.glyphs,
            collector.rules,
            collector.images,
            collector.has_images,
            collector.image_area,
        )
    }))
    .map_err(|_| TextError::PagePanic(page))?;

    let lines = assemble_styled_lines(glyphs);
    let non_ws_chars: usize = lines
        .iter()
        .flat_map(|l| l.spans.iter())
        .flat_map(|s| s.text.chars())
        .filter(|c| !c.is_whitespace())
        .count();
    let page_area = (metrics.width_pt * metrics.height_pt).max(1.0);
    let coverage = (image_area / page_area).clamp(0.0, 1.0);
    let is_likely_scanned = non_ws_chars < 12 && (has_images || coverage >= 0.45);

    Ok(StructuredPage {
        page,
        width_pt: metrics.width_pt,
        height_pt: metrics.height_pt,
        lines,
        rules,
        images,
        links,
        is_likely_scanned,
    })
}
