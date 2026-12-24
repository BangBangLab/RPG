//! PDF-to-`DocumentIr` extraction pipeline with optional scanned-page OCR fallback.

pub mod structure;
pub mod tables;

use crate::error::ConvertError;
use crate::ir::{DocumentIr, IrAsset, IrBlock, IrMeta};
use image::{ColorType, ImageEncoder};
use rpg_model::{JobToken, PageRangeSpec, PageTextLayer, ResourceLimits};
use rpg_ocr::{OcrEngine, recognize_page};
use rpg_pdf::PdfDocument;
use rpg_text::{SpanStyle, StructuredPage, StyledLine, StyledSpan, extract_page_structured};

/// Options controlling PDF-to-`DocumentIr` structural reconstruction.
#[derive(Debug, Clone)]
pub struct PdfToIrOptions {
    /// Page range expression (e.g., `"1-5, 8"` or empty for all pages).
    pub pages: String,
    /// Whether to extract embedded raster images into `DocumentIr::assets`.
    pub extract_images: bool,
    /// Automatically run offline OCR on scanned/image-only pages when an `OcrEngine` is supplied.
    pub auto_ocr: bool,
    /// Insert [`IrBlock::PageBreak`] between consecutive extracted pages.
    pub insert_page_breaks: bool,
    /// Resource limits bounding per-page extraction and OCR.
    pub limits: ResourceLimits,
}

impl Default for PdfToIrOptions {
    fn default() -> Self {
        Self {
            pages: String::new(),
            extract_images: true,
            auto_ocr: true,
            insert_page_breaks: true,
            limits: ResourceLimits::default(),
        }
    }
}

/// Extract a structured [`DocumentIr`] from `doc` across the requested pages.
pub fn pdf_to_ir(
    doc: &PdfDocument,
    opts: &PdfToIrOptions,
    ocr_engine: Option<&OcrEngine>,
    token: &JobToken,
) -> Result<DocumentIr, ConvertError> {
    let selected = PageRangeSpec::parse(&opts.pages, doc.page_count())?;
    let meta = doc.metadata();
    let mut ir = DocumentIr {
        meta: IrMeta {
            title: meta.title.clone(),
            author: meta.author.clone(),
            subject: meta.subject.clone(),
            source_pages: selected.pages().len(),
        },
        blocks: Vec::new(),
        assets: Vec::new(),
    };

    for (pos, &page) in selected.pages().iter().enumerate() {
        token.check()?;
        let mut structured = extract_page_structured(doc, page, opts.extract_images, &opts.limits)?;

        if structured.is_likely_scanned
            && opts.auto_ocr
            && let Some(engine) = ocr_engine
        {
            token.check()?;
            if let Ok(ocr_res) = recognize_page(engine, doc, page, &opts.limits)
                && !ocr_res.layer.lines.is_empty()
            {
                structured.lines = ocr_layer_to_styled_lines(&ocr_res.layer);
                structured.is_likely_scanned = false;
            }
        }

        let page_assets = register_page_assets(&mut ir.assets, &structured, page.to_number().get());
        let detected_tables = tables::detect_page_tables(&structured);
        let page_blocks =
            structure::reconstruct_page_blocks(&structured, &detected_tables, &page_assets);

        if pos > 0 && opts.insert_page_breaks && !ir.blocks.is_empty() && !page_blocks.is_empty() {
            ir.blocks.push(IrBlock::PageBreak);
        }
        ir.blocks.extend(page_blocks);
    }

    Ok(ir)
}

fn ocr_layer_to_styled_lines(layer: &PageTextLayer) -> Vec<StyledLine> {
    layer
        .lines
        .iter()
        .filter(|l| !l.text.trim().is_empty())
        .map(|l| {
            let fs = l.font_size_pt.clamp(6.0, 72.0);
            let style = SpanStyle {
                font_size_pt: fs,
                ..SpanStyle::default()
            };
            StyledLine {
                rect: l.rect,
                baseline_y: l.rect.y1,
                spans: vec![StyledSpan {
                    text: l.text.clone(),
                    rect: l.rect,
                    style,
                }],
                font_size_pt: fs,
                is_vertical: l.direction == rpg_model::WritingDirection::Vertical,
            }
        })
        .collect()
}

/// Asset placement record linking an extracted PDF raster image to its `DocumentIr::assets` index.
pub(crate) struct PlacedAsset {
    pub asset_idx: usize,
    pub rect: rpg_model::PageRect,
    pub alt: String,
}

fn register_page_assets(
    assets: &mut Vec<IrAsset>,
    page: &StructuredPage,
    page_num: u32,
) -> Vec<PlacedAsset> {
    let mut placed = Vec::new();
    for (idx, img) in page.images.iter().enumerate() {
        // Skip full-page background scan bitmaps when OCR/native text exists on top.
        let page_area = (page.width_pt * page.height_pt).max(1.0);
        if !page.lines.is_empty() && img.rect.area() / page_area > 0.88 {
            continue;
        }
        let mut png_bytes = Vec::new();
        if image::codecs::png::PngEncoder::new(&mut png_bytes)
            .write_image(&img.rgb, img.width, img.height, ColorType::Rgb8.into())
            .is_err()
        {
            continue;
        }
        let asset_idx = assets.len();
        let filename = format!("page-{page_num:04}-img-{:02}.png", idx + 1);
        assets.push(IrAsset {
            filename,
            mime: "image/png".into(),
            width: img.width,
            height: img.height,
            bytes: png_bytes,
        });
        placed.push(PlacedAsset {
            asset_idx,
            rect: img.rect,
            alt: format!("Page {page_num} Figure {}", idx + 1),
        });
    }
    placed
}
