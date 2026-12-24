//! Shared 8-point selection box, dashed outline, cursor mapping, and panic-free
//! clamped resize geometry (with opposite-anchor aspect-ratio lock) reused by
//! both `edit_overlay` and `form_design_ui`.

use crate::tab::BoxHandle;
use eframe::egui::{self, Color32, CursorIcon, Pos2, Rect, Stroke, StrokeKind, Vec2};
use rpg_model::{PageRect, Rotation};

const HANDLE_RADIUS: f32 = 4.2;
const SMALL_BOX_THRESHOLD_PX: f32 = 28.0;

/// Draw a solid or dashed rectangle around an editable object or form widget,
/// clipping dashed edge spans to `painter.clip_rect()` to stay strictly O(visible).
pub(crate) fn paint_dashed_rect(painter: &egui::Painter, rect: Rect, stroke: Stroke, dashed: bool) {
    if !dashed {
        painter.rect_stroke(rect, 1u8, stroke, StrokeKind::Outside);
        return;
    }
    let clip = painter.clip_rect().expand(2.0);
    if !rect.intersects(clip) {
        return;
    }
    let dash = 5.0f32;
    let gap = 3.5f32;
    let step = dash + gap;
    let draw_h = |y: f32| {
        if y < clip.min.y || y > clip.max.y {
            return;
        }
        let x0 = rect.min.x.max(clip.min.x);
        let x1 = rect.max.x.min(clip.max.x);
        let mut x = x0;
        while x < x1 {
            painter.line_segment([Pos2::new(x, y), Pos2::new((x + dash).min(x1), y)], stroke);
            x += step;
        }
    };
    let draw_v = |x: f32| {
        if x < clip.min.x || x > clip.max.x {
            return;
        }
        let y0 = rect.min.y.max(clip.min.y);
        let y1 = rect.max.y.min(clip.max.y);
        let mut y = y0;
        while y < y1 {
            painter.line_segment([Pos2::new(x, y), Pos2::new(x, (y + dash).min(y1))], stroke);
            y += step;
        }
    };
    draw_h(rect.min.y);
    draw_h(rect.max.y);
    draw_v(rect.min.x);
    draw_v(rect.max.x);
}

/// Paint corner & (when room permits) edge resize handles around a selected box.
pub(crate) fn paint_resize_handles(painter: &egui::Painter, sr: Rect, color: Color32) {
    paint_resize_handles_with_fill(painter, sr, color, Color32::WHITE);
}

/// Paint corner & edge resize handles with a paper-aware interior fill (`cp.handle_fill`).
pub(crate) fn paint_resize_handles_with_fill(
    painter: &egui::Painter,
    sr: Rect,
    stroke_color: Color32,
    fill_color: Color32,
) {
    let small = sr.width().min(sr.height()) < SMALL_BOX_THRESHOLD_PX;
    let r = if small { 3.2 } else { HANDLE_RADIUS };
    for (handle, pos) in box_handle_positions(sr) {
        if small && !is_corner(handle) {
            continue;
        }
        let hr = Rect::from_center_size(pos, Vec2::splat(r * 2.0));
        painter.rect_filled(hr, 1u8, fill_color);
        painter.rect_stroke(hr, 1u8, Stroke::new(1.3, stroke_color), StrokeKind::Inside);
    }
}

/// Hit-test resize handles around screen rectangle `sr`, guaranteeing small boxes
/// (like 18x18 checkboxes/radios) always keep a clickable `BoxHandle::Move` interior.
pub(crate) fn hit_box_handle(sr: Rect, pos: Pos2) -> Option<BoxHandle> {
    let min_dim = sr.width().min(sr.height());
    let small = min_dim < SMALL_BOX_THRESHOLD_PX;
    let hit_r = if small {
        (min_dim * 0.24).clamp(2.5, 4.5)
    } else {
        HANDLE_RADIUS + 3.0
    };
    for (handle, hpos) in box_handle_positions(sr) {
        if small && !is_corner(handle) {
            continue;
        }
        if pos.distance(hpos) <= hit_r {
            return Some(handle);
        }
    }
    if sr.contains(pos) {
        return Some(BoxHandle::Move);
    }
    None
}

fn is_corner(h: BoxHandle) -> bool {
    matches!(
        h,
        BoxHandle::TopLeft | BoxHandle::TopRight | BoxHandle::BottomRight | BoxHandle::BottomLeft
    )
}

fn box_handle_positions(sr: Rect) -> [(BoxHandle, Pos2); 8] {
    [
        (BoxHandle::TopLeft, sr.left_top()),
        (BoxHandle::Top, Pos2::new(sr.center().x, sr.min.y)),
        (BoxHandle::TopRight, sr.right_top()),
        (BoxHandle::Right, Pos2::new(sr.max.x, sr.center().y)),
        (BoxHandle::BottomRight, sr.right_bottom()),
        (BoxHandle::Bottom, Pos2::new(sr.center().x, sr.max.y)),
        (BoxHandle::BottomLeft, sr.left_bottom()),
        (BoxHandle::Left, Pos2::new(sr.min.x, sr.center().y)),
    ]
}

/// Appropriate cursor icon for a hovered box handle.
pub(crate) fn handle_cursor(h: BoxHandle) -> CursorIcon {
    match h {
        BoxHandle::Move => CursorIcon::Grab,
        BoxHandle::TopLeft | BoxHandle::BottomRight => CursorIcon::ResizeNwSe,
        BoxHandle::TopRight | BoxHandle::BottomLeft => CursorIcon::ResizeNeSw,
        BoxHandle::Top | BoxHandle::Bottom => CursorIcon::ResizeVertical,
        BoxHandle::Left | BoxHandle::Right => CursorIcon::ResizeHorizontal,
    }
}

/// Convert a screen-space handle under `rot` into canonical unrotated page-space handle.
pub(crate) const fn unrotate_box_handle(h: BoxHandle, rot: Rotation) -> BoxHandle {
    match rot {
        Rotation::Deg0 => h,
        Rotation::Deg90 => match h {
            BoxHandle::Move => BoxHandle::Move,
            BoxHandle::TopLeft => BoxHandle::BottomLeft,
            BoxHandle::Top => BoxHandle::Left,
            BoxHandle::TopRight => BoxHandle::TopLeft,
            BoxHandle::Right => BoxHandle::Top,
            BoxHandle::BottomRight => BoxHandle::TopRight,
            BoxHandle::Bottom => BoxHandle::Right,
            BoxHandle::BottomLeft => BoxHandle::BottomRight,
            BoxHandle::Left => BoxHandle::Bottom,
        },
        Rotation::Deg180 => match h {
            BoxHandle::Move => BoxHandle::Move,
            BoxHandle::TopLeft => BoxHandle::BottomRight,
            BoxHandle::Top => BoxHandle::Bottom,
            BoxHandle::TopRight => BoxHandle::BottomLeft,
            BoxHandle::Right => BoxHandle::Left,
            BoxHandle::BottomRight => BoxHandle::TopLeft,
            BoxHandle::Bottom => BoxHandle::Top,
            BoxHandle::BottomLeft => BoxHandle::TopRight,
            BoxHandle::Left => BoxHandle::Right,
        },
        Rotation::Deg270 => match h {
            BoxHandle::Move => BoxHandle::Move,
            BoxHandle::TopLeft => BoxHandle::TopRight,
            BoxHandle::Top => BoxHandle::Right,
            BoxHandle::TopRight => BoxHandle::BottomRight,
            BoxHandle::Right => BoxHandle::Bottom,
            BoxHandle::BottomRight => BoxHandle::BottomLeft,
            BoxHandle::Bottom => BoxHandle::Left,
            BoxHandle::BottomLeft => BoxHandle::TopLeft,
            BoxHandle::Left => BoxHandle::Top,
        },
    }
}

/// Convert a page-space handle into its screen-space visual handle under `rot`.
pub(crate) const fn rotate_box_handle(h: BoxHandle, rot: Rotation) -> BoxHandle {
    let inv = match rot {
        Rotation::Deg0 => Rotation::Deg0,
        Rotation::Deg90 => Rotation::Deg270,
        Rotation::Deg180 => Rotation::Deg180,
        Rotation::Deg270 => Rotation::Deg90,
    };
    unrotate_box_handle(h, inv)
}

/// Safe clamp that never panics even when `min > max`.
fn safe_clamp(val: f32, lo: f32, hi: f32) -> f32 {
    if lo <= hi { val.clamp(lo, hi) } else { lo }
}

/// Compute panic-free clamped moved/resized rectangle inside `bounds`, anchoring
/// the opposite edge/corner properly when `keep_aspect` is enabled.
pub(crate) fn compute_resized_rect(
    orig: PageRect,
    handle: BoxHandle,
    dx: f32,
    dy: f32,
    bounds: PageRect,
    keep_aspect: bool,
) -> PageRect {
    let min_w = 14.0f32
        .min(orig.width().max(4.0))
        .min(bounds.width().max(4.0));
    let min_h = 14.0f32
        .min(orig.height().max(4.0))
        .min(bounds.height().max(4.0));

    if handle == BoxHandle::Move {
        let w = orig.width().min(bounds.width().max(1.0));
        let h = orig.height().min(bounds.height().max(1.0));
        let nx0 = safe_clamp(orig.x0 + dx, bounds.x0, (bounds.x1 - w).max(bounds.x0));
        let ny0 = safe_clamp(orig.y0 + dy, bounds.y0, (bounds.y1 - h).max(bounds.y0));
        return PageRect::new(nx0, ny0, nx0 + w, ny0 + h);
    }

    if keep_aspect && orig.width() > 1.0 && orig.height() > 1.0 {
        return compute_aspect_locked_rect(orig, handle, dx, dy, bounds, min_w, min_h);
    }

    let (mut x0, mut y0, mut x1, mut y1) = (orig.x0, orig.y0, orig.x1, orig.y1);
    let max_x0 = (orig.x1 - min_w).max(bounds.x0);
    let max_y0 = (orig.y1 - min_h).max(bounds.y0);
    let min_x1 = (orig.x0 + min_w).min(bounds.x1);
    let min_y1 = (orig.y0 + min_h).min(bounds.y1);

    match handle {
        BoxHandle::TopLeft => {
            x0 = safe_clamp(orig.x0 + dx, bounds.x0, max_x0);
            y0 = safe_clamp(orig.y0 + dy, bounds.y0, max_y0);
        }
        BoxHandle::Top => y0 = safe_clamp(orig.y0 + dy, bounds.y0, max_y0),
        BoxHandle::TopRight => {
            x1 = safe_clamp(orig.x1 + dx, min_x1, bounds.x1);
            y0 = safe_clamp(orig.y0 + dy, bounds.y0, max_y0);
        }
        BoxHandle::Right => x1 = safe_clamp(orig.x1 + dx, min_x1, bounds.x1),
        BoxHandle::BottomRight => {
            x1 = safe_clamp(orig.x1 + dx, min_x1, bounds.x1);
            y1 = safe_clamp(orig.y1 + dy, min_y1, bounds.y1);
        }
        BoxHandle::Bottom => y1 = safe_clamp(orig.y1 + dy, min_y1, bounds.y1),
        BoxHandle::BottomLeft => {
            x0 = safe_clamp(orig.x0 + dx, bounds.x0, max_x0);
            y1 = safe_clamp(orig.y1 + dy, min_y1, bounds.y1);
        }
        BoxHandle::Left => x0 = safe_clamp(orig.x0 + dx, bounds.x0, max_x0),
        BoxHandle::Move => {}
    }
    PageRect::new(x0, y0, x1, y1)
}

fn compute_aspect_locked_rect(
    orig: PageRect,
    handle: BoxHandle,
    dx: f32,
    dy: f32,
    bounds: PageRect,
    min_w: f32,
    min_h: f32,
) -> PageRect {
    let w0 = orig.width().max(1.0);
    let h0 = orig.height().max(1.0);
    let min_s = (min_w / w0).max(min_h / h0);

    let (raw_s, avail_w, avail_h, anchor_right, anchor_bottom) = match handle {
        BoxHandle::TopLeft => (
            ((w0 - dx) / w0).min((h0 - dy) / h0),
            orig.x1 - bounds.x0,
            orig.y1 - bounds.y0,
            true,
            true,
        ),
        BoxHandle::TopRight => (
            ((w0 + dx) / w0).min((h0 - dy) / h0),
            bounds.x1 - orig.x0,
            orig.y1 - bounds.y0,
            false,
            true,
        ),
        BoxHandle::BottomLeft => (
            ((w0 - dx) / w0).min((h0 + dy) / h0),
            orig.x1 - bounds.x0,
            bounds.y1 - orig.y0,
            true,
            false,
        ),
        BoxHandle::BottomRight => (
            ((w0 + dx) / w0).max((h0 + dy) / h0),
            bounds.x1 - orig.x0,
            bounds.y1 - orig.y0,
            false,
            false,
        ),
        BoxHandle::Left => (
            (w0 - dx) / w0,
            orig.x1 - bounds.x0,
            bounds.y1 - orig.y0,
            true,
            false,
        ),
        BoxHandle::Right => (
            (w0 + dx) / w0,
            bounds.x1 - orig.x0,
            bounds.y1 - orig.y0,
            false,
            false,
        ),
        BoxHandle::Top => (
            (h0 - dy) / h0,
            bounds.x1 - orig.x0,
            orig.y1 - bounds.y0,
            false,
            true,
        ),
        BoxHandle::Bottom => (
            (h0 + dy) / h0,
            bounds.x1 - orig.x0,
            bounds.y1 - orig.y0,
            false,
            false,
        ),
        BoxHandle::Move => return orig,
    };

    let max_s = (avail_w.max(min_w) / w0).min(avail_h.max(min_h) / h0);
    let s = safe_clamp(raw_s, min_s.min(max_s), max_s.max(min_s));
    let nw = w0 * s;
    let nh = h0 * s;
    let (x0, x1) = if anchor_right {
        (orig.x1 - nw, orig.x1)
    } else {
        (orig.x0, orig.x0 + nw)
    };
    let (y0, y1) = if anchor_bottom {
        (orig.y1 - nh, orig.y1)
    } else {
        (orig.y0, orig.y0 + nh)
    };
    PageRect::new(x0, y0, x1, y1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_resized_rect_never_panics_on_edge_hugging_tiny_boxes() {
        let bounds = PageRect::new(0.0, 0.0, 595.0, 842.0);
        let tiny_edge = PageRect::new(0.0, 0.0, 8.0, 8.0);
        for h in [
            BoxHandle::TopLeft,
            BoxHandle::Top,
            BoxHandle::TopRight,
            BoxHandle::Right,
            BoxHandle::BottomRight,
            BoxHandle::Bottom,
            BoxHandle::BottomLeft,
            BoxHandle::Left,
            BoxHandle::Move,
        ] {
            let r1 = compute_resized_rect(tiny_edge, h, -50.0, -50.0, bounds, false);
            let r2 = compute_resized_rect(tiny_edge, h, 50.0, 50.0, bounds, true);
            assert!(r1.width() > 0.0 && r1.height() > 0.0);
            assert!(r2.width() > 0.0 && r2.height() > 0.0);
        }
    }

    #[test]
    fn aspect_lock_anchors_opposite_corner_on_top_left_and_bottom() {
        let bounds = PageRect::new(0.0, 0.0, 595.0, 842.0);
        let orig = PageRect::new(100.0, 100.0, 300.0, 200.0); // 2:1 aspect ratio
        let tl = compute_resized_rect(orig, BoxHandle::TopLeft, -40.0, -20.0, bounds, true);
        assert!((tl.x1 - orig.x1).abs() < 0.01 && (tl.y1 - orig.y1).abs() < 0.01);
        assert!((tl.width() / tl.height() - 2.0).abs() < 0.01);

        let bot = compute_resized_rect(orig, BoxHandle::Bottom, 0.0, 50.0, bounds, true);
        assert!((bot.height() - 150.0).abs() < 0.01);
        assert!((bot.width() - 300.0).abs() < 0.01);
    }
}
