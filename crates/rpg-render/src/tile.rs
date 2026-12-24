//! Tile keys, multi-LOD tile grid geometry, and premultiplied RGBA bitmaps.

use rpg_model::{DocRevision, PageIndex, PixelRect};
use std::sync::Arc;

/// Standard physical tile edge in pixels for high-zoom / large-format pages.
pub const DEFAULT_TILE_SIZE: u16 = 512;
/// Pages whose rasterized width and height both fit within this threshold are rendered as a single tile.
pub const SINGLE_TILE_THRESHOLD: u32 = 1024;

/// Visual paper color filter applied post-rasterization for reading comfort.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RenderTheme {
    /// Standard white paper.
    #[default]
    Normal,
    /// Warm low-glare sepia paper tint.
    Sepia,
    /// Night mode inverting paper luminance while softening pure contrast.
    DarkInvert,
}

/// Unique cache identity for a single rendered tile or whole-page preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TileKey {
    /// Process-unique document identifier isolating caches across tabs & external PDFs.
    pub doc_id: u64,
    /// Logical document revision (invalidates tiles on edits).
    pub revision: DocRevision,
    /// Zero-based page index.
    pub page: PageIndex,
    /// Quantized scale (`(scale * 1000.0).round() as u32`) avoiding float hash drift.
    pub scale_milli: u32,
    /// Tile column index (0 when single-tile page).
    pub tile_x: u16,
    /// Tile row index (0 when single-tile page).
    pub tile_y: u16,
    /// Tile grid cell edge (`0` denotes whole-page preview).
    pub tile_size: u16,
    /// Active visual reading theme.
    pub theme: RenderTheme,
    /// Whether PDF native annotations and AcroForm widget appearances are baked into this tile.
    ///
    /// Clean pages use `true` (`RenderContent::all()`) for zero-overhead vendor `/AP` fidelity;
    /// pages with modified/deleted native annotations or widgets switch once to `false`
    /// (`RenderContent::PAGE`) while remaining keyed on `doc_revision` for zero-ghost rendering.
    pub include_annotations: bool,
}

impl TileKey {
    /// Quantize a floating-point pixel-per-point scale factor to integer milli-scale.
    #[must_use]
    pub fn quantize_scale(scale: f32) -> u32 {
        (scale.clamp(0.05, 32.0) * 1000.0).round() as u32
    }

    /// Recover the floating-point scale from `scale_milli`.
    #[must_use]
    pub fn scale(self) -> f32 {
        self.scale_milli as f32 / 1000.0
    }
}

/// Rasterized tile payload in premultiplied RGBA8 format (zero-copy upload to `egui`).
#[derive(Debug, Clone)]
pub struct TileBitmap {
    /// Unique cache key.
    pub key: TileKey,
    /// Pixel width.
    pub width: u32,
    /// Pixel height.
    pub height: u32,
    /// Premultiplied RGBA8 pixels (`width * height * 4` bytes).
    pub rgba: Arc<[u8]>,
}

impl TileBitmap {
    /// Exact memory footprint of the pixel buffer in bytes.
    #[must_use]
    pub fn byte_len(&self) -> usize {
        self.rgba.len()
    }

    /// Composite premultiplied RGBA8 pixels onto an opaque white background as packed RGB8.
    ///
    /// Shared across OCR raster preprocessing, JPEG/TIFF image export, and PDF embedding.
    #[must_use]
    pub fn to_rgb8(&self) -> Vec<u8> {
        let pixels = (self.width as usize).saturating_mul(self.height as usize);
        let mut rgb = Vec::with_capacity(pixels.saturating_mul(3));
        for px in self.rgba.as_chunks::<4>().0 {
            let a = u16::from(px[3]);
            if a == 255 {
                rgb.extend_from_slice(&px[..3]);
            } else {
                let inv = 255u16.saturating_sub(a);
                rgb.push(u16::from(px[0]).saturating_add(inv).min(255) as u8);
                rgb.push(u16::from(px[1]).saturating_add(inv).min(255) as u8);
                rgb.push(u16::from(px[2]).saturating_add(inv).min(255) as u8);
            }
        }
        rgb
    }

    /// Convert premultiplied RGBA8 pixels into straight (unpremultiplied) RGBA8 for PNG/WebP encoders.
    #[must_use]
    pub fn to_straight_rgba8(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.rgba.len());
        for px in self.rgba.as_chunks::<4>().0 {
            let a = px[3];
            if a == 255 || a == 0 {
                out.extend_from_slice(px);
            } else {
                let af = u32::from(a);
                let unpremul =
                    |c: u8| -> u8 { ((u32::from(c) * 255 + af / 2) / af).min(255) as u8 };
                out.push(unpremul(px[0]));
                out.push(unpremul(px[1]));
                out.push(unpremul(px[2]));
                out.push(a);
            }
        }
        out
    }
}

/// Tiling partition for a single page at a specific pixel scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileGrid {
    /// Total rasterized page width in physical pixels.
    pub page_pixel_w: u32,
    /// Total rasterized page height in physical pixels.
    pub page_pixel_h: u32,
    /// Tile edge size (`0` means single whole-page tile).
    pub tile_size: u16,
    /// Number of tile columns.
    pub cols: u16,
    /// Number of tile rows.
    pub rows: u16,
}

impl TileGrid {
    /// Compute the optimal tile grid for a page of `(width_pt, height_pt)` at `scale`.
    #[must_use]
    pub fn for_page(width_pt: f32, height_pt: f32, scale: f32, tile_size: u16) -> Self {
        let page_pixel_w = (width_pt * scale).round().max(1.0) as u32;
        let page_pixel_h = (height_pt * scale).round().max(1.0) as u32;
        if page_pixel_w <= SINGLE_TILE_THRESHOLD && page_pixel_h <= SINGLE_TILE_THRESHOLD {
            return Self {
                page_pixel_w,
                page_pixel_h,
                tile_size: 0,
                cols: 1,
                rows: 1,
            };
        }
        let ts = u32::from(tile_size.max(128));
        let cols = page_pixel_w.div_ceil(ts).min(u32::from(u16::MAX)) as u16;
        let rows = page_pixel_h.div_ceil(ts).min(u32::from(u16::MAX)) as u16;
        Self {
            page_pixel_w,
            page_pixel_h,
            tile_size: ts as u16,
            cols: cols.max(1),
            rows: rows.max(1),
        }
    }

    /// Compute the exact [`PixelRect`] covered by tile `(tx, ty)`.
    #[must_use]
    pub fn tile_rect(&self, tx: u16, ty: u16) -> PixelRect {
        if self.tile_size == 0 {
            return PixelRect {
                x: 0,
                y: 0,
                width: self.page_pixel_w,
                height: self.page_pixel_h,
            };
        }
        let ts = u32::from(self.tile_size);
        let x = u32::from(tx) * ts;
        let y = u32::from(ty) * ts;
        let width = self.page_pixel_w.saturating_sub(x).min(ts).max(1);
        let height = self.page_pixel_h.saturating_sub(y).min(ts).max(1);
        PixelRect {
            x,
            y,
            width,
            height,
        }
    }

    /// Return all tile coordinates `(tx, ty)` intersecting `visible` pixel rect.
    #[must_use]
    pub fn visible_tiles(&self, visible: PixelRect) -> Vec<(u16, u16, PixelRect)> {
        if self.tile_size == 0 {
            return vec![(0, 0, self.tile_rect(0, 0))];
        }
        let ts = u32::from(self.tile_size);
        let vx0 = visible.x.min(self.page_pixel_w);
        let vy0 = visible.y.min(self.page_pixel_h);
        let vx1 = visible
            .x
            .saturating_add(visible.width)
            .min(self.page_pixel_w);
        let vy1 = visible
            .y
            .saturating_add(visible.height)
            .min(self.page_pixel_h);
        if vx0 >= vx1 || vy0 >= vy1 {
            return Vec::new();
        }
        let col_start = (vx0 / ts) as u16;
        let col_end = ((vx1 - 1) / ts).min(u32::from(self.cols - 1)) as u16;
        let row_start = (vy0 / ts) as u16;
        let row_end = ((vy1 - 1) / ts).min(u32::from(self.rows - 1)) as u16;

        let mut out = Vec::new();
        for ty in row_start..=row_end {
            for tx in col_start..=col_end {
                out.push((tx, ty, self.tile_rect(tx, ty)));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tile_grid_switches_between_single_tile_and_tiled_at_zoom() {
        let small = TileGrid::for_page(595.0, 842.0, 1.0, DEFAULT_TILE_SIZE);
        assert_eq!(small.tile_size, 0);
        assert_eq!((small.cols, small.rows), (1, 1));

        let zoomed = TileGrid::for_page(595.0, 842.0, 4.0, DEFAULT_TILE_SIZE);
        assert_eq!(zoomed.tile_size, 512);
        assert_eq!(zoomed.cols, 5);
        assert_eq!(zoomed.rows, 7);

        let vis = zoomed.visible_tiles(PixelRect {
            x: 500,
            y: 500,
            width: 600,
            height: 600,
        });
        // Covers cols 0..=2 and rows 0..=2 -> 9 tiles out of 35 total
        assert_eq!(vis.len(), 9);
    }

    #[test]
    fn bitmap_rgb_and_straight_rgba_handle_premultiplied_alpha() {
        let bmp = TileBitmap {
            key: TileKey {
                doc_id: 1,
                revision: DocRevision(0),
                page: PageIndex(0),
                scale_milli: 1000,
                tile_x: 0,
                tile_y: 0,
                tile_size: 0,
                theme: RenderTheme::Normal,
                include_annotations: true,
            },
            width: 2,
            height: 1,
            // Pixel 0: opaque red; Pixel 1: 50% premultiplied blue (0, 0, 128, 128)
            rgba: Arc::from([255u8, 0, 0, 255, 0, 0, 128, 128]),
        };
        let rgb = bmp.to_rgb8();
        assert_eq!(rgb, vec![255, 0, 0, 127, 127, 255]);
        let straight = bmp.to_straight_rgba8();
        assert_eq!(straight, vec![255, 0, 0, 255, 0, 0, 255, 128]);
    }
}
