//! Error types for offline OCR model loading, preprocessing, and inference.

use rpg_io::IoError;
use rpg_model::{ModelError, PageIndex};
use rpg_pdf::PdfError;
use rpg_render::RenderError;
use thiserror::Error;

/// Errors returned by `rpg-ocr`.
#[derive(Debug, Error)]
pub enum OcrError {
    /// Resource discovery or IO error.
    #[error(transparent)]
    Io(#[from] IoError),
    /// Cooperative cancellation or model limit error.
    #[error(transparent)]
    Model(#[from] ModelError),
    /// Underlying PDF error.
    #[error(transparent)]
    Pdf(#[from] PdfError),
    /// Rasterization error while preparing a page image for OCR.
    #[error(transparent)]
    Render(#[from] RenderError),
    /// Model failed to initialize or requested compute device is unavailable.
    #[error("OCR engine initialization failed: {0}")]
    EngineInit(String),
    /// Inference failure on a specific page or image.
    #[error("OCR inference failed on page {}: {reason}", page.to_number())]
    Inference {
        /// Page index where inference failed.
        page: PageIndex,
        /// Diagnostic error detail.
        reason: String,
    },
}
