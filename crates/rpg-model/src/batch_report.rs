//! Pure domain models for batch workflow execution status, live progress events,
//! and aggregate summary reports.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Execution status of a single batch queue item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BatchItemStatus {
    /// Queued and not yet started.
    Pending,
    /// Actively executing on a worker thread.
    Running,
    /// Completed successfully (or planned in dry-run mode).
    Succeeded,
    /// Skipped (e.g. cancelled before start or halted after earlier error).
    Skipped,
    /// Failed with a descriptive error message.
    Failed(String),
}

/// Per-file outcome record emitted by the batch execution engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchItemResult {
    /// Zero-based queue index.
    pub index: usize,
    /// Source file path processed.
    pub input_path: PathBuf,
    /// Emitted output file path(s), if any.
    pub output_paths: Vec<PathBuf>,
    /// Final execution status.
    pub status: BatchItemStatus,
    /// Number of pipeline steps completed for this file.
    pub steps_completed: usize,
    /// Wall-clock duration in milliseconds.
    pub elapsed_ms: u64,
    /// Human-readable diagnostic summary (e.g. `"PDF/A-2u compliant"`, `"2 signatures valid"`).
    pub detail: String,
}

/// Live progress event streamed from `rpg-batch` to CLI or Desktop UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BatchEvent {
    /// Batch execution started with `total_items` queued tasks.
    Started {
        /// Total queued input items.
        total_items: usize,
    },
    /// Worker began processing item `index`.
    ItemStarted {
        /// Zero-based item index.
        index: usize,
        /// Input file path.
        input_path: PathBuf,
    },
    /// Worker began a specific pipeline step on item `index`.
    ItemStepProgress {
        /// Zero-based item index.
        index: usize,
        /// Zero-based step index inside the recipe.
        step_index: usize,
        /// Display name of the active step.
        step_name: String,
    },
    /// Worker finished processing item `index`.
    ItemFinished {
        /// Completed per-file result record.
        result: BatchItemResult,
    },
    /// Entire batch run completed (or stopped after cancellation).
    Completed {
        /// Final aggregate report.
        summary: BatchSummaryReport,
    },
}

/// Aggregate execution summary for an entire batch run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchSummaryReport {
    /// Name of the executed recipe.
    pub recipe_name: String,
    /// Total items discovered.
    pub total_items: usize,
    /// Count of succeeded items.
    pub succeeded: usize,
    /// Count of skipped items.
    pub skipped: usize,
    /// Count of failed items.
    pub failed: usize,
    /// Whether cooperative cancellation interrupted the run.
    pub cancelled: bool,
    /// Whether this run was a dry-run preview.
    pub dry_run: bool,
    /// Total wall-clock elapsed time in milliseconds.
    pub elapsed_ms: u64,
    /// Ordered per-file result rows.
    pub items: Vec<BatchItemResult>,
}
