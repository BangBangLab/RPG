//! Canvas wheel/pinch zoom, panning (Hand / Space / canvas-originated Middle-click),
//! extra mouse buttons, pointer hit-testing, and right-click context menu dispatch.

use super::CanvasContext;
use crate::app::is_overlay_active;
use crate::canvas::annot_interact::{AnnotInteractInput, handle_annot_interaction, hit_annotation};
use crate::canvas::layout::{PlacedPage, ViewMode};
use crate::canvas::selection_ops::{
    SelectHit, handle_select_and_links, tick_selection_edge_autoscroll,
};
use crate::commands::{
    Cmd, ContextMenuTarget, FormMode, MenuKind, NavCmd, OpenMenu, PointerTool, WorkspaceMode,
};
use crate::tab::DocumentTab;
use eframe::egui::{self, CursorIcon, Id, Key, PointerButton, Rect, Vec2};
use rpg_model::{PageIndex, PagePoint};

const MID_PAN_KEY: &str = "rpg_canvas_mid_pan_active";

/// Returns `true` when hold-Space or canvas-originated middle-button panning is active.
pub(super) fn is_pan_override_active(ui: &egui::Ui, area: Rect) -> bool {
    let space_pan = !ui.ctx().egui_wants_keyboard_input() && ui.input(|i| i.key_down(Key::Space));
    let mid_down = ui.input(|i| i.pointer.middle_down());
    let mid_id = Id::NULL.with(MID_PAN_KEY);
    let mut mid_active = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(mid_id).unwrap_or(false));
    if !mid_down {
        mid_active = false;
    } else if ui.input(|i| i.pointer.button_pressed(PointerButton::Middle))
        && ui
            .input(|i| i.pointer.hover_pos())
            .is_some_and(|p| area.contains(p))
    {
        mid_active = true;
    }
    ui.ctx().data_mut(|d| d.insert_temp(mid_id, mid_active));
    space_pan || mid_active
}

/// Handle mouse extra buttons, pinch/Ctrl+Wheel anchored zoom, Shift+Wheel horizontal scroll,
/// SinglePage edge page-flip, and Hand / hold-Space / canvas-originated middle-mouse panning.
pub(super) fn handle_viewport_scroll_zoom(
    ui: &egui::Ui,
    tab: &mut DocumentTab,
    area: Rect,
    response: &egui::Response,
    sb_consumed: bool,
    ctx_in: &CanvasContext<'_>,
) -> Option<Cmd> {
    let overlay_open = ui.ctx().any_popup_open() || is_overlay_active(ui.ctx());
    if response.container_contains_pointer() && !overlay_open {
        if ui.input(|i| i.pointer.button_clicked(PointerButton::Extra1)) {
            return Some(Cmd::Nav(NavCmd::NavBack));
        }
        if ui.input(|i| i.pointer.button_clicked(PointerButton::Extra2)) {
            return Some(Cmd::Nav(NavCmd::NavForward));
        }

        let (scroll_delta, zoom_delta, modifiers, pointer) = ui.input(|i| {
            (
                i.smooth_scroll_delta,
                i.zoom_delta(),
                i.modifiers,
                i.pointer.hover_pos(),
            )
        });
        let anchor = pointer
            .filter(|p| area.contains(*p))
            .unwrap_or_else(|| area.center());
        if (zoom_delta - 1.0).abs() > 0.001 {
            tab.zoom_at_screen_pos(tab.layout.zoom * zoom_delta, area, anchor);
            ctx_in.env.scheduler.advance_generation();
        } else if modifiers.command && scroll_delta.y.abs() > 0.1 {
            let factor = 1.0025_f32.powf(scroll_delta.y.clamp(-180.0, 180.0));
            tab.zoom_at_screen_pos(tab.layout.zoom * factor, area, anchor);
            ctx_in.env.scheduler.advance_generation();
        } else if modifiers.shift && scroll_delta.y.abs() > 0.1 {
            tab.scroll.x -= scroll_delta.y;
            ctx_in.env.scheduler.advance_generation();
        } else if scroll_delta != Vec2::ZERO {
            if tab.layout.view_mode == ViewMode::SinglePage && scroll_delta.y.abs() > 4.0 {
                let (min_y, max_y) = tab
                    .layout
                    .vertical_scroll_bounds(tab.current_page, area.height());
                let at_top = (tab.scroll.y - min_y).abs() < 1.0;
                let at_bottom = (tab.scroll.y - max_y).abs() < 1.0;
                if scroll_delta.y < -12.0 && at_bottom {
                    return Some(Cmd::NextPage);
                }
                if scroll_delta.y > 12.0 && at_top {
                    return Some(Cmd::PrevPage);
                }
            }
            tab.scroll.x -= scroll_delta.x;
            tab.scroll.y -= scroll_delta.y;
            ctx_in.env.scheduler.advance_generation();
        }
    }

    if sb_consumed || overlay_open {
        return None;
    }

    let allow_hand_tool = matches!(ctx_in.mode, WorkspaceMode::Read | WorkspaceMode::Annotate)
        && ctx_in.annot_spec.tool == PointerTool::Hand;
    let pan_override = is_pan_override_active(ui, area);
    let mid_active = ui.ctx().data(|d| {
        d.get_temp::<bool>(Id::NULL.with(MID_PAN_KEY))
            .unwrap_or(false)
    });

    if allow_hand_tool || pan_override {
        let dragging = response.dragged() || mid_active;
        if response.hovered() || dragging {
            ui.ctx().set_cursor_icon(if dragging {
                CursorIcon::Grabbing
            } else {
                CursorIcon::Grab
            });
        }
        let delta = if mid_active {
            ui.input(|i| i.pointer.delta())
        } else if response.dragged() {
            response.drag_delta()
        } else {
            Vec2::ZERO
        };
        if delta != Vec2::ZERO {
            tab.scroll -= delta;
            ctx_in.env.scheduler.advance_generation();
        }
    } else if matches!(ctx_in.mode, WorkspaceMode::Read | WorkspaceMode::Annotate)
        && ctx_in.annot_spec.tool.is_annot_tool()
        && response.hovered()
    {
        ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
    }
    None
}

/// Dispatch right-click context menus, annotation interactions, and text selection / link clicks.
#[allow(clippy::too_many_arguments)]
pub(super) fn handle_canvas_pointer_and_context(
    ui: &egui::Ui,
    area: Rect,
    has_hscroll: bool,
    tab: &mut DocumentTab,
    visible: &[PlacedPage],
    response: &egui::Response,
    annot_bar_rect: Option<Rect>,
    ctx_in: &CanvasContext<'_>,
) -> Option<Cmd> {
    if is_overlay_active(ui.ctx()) {
        return None;
    }
    let pointer_pos = ui.input(|i| i.pointer.interact_pos());
    let pointer_hit = pointer_pos.filter(|p| area.contains(*p)).and_then(|p| {
        tab.layout
            .hit_page(visible, tab.doc.all_page_metrics(), area.min, tab.scroll, p)
    });

    if response.secondary_clicked()
        && let Some(pos) = pointer_pos
    {
        let target = resolve_canvas_context_target(tab, ctx_in.mode, ctx_in.form_mode, pointer_hit);
        return Some(Cmd::OpenMenu(OpenMenu {
            kind: MenuKind::Context(target),
            anchor: pos,
            align_right: false,
        }));
    }

    let owns_overlay = ctx_in.mode == WorkspaceMode::Edit
        || (ctx_in.mode == WorkspaceMode::Forms && ctx_in.form_mode == FormMode::Design);
    let pan_override = is_pan_override_active(ui, area);
    let is_hand = ctx_in.annot_spec.tool == PointerTool::Hand;
    let handled_annot =
        if owns_overlay || pan_override || is_hand || ctx_in.mode == WorkspaceMode::Forms {
            true
        } else {
            handle_annot_interaction(
                ui,
                tab,
                AnnotInteractInput {
                    area,
                    visible,
                    spec: ctx_in.annot_spec,
                    hit: pointer_hit,
                    pointer_pos,
                    annot_bar_rect,
                },
                response,
            )
        };

    if owns_overlay && response.clicked() && pointer_hit.is_none() {
        tab.flush_form_drafts();
        tab.history.seal_coalescing();
        tab.edit_props_popover_open = false;
        tab.wysiwyg = None;
        tab.selected_edit = None;
        tab.selected_form_key = None;
    }

    if !handled_annot && !pan_override && ctx_in.annot_spec.tool == PointerTool::Select {
        // Keep edge auto-scroll alive even when cursor drags across page gaps or outer margins.
        if response.dragged()
            && tab.selection.is_some()
            && tick_selection_edge_autoscroll(ui, area, tab)
        {
            ctx_in.env.scheduler.advance_generation();
        }
        if let Some((page, pt)) = pointer_hit {
            return handle_select_and_links(
                ui,
                SelectHit {
                    area,
                    has_hscroll,
                    page,
                    pt,
                },
                tab,
                response,
                ctx_in.env.locale,
                ctx_in.env.palette,
            );
        } else if response.clicked() || response.drag_started() {
            tab.selection = None;
        }
    }
    None
}

fn resolve_canvas_context_target(
    tab: &mut DocumentTab,
    mode: WorkspaceMode,
    form_mode: FormMode,
    hit: Option<(PageIndex, PagePoint)>,
) -> ContextMenuTarget {
    if mode == WorkspaceMode::Edit
        && let Some(sel) = tab.selected_edit
    {
        return ContextMenuTarget::EditObject(sel);
    }
    if mode == WorkspaceMode::Forms
        && form_mode == FormMode::Design
        && let Some(key) = tab.selected_form_key
    {
        return ContextMenuTarget::FormField(key);
    }
    if let Some((page, pt)) = hit {
        if let Some(link) = tab.page_links(page).iter().find(|l| l.rect.contains(pt)) {
            return ContextMenuTarget::Link(link.target.clone());
        }
        if let Some(annot_id) = hit_annotation(tab, page, pt) {
            tab.selected_annot = Some(annot_id);
            return ContextMenuTarget::Annotation(annot_id);
        }
        // Only open Selection context menu when right-clicking over an active selection rect.
        if let Some(sel) = &tab.selection
            && !sel.text.is_empty()
            && sel.rects_for_page(page).iter().any(|r| {
                rpg_model::PageRect::new(r.x0 - 4.0, r.y0 - 4.0, r.x1 + 4.0, r.y1 + 4.0)
                    .contains(pt)
            })
        {
            return ContextMenuTarget::Selection;
        }
    }
    ContextMenuTarget::CanvasBlank
}
