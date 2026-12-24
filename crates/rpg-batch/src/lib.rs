//! Headless Layer-3 composable batch document workflow engine for RPG (Rust PDF Glyph).
//!
//! Orchestrates single operations and multi-step pipelines across files/folders with
//! bounded worker parallelism, shared pre-loaded OCR/signing resources, cooperative
//! cancellation, dry-run preview, path-traversal guards, and JSON/CSV audit reports.
#![forbid(unsafe_code)]

pub mod discover;
pub mod error;
mod resources;
pub mod runner;
mod steps;

pub use discover::{DiscoveredInput, compute_output_path, discover_inputs, safe_child_path};
pub use error::BatchError;
pub use runner::{
    effective_concurrency, run_batch, write_batch_report_csv, write_batch_report_json,
};

use rpg_model::BatchRecipe;
use std::path::Path;

/// Load a JSON [`BatchRecipe`] from disk.
pub fn load_recipe_json(path: &Path) -> Result<BatchRecipe, BatchError> {
    let bytes = std::fs::read(path)?;
    serde_json::from_slice(&bytes)
        .map_err(|e| BatchError::InvalidRecipe(format!("failed to parse recipe JSON: {e}")))
}

/// Save a [`BatchRecipe`] to disk as pretty-printed JSON.
pub fn save_recipe_json(recipe: &BatchRecipe, path: &Path) -> Result<(), BatchError> {
    let bytes = serde_json::to_vec_pretty(recipe)
        .map_err(|e| BatchError::InvalidRecipe(format!("failed to serialize recipe JSON: {e}")))?;
    rpg_io::atomic_write(path, None, |w| {
        w.write_all(&bytes)?;
        Ok(())
    })?;
    Ok(())
}
