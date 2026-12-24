//! Error types for the `rpg-diff` comparison engine.

use rpg_io::IoError;
use rpg_model::ModelError;
use rpg_ocr::OcrError;
use rpg_pdf::PdfError;
use rpg_render::RenderError;
use rpg_text::TextError;
use thiserror::Error;

/// Errors returned by PDF comparison and diff report generation operations.
#[derive(Debug, Error)]
pub enum DiffError {
    /// Underlying filesystem or IO error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// Bounded IO / atomic write error.
    #[error("storage error: {0}")]
    Storage(#[from] IoError),
    /// Domain model or cancellation error.
    #[error("model error: {0}")]
    Model(#[from] ModelError),
    /// PDF document parsing error.
    #[error("PDF error: {0}")]
    Pdf(#[from] PdfError),
    /// Page rasterization error.
    #[error("render error: {0}")]
    Render(#[from] RenderError),
    /// Native text extraction error.
    #[error("text extraction error: {0}")]
    Text(#[from] TextError),
    /// Offline OCR fallback error.
    #[error("OCR error: {0}")]
    Ocr(#[from] OcrError),
    /// Report formatting or serialization failure.
    #[error("diff report error: {0}")]
    Report(String),
}
