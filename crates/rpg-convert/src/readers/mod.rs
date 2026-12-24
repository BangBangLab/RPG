//! Input document readers turning Markdown, HTML, DOCX/DOC, CSV, XLSX/XLS/ODS,
//! and plain text into the unified [`DocumentIr`].

pub(crate) mod assets;
pub mod docx;
pub mod html;
pub mod markdown;
pub mod spreadsheet;

use crate::error::ConvertError;
use crate::ir::{DocumentIr, IrBlock, IrInline, IrMeta};
use rpg_model::JobToken;
use std::fs::File;
use std::io::Read;
use std::path::Path;

/// Hard file-size cap for untrusted document inputs (64 MiB).
pub(crate) const MAX_INPUT_BYTES: u64 = 64 * 1024 * 1024;

/// Supported non-PDF input formats that can be converted into a PDF.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InputFormat {
    /// GitHub-Flavored Markdown (`.md`, `.markdown`).
    Markdown,
    /// HTML document (`.html`, `.htm`).
    Html,
    /// Word document (`.docx`, `.doc`).
    Docx,
    /// Comma-separated values (`.csv`).
    Csv,
    /// Excel / OpenDocument spreadsheet (`.xlsx`, `.xls`, `.ods`, `.xlsb`).
    Spreadsheet,
    /// Plain UTF-8 / GBK text (`.txt`).
    Text,
    /// Raster or vector image (`.png`, `.jpg`, `.jpeg`, `.webp`, `.bmp`, `.tif`, `.tiff`, `.svg`).
    Image,
}

impl InputFormat {
    /// Detect input format from file extension.
    pub fn from_path(path: &Path) -> Result<Self, ConvertError> {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        match ext.as_str() {
            "md" | "markdown" | "mdown" => Ok(Self::Markdown),
            "html" | "htm" | "xhtml" => Ok(Self::Html),
            "docx" | "doc" => Ok(Self::Docx),
            "csv" => Ok(Self::Csv),
            "xlsx" | "xls" | "ods" | "xlsb" => Ok(Self::Spreadsheet),
            "txt" | "log" => Ok(Self::Text),
            "png" | "jpg" | "jpeg" | "webp" | "bmp" | "tif" | "tiff" | "svg" => Ok(Self::Image),
            other => Err(ConvertError::UnsupportedFormat(format!(
                "unsupported input extension `.{other}`"
            ))),
        }
    }
}

/// Read raw bytes from `path` via a bounded `take()` reader enforcing [`MAX_INPUT_BYTES`].
pub(crate) fn read_bounded_bytes(path: &Path) -> Result<Vec<u8>, ConvertError> {
    let file = File::open(path)?;
    let mut buf = Vec::new();
    file.take(MAX_INPUT_BYTES.saturating_add(1))
        .read_to_end(&mut buf)?;
    if buf.len() as u64 > MAX_INPUT_BYTES {
        return Err(ConvertError::InputLimit(format!(
            "{} exceeds max input size of {} MiB",
            path.display(),
            MAX_INPUT_BYTES / (1024 * 1024)
        )));
    }
    Ok(buf)
}

/// Decode raw text bytes as UTF-8 (handling UTF-8/UTF-16 BOMs) with GB18030 fallback.
#[must_use]
pub(crate) fn decode_text_bytes(bytes: &[u8]) -> String {
    if let Some((enc, bom_len)) = encoding_rs::Encoding::for_bom(bytes) {
        let (cow, _, _) = enc.decode(&bytes[bom_len..]);
        return cow.into_owned();
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_owned();
    }
    let (cow, _, _) = encoding_rs::GB18030.decode(bytes);
    cow.into_owned()
}

/// Parse a structured document file (`Markdown`, `HTML`, `DOCX`, `CSV`, `XLSX/ODS`, `TXT`) into [`DocumentIr`].
pub fn read_document_to_ir(path: &Path, token: &JobToken) -> Result<DocumentIr, ConvertError> {
    token.check()?;
    let format = InputFormat::from_path(path)?;
    let stem_title = path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(ToOwned::to_owned);
    let mut ir = match format {
        InputFormat::Markdown => markdown::read_markdown_file(path, token)?,
        InputFormat::Html => html::read_html_file(path, token)?,
        InputFormat::Docx => docx::read_docx_file(path, token)?,
        InputFormat::Csv => spreadsheet::read_csv_file(path, token)?,
        InputFormat::Spreadsheet => spreadsheet::read_workbook_file(path, token)?,
        InputFormat::Text => read_plain_text_file(path, token)?,
        InputFormat::Image => {
            return Err(ConvertError::UnsupportedFormat(
                "image files use the direct image-to-PDF pipeline".into(),
            ));
        }
    };
    if ir.meta.title.is_none() {
        ir.meta.title = stem_title;
    }
    Ok(ir)
}

fn read_plain_text_file(path: &Path, token: &JobToken) -> Result<DocumentIr, ConvertError> {
    token.check()?;
    let bytes = read_bounded_bytes(path)?;
    let text = decode_text_bytes(&bytes);
    let mut blocks = Vec::new();
    let mut para = String::new();

    for line in text.lines() {
        if line.trim().is_empty() {
            if !para.is_empty() {
                blocks.push(IrBlock::Paragraph(vec![IrInline::plain(std::mem::take(
                    &mut para,
                ))]));
            }
        } else {
            if !para.is_empty() {
                para.push('\n');
            }
            para.push_str(line);
        }
    }
    if !para.is_empty() {
        blocks.push(IrBlock::Paragraph(vec![IrInline::plain(para)]));
    }

    Ok(DocumentIr {
        meta: IrMeta::default(),
        blocks,
        assets: Vec::new(),
    })
}
