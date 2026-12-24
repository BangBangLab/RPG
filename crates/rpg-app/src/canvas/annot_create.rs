//! Annotation creation builders (point tools StickyNote/Stamp and drag tools
//! Highlight/Underline/StrikeOut/FreeText/Ink/Shapes/Arrow/Redact) extracted from
//! [`super::annot_interact`] to keep each module focused and under 400 lines.

use crate::canvas::annot_bar::snap_markup_quads;
use crate::canvas::annot_interact::AnnotToolSpec;
use crate::commands::PointerTool;
use crate::tab::DocumentTab;
use eframe::egui::Response;
use rpg_edit::AddAnnotationCmd;
use rpg_model::{AnnotColor, Annotation, AnnotationKind, PageIndex, PagePoint, PageRect};

pub(super) fn handle_point_annot(
    tab: &mut DocumentTab,
    spec: AnnotToolSpec<'_>,
    response: &Response,
    hit: Option<(PageIndex, PagePoint)>,
) -> bool {
    if !response.clicked() {
        return false;
    }
    let Some((page, pt)) = hit else {
        return false;
    };
    let id = tab.overlay.alloc_annot_id();
    let annot = match spec.tool {
        PointerTool::StickyNote => Annotation {
            id,
            page,
            rect: PageRect::new(pt.x, pt.y, pt.x + 24.0, pt.y + 24.0),
            color: AnnotColor::NOTE_AMBER,
            contents: spec.locale.pick("批注内容", "Note").to_owned(),
            author: "RPG".to_owned(),
            modified: String::new(),
            kind: AnnotationKind::StickyNote,
            pdf_obj_num: None,
        },
        _ => Annotation {
            id,
            page,
            rect: PageRect::new(pt.x, pt.y, pt.x + 128.0, pt.y + 34.0),
            color: AnnotColor::RED,
            contents: spec.stamp_kind.label().to_owned(),
            author: "RPG".to_owned(),
            modified: String::new(),
            kind: AnnotationKind::Stamp {
                kind: spec.stamp_kind.clone(),
            },
            pdf_obj_num: None,
        },
    };
    tab.history
        .execute(Box::new(AddAnnotationCmd::new(annot)), &mut tab.overlay);
    tab.selected_annot = Some(id);
    if spec.tool == PointerTool::StickyNote {
        tab.annot_text_focus_requested = Some(id);
    }
    true
}

pub(super) fn finalize_drag_annot(tab: &mut DocumentTab, spec: AnnotToolSpec<'_>) -> bool {
    let (Some(page), Some(start), Some(end)) = (
        tab.draw_draft.page.take(),
        tab.draw_draft.start.take(),
        tab.draw_draft.current.take(),
    ) else {
        return false;
    };
    let ink = std::mem::take(&mut tab.draw_draft.ink_points);
    let rect = PageRect::new(start.x, start.y, end.x, end.y);
    if spec.tool != PointerTool::Ink && rect.width() < 4.0 && rect.height() < 4.0 {
        return false;
    }

    let Some((final_rect, kind, eff_color, contents)) =
        build_drag_annot_kind(tab, page, rect, start, end, ink, spec)
    else {
        return false;
    };

    let id = tab.overlay.alloc_annot_id();
    let annot = Annotation {
        id,
        page,
        rect: final_rect,
        color: eff_color,
        contents,
        author: "RPG".to_owned(),
        modified: String::new(),
        kind,
        pdf_obj_num: None,
    };
    tab.history
        .execute(Box::new(AddAnnotationCmd::new(annot)), &mut tab.overlay);
    tab.selected_annot = Some(id);
    if spec.tool == PointerTool::FreeText {
        tab.annot_text_focus_requested = Some(id);
    }
    true
}

fn build_drag_annot_kind(
    tab: &DocumentTab,
    page: PageIndex,
    rect: PageRect,
    start: PagePoint,
    end: PagePoint,
    ink: Vec<PagePoint>,
    spec: AnnotToolSpec<'_>,
) -> Option<(PageRect, AnnotationKind, AnnotColor, String)> {
    let color = spec.color;
    match spec.tool {
        PointerTool::Highlight | PointerTool::Underline | PointerTool::StrikeOut => {
            let quads = snap_markup_quads(tab, page, rect);
            let bounds = quads_bounds(&quads).unwrap_or(rect);
            let kind = match spec.tool {
                PointerTool::Highlight => AnnotationKind::Highlight { quads },
                PointerTool::Underline => AnnotationKind::Underline { quads },
                _ => AnnotationKind::StrikeOut { quads },
            };
            Some((bounds, kind, color, String::new()))
        }
        PointerTool::FreeText => {
            let default_txt = spec.locale.pick("自由文本批注", "Free Text").to_owned();
            Some((
                PageRect::new(
                    rect.x0,
                    rect.y0,
                    rect.x0 + rect.width().max(110.0),
                    rect.y0 + rect.height().max(28.0),
                ),
                AnnotationKind::FreeText {
                    text: default_txt.clone(),
                    font_size_pt: 12.0,
                },
                color,
                default_txt,
            ))
        }
        PointerTool::Ink => (ink.len() >= 2).then(|| {
            (
                ink_bounds(&ink),
                AnnotationKind::Ink {
                    strokes: vec![ink],
                    stroke_width: 2.2,
                },
                color,
                String::new(),
            )
        }),
        PointerTool::Rectangle => Some((
            rect,
            AnnotationKind::Rectangle {
                stroke_width: 1.8,
                fill: None,
            },
            color,
            String::new(),
        )),
        PointerTool::Ellipse => Some((
            rect,
            AnnotationKind::Ellipse {
                stroke_width: 1.8,
                fill: None,
            },
            color,
            String::new(),
        )),
        PointerTool::Arrow => Some((
            rect,
            AnnotationKind::Arrow {
                start,
                end,
                stroke_width: 2.0,
            },
            color,
            String::new(),
        )),
        PointerTool::Redact => Some((
            rect,
            AnnotationKind::Redaction {
                overlay_text: Some(spec.locale.pick("已脱敏", "REDACTED").to_owned()),
                fill_color: AnnotColor::BLACK,
            },
            AnnotColor::RED,
            spec.locale
                .pick("待应用密文脱敏", "Marked for Redaction")
                .to_owned(),
        )),
        _ => None,
    }
}

fn quads_bounds(quads: &[PageRect]) -> Option<PageRect> {
    let first = *quads.first()?;
    Some(quads.iter().skip(1).fold(first, |acc, &q| acc.union(q)))
}

fn ink_bounds(pts: &[PagePoint]) -> PageRect {
    let x0 = pts.iter().map(|p| p.x).fold(f32::INFINITY, f32::min);
    let y0 = pts.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
    let x1 = pts.iter().map(|p| p.x).fold(f32::NEG_INFINITY, f32::max);
    let y1 = pts.iter().map(|p| p.y).fold(f32::NEG_INFINITY, f32::max);
    PageRect::new(x0 - 2.0, y0 - 2.0, x1 + 2.0, y1 + 2.0)
}
