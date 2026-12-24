//! Prepare a PDF page as a clean, bounded RGB8 raster image for PP-OCRv6.

use crate::error::OcrError;
use rpg_model::{PageIndex, ResourceLimits};
use rpg_pdf::PdfDocument;
use rpg_render::{RenderTheme, rasterize_page};

/// Maximum long-edge raster pixels fed into OCR to keep memory & latency bounded.
const MAX_OCR_LONG_EDGE: f32 = 2400.0;

/// Prepared RGB8 page image plus its exact pixels-per-point scale factor.
pub struct PageRasterInput {
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// Packed RGB8 bytes (`width * height * 3`).
    pub rgb: Vec<u8>,
    /// Exact pixels-per-PDF-point ratio used to map OCR coordinates back to `PagePoint`.
    pub scale: f32,
}

/// Rasterize `page` at `dpi` (auto-capped to safety limits) and composite onto opaque white RGB8.
pub fn prepare_page_for_ocr(
    doc: &PdfDocument,
    page: PageIndex,
    dpi: u16,
    limits: &ResourceLimits,
) -> Result<PageRasterInput, OcrError> {
    let metrics = doc.page_metrics(page)?;
    let long_pt = metrics.width_pt.max(metrics.height_pt).max(1.0);
    let desired_scale = f32::from(dpi.clamp(150, 360)) / 72.0;
    let max_edge_scale = MAX_OCR_LONG_EDGE / long_pt;
    let pixel_budget_scale =
        ((limits.max_page_pixels as f32) / (metrics.width_pt * metrics.height_pt).max(1.0)).sqrt();
    let scale = desired_scale
        .min(max_edge_scale)
        .min(pixel_budget_scale)
        .max(0.5);

    // Exclude annotations/form widgets so OCR recognizes pure page content.
    let bitmap = rasterize_page(doc, page, scale, RenderTheme::Normal, false, limits)?;
    let rgb = bitmap.to_rgb8();

    Ok(PageRasterInput {
        width: bitmap.width,
        height: bitmap.height,
        rgb,
        scale: bitmap.key.scale(),
    })
}
