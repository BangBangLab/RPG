//! Live annotation & redaction preview overlay painter on the PDF canvas.

use crate::canvas::layout::{page_pt_to_screen, page_rect_to_screen};
use crate::tab::DocumentTab;
use crate::theme::Palette;
use eframe::egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2};
use rpg_model::{AnnotColor, Annotation, AnnotationKind, PageIndex, PageRect};

/// Paint all live annotations and active drawing draft belonging to `page` over `screen_rect`.
pub(crate) fn paint_page_annotations(
    painter: &Painter,
    tab: &DocumentTab,
    page: PageIndex,
    screen_rect: Rect,
    zoom: f32,
    palette: Palette,
) {
    for annot in tab.overlay.page_annotations(page) {
        let selected = tab.selected_annot == Some(annot.id);
        paint_single_annotation(painter, annot, screen_rect, zoom, selected, palette);
    }

    if tab.draw_draft.page == Some(page) {
        if tab.draw_draft.ink_points.len() >= 2 {
            let pts: Vec<Pos2> = tab
                .draw_draft
                .ink_points
                .iter()
                .map(|&p| page_pt_to_screen(p, screen_rect, zoom))
                .collect();
            painter.add(Shape::line(pts, Stroke::new(2.0 * zoom, palette.accent)));
        } else if let (Some(a), Some(b)) = (tab.draw_draft.start, tab.draw_draft.current) {
            let r = page_rect_to_screen(PageRect::new(a.x, a.y, b.x, b.y), screen_rect, zoom);
            painter.rect_filled(r, 2u8, palette.accent_soft);
            painter.rect_stroke(
                r,
                2u8,
                Stroke::new(1.5, palette.accent),
                StrokeKind::Outside,
            );
        }
    }
}

fn paint_single_annotation(
    painter: &Painter,
    annot: &Annotation,
    page_screen: Rect,
    zoom: f32,
    selected: bool,
    palette: Palette,
) {
    let solid = Color32::from_rgb(annot.color.r, annot.color.g, annot.color.b);
    let outer = page_rect_to_screen(annot.rect, page_screen, zoom);

    match &annot.kind {
        AnnotationKind::Highlight { quads } => {
            let fill = Color32::from_rgba_unmultiplied(
                annot.color.r,
                annot.color.g,
                annot.color.b,
                annot.color.a.clamp(55, 130),
            );
            for &q in quads {
                painter.rect_filled(page_rect_to_screen(q, page_screen, zoom), 2u8, fill);
            }
        }
        AnnotationKind::Underline { quads } => {
            let stroke = Stroke::new((1.6 * zoom).max(1.2), solid);
            for &q in quads {
                let r = page_rect_to_screen(q, page_screen, zoom);
                painter.line_segment(
                    [Pos2::new(r.min.x, r.max.y), Pos2::new(r.max.x, r.max.y)],
                    stroke,
                );
            }
        }
        AnnotationKind::StrikeOut { quads } => {
            let stroke = Stroke::new((1.6 * zoom).max(1.2), solid);
            for &q in quads {
                let r = page_rect_to_screen(q, page_screen, zoom);
                let mid = (r.min.y + r.max.y) * 0.5;
                painter.line_segment([Pos2::new(r.min.x, mid), Pos2::new(r.max.x, mid)], stroke);
            }
        }
        AnnotationKind::StickyNote => {
            paint_sticky_note(painter, annot, outer, page_screen, zoom, solid);
        }
        AnnotationKind::FreeText { text, font_size_pt } => {
            painter.rect_filled(
                outer,
                3u8,
                Color32::from_rgba_unmultiplied(255, 253, 240, 232),
            );
            painter.rect_stroke(outer, 3u8, Stroke::new(1.1, solid), StrokeKind::Inside);
            painter.text(
                outer.min + Vec2::new(5.0, 4.0),
                Align2::LEFT_TOP,
                text,
                FontId::proportional((font_size_pt * zoom).clamp(9.0, 36.0)),
                solid,
            );
        }
        AnnotationKind::Ink {
            strokes,
            stroke_width,
        } => {
            let stroke = Stroke::new((stroke_width * zoom).max(1.2), solid);
            for s in strokes {
                if s.len() >= 2 {
                    let pts: Vec<Pos2> = s
                        .iter()
                        .map(|&p| page_pt_to_screen(p, page_screen, zoom))
                        .collect();
                    painter.add(Shape::line(pts, stroke));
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
            let stroke = Stroke::new((stroke_width * zoom).max(1.2), solid);
            let center = outer.center();
            let rx = outer.width() * 0.5;
            let ry = outer.height() * 0.5;
            let pts: Vec<Pos2> = (0..=40)
                .map(|i| {
                    let theta = (i as f32 / 40.0) * std::f32::consts::TAU;
                    Pos2::new(center.x + rx * theta.cos(), center.y + ry * theta.sin())
                })
                .collect();
            if let Some(fc) = fill {
                painter.add(Shape::convex_polygon(
                    pts.clone(),
                    to_color32(*fc),
                    Stroke::NONE,
                ));
            }
            painter.add(Shape::closed_line(pts, stroke));
        }
        AnnotationKind::Arrow {
            start,
            end,
            stroke_width,
        } => {
            let p0 = page_pt_to_screen(*start, page_screen, zoom);
            let p1 = page_pt_to_screen(*end, page_screen, zoom);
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
        AnnotationKind::Stamp { kind } => {
            painter.rect_filled(
                outer,
                3u8,
                Color32::from_rgba_unmultiplied(annot.color.r, annot.color.g, annot.color.b, 26),
            );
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
                kind.label(),
                FontId::proportional((outer.height() * 0.48).clamp(10.0, 26.0)),
                solid,
            );
        }
        AnnotationKind::Redaction { overlay_text, .. } => {
            painter.rect_filled(outer, 1u8, Color32::from_rgba_unmultiplied(220, 38, 38, 56));
            painter.rect_stroke(
                outer,
                1u8,
                Stroke::new(1.8, Color32::from_rgb(214, 34, 34)),
                StrokeKind::Inside,
            );
            let tag = overlay_text.as_deref().unwrap_or("REDACTED");
            let galley =
                painter.layout_no_wrap(tag.to_owned(), FontId::proportional(9.5), Color32::WHITE);
            let pill_size = galley.size() + Vec2::new(8.0, 3.0);
            let pill_pos = Pos2::new(
                outer.min.x,
                (outer.min.y - pill_size.y).max(page_screen.min.y),
            );
            let pill_rect = Rect::from_min_size(pill_pos, pill_size);
            painter.rect_filled(pill_rect, 2u8, Color32::from_rgb(198, 32, 32));
            painter.galley(pill_pos + Vec2::new(4.0, 1.5), galley, Color32::WHITE);
        }
    }

    if selected {
        painter.rect_stroke(
            outer.expand(2.5),
            3u8,
            Stroke::new(1.6, palette.accent),
            StrokeKind::Outside,
        );
    }
}

fn paint_sticky_note(
    painter: &Painter,
    annot: &Annotation,
    outer: Rect,
    page_screen: Rect,
    zoom: f32,
    solid: Color32,
) {
    let badge = Rect::from_min_size(outer.min, Vec2::splat((22.0 * zoom).clamp(18.0, 32.0)));
    painter.rect_filled(badge, 4u8, solid);
    painter.rect_stroke(
        badge,
        4u8,
        Stroke::new(1.2, Color32::from_rgb(120, 74, 12)),
        StrokeKind::Inside,
    );
    painter.text(
        badge.center(),
        Align2::CENTER_CENTER,
        "✎",
        FontId::proportional((13.0 * zoom).clamp(11.0, 18.0)),
        Color32::from_rgb(72, 42, 6),
    );
    if !annot.contents.is_empty() {
        let snippet: String = annot.contents.chars().take(24).collect();
        let galley = painter.layout_no_wrap(
            snippet,
            FontId::proportional(11.5),
            Color32::from_rgb(56, 40, 12),
        );
        let tip_size = galley.size() + Vec2::new(10.0, 6.0);
        let right_pos = Pos2::new(badge.max.x + 6.0, badge.min.y);
        let tip_pos = if right_pos.x + tip_size.x > page_screen.max.x - 4.0 {
            Pos2::new(
                (badge.min.x - 6.0 - tip_size.x).max(page_screen.min.x + 4.0),
                badge.min.y,
            )
        } else {
            right_pos
        };
        let tip_rect = Rect::from_min_size(tip_pos, tip_size);
        painter.rect_filled(tip_rect, 4u8, Color32::from_rgb(255, 248, 214));
        painter.rect_stroke(
            tip_rect,
            4u8,
            Stroke::new(1.0, Color32::from_rgb(218, 178, 72)),
            StrokeKind::Inside,
        );
        painter.galley(tip_pos + Vec2::new(5.0, 3.0), galley, Color32::BLACK);
    }
}

fn to_color32(c: AnnotColor) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r, c.g, c.b, c.a)
}
