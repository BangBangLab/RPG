//! Error types for the `rpg-batch` headless workflow engine.

use rpg_convert::ConvertError;
use rpg_io::IoError;
use rpg_model::ModelError;
use rpg_ocr::OcrError;
use rpg_pdf::PdfError;
use rpg_render::RenderError;
use rpg_security::SecurityError;
use rpg_text::TextError;
use thiserror::Error;

/// Errors returned while validating, discovering, or executing a batch workflow.
#[derive(Debug, Error)]
pub enum BatchError {
    /// Filesystem I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// Storage / atomic write error.
    #[error("storage error: {0}")]
    Storage(#[from] IoError),
    /// Domain model or cancellation error.
    #[error("model error: {0}")]
    Model(#[from] ModelError),
    /// PDF parsing or incremental update error.
    #[error("PDF error: {0}")]
    Pdf(#[from] PdfError),
    /// Format conversion or PDF/A export error.
    #[error("conversion error: {0}")]
    Convert(#[from] ConvertError),
    /// Encryption or digital signature error.
    #[error("security error: {0}")]
    Security(#[from] SecurityError),
    /// Offline OCR engine error.
    #[error("OCR error: {0}")]
    Ocr(#[from] OcrError),
    /// Page rasterization error.
    #[error("render error: {0}")]
    Render(#[from] RenderError),
    /// Text extraction / search error.
    #[error("text error: {0}")]
    Text(#[from] TextError),
    /// Invalid or empty batch recipe configuration.
    #[error("invalid batch recipe: {0}")]
    InvalidRecipe(String),
    /// Rejected path traversal or self-overwrite output path.
    #[error("unsafe output path: {0}")]
    UnsafePath(String),
    /// Batch report serialization error.
    #[error("batch report error: {0}")]
    Report(String),
}
