//! Errors emitted during PDF rasterization and scheduling.

use rpg_model::PageIndex;
use rpg_pdf::PdfError;
use thiserror::Error;

/// Errors returned by `rpg-render`.
#[derive(Debug, Error)]
pub enum RenderError {
    /// Underlying PDF access error.
    #[error(transparent)]
    Pdf(#[from] PdfError),
    /// Requested dimensions are invalid or exceed configured pixel safety limits.
    #[error("invalid render dimensions ({width}x{height}) for page {}: {reason}", page.to_number())]
    InvalidDimensions {
        /// Page index.
        page: PageIndex,
        /// Requested width in pixels.
        width: u32,
        /// Requested height in pixels.
        height: u32,
        /// Diagnostic reason.
        reason: String,
    },
    /// Underlying PDF rasterizer panicked on malformed page content (isolated cleanly).
    #[error("page {} rendering failed safely due to malformed graphics stream", .0.to_number())]
    PagePanic(PageIndex),
}
