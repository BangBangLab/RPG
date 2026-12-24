//! Error types for editing transactions and incremental save commits.

use rpg_io::IoError;
use rpg_pdf::PdfError;
use thiserror::Error;

/// Errors emitted by `rpg-edit`.
#[derive(Debug, Error)]
pub enum EditError {
    /// Underlying PDF save/incremental update error.
    #[error(transparent)]
    Pdf(#[from] PdfError),
    /// Atomic filesystem I/O error.
    #[error(transparent)]
    Io(#[from] IoError),
    /// Save requested when there are no uncommitted changes to write.
    #[error("no pending edits to save")]
    NothingToSave,
}
