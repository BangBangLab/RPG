//! Error types for PDF text extraction and search queries.

use rpg_model::PageIndex;
use rpg_pdf::PdfError;
use thiserror::Error;

/// Errors emitted by `rpg-text`.
#[derive(Debug, Error)]
pub enum TextError {
    /// Underlying PDF access error.
    #[error(transparent)]
    Pdf(#[from] PdfError),
    /// Invalid regular expression supplied to full-text search.
    #[error("invalid search regex: {0}")]
    InvalidRegex(#[from] regex::Error),
    /// Text interpreter panicked on malformed page stream (safely isolated).
    #[error("text extraction failed safely on page {}", .0.to_number())]
    PagePanic(PageIndex),
}
