//! Rich structured per-page extraction for format conversion (`rpg-convert`) and
//! Acrobat-grade WYSIWYG paragraph inspection (`crate::editable`).
//!
//! Captures exact PDF `/Resources /Font` metadata (family, weight, italic, base font,
//! resource key, `Tc`, `Ts`, `3 Tr` OCR flag), RGB color, vector rules, embedded raster
//! images, and links without slowing down [`crate::extract_page_text`].

mod collector;
mod collector_util;
mod lines;

use crate::error::TextError;
use collector::StructuredCollector;
use hayro_interpret::font::{FontData, FontQuery};
use hayro_interpret::{
    Context, InterpreterCache, InterpreterSettings, RenderContent, interpret_page,
};
use kurbo::{Affine, Rect};
use lines::assemble_styled_lines;
pub(crate) use lines::is_cjk;
use rpg_io::fallback_font_face;
use rpg_model::{PageIndex, PageLink, PageRect, ResourceLimits, TextFontFamily};
use rpg_pdf::{PdfDocument, extract_page_text_op_meta};
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

/// Visual typography style of a [`StyledSpan`].
#[derive(Debug, Clone, PartialEq)]
pub struct SpanStyle {
    /// Classified logical typeface family (`Sans` / `Serif` / `Mono`).
    pub family: TextFontFamily,
    /// Numeric font weight (`100..=900`; `>= 600` sets `bold`).
    pub weight: u16,
    /// Bold weight or synthetic bold stroke.
    pub bold: bool,
    /// Italic / oblique posture.
    pub italic: bool,
    /// Fixed-pitch / monospace typeface (`family == TextFontFamily::Mono`).
    pub monospace: bool,
    /// Effective font size in PDF points.
    pub font_size_pt: f32,
    /// Foreground sRGB color `[r, g, b]`.
    pub color_rgb: [u8; 3],
    /// Original PDF page `/Resources /Font` key (`Some("F1")`) for Tier-1 reuse.
    pub source_font_key: Option<String>,
    /// Original PDF `/BaseFont` name (e.g. `"TimesNewRomanPS-BoldMT"`).
    pub source_base_font: Option<String>,
    /// Character spacing (`Tc`) in PDF points.
    pub char_spacing_pt: f32,
    /// Vertical baseline shift (`Ts`) in PDF points.
    pub baseline_shift_pt: f32,
    /// `true` when emitted with PDF `3 Tr` invisible OCR text rendering mode.
    pub is_invisible_ocr: bool,
}

impl Default for SpanStyle {
    fn default() -> Self {
        Self {
            family: TextFontFamily::Sans,
            weight: 400,
            bold: false,
            italic: false,
            monospace: false,
            font_size_pt: 11.0,
            color_rgb: [0, 0, 0],
            source_font_key: None,
            source_base_font: None,
            char_spacing_pt: 0.0,
            baseline_shift_pt: 0.0,
            is_invisible_ocr: false,
        }
    }
}

impl SpanStyle {
    pub(super) fn compatible_with(&self, other: &Self) -> bool {
        self.family == other.family
            && self.bold == other.bold
            && self.italic == other.italic
            && self.monospace == other.monospace
            && self.is_invisible_ocr == other.is_invisible_ocr
            && self.source_font_key == other.source_font_key
            && (self.font_size_pt - other.font_size_pt).abs() <= 0.75
            && self.color_rgb == other.color_rgb
            && (self.baseline_shift_pt - other.baseline_shift_pt).abs() <= 0.4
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

fn text_interpreter_settings() -> InterpreterSettings {
    InterpreterSettings {
        render_content: RenderContent::PAGE,
        cmap_resolver: Arc::new(hayro_cmap::load_embedded),
        font_resolver: Arc::new(|query| match query {
            FontQuery::Standard(std_font) => Some(std_font.get_font_data()),
            FontQuery::Fallback(fb) => {
                let is_cjk = fb.character_collection.is_some();
                if (is_cjk || fb.is_fixed_pitch || fb.is_bold || fb.is_serif || fb.is_italic)
                    && let Some((bytes, idx)) = fallback_font_face(
                        is_cjk,
                        fb.is_serif,
                        fb.is_fixed_pitch,
                        fb.is_bold,
                        fb.is_italic,
                    )
                {
                    return Some((Arc::clone(bytes) as FontData, idx));
                }
                Some(fb.pick_standard_font().get_font_data())
            }
        }),
        ..InterpreterSettings::default()
    }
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
    let mut op_metas = extract_page_text_op_meta(doc, page).unwrap_or_default();
    op_metas.sort_by(|a, b| {
        a.is_invisible_ocr
            .cmp(&b.is_invisible_ocr)
            .then_with(|| a.baseline_pt.y.total_cmp(&b.baseline_pt.y))
    });
    let pdf = doc.syntax();
    let Some(raw_page) = pdf.pages().get(page.as_usize()) else {
        return Err(TextError::Pdf(rpg_pdf::PdfError::PageOutOfRange {
            page,
            total: doc.page_count(),
        }));
    };
    let max_pixels = limits.max_page_pixels.min(4_000_000);

    let (glyphs, rules, images, has_images, image_area) = catch_unwind(AssertUnwindSafe(|| {
        let settings = text_interpreter_settings();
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
            op_metas: &op_metas,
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
