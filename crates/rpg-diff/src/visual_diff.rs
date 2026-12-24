//! Pixel-level visual diff engine producing perceptual RGBA heatmaps and clustered diff regions.

use crate::error::DiffError;
use rpg_model::{PageIndex, PageRect, ResourceLimits, VisualDiffRegion};
use rpg_pdf::PdfDocument;
use rpg_render::{RenderTheme, TileBitmap, rasterize_page};
use std::collections::VecDeque;

const CELL_SIZE: usize = 16;

/// Rendered RGBA visual diff heatmap + clustered change regions for one aligned page pair.
#[derive(Debug, Clone)]
pub struct VisualHeatmap {
    /// Heatmap image width in pixels.
    pub width: u32,
    /// Heatmap image height in pixels.
    pub height: u32,
    /// Straight RGBA8 heatmap pixels (dimmed page context + vivid diff highlights).
    pub rgba: Vec<u8>,
    /// Visual similarity percentage (`0.0..=100.0`).
    pub similarity_pct: f32,
    /// Fraction of pixels exceeding `pixel_threshold` (`0.0..=1.0`).
    pub changed_pixel_ratio: f32,
    /// Clustered bounding boxes of visual differences in display PDF points.
    pub regions: Vec<VisualDiffRegion>,
}

/// Render and compare two PDF pages pixel-by-pixel, emitting an RGBA heatmap and diff regions.
///
/// Automatically computes a shared safe DPI so the union canvas `max(w_a, w_b) × max(h_a, h_b)`
/// stays strictly within `limits.max_page_pixels` even for extreme mismatched aspect ratios.
pub fn render_visual_diff_heatmap(
    doc_a: &PdfDocument,
    page_a: PageIndex,
    doc_b: &PdfDocument,
    page_b: PageIndex,
    dpi: f32,
    pixel_threshold: u8,
    limits: &ResourceLimits,
) -> Result<VisualHeatmap, DiffError> {
    let metrics_a = doc_a.page_metrics(page_a)?;
    let metrics_b = doc_b.page_metrics(page_b)?;
    let pt_w = metrics_a.width_pt.max(metrics_b.width_pt).max(1.0);
    let pt_h = metrics_a.height_pt.max(metrics_b.height_pt).max(1.0);

    // Clamp common DPI so BOTH pages use the exact same scale and union canvas never exceeds budget!
    let mut eff_dpi = if dpi.is_finite() {
        dpi.clamp(36.0, 300.0)
    } else {
        120.0
    };
    let est_px = ((pt_w as f64 * f64::from(eff_dpi) / 72.0).ceil())
        * ((pt_h as f64 * f64::from(eff_dpi) / 72.0).ceil());
    let max_px = (limits.max_page_pixels as f64).max(65_536.0);
    if est_px > max_px {
        let factor = (max_px / est_px).sqrt() * 0.95;
        eff_dpi = (f64::from(eff_dpi) * factor).max(18.0) as f32;
    }

    let scale = eff_dpi / 72.0;
    let rast_a = rasterize_page(doc_a, page_a, scale, RenderTheme::Normal, true, limits)?;
    let rast_b = rasterize_page(doc_b, page_b, scale, RenderTheme::Normal, true, limits)?;
    diff_raster_bitmaps(&rast_a, &rast_b, pt_w, pt_h, pixel_threshold, limits)
}

/// Compare two already-rasterized page bitmaps directly (zero redundant rasterization).
#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
pub fn diff_raster_bitmaps(
    rast_a: &TileBitmap,
    rast_b: &TileBitmap,
    pt_w: f32,
    pt_h: f32,
    pixel_threshold: u8,
    limits: &ResourceLimits,
) -> Result<VisualHeatmap, DiffError> {
    let w = rast_a.width.max(rast_b.width).max(1);
    let h = rast_a.height.max(rast_b.height).max(1);
    let total_px = u64::from(w)
        .checked_mul(u64::from(h))
        .ok_or_else(|| DiffError::Report("visual diff dimensions overflow".into()))?;
    if total_px > limits.max_page_pixels {
        return Err(DiffError::Report(format!(
            "visual diff canvas {w}x{h} ({total_px} px) exceeds pixel limit {}",
            limits.max_page_pixels
        )));
    }
    let w_us = w as usize;
    let h_us = h as usize;
    let buf_len = w_us
        .checked_mul(h_us)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| DiffError::Report("visual diff buffer size overflow".into()))?;

    let grid_w = w_us.div_ceil(CELL_SIZE);
    let grid_h = h_us.div_ceil(CELL_SIZE);
    let grid_len = grid_w
        .checked_mul(grid_h)
        .ok_or_else(|| DiffError::Report("visual diff grid overflow".into()))?;
    let mut cell_hits = vec![0u32; grid_len];
    let mut cell_delta_sum = vec![0u64; grid_len];

    let mut rgba = vec![255u8; buf_len];
    let mut changed_px = 0u64;
    let mut sum_delta = 0u64;

    for y in 0..h_us {
        let row_a_ok = y < rast_a.height as usize;
        let row_b_ok = y < rast_b.height as usize;
        let gy = y / CELL_SIZE;

        for x in 0..w_us {
            let px_a = if row_a_ok && x < rast_a.width as usize {
                let off = (y * rast_a.width as usize + x) * 4;
                [rast_a.rgba[off], rast_a.rgba[off + 1], rast_a.rgba[off + 2]]
            } else {
                [255, 255, 255]
            };
            let px_b = if row_b_ok && x < rast_b.width as usize {
                let off = (y * rast_b.width as usize + x) * 4;
                [rast_b.rgba[off], rast_b.rgba[off + 1], rast_b.rgba[off + 2]]
            } else {
                [255, 255, 255]
            };

            let max_d = px_a[0]
                .abs_diff(px_b[0])
                .max(px_a[1].abs_diff(px_b[1]))
                .max(px_a[2].abs_diff(px_b[2]));
            let out_off = (y * w_us + x) * 4;

            if max_d > pixel_threshold {
                changed_px += 1;
                sum_delta += u64::from(max_d);
                let cell_idx = gy * grid_w + (x / CELL_SIZE);
                cell_hits[cell_idx] = cell_hits[cell_idx].saturating_add(1);
                cell_delta_sum[cell_idx] =
                    cell_delta_sum[cell_idx].saturating_add(u64::from(max_d));

                let luma_a = luma(px_a);
                let luma_b = luma(px_b);
                if luma_a > 220 && luma_b < 200 {
                    rgba[out_off] = 16;
                    rgba[out_off + 1] = 163;
                    rgba[out_off + 2] = 127;
                    rgba[out_off + 3] = 255;
                } else {
                    rgba[out_off] = 225;
                    rgba[out_off + 1] = 29;
                    rgba[out_off + 2] = 72;
                    rgba[out_off + 3] = 255;
                }
            } else {
                let gray = luma(px_b);
                let dimmed = 255u8.saturating_sub(((255u16 - u16::from(gray)) * 35 / 100) as u8);
                rgba[out_off] = dimmed;
                rgba[out_off + 1] = dimmed;
                rgba[out_off + 2] = dimmed;
                rgba[out_off + 3] = 255;
            }
        }
    }

    let changed_ratio = (changed_px as f32 / total_px.max(1) as f32).clamp(0.0, 1.0);
    let weighted_diff = if changed_px == 0 {
        0.0
    } else {
        let mean_intensity = (sum_delta as f32 / changed_px as f32) / 255.0;
        (changed_ratio * (0.5 + 0.5 * mean_intensity)).clamp(0.0, 1.0)
    };
    let similarity_pct = ((1.0 - weighted_diff) * 100.0).clamp(0.0, 100.0);

    let proj = GridProjection {
        grid_w,
        grid_h,
        px_w: w as f32,
        px_h: h as f32,
        pt_w: pt_w.max(1.0),
        pt_h: pt_h.max(1.0),
    };
    let regions = cluster_changed_cells(&cell_hits, &cell_delta_sum, &proj);

    Ok(VisualHeatmap {
        width: w,
        height: h,
        rgba,
        similarity_pct,
        changed_pixel_ratio: changed_ratio,
        regions,
    })
}

fn luma([r, g, b]: [u8; 3]) -> u8 {
    ((u16::from(r) * 77 + u16::from(g) * 150 + u16::from(b) * 29) >> 8) as u8
}

struct GridProjection {
    grid_w: usize,
    grid_h: usize,
    px_w: f32,
    px_h: f32,
    pt_w: f32,
    pt_h: f32,
}

fn cluster_changed_cells(
    hits: &[u32],
    delta_sum: &[u64],
    proj: &GridProjection,
) -> Vec<VisualDiffRegion> {
    let grid_w = proj.grid_w;
    let grid_h = proj.grid_h;
    let mut visited = vec![false; grid_w * grid_h];
    let mut regions = Vec::new();
    let mut queue = VecDeque::new();

    for sy in 0..grid_h {
        for sx in 0..grid_w {
            let start = sy * grid_w + sx;
            if visited[start] || hits[start] < 2 {
                continue;
            }
            visited[start] = true;
            queue.push_back((sx, sy));

            let (mut min_x, mut max_x, mut min_y, mut max_y) = (sx, sx, sy, sy);
            let (mut total_hits, mut total_delta) = (0u64, 0u64);

            while let Some((cx, cy)) = queue.pop_front() {
                let idx = cy * grid_w + cx;
                min_x = min_x.min(cx);
                max_x = max_x.max(cx);
                min_y = min_y.min(cy);
                max_y = max_y.max(cy);
                total_hits = total_hits.saturating_add(u64::from(hits[idx]));
                total_delta = total_delta.saturating_add(delta_sum[idx]);

                let ny0 = cy.saturating_sub(1);
                let ny1 = (cy + 1).min(grid_h - 1);
                let nx0 = cx.saturating_sub(1);
                let nx1 = (cx + 1).min(grid_w - 1);
                for ny in ny0..=ny1 {
                    for nx in nx0..=nx1 {
                        let nidx = ny * grid_w + nx;
                        if !visited[nidx] && hits[nidx] >= 2 {
                            visited[nidx] = true;
                            queue.push_back((nx, ny));
                        }
                    }
                }
            }

            let sx_pt = proj.pt_w / proj.px_w.max(1.0);
            let sy_pt = proj.pt_h / proj.px_h.max(1.0);
            let x0 = (min_x * CELL_SIZE) as f32 * sx_pt;
            let y0 = (min_y * CELL_SIZE) as f32 * sy_pt;
            let x1 = (((max_x + 1) * CELL_SIZE) as f32 * sx_pt).min(proj.pt_w);
            let y1 = (((max_y + 1) * CELL_SIZE) as f32 * sy_pt).min(proj.pt_h);
            let mean_delta = if total_hits > 0 {
                (total_delta as f32 / total_hits as f32 / 255.0).clamp(0.0, 1.0)
            } else {
                0.0
            };
            regions.push(VisualDiffRegion {
                rect: PageRect::new(x0, y0, x1, y1),
                changed_pixels: total_hits,
                mean_delta,
            });
        }
    }

    regions.sort_by(|a, b| {
        a.rect
            .y0
            .total_cmp(&b.rect.y0)
            .then_with(|| a.rect.x0.total_cmp(&b.rect.x0))
    });
    regions
}
