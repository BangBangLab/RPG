//! Shared page surface, multi-LOD tile rendering, neighbor prefetching,
//! and rotated thumbnail painting reused by canvas, sidebar, and organizer.

use crate::canvas::layout::PlacedPage;
use crate::canvas::tiles::TexturePool;
use crate::i18n::Locale;
use crate::tab::DocumentTab;
use crate::theme::Palette;
use eframe::egui::{self, Color32, Painter, Pos2, Rect, Stroke, StrokeKind, Vec2};
use rpg_model::{DocRevision, PageIndex, PixelRect, Rotation};
use rpg_pdf::PdfDocument;
use rpg_render::{
    DEFAULT_TILE_SIZE, RenderPriority, RenderRequest, RenderScheduler, RenderTheme, TileGrid,
    TileKey,
};
use std::sync::Arc;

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
    pub dpr: f32,
    pub phys_scale: f32,
    pub scale_milli: u32,
    pub rev: DocRevision,
    pub generation: u64,
}

/// Paint paper background, preview LOD, and visible hi-res tiles for one PDF page.
pub(crate) fn paint_page_surface(
    ui: &egui::Ui,
    painter: &Painter,
    tab: &DocumentTab,
    page: PageIndex,
    screen_rect: Rect,
    frame: SurfaceFrame,
    env: &mut RenderEnv<'_>,
) {
    painter.rect_filled(
        screen_rect.translate(Vec2::new(0.0, 3.0)),
        2u8,
        env.palette.page_shadow,
    );
    let paper_bg = match env.render_theme {
        RenderTheme::Normal => Color32::WHITE,
        RenderTheme::Sepia => Color32::from_rgb(248, 240, 220),
        RenderTheme::DarkInvert => Color32::from_rgb(30, 32, 38),
    };
    painter.rect_filled(screen_rect, 1u8, paper_bg);

    let Ok(pm) = tab.doc.page_metrics(page) else {
        return;
    };

    let preview_scale = (480.0 / pm.width_pt.max(pm.height_pt).max(1.0)).min(frame.phys_scale);
    let preview_key = TileKey {
        doc_id: tab.doc.doc_id(),
        revision: frame.rev,
        page,
        scale_milli: TileKey::quantize_scale(preview_scale),
        tile_x: 0,
        tile_y: 0,
        tile_size: 0,
        theme: env.render_theme,
    };
    draw_cached_or_upload(ui, painter, &preview_key, screen_rect, Rotation::Deg0, env);

    let grid = TileGrid::for_page(
        pm.width_pt,
        pm.height_pt,
        frame.phys_scale,
        DEFAULT_TILE_SIZE,
    );
    let clipped = screen_rect.intersect(frame.area);
    let vis_px = PixelRect {
        x: ((clipped.min.x - screen_rect.min.x).max(0.0) * frame.dpr).floor() as u32,
        y: ((clipped.min.y - screen_rect.min.y).max(0.0) * frame.dpr).floor() as u32,
        width: (clipped.width().max(1.0) * frame.dpr).ceil() as u32,
        height: (clipped.height().max(1.0) * frame.dpr).ceil() as u32,
    };

    let mut any_missing = false;
    for (tx, ty, tile_px) in grid.visible_tiles(vis_px) {
        let key = TileKey {
            doc_id: tab.doc.doc_id(),
            revision: frame.rev,
            page,
            scale_milli: frame.scale_milli,
            tile_x: tx,
            tile_y: ty,
            tile_size: grid.tile_size,
            theme: env.render_theme,
        };
        let tile_screen = Rect::from_min_size(
            Pos2::new(
                screen_rect.min.x + tile_px.x as f32 / frame.dpr,
                screen_rect.min.y + tile_px.y as f32 / frame.dpr,
            ),
            Vec2::new(
                tile_px.width as f32 / frame.dpr,
                tile_px.height as f32 / frame.dpr,
            ),
        );
        if !draw_cached_or_upload(ui, painter, &key, tile_screen, Rotation::Deg0, env) {
            any_missing = true;
            env.scheduler.enqueue(RenderRequest {
                doc: Arc::clone(&tab.doc),
                key,
                pixel_rect: tile_px,
                priority: RenderPriority::VisibleHiRes,
                generation: frame.generation,
                include_annotations: true,
            });
        }
    }

    if any_missing && grid.tile_size > 0 && env.textures.get(&preview_key).is_none() {
        env.scheduler.enqueue(RenderRequest {
            doc: Arc::clone(&tab.doc),
            key: preview_key,
            pixel_rect: PixelRect {
                x: 0,
                y: 0,
                width: (pm.width_pt * preview_scale).round().max(1.0) as u32,
                height: (pm.height_pt * preview_scale).round().max(1.0) as u32,
            },
            priority: RenderPriority::VisiblePreview,
            generation: frame.generation,
            include_annotations: true,
        });
    }

    painter.rect_stroke(
        screen_rect,
        0u8,
        Stroke::new(1.0, env.palette.border),
        StrokeKind::Inside,
    );
}

/// Prefetch low-res previews for pages immediately before and after the visible viewport.
pub(crate) fn prefetch_neighbors(
    tab: &DocumentTab,
    visible: &[PlacedPage],
    frame: SurfaceFrame,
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
            let key = TileKey {
                doc_id: tab.doc.doc_id(),
                revision: frame.rev,
                page: neighbor,
                scale_milli: TileKey::quantize_scale(ps),
                tile_x: 0,
                tile_y: 0,
                tile_size: 0,
                theme: env.render_theme,
            };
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
                include_annotations: true,
            });
        }
    }
}

/// Geometry specification for drawing or enqueuing one page thumbnail.
#[derive(Clone, Copy)]
pub(crate) struct ThumbnailSpec {
    pub page: PageIndex,
    pub rect: Rect,
    pub max_side_px: f32,
    pub extra_rotation: Rotation,
}

/// Shared thumbnail lookup/upload/enqueue helper used by both Sidebar and Page Organizer.
pub(crate) fn draw_or_enqueue_thumbnail(
    ui: &egui::Ui,
    painter: &Painter,
    doc: &Arc<PdfDocument>,
    spec: ThumbnailSpec,
    env: &mut RenderEnv<'_>,
) {
    let Ok(pm) = doc.page_metrics(spec.page) else {
        return;
    };
    let thumb_scale = spec.max_side_px / pm.width_pt.max(pm.height_pt).max(1.0);
    let key = TileKey {
        doc_id: doc.doc_id(),
        revision: DocRevision(0),
        page: spec.page,
        scale_milli: TileKey::quantize_scale(thumb_scale),
        tile_x: 0,
        tile_y: 0,
        tile_size: 0,
        theme: env.render_theme,
    };

    if draw_cached_or_upload(ui, painter, &key, spec.rect, spec.extra_rotation, env) {
        return;
    }
    env.scheduler.enqueue(RenderRequest {
        doc: Arc::clone(doc),
        key,
        pixel_rect: PixelRect {
            x: 0,
            y: 0,
            width: (pm.width_pt * thumb_scale).round().max(1.0) as u32,
            height: (pm.height_pt * thumb_scale).round().max(1.0) as u32,
        },
        priority: RenderPriority::Thumbnail,
        generation: 0,
        include_annotations: true,
    });
}

fn draw_cached_or_upload(
    ui: &egui::Ui,
    painter: &Painter,
    key: &TileKey,
    dest: Rect,
    rot: Rotation,
    env: &mut RenderEnv<'_>,
) -> bool {
    if let Some(tex) = env.textures.get(key) {
        draw_rotated_image(painter, tex.id(), dest, rot);
        return true;
    }
    if let Some(bmp) = env.scheduler.cache().get(key) {
        env.textures.upload(ui.ctx(), &bmp);
        if let Some(tex) = env.textures.get(key) {
            draw_rotated_image(painter, tex.id(), dest, rot);
            return true;
        }
    }
    false
}

fn draw_rotated_image(painter: &Painter, tex_id: egui::TextureId, rect: Rect, rot: Rotation) {
    if rot == Rotation::Deg0 {
        painter.image(
            tex_id,
            rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
        return;
    }
    let uvs = match rot {
        Rotation::Deg0 => [
            Pos2::new(0.0, 0.0),
            Pos2::new(1.0, 0.0),
            Pos2::new(1.0, 1.0),
            Pos2::new(0.0, 1.0),
        ],
        Rotation::Deg90 => [
            Pos2::new(0.0, 1.0),
            Pos2::new(0.0, 0.0),
            Pos2::new(1.0, 0.0),
            Pos2::new(1.0, 1.0),
        ],
        Rotation::Deg180 => [
            Pos2::new(1.0, 1.0),
            Pos2::new(0.0, 1.0),
            Pos2::new(0.0, 0.0),
            Pos2::new(1.0, 0.0),
        ],
        Rotation::Deg270 => [
            Pos2::new(1.0, 0.0),
            Pos2::new(1.0, 1.0),
            Pos2::new(0.0, 1.0),
            Pos2::new(0.0, 0.0),
        ],
    };
    let mut mesh = egui::Mesh::with_texture(tex_id);
    let pts = [
        rect.left_top(),
        rect.right_top(),
        rect.right_bottom(),
        rect.left_bottom(),
    ];
    for (pos, uv) in pts.into_iter().zip(uvs) {
        mesh.vertices.push(egui::epaint::Vertex {
            pos,
            uv,
            color: Color32::WHITE,
        });
    }
    mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    painter.add(egui::Shape::mesh(mesh));
}
