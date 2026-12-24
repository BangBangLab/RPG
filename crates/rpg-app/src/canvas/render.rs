//! Shared page surface, multi-LOD tile rendering, and neighbor prefetching.

use super::render_util::{draw_cached_or_upload, draw_rotated_image};
use crate::canvas::layout::{PlacedPage, page_rect_to_screen_rot, screen_to_page_rot};
use crate::canvas::tiles::TexturePool;
use crate::i18n::Locale;
use crate::tab::DocumentTab;
use crate::theme::{CanvasPalette, Palette};
use eframe::egui::{self, Color32, Painter, Rect, Stroke, StrokeKind, Vec2};
use rpg_model::{DocRevision, PageIndex, PageMetrics, PageRect, PixelRect, Rotation};
use rpg_render::{
    DEFAULT_TILE_SIZE, RenderPriority, RenderRequest, RenderScheduler, RenderTheme, TileGrid,
    TileKey,
};
use std::sync::Arc;

pub(crate) use super::render_util::{
    ThumbnailSpec, draw_or_enqueue_thumbnail, paint_page_error_placeholder,
};

/// Shared rendering environment threaded across canvas, sidebar, and page organizer.
pub(crate) struct RenderEnv<'a> {
    pub locale: Locale,
    pub palette: Palette,
    pub render_theme: RenderTheme,
    pub scheduler: &'a RenderScheduler,
    pub textures: &'a mut TexturePool,
}

/// Per-frame viewport projection metrics computed once before painting visible pages.
#[derive(Clone, Copy)]
pub(crate) struct SurfaceFrame {
    pub area: Rect,
    pub phys_scale: f32,
    pub scale_milli: u32,
    pub rev: DocRevision,
    pub generation: u64,
}

struct PageDrawTarget<'a> {
    tab: &'a DocumentTab,
    page: PageIndex,
    metrics: PageMetrics,
    view_rotation: Rotation,
    screen_rect: Rect,
    frame: SurfaceFrame,
    grid: TileGrid,
    include_annotations: bool,
}

/// Paint paper background, fallback LOD (only when hi-res tiles are missing), and visible tiles.
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_page_surface(
    ui: &egui::Ui,
    painter: &Painter,
    tab: &DocumentTab,
    page: PageIndex,
    screen_rect: Rect,
    frame: SurfaceFrame,
    include_annotations: bool,
    env: &mut RenderEnv<'_>,
) {
    if !screen_rect.intersects(frame.area) {
        return;
    }
    painter.rect_filled(
        screen_rect.translate(Vec2::new(0.0, 3.0)),
        2u8,
        env.palette.page_shadow,
    );
    painter.rect_filled(screen_rect, 1u8, paper_background(env.render_theme));

    let Ok(pm) = tab.doc.page_metrics(page) else {
        return;
    };
    let preview_scale = (480.0 / pm.width_pt.max(pm.height_pt).max(1.0)).min(frame.phys_scale);
    let preview_key = preview_tile_key(
        tab.doc.doc_id(),
        frame.rev,
        page,
        preview_scale,
        include_annotations,
        env,
    );
    let grid = TileGrid::for_page(
        pm.width_pt,
        pm.height_pt,
        frame.phys_scale,
        DEFAULT_TILE_SIZE,
    );
    let target = PageDrawTarget {
        tab,
        page,
        metrics: pm,
        view_rotation: tab.layout.view_rotation,
        screen_rect,
        frame,
        grid,
        include_annotations,
    };

    let vis_tiles = visible_tile_specs(&target, env.render_theme);
    let all_ready = vis_tiles.iter().all(|(key, _, _)| {
        env.textures.get(key).is_some() || env.scheduler.cache().get(key).is_some()
    });
    if !all_ready {
        paint_preview_or_fallback(ui, painter, &target, &preview_key, env);
    }

    let (any_missing, any_failed) = paint_visible_tiles(ui, painter, &target, &vis_tiles, env);
    let preview_failed = !all_ready && env.scheduler.is_failed(&preview_key);
    if any_failed || preview_failed {
        let vis_rect = screen_rect.intersect(frame.area);
        let err_rect = if vis_rect.width() > 16.0 && vis_rect.height() > 16.0 {
            vis_rect
        } else {
            screen_rect
        };
        paint_page_error_placeholder(painter, err_rect, env);
    }

    if any_missing
        && !preview_failed
        && grid.tile_size > 0
        && env.textures.get(&preview_key).is_none()
    {
        enqueue_preview_tile(
            tab,
            preview_key,
            pm.width_pt,
            pm.height_pt,
            preview_scale,
            frame,
            env,
        );
    }

    painter.rect_stroke(
        screen_rect,
        0u8,
        Stroke::new(1.0, env.palette.border),
        StrokeKind::Inside,
    );
}

fn paper_background(theme: RenderTheme) -> Color32 {
    CanvasPalette::for_render_theme(theme).paper_bg
}

fn preview_tile_key(
    doc_id: u64,
    rev: DocRevision,
    page: PageIndex,
    preview_scale: f32,
    include_annotations: bool,
    env: &RenderEnv<'_>,
) -> TileKey {
    TileKey {
        doc_id,
        revision: rev,
        page,
        scale_milli: TileKey::quantize_scale(preview_scale),
        tile_x: 0,
        tile_y: 0,
        tile_size: 0,
        theme: env.render_theme,
        include_annotations,
    }
}

fn paint_preview_or_fallback(
    ui: &egui::Ui,
    painter: &Painter,
    target: &PageDrawTarget<'_>,
    preview_key: &TileKey,
    env: &mut RenderEnv<'_>,
) {
    let drew_preview = draw_cached_or_upload(
        ui,
        painter,
        preview_key,
        target.screen_rect,
        target.view_rotation,
        env,
    );
    if !drew_preview
        && let Some(fallback_tex) = env.textures.best_page_fallback(
            target.tab.doc.doc_id(),
            target.frame.rev,
            target.page,
            env.render_theme,
            target.include_annotations,
            target.frame.scale_milli,
        )
    {
        draw_rotated_image(
            painter,
            fallback_tex.id(),
            target.screen_rect,
            target.view_rotation,
        );
    }
}

fn enqueue_preview_tile(
    tab: &DocumentTab,
    key: TileKey,
    width_pt: f32,
    height_pt: f32,
    preview_scale: f32,
    frame: SurfaceFrame,
    env: &RenderEnv<'_>,
) {
    env.scheduler.enqueue(RenderRequest {
        doc: Arc::clone(&tab.doc),
        key,
        pixel_rect: PixelRect {
            x: 0,
            y: 0,
            width: (width_pt * preview_scale).round().max(1.0) as u32,
            height: (height_pt * preview_scale).round().max(1.0) as u32,
        },
        priority: RenderPriority::VisiblePreview,
        generation: frame.generation,
    });
}

fn visible_tile_specs(
    target: &PageDrawTarget<'_>,
    theme: RenderTheme,
) -> Vec<(TileKey, PixelRect, Rect)> {
    let clipped = target.screen_rect.intersect(target.frame.area);
    if !clipped.is_positive() {
        return Vec::new();
    }
    let pm = target.metrics;
    let zoom = target.tab.layout.zoom;
    let rot = target.view_rotation;
    let p_a = screen_to_page_rot(
        clipped.min,
        pm.width_pt,
        pm.height_pt,
        target.screen_rect,
        zoom,
        rot,
    );
    let p_b = screen_to_page_rot(
        clipped.max,
        pm.width_pt,
        pm.height_pt,
        target.screen_rect,
        zoom,
        rot,
    );
    let min_x = p_a.x.min(p_b.x).clamp(0.0, pm.width_pt);
    let max_x = p_a.x.max(p_b.x).clamp(0.0, pm.width_pt);
    let min_y = p_a.y.min(p_b.y).clamp(0.0, pm.height_pt);
    let max_y = p_a.y.max(p_b.y).clamp(0.0, pm.height_pt);
    let vis_px = PixelRect {
        x: (min_x * target.frame.phys_scale).floor().max(0.0) as u32,
        y: (min_y * target.frame.phys_scale).floor().max(0.0) as u32,
        width: ((max_x - min_x) * target.frame.phys_scale).ceil().max(1.0) as u32,
        height: ((max_y - min_y) * target.frame.phys_scale).ceil().max(1.0) as u32,
    };
    let inv_phys = if target.frame.phys_scale > 0.0 {
        1.0 / target.frame.phys_scale
    } else {
        1.0
    };
    target
        .grid
        .visible_tiles(vis_px)
        .into_iter()
        .map(|(tx, ty, tile_px)| {
            let key = TileKey {
                doc_id: target.tab.doc.doc_id(),
                revision: target.frame.rev,
                page: target.page,
                scale_milli: target.frame.scale_milli,
                tile_x: tx,
                tile_y: ty,
                tile_size: target.grid.tile_size,
                theme,
                include_annotations: target.include_annotations,
            };
            let tile_page_rect = PageRect::new(
                tile_px.x as f32 * inv_phys,
                tile_px.y as f32 * inv_phys,
                (tile_px.x + tile_px.width) as f32 * inv_phys,
                (tile_px.y + tile_px.height) as f32 * inv_phys,
            );
            let tile_screen = page_rect_to_screen_rot(
                tile_page_rect,
                pm.width_pt,
                pm.height_pt,
                target.screen_rect,
                zoom,
                rot,
            );
            (key, tile_px, tile_screen)
        })
        .collect()
}

fn paint_visible_tiles(
    ui: &egui::Ui,
    painter: &Painter,
    target: &PageDrawTarget<'_>,
    vis_tiles: &[(TileKey, PixelRect, Rect)],
    env: &mut RenderEnv<'_>,
) -> (bool, bool) {
    let mut any_missing = false;
    let mut any_failed = false;
    for &(key, tile_px, tile_screen) in vis_tiles {
        if draw_cached_or_upload(ui, painter, &key, tile_screen, target.view_rotation, env) {
            continue;
        }
        if env.scheduler.is_failed(&key) {
            any_failed = true;
            continue;
        }
        any_missing = true;
        env.scheduler.enqueue(RenderRequest {
            doc: Arc::clone(&target.tab.doc),
            key,
            pixel_rect: tile_px,
            priority: RenderPriority::VisibleHiRes,
            generation: target.frame.generation,
        });
    }
    (any_missing, any_failed)
}

/// Prefetch low-res previews for pages immediately before and after the visible viewport.
pub(crate) fn prefetch_neighbors(
    tab: &DocumentTab,
    visible: &[PlacedPage],
    frame: SurfaceFrame,
    is_form_design: bool,
    env: &RenderEnv<'_>,
) {
    let (Some(first), Some(last)) = (visible.first(), visible.last()) else {
        return;
    };
    let neighbors = [
        first.page.0.checked_sub(1).map(PageIndex),
        (last.page.0 + 1 < tab.doc.page_count() as u32).then_some(PageIndex(last.page.0 + 1)),
    ];
    for neighbor in neighbors.into_iter().flatten() {
        if let Ok(pm) = tab.doc.page_metrics(neighbor) {
            let ps = (480.0 / pm.width_pt.max(pm.height_pt).max(1.0)).min(frame.phys_scale);
            let design_forms = is_form_design && tab.overlay.page_has_form_widgets(neighbor);
            let inc = !tab.overlay.page_has_native_annot_or_form_edits(neighbor) && !design_forms;
            let key = preview_tile_key(tab.doc.doc_id(), frame.rev, neighbor, ps, inc, env);
            env.scheduler.enqueue(RenderRequest {
                doc: Arc::clone(&tab.doc),
                key,
                pixel_rect: PixelRect {
                    x: 0,
                    y: 0,
                    width: (pm.width_pt * ps).round().max(1.0) as u32,
                    height: (pm.height_pt * ps).round().max(1.0) as u32,
                },
                priority: RenderPriority::Prefetch,
                generation: frame.generation,
            });
        }
    }
}
