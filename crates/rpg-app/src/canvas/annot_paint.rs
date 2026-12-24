//! Two-layer zero-ghost annotation & redaction overlay painter using strictly
//! paper-keyed [`CanvasPalette`] tokens (zero raw `Color32` hues, zero per-frame clones).

use crate::canvas::annot_bar::{
    paint_sticky_note_badge, paint_sticky_note_card, remap_arrow_for_rect, snap_markup_quads,
};
use crate::canvas::annot_interact::{annot_is_resizable, hit_annotation};
use crate::canvas::box_handles::paint_resize_handles_with_fill;
use crate::canvas::layout::{page_pt_to_screen_rot, page_rect_to_screen_rot};
use crate::commands::PointerTool;
use crate::tab::DocumentTab;
use crate::theme::{CanvasPalette, annot_canvas_color, annot_to_color32, with_alpha};
use eframe::egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2};
use rpg_model::{
    AnnotColor, Annotation, AnnotationKind, PageIndex, PageMetrics, PagePoint, PageRect, Rotation,
};
use rpg_render::RenderTheme;

/// Per-page annotation rendering parameters.
#[derive(Clone, Copy)]
pub(crate) struct AnnotPaintArgs {
    pub page: PageIndex,
    pub metrics: PageMetrics,
    pub screen_rect: Rect,
    pub zoom: f32,
    pub render_theme: RenderTheme,
    /// `true` when the base tile rendered `RenderContent::all()` (unmodified native
    /// annotations are already baked into the base tile and must NOT be double-painted).
    pub base_has_native_annots: bool,
    /// `true` only in `Read` / `Annotate` modes so selection handles & hover cards never
    /// bleed into `Edit` or `Forms` modes.
    pub allow_hover_select: bool,
    pub active_tool: PointerTool,
    pub active_color: AnnotColor,
    pub hover_pt: Option<PagePoint>,
    pub can_edit_annot: bool,
}

#[derive(Clone, Copy)]
struct PageProj {
    screen: Rect,
    page_w: f32,
    page_h: f32,
    zoom: f32,
    rot: Rotation,
}

impl PageProj {
    fn pt(self, p: PagePoint) -> Pos2 {
        page_pt_to_screen_rot(
            p,
            self.page_w,
            self.page_h,
            self.screen,
            self.zoom,
            self.rot,
        )
    }

    fn rect(self, r: PageRect) -> Rect {
        page_rect_to_screen_rot(
            r,
            self.page_w,
            self.page_h,
            self.screen,
            self.zoom,
            self.rot,
        )
    }
}

/// Paint live annotations (skipping already-baked native bodies on clean pages), hover/selection
/// affordances, resize handles, collapsed-until-hovered StickyNote cards, and live creation previews.
pub(crate) fn paint_page_annotations(painter: &Painter, tab: &DocumentTab, args: AnnotPaintArgs) {
    let cp = CanvasPalette::for_render_theme(args.render_theme);
    let proj = PageProj {
        screen: args.screen_rect,
        page_w: args.metrics.width_pt,
        page_h: args.metrics.height_pt,
        zoom: args.zoom,
        rot: tab.layout.view_rotation,
    };
    let clip = painter.clip_rect();
    let allow_hover = args.allow_hover_select && args.active_tool == PointerTool::Select;
    let hovered_id = allow_hover
        .then_some(args.hover_pt)
        .flatten()
        .and_then(|pt| hit_annotation(tab, args.page, pt));

    for annot in tab.overlay.page_annotations(args.page) {
        let selected = args.allow_hover_select && tab.selected_annot == Some(annot.id);
        let hovered = hovered_id == Some(annot.id);
        let drag_rect = if selected
            && let Some(drag) = &tab.annot_drag
            && drag.page == args.page
        {
            Some((drag.orig_rect, drag.current_rect))
        } else {
            None
        };
        let eff_rect = drag_rect.map_or(annot.rect, |(_, cur)| cur);
        let outer = proj.rect(eff_rect);
        let is_note = matches!(annot.kind, AnnotationKind::StickyNote);
        let cull_pad = if is_note && (hovered || selected) {
            220.0
        } else {
            8.0
        };
        if !outer.expand(cull_pad).intersects(clip) {
            continue;
        }
        let skip_native_body = args.base_has_native_annots
            && annot.pdf_obj_num.is_some()
            && !tab.overlay.is_annot_modified(annot.id)
            && drag_rect.is_none();

        if !skip_native_body {
            paint_annot_body(
                painter,
                annot,
                eff_rect,
                drag_rect,
                proj,
                args.render_theme,
                cp,
            );
        }
        if is_note && (hovered || selected) {
            paint_sticky_note_card(painter, annot, outer, proj.screen, proj.zoom, cp);
        }
        if selected {
            painter.rect_stroke(
                outer.expand(2.5),
                3u8,
                Stroke::new(1.6, cp.canvas_accent),
                StrokeKind::Outside,
            );
            if args.can_edit_annot && annot_is_resizable(&annot.kind) {
                paint_resize_handles_with_fill(painter, outer, cp.canvas_accent, cp.handle_fill);
            }
        } else if hovered {
            painter.rect_stroke(
                outer.expand(1.5),
                3u8,
                Stroke::new(1.1, cp.annot_hover_stroke),
                StrokeKind::Outside,
            );
        }
    }

    if args.active_tool.is_annot_tool() && tab.draw_draft.page == Some(args.page) {
        paint_active_draw_draft(painter, tab, args, proj, cp);
    }
}

fn paint_annot_body(
    painter: &Painter,
    annot: &Annotation,
    eff_rect: PageRect,
    drag: Option<(PageRect, PageRect)>,
    proj: PageProj,
    render_theme: RenderTheme,
    cp: CanvasPalette,
) {
    let zoom = proj.zoom;
    let solid = if matches!(
        annot.kind,
        AnnotationKind::StickyNote | AnnotationKind::Highlight { .. }
    ) {
        annot_to_color32(annot.color)
    } else {
        annot_canvas_color(annot.color, render_theme)
    };
    let outer = proj.rect(eff_rect);
    let delta = drag.map_or((0.0, 0.0), |(o, c)| (c.x0 - o.x0, c.y0 - o.y0));

    match &annot.kind {
        AnnotationKind::Highlight { .. }
        | AnnotationKind::Underline { .. }
        | AnnotationKind::StrikeOut { .. } => {
            paint_markup_body(painter, annot, delta, proj, solid);
        }
        AnnotationKind::StickyNote => paint_sticky_note_badge(painter, outer, zoom, solid, cp),
        AnnotationKind::FreeText { text, font_size_pt } => {
            paint_freetext_body(painter, outer, text, *font_size_pt, zoom, solid, cp);
        }
        AnnotationKind::Ink {
            strokes,
            stroke_width,
        } => {
            let st = Stroke::new((stroke_width * zoom).max(1.2), solid);
            for s in strokes {
                if s.len() >= 2 {
                    let pts: Vec<Pos2> = s
                        .iter()
                        .map(|&p| proj.pt(PagePoint::new(p.x + delta.0, p.y + delta.1)))
                        .collect();
                    painter.add(Shape::line(pts, st));
                }
            }
        }
        AnnotationKind::Rectangle { stroke_width, fill } => {
            if let Some(fc) = fill {
                painter.rect_filled(outer, 1u8, to_color32(*fc));
            }
            painter.rect_stroke(
                outer,
                1u8,
                Stroke::new((stroke_width * zoom).max(1.2), solid),
                StrokeKind::Inside,
            );
        }
        AnnotationKind::Ellipse { stroke_width, fill } => {
            paint_ellipse(
                painter,
                outer,
                Stroke::new((stroke_width * zoom).max(1.2), solid),
                fill.map(to_color32),
            );
        }
        AnnotationKind::Arrow {
            start,
            end,
            stroke_width,
        } => {
            let (s_pt, e_pt) = match drag {
                Some((orig_r, cur_r)) => remap_arrow_for_rect(*start, *end, orig_r, cur_r),
                None => (*start, *end),
            };
            paint_arrow(
                painter,
                proj.pt(s_pt),
                proj.pt(e_pt),
                *stroke_width,
                zoom,
                solid,
            );
        }
        AnnotationKind::Stamp { kind } => paint_stamp_body(painter, outer, kind.label(), solid),
        AnnotationKind::Redaction { overlay_text, .. } => {
            paint_redaction_box(painter, outer, proj.screen, overlay_text.as_deref(), cp);
        }
    }
}

fn paint_markup_body(
    painter: &Painter,
    annot: &Annotation,
    (dx, dy): (f32, f32),
    proj: PageProj,
    solid: Color32,
) {
    let st = Stroke::new((1.6 * proj.zoom).max(1.2), solid);
    match &annot.kind {
        AnnotationKind::Highlight { quads } => {
            let fill = with_alpha(solid, annot.color.a.clamp(55, 130));
            for q in quads {
                let shifted = PageRect::new(q.x0 + dx, q.y0 + dy, q.x1 + dx, q.y1 + dy);
                painter.rect_filled(proj.rect(shifted), 2u8, fill);
            }
        }
        AnnotationKind::Underline { quads } => {
            for q in quads {
                painter.line_segment(
                    [
                        proj.pt(PagePoint::new(q.x0 + dx, q.y1 + dy)),
                        proj.pt(PagePoint::new(q.x1 + dx, q.y1 + dy)),
                    ],
                    st,
                );
            }
        }
        AnnotationKind::StrikeOut { quads } => {
            for q in quads {
                let mid_y = (q.y0 + q.y1) * 0.5 + dy;
                painter.line_segment(
                    [
                        proj.pt(PagePoint::new(q.x0 + dx, mid_y)),
                        proj.pt(PagePoint::new(q.x1 + dx, mid_y)),
                    ],
                    st,
                );
            }
        }
        _ => {}
    }
}

fn paint_freetext_body(
    painter: &Painter,
    outer: Rect,
    text: &str,
    font_size_pt: f32,
    zoom: f32,
    solid: Color32,
    cp: CanvasPalette,
) {
    let pad_x = (5.0 * zoom).clamp(4.0, 10.0);
    let pad_y = (4.0 * zoom).clamp(3.0, 8.0);
    painter.rect_filled(outer, 3u8, cp.free_text_bg);
    painter.rect_stroke(outer, 3u8, Stroke::new(1.1, solid), StrokeKind::Inside);
    let inner_p = painter.with_clip_rect(outer.shrink(2.0).intersect(painter.clip_rect()));
    let galley = inner_p.layout(
        text.to_owned(),
        FontId::proportional((font_size_pt * zoom).clamp(9.0, 36.0)),
        solid,
        (outer.width() - pad_x * 2.0).max(16.0),
    );
    inner_p.galley(outer.min + Vec2::new(pad_x, pad_y), galley, solid);
}

fn paint_stamp_body(painter: &Painter, outer: Rect, label: &str, solid: Color32) {
    painter.rect_filled(outer, 3u8, with_alpha(solid, 26));
    painter.rect_stroke(outer, 3u8, Stroke::new(2.0, solid), StrokeKind::Inside);
    painter.rect_stroke(
        outer.shrink(3.0),
        2u8,
        Stroke::new(0.9, solid),
        StrokeKind::Inside,
    );
    painter.text(
        outer.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional((outer.height() * 0.48).clamp(10.0, 26.0)),
        solid,
    );
}

fn paint_active_draw_draft(
    painter: &Painter,
    tab: &DocumentTab,
    args: AnnotPaintArgs,
    proj: PageProj,
    cp: CanvasPalette,
) {
    let solid = if args.active_tool == PointerTool::Highlight {
        annot_to_color32(args.active_color)
    } else {
        annot_canvas_color(args.active_color, args.render_theme)
    };
    if tab.draw_draft.ink_points.len() >= 2 {
        let pts: Vec<Pos2> = tab
            .draw_draft
            .ink_points
            .iter()
            .map(|&p| proj.pt(p))
            .collect();
        painter.add(Shape::line(
            pts,
            Stroke::new((2.0 * proj.zoom).max(1.4), solid),
        ));
        return;
    }
    let (Some(a), Some(b)) = (tab.draw_draft.start, tab.draw_draft.current) else {
        return;
    };
    let page_r = PageRect::new(a.x, a.y, b.x, b.y);
    let screen_r = proj.rect(page_r);
    match args.active_tool {
        PointerTool::Arrow => paint_arrow(painter, proj.pt(a), proj.pt(b), 2.0, proj.zoom, solid),
        PointerTool::Ellipse => paint_ellipse(
            painter,
            screen_r,
            Stroke::new((1.8 * proj.zoom).max(1.2), solid),
            None,
        ),
        PointerTool::Rectangle => {
            painter.rect_stroke(
                screen_r,
                1u8,
                Stroke::new((1.8 * proj.zoom).max(1.2), solid),
                StrokeKind::Inside,
            );
        }
        PointerTool::FreeText => {
            painter.rect_filled(screen_r, 3u8, cp.free_text_bg);
            painter.rect_stroke(screen_r, 3u8, Stroke::new(1.2, solid), StrokeKind::Inside);
        }
        PointerTool::Highlight => {
            let quads = snap_markup_quads(tab, args.page, page_r);
            let fill = with_alpha(solid, 95);
            for q in quads {
                painter.rect_filled(proj.rect(q), 2u8, fill);
            }
        }
        PointerTool::Underline | PointerTool::StrikeOut => {
            let quads = snap_markup_quads(tab, args.page, page_r);
            let st = Stroke::new((1.6 * proj.zoom).max(1.2), solid);
            let is_strike = args.active_tool == PointerTool::StrikeOut;
            for q in quads {
                let y = if is_strike { (q.y0 + q.y1) * 0.5 } else { q.y1 };
                painter.line_segment(
                    [
                        proj.pt(PagePoint::new(q.x0, y)),
                        proj.pt(PagePoint::new(q.x1, y)),
                    ],
                    st,
                );
            }
        }
        PointerTool::Redact => {
            painter.rect_filled(screen_r, 1u8, cp.redact_fill);
            painter.rect_stroke(
                screen_r,
                1u8,
                Stroke::new(1.6, cp.redact_stroke),
                StrokeKind::Inside,
            );
        }
        _ => {}
    }
}

fn paint_ellipse(painter: &Painter, outer: Rect, stroke: Stroke, fill: Option<Color32>) {
    let center = outer.center();
    let (rx, ry) = (outer.width() * 0.5, outer.height() * 0.5);
    let pts: Vec<Pos2> = (0..=40)
        .map(|i| {
            let theta = (i as f32 / 40.0) * std::f32::consts::TAU;
            Pos2::new(center.x + rx * theta.cos(), center.y + ry * theta.sin())
        })
        .collect();
    if let Some(fc) = fill {
        painter.add(Shape::convex_polygon(pts.clone(), fc, Stroke::NONE));
    }
    painter.add(Shape::closed_line(pts, stroke));
}

fn paint_arrow(
    painter: &Painter,
    p0: Pos2,
    p1: Pos2,
    stroke_width: f32,
    zoom: f32,
    solid: Color32,
) {
    let stroke = Stroke::new((stroke_width * zoom).max(1.4), solid);
    painter.line_segment([p0, p1], stroke);
    let angle = (p1.y - p0.y).atan2(p1.x - p0.x);
    let head = (stroke_width * 4.8 * zoom).clamp(7.0, 22.0);
    for offset in [2.62f32, -2.62f32] {
        let wing = Pos2::new(
            p1.x + head * (angle + offset).cos(),
            p1.y + head * (angle + offset).sin(),
        );
        painter.line_segment([p1, wing], stroke);
    }
}

fn paint_redaction_box(
    painter: &Painter,
    outer: Rect,
    page_screen: Rect,
    overlay_text: Option<&str>,
    cp: CanvasPalette,
) {
    painter.rect_filled(outer, 1u8, cp.redact_fill);
    painter.rect_stroke(
        outer,
        1u8,
        Stroke::new(1.8, cp.redact_stroke),
        StrokeKind::Inside,
    );
    let tag = overlay_text.unwrap_or("REDACTED");
    let galley = painter.layout_no_wrap(tag.to_owned(), FontId::proportional(9.5), Color32::WHITE);
    let pill_size = galley.size() + Vec2::new(8.0, 3.0);
    let pill_pos = Pos2::new(
        outer.min.x,
        (outer.min.y - pill_size.y).max(page_screen.min.y),
    );
    let pill_rect = Rect::from_min_size(pill_pos, pill_size);
    painter.rect_filled(pill_rect, 2u8, cp.redact_badge_bg);
    painter.galley(pill_pos + Vec2::new(4.0, 1.5), galley, Color32::WHITE);
}

fn to_color32(c: AnnotColor) -> Color32 {
    with_alpha(annot_to_color32(c), c.a)
}
