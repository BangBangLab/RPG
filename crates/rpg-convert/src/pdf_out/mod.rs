//! High-level PDF creation entry points (`ir_to_pdf` and `images_to_pdf`).

pub mod fonts;
pub mod images_in;
pub mod layout;
pub mod pdfa;
mod pdfa_doc;
pub mod render;
pub(crate) mod wrap;

pub use images_in::images_to_pdf;
pub use pdfa::{PdfAExportOptions, PdfAExportReport, export_pdf_to_pdfa};
pub use pdfa_doc::guess_mime_from_path;

use crate::error::ConvertError;
use crate::ir::DocumentIr;
use crate::pdf_out::fonts::PdfFontBank;
use crate::pdf_out::layout::{LayoutSpec, paginate_ir};
use crate::pdf_out::render::emit_pdf_bytes;
use rpg_io::atomic_write;
use rpg_model::{JobToken, PdfAAttachment, PdfALevel};
use std::path::{Path, PathBuf};

/// Target page paper geometry for created PDFs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PageSizePreset {
    /// ISO A4 (`595.28 × 841.89 pt`).
    #[default]
    A4,
    /// US Letter (`612 × 792 pt`).
    Letter,
    /// ISO A4 Landscape (`841.89 × 595.28 pt`).
    A4Landscape,
    /// Fit each page closely to the input image/SVG aspect ratio (for image-to-PDF).
    FitImage,
}

impl PageSizePreset {
    /// Parse a preset name from CLI flags (`a4`, `letter`, `a4-landscape`, `fit`).
    pub fn parse(raw: &str) -> Result<Self, ConvertError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "a4" => Ok(Self::A4),
            "letter" => Ok(Self::Letter),
            "a4-landscape" | "landscape" => Ok(Self::A4Landscape),
            "fit" | "auto" => Ok(Self::FitImage),
            other => Err(ConvertError::UnsupportedFormat(format!(
                "unknown page size `{other}` (expected a4|letter|a4-landscape|fit)"
            ))),
        }
    }

    /// `(width_pt, height_pt)` for standard document layouts.
    #[must_use]
    pub const fn dimensions_pt(self) -> (f32, f32) {
        match self {
            Self::A4 | Self::FitImage => (595.28, 841.89),
            Self::Letter => (612.0, 792.0),
            Self::A4Landscape => (841.89, 595.28),
        }
    }
}

/// Options governing PDF creation from documents or images.
#[derive(Debug, Clone)]
pub struct CreateOptions {
    /// Paper dimensions preset.
    pub page_size: PageSizePreset,
    /// Page margin in points (default `54.0` = 0.75 in).
    pub margin_pt: f32,
    /// Base body text font size in points (default `10.5`).
    pub body_font_pt: f32,
    /// Draw centered page numbers (`1 / N`) on multi-page document PDFs.
    pub page_numbers: bool,
    /// Run offline PP-OCRv6 on image-to-PDF pages to embed an invisible `3 Tr` searchable text layer.
    pub ocr_images: bool,
    /// Optional document title override.
    pub title: Option<String>,
    /// Optional ISO 19005 PDF/A conformance standard (`None` = standard PDF 1.7).
    pub pdfa_level: Option<PdfALevel>,
    /// Associated files embedded when targeting PDF/A-3 or PDF/A-4.
    pub pdfa_attachments: Vec<PdfAAttachment>,
    /// Automatically embed source input document(s) as `/AFRelationship /Source` when PDF/A-3/4 is selected.
    pub embed_source_in_pdfa3: bool,
}

impl Default for CreateOptions {
    fn default() -> Self {
        Self {
            page_size: PageSizePreset::A4,
            margin_pt: 54.0,
            body_font_pt: 10.5,
            page_numbers: true,
            ocr_images: false,
            title: None,
            pdfa_level: None,
            pdfa_attachments: Vec::new(),
            embed_source_in_pdfa3: false,
        }
    }
}

/// Summary report returned after creating a PDF.
#[derive(Debug, Clone)]
pub struct CreateReport {
    /// Output PDF file path.
    pub output_path: PathBuf,
    /// Total PDF pages generated.
    pub page_count: usize,
    /// Number of pages that received an embedded OCR text layer.
    pub ocr_pages_baked: usize,
    /// Final PDF size in bytes.
    pub output_bytes: u64,
}

/// Render a structured [`DocumentIr`] to a PDF file written atomically to `output`.
pub fn ir_to_pdf(
    ir: &DocumentIr,
    opts: &CreateOptions,
    output: &Path,
    token: &JobToken,
) -> Result<CreateReport, ConvertError> {
    token.check()?;
    let fonts = PdfFontBank::load()?;
    let (page_w, page_h) = opts.page_size.dimensions_pt();
    let mut ir_owned = ir.clone();
    if let Some(title) = &opts.title {
        ir_owned.meta.title = Some(title.clone());
    }
    if !opts.margin_pt.is_finite() || opts.margin_pt < 0.0 {
        return Err(ConvertError::Format(
            "margin must be a finite non-negative number".into(),
        ));
    }
    if !opts.body_font_pt.is_finite() || opts.body_font_pt <= 0.0 {
        return Err(ConvertError::Format(
            "body font size must be a finite positive number".into(),
        ));
    }
    let spec = LayoutSpec {
        page_w,
        page_h,
        margin_pt: opts.margin_pt.clamp(18.0, 120.0),
        body_pt: opts.body_font_pt.clamp(7.0, 24.0),
    };
    let laid_out = paginate_ir(&ir_owned, &fonts, spec, token)?;
    let page_count = laid_out.pages.len();
    let bytes = emit_pdf_bytes(&laid_out, &ir_owned, &fonts, opts, token)?;

    atomic_write(output, None, |w| {
        w.write_all(&bytes)?;
        Ok(())
    })?;

    Ok(CreateReport {
        output_path: output.to_path_buf(),
        page_count,
        ocr_pages_baked: 0,
        output_bytes: bytes.len() as u64,
    })
}
