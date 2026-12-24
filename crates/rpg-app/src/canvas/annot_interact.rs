//! Annotation pointer drawing gestures, hit-testing, and floating selection quick-bar.

use crate::commands::{Cmd, PointerTool};
use crate::i18n::Locale;
use crate::tab::DocumentTab;
use crate::theme::Palette;
use eframe::egui::{self, Pos2, Response, Stroke};
use rpg_edit::AddAnnotationCmd;
use rpg_model::{
    AnnotColor, AnnotId, Annotation, AnnotationKind, PageIndex, PagePoint, PageRect, StampKind,
};

/// Active annotation authoring tool configuration passed into gesture handlers.
#[derive(Clone, Copy)]
pub(crate) struct AnnotToolSpec<'a> {
    pub tool: PointerTool,
    pub color: AnnotColor,
    pub stamp_kind: &'a StampKind,
}

/// Process pointer gestures for annotation creation and annotation hit selection.
pub(crate) fn handle_annot_interaction(
    tab: &mut DocumentTab,
    spec: AnnotToolSpec<'_>,
    response: &Response,
    hit: Option<(PageIndex, PagePoint)>,
) -> bool {
    if !spec.tool.is_annot_tool() {
        if response.clicked()
            && let Some((page, pt)) = hit
            && let Some(found) = hit_annotation(tab, page, pt)
        {
            tab.selected_annot = Some(found);
            return true;
        }
        return false;
    }

    // Enforce PDF document permission restrictions before authoring annotations or redactions.
    let allowed = if spec.tool == PointerTool::Redact {
        tab.doc.security_info().can_modify()
    } else {
        tab.doc.security_info().can_annotate()
    };
    if !allowed {
        return false;
    }

    if matches!(spec.tool, PointerTool::StickyNote | PointerTool::Stamp) {
        return handle_point_annot(tab, spec, response, hit);
    }

    if response.drag_started()
        && let Some((page, pt)) = hit
    {
        tab.draw_draft.page = Some(page);
        tab.draw_draft.start = Some(pt);
        tab.draw_draft.current = Some(pt);
        tab.draw_draft.ink_points.clear();
        if spec.tool == PointerTool::Ink {
            tab.draw_draft.ink_points.push(pt);
        }
        return true;
    }

    if response.dragged()
        && let Some((page, pt)) = hit
        && tab.draw_draft.page == Some(page)
    {
        tab.draw_draft.current = Some(pt);
        if spec.tool == PointerTool::Ink {
            let push = tab
                .draw_draft
                .ink_points
                .last()
                .is_none_or(|prev| (prev.x - pt.x).hypot(prev.y - pt.y) >= 1.5);
            if push {
                tab.draw_draft.ink_points.push(pt);
            }
        }
        return true;
    }

    if response.drag_stopped() {
        return finalize_drag_annot(tab, spec);
    }

    false
}

fn handle_point_annot(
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
            contents: "批注内容".to_owned(),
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
    true
}

fn finalize_drag_annot(tab: &mut DocumentTab, spec: AnnotToolSpec<'_>) -> bool {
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

    let color = spec.color;
    let (final_rect, kind, eff_color, contents) = match spec.tool {
        PointerTool::Highlight => (
            rect,
            AnnotationKind::Highlight { quads: vec![rect] },
            color,
            String::new(),
        ),
        PointerTool::Underline => (
            rect,
            AnnotationKind::Underline { quads: vec![rect] },
            color,
            String::new(),
        ),
        PointerTool::StrikeOut => (
            rect,
            AnnotationKind::StrikeOut { quads: vec![rect] },
            color,
            String::new(),
        ),
        PointerTool::FreeText => (
            PageRect::new(
                rect.x0,
                rect.y0,
                rect.x0 + rect.width().max(110.0),
                rect.y0 + rect.height().max(28.0),
            ),
            AnnotationKind::FreeText {
                text: "自由文本批注".to_owned(),
                font_size_pt: 12.0,
            },
            color,
            "自由文本批注".to_owned(),
        ),
        PointerTool::Ink => {
            if ink.len() < 2 {
                return false;
            }
            (
                ink_bounds(&ink),
                AnnotationKind::Ink {
                    strokes: vec![ink],
                    stroke_width: 2.2,
                },
                color,
                String::new(),
            )
        }
        PointerTool::Rectangle => (
            rect,
            AnnotationKind::Rectangle {
                stroke_width: 1.8,
                fill: None,
            },
            color,
            String::new(),
        ),
        PointerTool::Ellipse => (
            rect,
            AnnotationKind::Ellipse {
                stroke_width: 1.8,
                fill: None,
            },
            color,
            String::new(),
        ),
        PointerTool::Arrow => (
            rect,
            AnnotationKind::Arrow {
                start,
                end,
                stroke_width: 2.0,
            },
            color,
            String::new(),
        ),
        PointerTool::Redact => (
            rect,
            AnnotationKind::Redaction {
                overlay_text: Some("REDACTED".to_owned()),
                fill_color: AnnotColor::BLACK,
            },
            AnnotColor::RED,
            "Marked for Redaction".to_owned(),
        ),
        _ => return false,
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
    true
}

/// Floating quick-action toolbar appearing right above an active text selection.
pub(crate) fn show_selection_quick_bar(
    ctx: &egui::Context,
    anchor_screen: Pos2,
    locale: Locale,
    palette: Palette,
) -> Option<Cmd> {
    let mut cmd = None;
    let pos = Pos2::new(
        (anchor_screen.x - 120.0).max(16.0),
        (anchor_screen.y - 38.0).max(60.0),
    );
    egui::Area::new(egui::Id::unique("rpg_selection_quickbar"))
        .fixed_pos(pos)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(palette.panel_bg)
                .corner_radius(6u8)
                .inner_margin(egui::Margin::symmetric(8, 4))
                .stroke(Stroke::new(1.0, palette.border))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if ui.small_button(locale.pick("高亮", "Highlight")).clicked() {
                            cmd = Some(Cmd::MarkupSelection(PointerTool::Highlight));
                        }
                        if ui
                            .small_button(locale.pick("下划线", "Underline"))
                            .clicked()
                        {
                            cmd = Some(Cmd::MarkupSelection(PointerTool::Underline));
                        }
                        if ui.small_button(locale.pick("删除线", "Strike")).clicked() {
                            cmd = Some(Cmd::MarkupSelection(PointerTool::StrikeOut));
                        }
                        if ui.small_button(locale.pick("密文", "Redact")).clicked() {
                            cmd = Some(Cmd::MarkupSelection(PointerTool::Redact));
                        }
                        if ui.small_button(locale.pick("复制", "Copy")).clicked() {
                            cmd = Some(Cmd::CopySelection);
                        }
                    });
                });
        });
    cmd
}

fn hit_annotation(tab: &DocumentTab, page: PageIndex, pt: PagePoint) -> Option<AnnotId> {
    tab.overlay
        .page_annotations(page)
        .into_iter()
        .rev()
        .find(|a| {
            let expanded = PageRect::new(
                a.rect.x0 - 4.0,
                a.rect.y0 - 4.0,
                a.rect.x1 + 4.0,
                a.rect.y1 + 4.0,
            );
            expanded.contains(pt)
        })
        .map(|a| a.id)
}

fn ink_bounds(pts: &[PagePoint]) -> PageRect {
    let x0 = pts.iter().map(|p| p.x).fold(f32::INFINITY, f32::min);
    let y0 = pts.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
    let x1 = pts.iter().map(|p| p.x).fold(f32::NEG_INFINITY, f32::max);
    let y1 = pts.iter().map(|p| p.y).fold(f32::NEG_INFINITY, f32::max);
    PageRect::new(x0 - 2.0, y0 - 2.0, x1 + 2.0, y1 + 2.0)
}
