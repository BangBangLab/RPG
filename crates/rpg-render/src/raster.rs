//! Core `hayro::render_into` tile and full-page rasterization with panic isolation
//! and resource budget guards.

use crate::error::RenderError;
use crate::fonts::interpreter_settings;
use crate::tile::{RenderTheme, TileBitmap, TileKey};
use hayro::{RenderCache, RenderSettings};
use kurbo::Affine;
use rpg_model::{DocRevision, PageIndex, PixelRect, ResourceLimits};
use rpg_pdf::PdfDocument;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use vello_cpu::color::palette::css::WHITE;
use vello_cpu::{Pixmap, RasterizerSettings, RenderContext, Resources, TargetInit};

/// Rasterize an arbitrary pixel tile (`pixel_rect`) of `page` at `key.scale()`.
///
/// Uses `hayro::render_into` with a tile-translated affine matrix so graphics
/// outside the tile are culled directly inside `hayro`.
pub fn rasterize_tile(
    doc: &PdfDocument,
    key: TileKey,
    pixel_rect: PixelRect,
    include_annotations: bool,
    limits: &ResourceLimits,
) -> Result<TileBitmap, RenderError> {
    let page_idx = key.page;
    let _metrics = doc.page_metrics(page_idx)?;
    let width = pixel_rect.width;
    let height = pixel_rect.height;

    if width == 0 || height == 0 {
        return Err(RenderError::InvalidDimensions {
            page: page_idx,
            width,
            height,
            reason: "width and height must be positive".into(),
        });
    }
    let pixels = u64::from(width) * u64::from(height);
    if pixels > limits.max_page_pixels {
        return Err(RenderError::InvalidDimensions {
            page: page_idx,
            width,
            height,
            reason: format!(
                "pixel count {pixels} exceeds configured limit {}",
                limits.max_page_pixels
            ),
        });
    }
    let (Ok(w16), Ok(h16)) = (u16::try_from(width), u16::try_from(height)) else {
        return Err(RenderError::InvalidDimensions {
            page: page_idx,
            width,
            height,
            reason: "dimension exceeds u16::MAX".into(),
        });
    };

    let scale = f64::from(key.scale());
    let settings = interpreter_settings(include_annotations);
    let render_settings = RenderSettings::default();
    let pdf = doc.syntax();
    let Some(raw_page) = pdf.pages().get(page_idx.as_usize()) else {
        return Err(RenderError::Pdf(rpg_pdf::PdfError::PageOutOfRange {
            page: page_idx,
            total: doc.page_count(),
        }));
    };

    let raw_bytes = catch_unwind(AssertUnwindSafe(|| {
        let mut ctx = RenderContext::new(w16, h16);
        let init = raw_page.initial_transform(true);
        let [a, b, c, d, e, f] = init.as_coeffs();
        let initial_kurbo = Affine::new([a, b, c, d, e, f]);
        let transform = Affine::translate((-(pixel_rect.x as f64), -(pixel_rect.y as f64)))
            * Affine::scale(scale)
            * initial_kurbo;

        let cache = RenderCache::new();
        hayro::render_into(
            raw_page,
            &cache,
            &settings,
            &render_settings,
            &mut ctx,
            transform,
        );
        ctx.flush();

        let mut pixmap = Pixmap::new(w16, h16);
        ctx.render_with(
            &mut pixmap,
            &mut Resources::default(),
            RasterizerSettings {
                target_init: TargetInit::Clear(WHITE),
                ..RasterizerSettings::default()
            },
        );
        pixmap.data_as_u8_slice().to_vec()
    }))
    .map_err(|_| RenderError::PagePanic(page_idx))?;

    let mut rgba = raw_bytes;
    apply_theme_filter(&mut rgba, key.theme);

    Ok(TileBitmap {
        key,
        width,
        height,
        rgba: Arc::from(rgba),
    })
}

/// Convenience wrapper to rasterize an entire page at `scale` (pixels per PDF point).
pub fn rasterize_page(
    doc: &PdfDocument,
    page: PageIndex,
    scale: f32,
    theme: RenderTheme,
    include_annotations: bool,
    limits: &ResourceLimits,
) -> Result<TileBitmap, RenderError> {
    let metrics = doc.page_metrics(page)?;
    let width = (metrics.width_pt * scale).round().max(1.0) as u32;
    let height = (metrics.height_pt * scale).round().max(1.0) as u32;
    let key = TileKey {
        doc_id: doc.doc_id(),
        revision: DocRevision(0),
        page,
        scale_milli: TileKey::quantize_scale(scale),
        tile_x: 0,
        tile_y: 0,
        tile_size: 0,
        theme,
    };
    rasterize_tile(
        doc,
        key,
        PixelRect {
            x: 0,
            y: 0,
            width,
            height,
        },
        include_annotations,
        limits,
    )
}

fn apply_theme_filter(rgba: &mut [u8], theme: RenderTheme) {
    match theme {
        RenderTheme::Normal => {}
        RenderTheme::Sepia => {
            for px in rgba.as_chunks_mut::<4>().0 {
                px[0] = ((u16::from(px[0]) * 248) / 255) as u8;
                px[1] = ((u16::from(px[1]) * 240) / 255) as u8;
                px[2] = ((u16::from(px[2]) * 220) / 255) as u8;
            }
        }
        RenderTheme::DarkInvert => {
            for px in rgba.as_chunks_mut::<4>().0 {
                // Soft dark paper background (#1E2026) instead of harsh pure black.
                px[0] = 30u8.saturating_add(((u16::from(255 - px[0]) * 205) / 255) as u8);
                px[1] = 32u8.saturating_add(((u16::from(255 - px[1]) * 205) / 255) as u8);
                px[2] = 38u8.saturating_add(((u16::from(255 - px[2]) * 200) / 255) as u8);
            }
        }
    }
}
