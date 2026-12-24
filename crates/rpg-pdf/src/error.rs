//! Error types for PDF parsing, decryption, and incremental saving.

use rpg_io::IoError;
use rpg_model::{ModelError, PageIndex};
use thiserror::Error;

/// Errors emitted by `rpg-pdf`.
#[derive(Debug, Error)]
pub enum PdfError {
    /// Underlying IO failure.
    #[error(transparent)]
    Io(#[from] IoError),
    /// Domain/model validation error.
    #[error(transparent)]
    Model(#[from] ModelError),
    /// PDF is encrypted and requires a password (or the provided password was wrong).
    #[error("PDF is password-protected or password is incorrect")]
    PasswordRequired,
    /// PDF structure is malformed or unsupported.
    #[error("invalid or unsupported PDF: {0}")]
    Invalid(String),
    /// Requested page index does not exist.
    #[error("page {} out of range (document has {total} pages)", page.to_number())]
    PageOutOfRange {
        /// Requested 0-based page index.
        page: PageIndex,
        /// Actual page count.
        total: usize,
    },
    /// Operation is unsupported on this PDF variant (e.g., incremental save on encrypted PDF).
    #[error("unsupported operation: {0}")]
    Unsupported(String),
}
