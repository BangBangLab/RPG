//! Format export writers turning [`DocumentIr`] or [`PdfDocument`] pages into
//! Markdown, HTML5, DOCX, TXT, CSV, XLSX, PNG, JPEG, WebP, and Multi-page TIFF.

pub mod docx;
pub mod html;
pub mod images;
pub mod markdown;
pub mod tables_out;
pub mod text;

use crate::error::ConvertError;
use crate::ir::DocumentIr;
use rpg_model::{JobToken, ResourceLimits};
use rpg_render::RenderTheme;
use std::path::{Path, PathBuf};

/// Supported PDF export target formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExportFormat {
    /// GitHub-Flavored Markdown (`.md`) + optional `<stem>_assets/`.
    Markdown,
    /// Self-contained semantic HTML5 (`.html`) with embedded CSS and data-URI images.
    Html,
    /// Pure-Rust OOXML Microsoft Word document (`.docx`).
    Docx,
    /// Clean UTF-8 plain text (`.txt`).
    Text,
    /// Extracted tables as RFC 4180 CSV (`.csv`).
    Csv,
    /// Extracted tables as multi-sheet OOXML Excel workbook (`.xlsx`).
    Xlsx,
    /// Lossless per-page PNG images (`.png`).
    Png,
    /// Compressed per-page JPEG images (`.jpg`).
    Jpeg,
    /// Modern per-page WebP images (`.webp`).
    Webp,
    /// Single multi-page RGB8 TIFF archive (`.tif` / `.tiff`).
    Tiff,
}

impl ExportFormat {
    /// Parse a format identifier from CLI flag or file extension.
    pub fn parse(raw: &str) -> Result<Self, ConvertError> {
        match raw
            .trim()
            .trim_start_matches('.')
            .to_ascii_lowercase()
            .as_str()
        {
            "md" | "markdown" => Ok(Self::Markdown),
            "html" | "htm" => Ok(Self::Html),
            "docx" | "word" => Ok(Self::Docx),
            "txt" | "text" => Ok(Self::Text),
            "csv" => Ok(Self::Csv),
            "xlsx" | "excel" => Ok(Self::Xlsx),
            "png" => Ok(Self::Png),
            "jpg" | "jpeg" => Ok(Self::Jpeg),
            "webp" => Ok(Self::Webp),
            "tif" | "tiff" => Ok(Self::Tiff),
            other => Err(ConvertError::UnsupportedFormat(other.to_owned())),
        }
    }

    /// Infer export format from an output file extension if recognized.
    #[must_use]
    pub fn from_path(path: &Path) -> Option<Self> {
        path.extension()
            .and_then(|e| e.to_str())
            .and_then(|ext| Self::parse(ext).ok())
    }

    /// Canonical lowercase file extension without leading dot.
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Markdown => "md",
            Self::Html => "html",
            Self::Docx => "docx",
            Self::Text => "txt",
            Self::Csv => "csv",
            Self::Xlsx => "xlsx",
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
            Self::Tiff => "tif",
        }
    }

    /// Whether this format exports rasterized page images rather than structured `DocumentIr`.
    #[must_use]
    pub const fn is_image_format(self) -> bool {
        matches!(self, Self::Png | Self::Jpeg | Self::Webp | Self::Tiff)
    }
}

/// Configuration options for exporting a PDF document.
#[derive(Debug, Clone)]
pub struct ExportOptions {
    /// Target export format.
    pub format: ExportFormat,
    /// Page range expression (`""` exports all pages).
    pub pages: String,
    /// Render DPI for image formats (default `150.0`, clamped to `36..=600`).
    pub dpi: f32,
    /// JPEG quality (`1..=100`, default `88`).
    pub jpeg_quality: u8,
    /// Paper theme applied during image export.
    pub theme: RenderTheme,
    /// Extract embedded images when exporting Markdown/HTML/DOCX.
    pub extract_images: bool,
    /// Automatically run offline OCR on scanned pages when an `OcrEngine` is provided.
    pub auto_ocr: bool,
    /// Resource limits bounding extraction and rasterization.
    pub limits: ResourceLimits,
}

impl ExportOptions {
    /// Build default options for `format`.
    #[must_use]
    pub fn new(format: ExportFormat) -> Self {
        Self {
            format,
            pages: String::new(),
            dpi: 150.0,
            jpeg_quality: 88,
            theme: RenderTheme::Normal,
            extract_images: true,
            auto_ocr: true,
            limits: ResourceLimits::default(),
        }
    }
}

/// Summary report returned after a successful PDF export.
#[derive(Debug, Clone)]
pub struct ExportReport {
    /// Export format produced.
    pub format: ExportFormat,
    /// Primary output path (or output directory for multi-file image export).
    pub primary_output: PathBuf,
    /// All files written during export.
    pub files_written: Vec<PathBuf>,
    /// Number of PDF pages processed.
    pub pages_processed: usize,
    /// Number of structured tables exported (for CSV/XLSX/DOCX/MD/HTML).
    pub tables_exported: usize,
    /// Total output size in bytes across written files.
    pub total_bytes: u64,
}

/// Dispatch a [`DocumentIr`] export to the selected structured writer.
pub(crate) fn write_ir_export(
    ir: &DocumentIr,
    format: ExportFormat,
    output: &Path,
    token: &JobToken,
) -> Result<ExportReport, ConvertError> {
    token.check()?;
    match format {
        ExportFormat::Markdown => markdown::write_markdown(ir, output, token),
        ExportFormat::Html => html::write_html(ir, output, token),
        ExportFormat::Docx => docx::write_docx(ir, output, token),
        ExportFormat::Text => text::write_text(ir, output, token),
        ExportFormat::Csv => tables_out::write_csv(ir, output, token),
        ExportFormat::Xlsx => tables_out::write_xlsx(ir, output, token),
        ExportFormat::Png | ExportFormat::Jpeg | ExportFormat::Webp | ExportFormat::Tiff => Err(
            ConvertError::UnsupportedFormat("image formats must use the raster export path".into()),
        ),
    }
}

/// Escape text safely for XML 1.0 / HTML5 content and attribute values, stripping invalid XML control chars.
#[must_use]
pub(crate) fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 16);
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            // Strip XML 1.0 forbidden control characters while preserving \t, \n, \r.
            '\u{0000}'..='\u{0008}'
            | '\u{000B}'
            | '\u{000C}'
            | '\u{000E}'..='\u{001F}'
            | '\u{FFFE}'
            | '\u{FFFF}' => {}
            other => out.push(other),
        }
    }
    out
}

/// Strict external URI validator (`http://`, `https://`, `mailto:` only) for DOCX & PDF `/URI` actions.
#[must_use]
pub(crate) fn is_safe_external_uri(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:")
}

/// Validate that a hyperlink URL uses a safe non-executable scheme before writing HTML/Markdown links.
///
/// Explicitly blocks `javascript:`, `vbscript:`, `data:`, `file:`, and UNC/protocol-relative `//` or `\\`.
#[must_use]
pub(crate) fn is_safe_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return false;
    }
    if is_safe_external_uri(trimmed) || trimmed.starts_with('#') {
        return true;
    }
    // Reject protocol-relative URLs and Windows UNC paths (`//host/share`, `\\host\share`).
    if trimmed.starts_with("//") || trimmed.starts_with("\\\\") {
        return false;
    }
    !trimmed.contains(':')
}
