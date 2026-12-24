//! IO and resource discovery errors.

use std::path::PathBuf;
use thiserror::Error;

/// Errors returned by `rpg-io`.
#[derive(Debug, Error)]
pub enum IoError {
    /// Underlying operating system IO failure.
    #[error("I/O error on `{path}`: {source}")]
    Fs {
        /// Associated file or directory path.
        path: PathBuf,
        /// Underlying standard library error.
        #[source]
        source: std::io::Error,
    },
    /// Generic OS error without a specific path.
    #[error("I/O error: {0}")]
    Generic(#[from] std::io::Error),
    /// Target path is not a readable regular file or is empty.
    #[error("invalid PDF file `{path}`: {reason}")]
    InvalidFile {
        /// Offending path.
        path: PathBuf,
        /// Diagnostic reason.
        reason: String,
    },
    /// File was modified on disk between open and save.
    #[error("file `{0}` was modified externally since it was opened")]
    ExternalModification(PathBuf),
    /// Required resource (OCR model / font) missing or failed SHA-256 integrity check.
    #[error("resource error: {0}")]
    Resource(String),
}
