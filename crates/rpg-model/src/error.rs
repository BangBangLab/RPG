//! Error types for pure domain model operations.

use thiserror::Error;

/// Errors emitted by `rpg-model` validation and cooperative cancellation.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ModelError {
    /// A cooperative cancellation token was triggered.
    #[error("operation cancelled")]
    Cancelled,
    /// A page index or user-supplied page range was out of bounds or malformed.
    #[error("invalid page range: {0}")]
    InvalidPageRange(String),
    /// A configured security/resource budget was exceeded.
    #[error("resource limit exceeded: {0}")]
    LimitExceeded(String),
}
