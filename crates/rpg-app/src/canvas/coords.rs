//! Pure display-space (`PagePoint` / `PageRect`) <-> screen-space coordinate projections
//! supporting non-destructive reading-view rotations (`Deg0`, `Deg90`, `Deg180`, `Deg270`).

use eframe::egui::{Pos2, Rect};
use rpg_model::{PageMetrics, PagePoint, PageRect, Rotation};

/// Effective page `(width_pt, height_pt)` after applying temporary reading-view rotation.
#[must_use]
pub(crate) const fn rotated_page_size(pm: PageMetrics, view_rot: Rotation) -> (f32, f32) {
    match view_rot {
        Rotation::Deg0 | Rotation::Deg180 => (pm.width_pt, pm.height_pt),
        Rotation::Deg90 | Rotation::Deg270 => (pm.height_pt, pm.width_pt),
    }
}

/// Project one display-space `PagePoint` into screen space under arbitrary `view_rotation`.
#[must_use]
pub(crate) fn page_pt_to_screen_rot(
    p: PagePoint,
    page_w: f32,
    page_h: f32,
    page_screen: Rect,
    zoom: f32,
    rot: Rotation,
) -> Pos2 {
    let (rx, ry) = match rot {
        Rotation::Deg0 => (p.x, p.y),
        Rotation::Deg90 => (page_h - p.y, p.x),
        Rotation::Deg180 => (page_w - p.x, page_h - p.y),
        Rotation::Deg270 => (p.y, page_w - p.x),
    };
    Pos2::new(page_screen.min.x + rx * zoom, page_screen.min.y + ry * zoom)
}

/// Project one display-space `PageRect` into screen space under arbitrary `view_rotation`.
#[must_use]
pub(crate) fn page_rect_to_screen_rot(
    r: PageRect,
    page_w: f32,
    page_h: f32,
    page_screen: Rect,
    zoom: f32,
    rot: Rotation,
) -> Rect {
    let a = page_pt_to_screen_rot(
        PagePoint::new(r.x0, r.y0),
        page_w,
        page_h,
        page_screen,
        zoom,
        rot,
    );
    let b = page_pt_to_screen_rot(
        PagePoint::new(r.x1, r.y1),
        page_w,
        page_h,
        page_screen,
        zoom,
        rot,
    );
    Rect::from_two_pos(a, b)
}

/// Convert a screen-space point back into unrotated display `PagePoint` under `view_rotation`.
#[must_use]
pub(crate) fn screen_to_page_rot(
    pos: Pos2,
    page_w: f32,
    page_h: f32,
    page_screen: Rect,
    zoom: f32,
    rot: Rotation,
) -> PagePoint {
    let inv = if zoom > 0.0 { 1.0 / zoom } else { 1.0 };
    let dx = (pos.x - page_screen.min.x) * inv;
    let dy = (pos.y - page_screen.min.y) * inv;
    match rot {
        Rotation::Deg0 => PagePoint::new(dx, dy),
        Rotation::Deg90 => PagePoint::new(dy, page_h - dx),
        Rotation::Deg180 => PagePoint::new(page_w - dx, page_h - dy),
        Rotation::Deg270 => PagePoint::new(page_w - dy, dx),
    }
}
