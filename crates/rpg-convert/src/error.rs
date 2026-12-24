//! Error types for bidirectional PDF format conversion (`rpg-convert`).

use rpg_io::IoError;
use rpg_model::ModelError;
use rpg_ocr::OcrError;
use rpg_pdf::PdfError;
use rpg_render::RenderError;
use rpg_text::TextError;
use thiserror::Error;

/// Unified conversion error emitted across readers, writers, and PDF emission.
#[derive(Debug, Error)]
pub enum ConvertError {
    /// Operation cancelled cooperatively via [`rpg_model::JobToken`].
    #[error("conversion cancelled")]
    Cancelled,
    /// Underlying PDF parsing or write error.
    #[error(transparent)]
    Pdf(#[from] PdfError),
    /// Page rasterization error.
    #[error(transparent)]
    Render(#[from] RenderError),
    /// Structured text extraction error.
    #[error(transparent)]
    Text(#[from] TextError),
    /// Offline OCR error.
    #[error(transparent)]
    Ocr(#[from] OcrError),
    /// Filesystem or atomic write I/O error.
    #[error(transparent)]
    Io(#[from] IoError),
    /// Standard I/O error.
    #[error("I/O error: {0}")]
    StdIo(#[from] std::io::Error),
    /// Invalid page range or domain parameter.
    #[error(transparent)]
    Model(ModelError),
    /// Unsupported or unrecognized input/output format.
    #[error("unsupported format: {0}")]
    UnsupportedFormat(String),
    /// Untrusted input exceeded a safety limit (file size, cell count, pixel budget).
    #[error("input limit exceeded: {0}")]
    InputLimit(String),
    /// Format-specific encoding or decoding failure.
    #[error("{0}")]
    Format(String),
}

impl From<ModelError> for ConvertError {
    fn from(err: ModelError) -> Self {
        match err {
            ModelError::Cancelled => Self::Cancelled,
            other => Self::Model(other),
        }
    }
}
