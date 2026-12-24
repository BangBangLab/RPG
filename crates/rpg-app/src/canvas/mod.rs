//! Interactive virtualized multi-page PDF canvas orchestrating multi-LOD rendering,
//! zoom/pan, text selection, lazy annotation loading, AcroForms, links, and OCR overlays.

pub(crate) mod annot_interact;
pub(crate) mod annot_paint;
pub(crate) mod box_handles;
pub(crate) mod edit_overlay;
mod edit_paint;
pub(crate) mod form_design_ui;
pub(crate) mod forms_ui;
pub(crate) mod layout;
pub(crate) mod render;
pub(crate) mod tiles;

use crate::canvas::annot_interact::{
    AnnotToolSpec, handle_annot_interaction, show_selection_quick_bar,
};
use crate::canvas::annot_paint::paint_page_annotations;
use crate::canvas::edit_overlay::{EditOverlayArgs, show_page_edit_overlay};
use crate::canvas::form_design_ui::{FormDesignArgs, show_page_form_designer};
use crate::canvas::forms_ui::{FormOverlayArgs, show_page_forms};
use crate::canvas::layout::page_rect_to_screen;
use crate::canvas::render::{RenderEnv, SurfaceFrame, paint_page_surface, prefetch_neighbors};
use crate::commands::{Cmd, EditTool, FormDesignTool, FormMode, PointerTool, WorkspaceMode};
use crate::tab::{ActiveSelection, DocumentTab};
use eframe::egui::{self, CursorIcon, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};
use rpg_model::{LinkTarget, PageIndex, TextSource};
use rpg_ocr::StreamingOcrScheduler;
use rpg_render::TileKey;
use rpg_text::{hit_test, select_line_at, select_range, select_word_at};
use std::sync::Arc;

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
    let response = ui.allocate_rect(area, Sense::click_and_drag());
    let painter = ui.painter().with_clip_rect(area);
    painter.rect_filled(area, 0u8, ctx_in.env.palette.canvas_bg);

    tab.layout
        .ensure_layout(tab.doc.all_page_metrics(), area.size());

    handle_viewport_scroll_zoom(ui, tab, area, &response, ctx_in);

    let max_scroll_x = (tab.layout.content_width - area.width()).max(0.0);
    let max_scroll_y = (tab.layout.content_height - area.height()).max(0.0);
    tab.scroll.x = tab.scroll.x.clamp(0.0, max_scroll_x);
    tab.scroll.y = tab.scroll.y.clamp(0.0, max_scroll_y);

    let center = tab.layout.center_page(tab.scroll.y, area.height());
    if center != tab.current_page {
        tab.current_page = center;
        tab.page_jump_input = center.to_number().to_string();
    }

    let visible = tab.layout.visible_pages(tab.scroll.y, area.height());
    tab.visible_pages_snapshot.clear();
    tab.visible_pages_snapshot
        .extend(visible.iter().map(|p| p.page));
    // Cancel or clean up stale drag states whenever primary button is released (even if scrolled off-screen).
    if !ui.input(|i| i.pointer.primary_down()) && !ui.input(|i| i.pointer.primary_released()) {
        tab.edit_drag = None;
        tab.form_drag = None;
    }
    let dpr = ui.ctx().pixels_per_point().clamp(1.0, 3.0);
    let phys_scale = tab.layout.zoom * dpr;
    let frame = SurfaceFrame {
        area,
        dpr,
        phys_scale,
        scale_milli: TileKey::quantize_scale(phys_scale),
        rev: tab.revision(),
        generation: tab.viewport_generation,
    };
    let mut quick_bar_anchor: Option<Pos2> = None;
    let mut overlay_cmd: Option<Cmd> = None;

    for placed in &visible {
        // Lazily load pre-existing PDF annotations on first visit to any page (supports page 33+!).
        tab.overlay.ensure_page_annotations(&tab.doc, placed.page);

        let screen_rect = Rect::from_min_size(
            Pos2::new(
                area.min.x + placed.rect.min.x - tab.scroll.x,
                area.min.y + placed.rect.min.y - tab.scroll.y,
            ),
            placed.rect.size(),
        );
        paint_page_surface(
            ui,
            &painter,
            tab,
            placed.page,
            screen_rect,
            frame,
            &mut ctx_in.env,
        );

        paint_search_and_selection(
            &painter,
            tab,
            placed.page,
            screen_rect,
            ctx_in.env.palette,
            &mut quick_bar_anchor,
        );
        paint_page_annotations(
            &painter,
            tab,
            placed.page,
            screen_rect,
            tab.layout.zoom,
            ctx_in.env.palette,
        );

        if ctx_in.mode == WorkspaceMode::Edit {
            let can_edit = !tab.doc.is_encrypted() && tab.doc.security_info().can_modify();
            if let Some(c) = show_page_edit_overlay(
                ui,
                tab,
                EditOverlayArgs {
                    page: placed.page,
                    page_screen: screen_rect,
                    canvas_clip: area,
                    zoom: tab.layout.zoom,
                    edit_tool: ctx_in.edit_tool,
                    can_edit,
                    render_theme: ctx_in.env.render_theme,
                    locale: ctx_in.env.locale,
                    palette: ctx_in.env.palette,
                },
            ) {
                overlay_cmd = Some(c);
            }
        } else if ctx_in.mode == WorkspaceMode::Forms && ctx_in.form_mode == FormMode::Design {
            let can_design = tab.doc.security_info().can_annotate();
            show_page_form_designer(
                ui,
                tab,
                FormDesignArgs {
                    page: placed.page,
                    page_screen: screen_rect,
                    canvas_clip: area,
                    zoom: tab.layout.zoom,
                    design_tool: ctx_in.form_design_tool,
                    can_design,
                    palette: ctx_in.env.palette,
                },
            );
        } else if ctx_in.mode == WorkspaceMode::Forms || ctx_in.mode == WorkspaceMode::Read {
            show_page_forms(
                ui,
                tab,
                FormOverlayArgs {
                    page: placed.page,
                    page_screen: screen_rect,
                    canvas_clip: area,
                    zoom: tab.layout.zoom,
                    highlight_fields: ctx_in.mode == WorkspaceMode::Forms,
                    palette: ctx_in.env.palette,
                },
            );
        }

        handle_page_ocr_overlay(&painter, tab, placed.page, screen_rect, ctx_in);
    }

    prefetch_neighbors(tab, &visible, frame, &ctx_in.env);

    let pointer_hit = ui
        .input(|i| i.pointer.interact_pos())
        .filter(|p| area.contains(*p))
        .and_then(|p| tab.layout.hit_page(&visible, area.min, tab.scroll, p));

    let mut emitted_cmd = overlay_cmd;
    let owns_overlay = ctx_in.mode == WorkspaceMode::Edit
        || (ctx_in.mode == WorkspaceMode::Forms && ctx_in.form_mode == FormMode::Design);
    let handled_annot = if owns_overlay {
        true
    } else {
        handle_annot_interaction(tab, ctx_in.annot_spec, &response, pointer_hit)
    };

    // Clicking gray canvas margin outside any page exits inline text editing cleanly.
    if owns_overlay && response.clicked() && pointer_hit.is_none() {
        tab.editing_text_inline = None;
        tab.selected_edit = None;
        tab.selected_form_key = None;
    }

    if !handled_annot
        && ctx_in.annot_spec.tool == PointerTool::Select
        && let Some((page, pt)) = pointer_hit
    {
        emitted_cmd = handle_select_and_links(ui, tab, &response, page, pt);
    }

    if emitted_cmd.is_none()
        && let Some(anchor) = quick_bar_anchor
        && tab.selection.is_some()
        && !response.dragged()
    {
        emitted_cmd =
            show_selection_quick_bar(ui.ctx(), anchor, ctx_in.env.locale, ctx_in.env.palette);
    }

    emitted_cmd
}

fn handle_viewport_scroll_zoom(
    ui: &egui::Ui,
    tab: &mut DocumentTab,
    area: Rect,
    response: &egui::Response,
    ctx_in: &CanvasContext<'_>,
) {
    // Use `container_contains_pointer` so wheel scrolling & Ctrl+scroll/pinch zoom
    // stay active even over Edit / Form Designer full-page interactive overlays!
    let popup_open = ui.ctx().any_popup_open();
    if response.container_contains_pointer() && !popup_open {
        let (scroll_delta, zoom_delta, modifiers) =
            ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta(), i.modifiers));
        if (zoom_delta - 1.0).abs() > 0.001 {
            tab.set_zoom(tab.layout.zoom * zoom_delta);
            tab.layout
                .ensure_layout(tab.doc.all_page_metrics(), area.size());
        } else if modifiers.command && scroll_delta.y.abs() > 0.1 {
            let factor = if scroll_delta.y > 0.0 {
                1.12
            } else {
                1.0 / 1.12
            };
            tab.set_zoom(tab.layout.zoom * factor);
            tab.layout
                .ensure_layout(tab.doc.all_page_metrics(), area.size());
        } else if scroll_delta != Vec2::ZERO {
            tab.scroll.x -= scroll_delta.x;
            tab.scroll.y -= scroll_delta.y;
            let next_gen = tab.bump_generation();
            ctx_in.env.scheduler.set_generation(next_gen);
        }
    }

    let allow_hand = matches!(ctx_in.mode, WorkspaceMode::Read | WorkspaceMode::Annotate);
    let tool = ctx_in.annot_spec.tool;
    if allow_hand && tool == PointerTool::Hand {
        if response.hovered() {
            ui.ctx().set_cursor_icon(if response.dragged() {
                CursorIcon::Grabbing
            } else {
                CursorIcon::Grab
            });
        }
        if response.dragged() {
            tab.scroll -= response.drag_delta();
            let next_gen = tab.bump_generation();
            ctx_in.env.scheduler.set_generation(next_gen);
        }
    } else if allow_hand && tool.is_annot_tool() && response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
    }
}

fn paint_search_and_selection(
    painter: &egui::Painter,
    tab: &DocumentTab,
    page: PageIndex,
    screen_rect: Rect,
    palette: crate::theme::Palette,
    quick_bar_anchor: &mut Option<Pos2>,
) {
    for (hit_idx, hit) in tab.search.hits.iter().enumerate() {
        if hit.page != page {
            continue;
        }
        let color = if hit_idx == tab.search.active_hit {
            palette.search_active_fill
        } else {
            palette.search_fill
        };
        for r in &hit.rects {
            painter.rect_filled(
                page_rect_to_screen(*r, screen_rect, tab.layout.zoom),
                2u8,
                color,
            );
        }
    }

    if let Some(sel) = &tab.selection
        && sel.page == page
    {
        for r in &sel.result.rects {
            let sr = page_rect_to_screen(*r, screen_rect, tab.layout.zoom);
            painter.rect_filled(sr, 2u8, palette.selection_fill);
            if quick_bar_anchor.is_none() {
                *quick_bar_anchor = Some(Pos2::new(sr.center().x, sr.min.y));
            }
        }
    }
}

fn handle_page_ocr_overlay(
    painter: &egui::Painter,
    tab: &mut DocumentTab,
    page: PageIndex,
    screen_rect: Rect,
    ctx_in: &CanvasContext<'_>,
) {
    let Some(layer) = tab.page_text(page) else {
        return;
    };
    if ctx_in.auto_ocr
        && layer.is_likely_scanned()
        && !tab.ocr_requested.contains(&page)
        && !tab.ocr_completed.contains(&page)
        && !tab.ocr_failed.contains_key(&page)
    {
        tab.ocr_requested.insert(page);
        ctx_in
            .ocr_scheduler
            .enqueue(Arc::clone(&tab.doc), page, true);
    }
    if ctx_in.show_ocr_overlay && layer.source == TextSource::Ocr {
        for line in &layer.lines {
            let sr = page_rect_to_screen(line.rect, screen_rect, tab.layout.zoom);
            let stroke_col = if line.confidence.unwrap_or(1.0) >= 0.75 {
                ctx_in.env.palette.ocr_box_ok
            } else {
                ctx_in.env.palette.ocr_box_low
            };
            painter.rect_stroke(sr, 1u8, Stroke::new(1.2, stroke_col), StrokeKind::Outside);
        }
    }
}

fn handle_select_and_links(
    ui: &egui::Ui,
    tab: &mut DocumentTab,
    response: &egui::Response,
    page: PageIndex,
    pt: rpg_model::PagePoint,
) -> Option<Cmd> {
    let hovered_link = tab
        .page_links(page)
        .iter()
        .find(|l| l.rect.contains(pt))
        .cloned();
    if let Some(link) = hovered_link {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        if response.clicked() {
            match link.target {
                LinkTarget::Page { page: target, top } => {
                    return Some(Cmd::GoToPage(target, top));
                }
                LinkTarget::Uri(url) => {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                }
            }
        }
        return None;
    }

    if let Some(layer) = tab.page_text(page) {
        if hit_test(&layer, pt).is_some() {
            ui.ctx().set_cursor_icon(CursorIcon::Text);
        }
        if response.triple_clicked() {
            if let Some((a, b)) = select_line_at(&layer, pt) {
                let result = select_range(&layer, a, b);
                tab.selection = Some(ActiveSelection {
                    page,
                    anchor_start: a,
                    anchor_end: b,
                    result,
                });
            }
        } else if response.double_clicked() {
            if let Some((a, b)) = select_word_at(&layer, pt) {
                let result = select_range(&layer, a, b);
                tab.selection = Some(ActiveSelection {
                    page,
                    anchor_start: a,
                    anchor_end: b,
                    result,
                });
            }
        } else if response.drag_started() {
            if let Some(anchor) = hit_test(&layer, pt) {
                let result = select_range(&layer, anchor, anchor);
                tab.selection = Some(ActiveSelection {
                    page,
                    anchor_start: anchor,
                    anchor_end: anchor,
                    result,
                });
            } else {
                tab.selection = None;
            }
        } else if response.dragged() {
            if let Some(anchor) = hit_test(&layer, pt)
                && let Some(sel) = &mut tab.selection
                && sel.page == page
            {
                sel.anchor_end = anchor;
                sel.result = select_range(&layer, sel.anchor_start, sel.anchor_end);
            }
        } else if response.clicked() {
            tab.selection = None;
            tab.selected_annot = None;
        }
    }
    None
}
