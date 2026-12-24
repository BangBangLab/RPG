//! Pure-Rust, zero-unsafe, offline bidirectional PDF conversion engine for RPG.
//!
//! Supports:
//! - **Export PDF →**: Markdown (GFM), HTML5, OOXML Word (`.docx`), Plain Text (`.txt`),
//!   Extracted Tables (`.csv`, `.xlsx`), and Images (`.png`, `.jpg`, `.webp`, Multi-page `.tif`).
//! - **Create PDF ←**: Markdown, HTML, DOCX/DOC, CSV, XLSX/XLS/ODS, Plain Text, and
//!   Images / Multi-page TIFF / Vector SVG (with optional offline PP-OCRv6 searchable text layer).
#![forbid(unsafe_code)]

pub mod error;
pub mod ir;
pub mod pdf_in;
pub mod pdf_out;
pub mod readers;
pub(crate) mod svg_util;
pub mod writers;

pub use error::ConvertError;
pub use ir::{ColumnAlign, DocumentIr, IrAsset, IrBlock, IrInline, IrMeta, IrTable};
pub use pdf_in::{PdfToIrOptions, pdf_to_ir};
pub use pdf_out::{
    CreateOptions, CreateReport, PageSizePreset, PdfAExportOptions, PdfAExportReport,
    export_pdf_to_pdfa, guess_mime_from_path, images_to_pdf, ir_to_pdf,
};
pub use readers::{InputFormat, read_document_to_ir};
pub use writers::{ExportFormat, ExportOptions, ExportReport};

use rpg_model::{JobToken, PdfAAssociationKind, PdfAAttachment};
use rpg_ocr::OcrEngine;
use rpg_pdf::PdfDocument;
use std::path::{Path, PathBuf};

/// Export `doc` to the format configured in `opts` at `output`.
pub fn export_pdf(
    doc: &PdfDocument,
    opts: &ExportOptions,
    ocr_engine: Option<&OcrEngine>,
    output: &Path,
    token: &JobToken,
) -> Result<ExportReport, ConvertError> {
    token.check()?;
    if opts.format.is_image_format() {
        return writers::images::export_pdf_images(doc, opts, output, token);
    }

    let ir_opts = PdfToIrOptions {
        pages: opts.pages.clone(),
        extract_images: opts.extract_images
            && matches!(
                opts.format,
                ExportFormat::Markdown | ExportFormat::Html | ExportFormat::Docx
            ),
        auto_ocr: opts.auto_ocr,
        insert_page_breaks: true,
        limits: opts.limits,
    };
    let ir = pdf_to_ir(doc, &ir_opts, ocr_engine, token)?;
    writers::write_ir_export(&ir, opts.format, output, token)
}

/// Create a PDF at `output` from one or more input files (document or images/TIFF/SVG).
///
/// If all inputs are image formats (`.png`, `.jpg`, `.webp`, `.bmp`, `.tif`, `.svg`),
/// they are assembled into a multi-page image/vector PDF (optionally OCR'd into a
/// searchable PDF when `opts.ocr_images` is true). Otherwise a single structured document
/// (`.md`, `.html`, `.docx`, `.doc`, `.csv`, `.xlsx`, `.xls`, `.ods`, `.txt`) is parsed
/// into [`DocumentIr`] and typeset via `krilla`.
pub fn create_pdf(
    inputs: &[PathBuf],
    opts: &CreateOptions,
    ocr_engine: Option<&OcrEngine>,
    output: &Path,
    token: &JobToken,
) -> Result<CreateReport, ConvertError> {
    token.check()?;
    if inputs.is_empty() {
        return Err(ConvertError::Format("no input files provided".into()));
    }
    let mut eff_opts = opts.clone();
    if eff_opts.embed_source_in_pdfa3
        && eff_opts
            .pdfa_level
            .is_some_and(rpg_model::PdfALevel::allows_embedded_files)
    {
        for p in inputs {
            let name = p
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("source")
                .to_owned();
            eff_opts.pdfa_attachments.push(PdfAAttachment {
                path: p.clone(),
                mime_type: guess_mime_from_path(p).to_owned(),
                description: format!("Original source document ({name})"),
                relationship: PdfAAssociationKind::Source,
            });
        }
    }

    let all_images = inputs
        .iter()
        .all(|p| matches!(InputFormat::from_path(p), Ok(InputFormat::Image)));
    if all_images {
        return images_to_pdf(inputs, &eff_opts, ocr_engine, output, token);
    }
    if inputs.len() == 1 {
        let ir = read_document_to_ir(&inputs[0], token)?;
        return ir_to_pdf(&ir, &eff_opts, output, token);
    }

    // Multiple structured documents: concatenate their IR blocks separated by PageBreaks.
    let mut combined = DocumentIr::default();
    for (idx, path) in inputs.iter().enumerate() {
        token.check()?;
        let mut ir = read_document_to_ir(path, token)?;
        let asset_offset = combined.assets.len();
        if asset_offset > 0 {
            shift_asset_indices(&mut ir.blocks, asset_offset);
        }
        if idx > 0 && !combined.blocks.is_empty() && !ir.blocks.is_empty() {
            combined.blocks.push(IrBlock::PageBreak);
        }
        if combined.meta.title.is_none() {
            combined.meta.title = ir.meta.title;
        }
        combined.blocks.extend(ir.blocks);
        combined.assets.extend(ir.assets);
    }
    ir_to_pdf(&combined, &eff_opts, output, token)
}

fn shift_asset_indices(blocks: &mut [IrBlock], offset: usize) {
    for block in blocks {
        match block {
            IrBlock::Image { asset_idx, .. } => *asset_idx += offset,
            IrBlock::BlockQuote(children) => shift_asset_indices(children, offset),
            IrBlock::List { items, .. } => {
                for item in items {
                    shift_asset_indices(item, offset);
                }
            }
            _ => {}
        }
    }
}
