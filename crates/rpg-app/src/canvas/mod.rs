//! Interactive virtualized multi-page PDF canvas orchestrating multi-LOD rendering,
//! two-phase floating scrollbars, anchor-stable viewport resizes, pointer-anchored zoom,
//! unified `view_rotation`, cross-page text selection, links, context menus, and overlays.

pub(crate) mod annot_bar;
mod annot_create;
pub(crate) mod annot_interact;
pub(crate) mod annot_paint;
pub(crate) mod box_handles;
mod coords;
pub(crate) mod edit_overlay;
mod edit_paint;
mod edit_pointer;
pub(crate) mod form_atomic;
mod form_design_helpers;
pub(crate) mod form_design_ui;
mod forms_choice;
pub(crate) mod forms_ui;
mod forms_widgets;
mod input;
pub(crate) mod layout;
pub(crate) mod render;
mod render_util;
pub(crate) mod scrollbar;
pub(crate) mod selection_ops;
pub(crate) mod tiles;
pub(crate) mod wysiwyg;

use crate::app::is_overlay_active;
use crate::canvas::annot_bar::{show_annot_floating_bar, show_selection_quick_bar};
use crate::canvas::annot_interact::AnnotToolSpec;
use crate::canvas::annot_paint::{AnnotPaintArgs, paint_page_annotations};
use crate::canvas::edit_overlay::{EditOverlayArgs, show_page_edit_overlay};
use crate::canvas::form_design_ui::{FormDesignArgs, show_page_form_designer};
use crate::canvas::forms_ui::{FormOverlayArgs, paint_readonly_page_forms, show_page_forms};
use crate::canvas::input::{
    handle_canvas_pointer_and_context, handle_viewport_scroll_zoom, is_pan_override_active,
};
use crate::canvas::layout::{PlacedPage, ViewMode, page_rect_to_screen_rot};
use crate::canvas::render::{RenderEnv, SurfaceFrame, paint_page_surface, prefetch_neighbors};
use crate::canvas::render_util::{handle_page_ocr_overlay, paint_search_and_selection};
use crate::canvas::scrollbar::{
    ScrollbarFrameState, interact_canvas_scrollbars, paint_canvas_scrollbars,
};
use crate::commands::{Cmd, EditTool, FormDesignTool, FormMode, WorkspaceMode};
use crate::tab::DocumentTab;
use eframe::egui::{self, Pos2, Rect, Sense};
use rpg_model::{PageIndex, PageMetrics};
use rpg_ocr::StreamingOcrScheduler;
use rpg_render::TileKey;

/// Configuration snapshot passed into canvas rendering for one frame.
pub(crate) struct CanvasContext<'a> {
    pub env: RenderEnv<'a>,
    pub mode: WorkspaceMode,
    pub edit_tool: EditTool,
    pub form_mode: FormMode,
    pub form_design_tool: FormDesignTool,
    pub annot_spec: AnnotToolSpec<'a>,
    pub auto_ocr: bool,
    pub show_ocr_overlay: bool,
    pub ocr_scheduler: &'a StreamingOcrScheduler,
}

/// Draw the interactive PDF document canvas and return any triggered command.
pub(crate) fn show_canvas(
    ui: &mut egui::Ui,
    tab: &mut DocumentTab,
    ctx_in: &mut CanvasContext<'_>,
) -> Option<Cmd> {
    let area = ui.available_rect_before_wrap();
    tab.last_canvas_size = area.size();

    // Preserve exact reading anchor across sidebar/panel/mode/window resizes using PREVIOUS viewport size.
    if tab.layout.needs_recompute(area.size()) {
        let prev_vp = if tab.layout.last_viewport().x > 1.0 {
            tab.layout.last_viewport()
        } else {
            area.size()
        };
        let anchor = tab
            .layout
            .capture_anchor(tab.scroll, prev_vp, tab.current_page);
        tab.layout
            .ensure_layout(tab.doc.all_page_metrics(), area.size());
        if let Some(a) = anchor {
            tab.scroll = tab.layout.restore_anchor(a, area.size());
        }
    }

    // Allocate canvas background first so floating overlay scrollbars sit ON TOP in egui hit-test order.
    let response = ui.allocate_rect(area, Sense::click_and_drag());
    let sb = interact_canvas_scrollbars(ui, area, tab);
    if sb.scroll_changed {
        ctx_in.env.scheduler.advance_generation();
    }
    let painter = ui.painter().with_clip_rect(area);
    painter.rect_filled(area, 0u8, ctx_in.env.palette.canvas);

    let mut emitted_cmd =
        handle_viewport_scroll_zoom(ui, tab, area, &response, sb.consumed_pointer, ctx_in);

    let max_scroll_x = (tab.layout.content_width - area.width()).max(0.0);
    let (min_scroll_y, max_scroll_y) = tab
        .layout
        .vertical_scroll_bounds(tab.current_page, area.height());
    tab.scroll.x = tab.scroll.x.clamp(0.0, max_scroll_x);
    tab.scroll.y = tab.scroll.y.clamp(min_scroll_y, max_scroll_y);

    if tab.layout.view_mode != ViewMode::SinglePage {
        let center = tab.layout.center_page(tab.scroll.y, area.height());
        if center != tab.current_page {
            tab.current_page = center;
            tab.page_jump_input = center.to_number().to_string();
            tab.thumb_follow_page = Some(center);
        }
    }

    let visible = tab
        .layout
        .visible_pages(tab.scroll.y, area.height(), tab.current_page);
    tab.visible_pages_snapshot.clear();
    tab.visible_pages_snapshot
        .extend(visible.iter().map(|p| p.page));
    if !ui.input(|i| i.pointer.primary_down()) && !ui.input(|i| i.pointer.primary_released()) {
        tab.annot_drag = None;
        tab.draw_draft = crate::tab::DrawDraft::default();
        tab.edit_drag = None;
        tab.form_drag = None;
        tab.form_create_draft = None;
    }

    let (quick_bar_anchor, annot_bar_rect, overlay_cmd) =
        paint_visible_pages(ui, &painter, area, sb, tab, &visible, ctx_in);
    emitted_cmd = overlay_cmd.or(emitted_cmd);

    // Phase 2: paint floating scrollbars visually ON TOP of rendered PDF pages.
    paint_canvas_scrollbars(ui, area, tab, sb, ctx_in.env.locale, ctx_in.env.palette);

    if sb.consumed_pointer {
        return emitted_cmd;
    }

    emitted_cmd = handle_canvas_pointer_and_context(
        ui,
        area,
        sb.has_horizontal(),
        tab,
        &visible,
        &response,
        annot_bar_rect,
        ctx_in,
    )
    .or(emitted_cmd);

    if emitted_cmd.is_none()
        && !is_overlay_active(ui.ctx())
        && let Some(anchor) = quick_bar_anchor
        && tab.selection.is_some()
        && !response.dragged()
    {
        emitted_cmd = show_selection_quick_bar(
            ui.ctx(),
            area,
            anchor,
            ctx_in.env.locale,
            ctx_in.env.palette,
        );
    }
    emitted_cmd
}

#[allow(clippy::too_many_arguments)]
fn paint_visible_pages(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    area: Rect,
    sb: ScrollbarFrameState,
    tab: &mut DocumentTab,
    visible: &[PlacedPage],
    ctx_in: &mut CanvasContext<'_>,
) -> (Option<Pos2>, Option<Rect>, Option<Cmd>) {
    let dpr = ui.ctx().pixels_per_point().clamp(1.0, 3.0);
    let phys_scale = tab.layout.zoom * dpr;
    let frame = SurfaceFrame {
        area,
        phys_scale,
        scale_milli: TileKey::quantize_scale(phys_scale),
        rev: tab.revision(),
        generation: ctx_in.env.scheduler.current_generation(),
    };
    let usable_clip = sb.usable_content_rect(area);
    let block_overlay_ptr =
        sb.consumed_pointer || is_overlay_active(ui.ctx()) || is_pan_override_active(ui, area);
    let hover_hit = (!block_overlay_ptr)
        .then(|| ui.input(|i| i.pointer.hover_pos()))
        .flatten()
        .filter(|p| usable_clip.contains(*p))
        .and_then(|p| {
            tab.layout
                .hit_page(visible, tab.doc.all_page_metrics(), area.min, tab.scroll, p)
        });
    let mut acc = VisiblePagesAcc::default();
    for placed in visible {
        paint_single_visible_page(
            ui,
            painter,
            placed,
            area,
            usable_clip,
            block_overlay_ptr,
            hover_hit,
            frame,
            tab,
            ctx_in,
            &mut acc,
        );
    }

    let annot_bar_rect = if !block_overlay_ptr
        && tab.annot_drag.is_none()
        && tab.draw_draft.page.is_none()
        && let Some((aid, sr)) = acc.selected_annot_sr
    {
        show_annot_floating_bar(
            ui,
            tab,
            aid,
            sr,
            usable_clip,
            ctx_in.env.locale,
            ctx_in.env.palette,
        )
    } else {
        None
    };

    let is_form_design =
        ctx_in.mode == WorkspaceMode::Forms && ctx_in.form_mode == FormMode::Design;
    prefetch_neighbors(tab, visible, frame, is_form_design, &ctx_in.env);
    (acc.quick_bar_anchor, annot_bar_rect, acc.overlay_cmd)
}

#[derive(Default)]
struct VisiblePagesAcc {
    quick_bar_anchor: Option<Pos2>,
    selected_annot_sr: Option<(rpg_model::AnnotId, Rect)>,
    overlay_cmd: Option<Cmd>,
}

#[allow(clippy::too_many_arguments)]
fn paint_single_visible_page(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    placed: &PlacedPage,
    area: Rect,
    usable_clip: Rect,
    block_overlay_ptr: bool,
    hover_hit: Option<(PageIndex, rpg_model::PagePoint)>,
    frame: SurfaceFrame,
    tab: &mut DocumentTab,
    ctx_in: &mut CanvasContext<'_>,
    acc: &mut VisiblePagesAcc,
) {
    tab.overlay.ensure_page_annotations(&tab.doc, placed.page);
    let screen_rect = Rect::from_min_size(
        Pos2::new(
            area.min.x + placed.rect.min.x - tab.scroll.x,
            area.min.y + placed.rect.min.y - tab.scroll.y,
        ),
        placed.rect.size(),
    );
    let is_design_with_forms = ctx_in.mode == WorkspaceMode::Forms
        && ctx_in.form_mode == FormMode::Design
        && tab.overlay.page_has_form_widgets(placed.page);
    let dragging_annot_here = tab
        .annot_drag
        .as_ref()
        .is_some_and(|d| d.page == placed.page);
    let base_has_native_annots = !tab.overlay.page_has_native_annot_or_form_edits(placed.page)
        && !is_design_with_forms
        && !dragging_annot_here;
    paint_page_surface(
        ui,
        painter,
        tab,
        placed.page,
        screen_rect,
        frame,
        base_has_native_annots,
        &mut ctx_in.env,
    );
    let Ok(pm) = tab.doc.page_metrics(placed.page) else {
        return;
    };
    paint_search_and_selection(
        painter,
        tab,
        placed.page,
        pm,
        screen_rect,
        ctx_in.env.render_theme,
        &mut acc.quick_bar_anchor,
    );
    handle_page_ocr_overlay(painter, tab, placed.page, pm, screen_rect, ctx_in);
    paint_page_annot_and_readonly_forms(
        painter,
        tab,
        placed.page,
        pm,
        screen_rect,
        usable_clip,
        base_has_native_annots,
        hover_hit,
        ctx_in,
        acc,
    );
    acc.overlay_cmd = render_mode_page_overlay(
        ui,
        usable_clip,
        block_overlay_ptr,
        base_has_native_annots,
        tab,
        placed.page,
        pm,
        screen_rect,
        ctx_in,
    )
    .or(acc.overlay_cmd.take());
}

#[allow(clippy::too_many_arguments)]
fn paint_page_annot_and_readonly_forms(
    painter: &egui::Painter,
    tab: &DocumentTab,
    page: PageIndex,
    pm: PageMetrics,
    screen_rect: Rect,
    usable_clip: Rect,
    base_has_native_annots: bool,
    hover_hit: Option<(PageIndex, rpg_model::PagePoint)>,
    ctx_in: &CanvasContext<'_>,
    acc: &mut VisiblePagesAcc,
) {
    let allow_annot_hover_select =
        matches!(ctx_in.mode, WorkspaceMode::Read | WorkspaceMode::Annotate);
    let page_hover = hover_hit.and_then(|(p, pt)| (p == page).then_some(pt));
    let can_edit_annot = tab.doc.security_info().can_annotate();
    if !base_has_native_annots && !matches!(ctx_in.mode, WorkspaceMode::Forms | WorkspaceMode::Read)
    {
        paint_readonly_page_forms(
            painter,
            tab,
            FormOverlayArgs {
                page,
                metrics: pm,
                view_rotation: tab.layout.view_rotation,
                page_screen: screen_rect,
                canvas_clip: usable_clip,
                zoom: tab.layout.zoom,
                highlight_fields: false,
                base_has_native_annots,
                block_pointer: true,
                render_theme: ctx_in.env.render_theme,
                palette: ctx_in.env.palette,
                locale: ctx_in.env.locale,
            },
        );
    }
    paint_page_annotations(
        painter,
        tab,
        AnnotPaintArgs {
            page,
            metrics: pm,
            screen_rect,
            zoom: tab.layout.zoom,
            render_theme: ctx_in.env.render_theme,
            base_has_native_annots,
            allow_hover_select: allow_annot_hover_select,
            active_tool: ctx_in.annot_spec.tool,
            active_color: ctx_in.annot_spec.color,
            hover_pt: page_hover,
            can_edit_annot,
        },
    );
    if allow_annot_hover_select
        && let Some(aid) = tab.selected_annot
        && let Some(annot) = tab.overlay.annotation(aid)
        && annot.page == page
    {
        let sr = page_rect_to_screen_rot(
            annot.rect,
            pm.width_pt,
            pm.height_pt,
            screen_rect,
            tab.layout.zoom,
            tab.layout.view_rotation,
        );
        acc.selected_annot_sr = Some((aid, sr));
    }
}

#[allow(clippy::too_many_arguments)]
fn render_mode_page_overlay(
    ui: &mut egui::Ui,
    usable_clip: Rect,
    block_pointer: bool,
    base_has_native_annots: bool,
    tab: &mut DocumentTab,
    page: PageIndex,
    pm: PageMetrics,
    screen_rect: Rect,
    ctx_in: &CanvasContext<'_>,
) -> Option<Cmd> {
    let view_rotation = tab.layout.view_rotation;
    if ctx_in.mode == WorkspaceMode::Edit {
        let can_edit = !tab.doc.is_encrypted() && tab.doc.security_info().can_modify();
        return show_page_edit_overlay(
            ui,
            tab,
            EditOverlayArgs {
                page,
                metrics: pm,
                view_rotation,
                page_screen: screen_rect,
                canvas_clip: usable_clip,
                zoom: tab.layout.zoom,
                edit_tool: ctx_in.edit_tool,
                can_edit,
                block_pointer,
                render_theme: ctx_in.env.render_theme,
                locale: ctx_in.env.locale,
                palette: ctx_in.env.palette,
            },
        );
    }
    if ctx_in.mode == WorkspaceMode::Forms && ctx_in.form_mode == FormMode::Design {
        let sec = tab.doc.security_info();
        let can_design = sec.can_annotate() && sec.can_modify();
        return show_page_form_designer(
            ui,
            tab,
            FormDesignArgs {
                page,
                metrics: pm,
                view_rotation,
                page_screen: screen_rect,
                canvas_clip: usable_clip,
                zoom: tab.layout.zoom,
                design_tool: ctx_in.form_design_tool,
                can_design,
                block_pointer,
                render_theme: ctx_in.env.render_theme,
                locale: ctx_in.env.locale,
            },
        );
    }
    if ctx_in.mode == WorkspaceMode::Forms || ctx_in.mode == WorkspaceMode::Read {
        return show_page_forms(
            ui,
            tab,
            FormOverlayArgs {
                page,
                metrics: pm,
                view_rotation,
                page_screen: screen_rect,
                canvas_clip: usable_clip,
                zoom: tab.layout.zoom,
                highlight_fields: ctx_in.mode == WorkspaceMode::Forms,
                base_has_native_annots,
                block_pointer,
                render_theme: ctx_in.env.render_theme,
                palette: ctx_in.env.palette,
                locale: ctx_in.env.locale,
            },
        );
    }
    None
}
