//! Annotation pointer drawing gestures, drag-to-move / 8-point resize manipulation,
//! text-line snapping for markup tools, double-click inline focus, and shared hit-testing.

use super::annot_create::{finalize_drag_annot, handle_point_annot};
use crate::canvas::annot_bar::{remap_arrow_for_rect, translate_quads};
use crate::canvas::box_handles::{
    compute_resized_rect, handle_cursor, hit_box_handle, rotate_box_handle, unrotate_box_handle,
};
use crate::canvas::layout::{PlacedPage, page_rect_to_screen_rot, screen_to_page_rot};
use crate::commands::PointerTool;
use crate::i18n::Locale;
use crate::tab::{BoxDragState, BoxHandle, DocumentTab};
use eframe::egui::{self, CursorIcon, Pos2, Rect, Response};
use rpg_edit::{AnnotEditKind, UpdateAnnotationCmd};
use rpg_model::{AnnotColor, AnnotId, AnnotationKind, PageIndex, PagePoint, PageRect, StampKind};

/// Active annotation authoring tool configuration passed into gesture handlers.
#[derive(Clone, Copy)]
pub(crate) struct AnnotToolSpec<'a> {
    pub tool: PointerTool,
    pub color: AnnotColor,
    pub stamp_kind: &'a StampKind,
    pub locale: Locale,
}

/// Shared pointer/geometry snapshot for annotation interaction dispatch.
#[derive(Clone, Copy)]
pub(crate) struct AnnotInteractInput<'a> {
    pub area: Rect,
    pub visible: &'a [PlacedPage],
    pub spec: AnnotToolSpec<'a>,
    pub hit: Option<(PageIndex, PagePoint)>,
    pub pointer_pos: Option<Pos2>,
    pub annot_bar_rect: Option<Rect>,
}

/// Whether `kind` supports 8-point resize handles on the canvas.
pub(crate) const fn annot_is_resizable(kind: &AnnotationKind) -> bool {
    matches!(
        kind,
        AnnotationKind::Rectangle { .. }
            | AnnotationKind::Ellipse { .. }
            | AnnotationKind::FreeText { .. }
            | AnnotationKind::Stamp { .. }
            | AnnotationKind::Redaction { .. }
            | AnnotationKind::Arrow { .. }
    )
}

/// Reverse-order `±4.0 pt` annotation hit-test shared by canvas painting, pointer
/// interaction, and right-click context menus.
pub(crate) fn hit_annotation(tab: &DocumentTab, page: PageIndex, pt: PagePoint) -> Option<AnnotId> {
    tab.overlay
        .page_annotations(page)
        .into_iter()
        .rev()
        .find(|a| {
            PageRect::new(
                a.rect.x0 - 4.0,
                a.rect.y0 - 4.0,
                a.rect.x1 + 4.0,
                a.rect.y1 + 4.0,
            )
            .contains(pt)
        })
        .map(|a| a.id)
}

/// Process pointer gestures for existing annotation move/resize, selection, and creation.
pub(crate) fn handle_annot_interaction(
    ui: &egui::Ui,
    tab: &mut DocumentTab,
    input: AnnotInteractInput<'_>,
    response: &Response,
) -> bool {
    if let Some(pos) = input.pointer_pos
        && input.annot_bar_rect.is_some_and(|r| r.contains(pos))
    {
        return true;
    }
    if input.spec.tool == PointerTool::Hand {
        return false;
    }

    if !input.spec.tool.is_annot_tool() {
        return handle_existing_annot_select_and_drag(ui, tab, input, response);
    }

    let allowed = if input.spec.tool == PointerTool::Redact {
        tab.doc.security_info().can_modify()
    } else {
        tab.doc.security_info().can_annotate()
    };
    if !allowed {
        return false;
    }

    if matches!(
        input.spec.tool,
        PointerTool::StickyNote | PointerTool::Stamp
    ) {
        return handle_point_annot(tab, input.spec, response, input.hit);
    }

    if response.drag_started()
        && let Some((page, pt)) = input.hit
    {
        tab.draw_draft.page = Some(page);
        tab.draw_draft.start = Some(pt);
        tab.draw_draft.current = Some(pt);
        tab.draw_draft.ink_points.clear();
        if input.spec.tool == PointerTool::Ink {
            tab.draw_draft.ink_points.push(pt);
        }
        return true;
    }

    if response.dragged()
        && let Some(draft_page) = tab.draw_draft.page
        && let Some(pos) = input.pointer_pos
        && let Some(pt) = project_pos_to_page(tab, input.visible, input.area, draft_page, pos)
    {
        tab.draw_draft.current = Some(pt);
        if input.spec.tool == PointerTool::Ink {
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
        return finalize_drag_annot(tab, input.spec);
    }
    false
}

fn handle_existing_annot_select_and_drag(
    ui: &egui::Ui,
    tab: &mut DocumentTab,
    input: AnnotInteractInput<'_>,
    response: &Response,
) -> bool {
    let can_edit = tab.doc.security_info().can_annotate();
    if advance_active_annot_drag(ui, tab, input, response) {
        return true;
    }

    // Hover / start resize handle drag on currently selected annotation (zero Annotation clone).
    if can_edit
        && let Some(sel_id) = tab.selected_annot
        && let Some(pos) = input.pointer_pos
        && let Some((annot_page, annot_rect, resizable)) = tab
            .overlay
            .annotation(sel_id)
            .map(|a| (a.page, a.rect, annot_is_resizable(&a.kind)))
        && resizable
        && let Some(sr) = annot_screen_rect(tab, input.visible, input.area, annot_page, annot_rect)
        && let Some(screen_handle) = hit_box_handle(sr, pos)
    {
        ui.ctx().set_cursor_icon(handle_cursor(screen_handle));
        if response.drag_started()
            && let Some(pt) = project_pos_to_page(tab, input.visible, input.area, annot_page, pos)
        {
            tab.annot_drag = Some(BoxDragState {
                handle: unrotate_box_handle(screen_handle, tab.layout.view_rotation),
                page: annot_page,
                start_pt: pt,
                orig_rect: annot_rect,
                current_rect: annot_rect,
            });
        }
        if response.double_clicked() && annot_has_inline_text(tab, sel_id) {
            tab.annot_text_focus_requested = Some(sel_id);
        }
        return true;
    }

    // Hover cursor, double-click inline edit, and click/drag-to-move any annotation.
    if let Some((page, pt)) = input.hit
        && let Some(found) = hit_annotation(tab, page, pt)
    {
        if can_edit && response.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        }
        if response.double_clicked() {
            tab.selected_annot = Some(found);
            if can_edit && annot_has_inline_text(tab, found) {
                tab.annot_text_focus_requested = Some(found);
            }
            return true;
        }
        if response.clicked() {
            tab.selected_annot = Some(found);
            return true;
        }
        if can_edit
            && response.drag_started()
            && let Some(rect) = tab.overlay.annotation(found).map(|a| a.rect)
        {
            tab.selected_annot = Some(found);
            tab.annot_drag = Some(BoxDragState {
                handle: BoxHandle::Move,
                page,
                start_pt: pt,
                orig_rect: rect,
                current_rect: rect,
            });
            return true;
        }
    } else if response.clicked() && tab.selected_annot.is_some() {
        tab.selected_annot = None;
    }
    false
}

fn advance_active_annot_drag(
    ui: &egui::Ui,
    tab: &mut DocumentTab,
    input: AnnotInteractInput<'_>,
    response: &Response,
) -> bool {
    let Some(drag_page) = tab.annot_drag.as_ref().map(|d| d.page) else {
        return false;
    };
    let proj_pt = input
        .pointer_pos
        .and_then(|p| project_pos_to_page(tab, input.visible, input.area, drag_page, p));
    let pm_ok = tab.doc.page_metrics(drag_page).ok();
    if let Some(drag) = tab.annot_drag.as_mut() {
        if let (Some(pt), Some(pm)) = (proj_pt, pm_ok) {
            let bounds = PageRect::new(0.0, 0.0, pm.width_pt, pm.height_pt);
            drag.current_rect = compute_resized_rect(
                drag.orig_rect,
                drag.handle,
                pt.x - drag.start_pt.x,
                pt.y - drag.start_pt.y,
                bounds,
                false,
            );
        }
        let visual_handle = rotate_box_handle(drag.handle, tab.layout.view_rotation);
        ui.ctx().set_cursor_icon(if drag.handle == BoxHandle::Move {
            CursorIcon::Grabbing
        } else {
            handle_cursor(visual_handle)
        });
    }
    if response.drag_stopped() || !ui.input(|i| i.pointer.primary_down()) {
        commit_annot_drag(tab);
    }
    true
}

fn annot_has_inline_text(tab: &DocumentTab, id: AnnotId) -> bool {
    tab.overlay.annotation(id).is_some_and(|a| {
        matches!(
            a.kind,
            AnnotationKind::FreeText { .. } | AnnotationKind::StickyNote
        )
    })
}

fn commit_annot_drag(tab: &mut DocumentTab) {
    let Some(done) = tab.annot_drag.take() else {
        return;
    };
    if done.current_rect == done.orig_rect {
        return;
    }
    let Some(sel_id) = tab.selected_annot else {
        return;
    };
    let Some(mut annot) = tab.overlay.annotation(sel_id).cloned() else {
        return;
    };
    let dx = done.current_rect.x0 - done.orig_rect.x0;
    let dy = done.current_rect.y0 - done.orig_rect.y0;
    annot.rect = done.current_rect;
    match &mut annot.kind {
        AnnotationKind::Highlight { quads }
        | AnnotationKind::Underline { quads }
        | AnnotationKind::StrikeOut { quads } => {
            *quads = translate_quads(quads, dx, dy);
        }
        AnnotationKind::Ink { strokes, .. } => {
            for s in strokes {
                for p in s {
                    p.x += dx;
                    p.y += dy;
                }
            }
        }
        AnnotationKind::Arrow { start, end, .. } => {
            let (ns, ne) = remap_arrow_for_rect(*start, *end, done.orig_rect, done.current_rect);
            *start = ns;
            *end = ne;
        }
        _ => {}
    }
    tab.history.execute(
        Box::new(UpdateAnnotationCmd::with_kind(
            annot,
            AnnotEditKind::Geometry,
        )),
        &mut tab.overlay,
    );
}

fn page_screen_rect(
    tab: &DocumentTab,
    visible: &[PlacedPage],
    area: Rect,
    page: PageIndex,
) -> Option<Rect> {
    let placed = visible.iter().find(|p| p.page == page)?;
    Some(Rect::from_min_size(
        Pos2::new(
            area.min.x + placed.rect.min.x - tab.scroll.x,
            area.min.y + placed.rect.min.y - tab.scroll.y,
        ),
        placed.rect.size(),
    ))
}

fn project_pos_to_page(
    tab: &DocumentTab,
    visible: &[PlacedPage],
    area: Rect,
    page: PageIndex,
    pos: Pos2,
) -> Option<PagePoint> {
    let page_screen = page_screen_rect(tab, visible, area, page)?;
    let pm = tab.doc.page_metrics(page).ok()?;
    Some(screen_to_page_rot(
        pos,
        pm.width_pt,
        pm.height_pt,
        page_screen,
        tab.layout.zoom,
        tab.layout.view_rotation,
    ))
}

fn annot_screen_rect(
    tab: &DocumentTab,
    visible: &[PlacedPage],
    area: Rect,
    page: PageIndex,
    rect: PageRect,
) -> Option<Rect> {
    let page_screen = page_screen_rect(tab, visible, area, page)?;
    let pm = tab.doc.page_metrics(page).ok()?;
    Some(page_rect_to_screen_rot(
        rect,
        pm.width_pt,
        pm.height_pt,
        page_screen,
        tab.layout.zoom,
        tab.layout.view_rotation,
    ))
}
