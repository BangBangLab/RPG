//! Error types for pure-Rust PDF security, digital signing, and verification.

use rpg_pdf::PdfError;
use thiserror::Error;

/// Unified error type returned by `rpg-security` operations.
#[derive(Debug, Error)]
pub enum SecurityError {
    /// Underlying PDF parsing, encryption, or incremental-write failure.
    #[error("PDF security error: {0}")]
    Pdf(#[from] PdfError),

    /// Zero-copy backing or atomic-copy I/O failure.
    #[error("backing I/O error: {0}")]
    BackingIo(#[from] rpg_io::IoError),

    /// Filesystem or atomic I/O failure.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// PKCS#12 keystore decode/encode or wrong passphrase error.
    #[error("PKCS#12 keystore error: {0}")]
    Pkcs12(String),

    /// X.509 certificate parsing, generation, or validation error.
    #[error("certificate error: {0}")]
    Certificate(String),

    /// Cryptographic key, digest, or CMS signing/verification error.
    #[error("cryptographic error: {0}")]
    Crypto(String),

    /// Invalid encryption/signing parameters or unsupported algorithm.
    #[error("invalid security policy: {0}")]
    InvalidPolicy(String),

    /// Target document is certified with DocMDP `/P 1` (no further changes allowed).
    #[error("document is locked by DocMDP certification (/P 1): {0}")]
    DocMdpLocked(String),
}
