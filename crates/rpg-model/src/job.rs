//! Cooperative cancellation tokens and progress snapshots for background tasks.

use crate::error::ModelError;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// Cloneable cancellation token shared between UI/CLI callers and background workers.
#[derive(Debug, Clone, Default)]
pub struct JobToken {
    cancelled: Arc<AtomicBool>,
}

impl JobToken {
    /// Create a fresh, active token.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Signal cancellation to any worker observing this token.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    /// Returns `true` once [`Self::cancel`] has been called.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// Return `Err(ModelError::Cancelled)` if cancelled.
    pub fn check(&self) -> Result<(), ModelError> {
        if self.is_cancelled() {
            Err(ModelError::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// Progress snapshot reported by long-running tasks (search, OCR, batch save).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct JobProgress {
    /// Number of completed units (e.g., pages).
    pub completed: usize,
    /// Total planned units (0 if indeterminate).
    pub total: usize,
    /// Short human-readable status message.
    pub message: String,
}

impl JobProgress {
    /// Completion ratio clamped to `[0.0, 1.0]`.
    #[must_use]
    pub fn fraction(&self) -> f32 {
        if self.total == 0 {
            0.0
        } else {
            (self.completed as f32 / self.total as f32).clamp(0.0, 1.0)
        }
    }
}
