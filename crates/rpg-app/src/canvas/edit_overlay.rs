//! Acrobat-style direct PDF content editing canvas overlay.
//!
//! Renders dashed editable bounding boxes around detected native text blocks
//! and embedded images, masks modified/deleted original content matching the
//! active paper theme, provides word-wrapped WYSIWYG previews and auto-focused
//! inline text editing, rotated image previews, drag-to-move, 8-point resize
//! handles, and clamped click-to-place new text boxes.

use crate::canvas::box_handles::{
    compute_resized_rect, handle_cursor, hit_box_handle, paint_dashed_rect, paint_resize_handles,
};
use crate::canvas::edit_paint::{
    paint_rotated_texture, paint_wrapped_text_preview, show_inline_text_editor,
};
use crate::canvas::layout::{page_rect_to_screen, screen_to_page};
use crate::commands::{Cmd, EditTool};
use crate::i18n::Locale;
use crate::tab::{BoxDragState, BoxHandle, DocumentTab, SelectedEditObject};
use crate::theme::Palette;
use eframe::egui::{self, Color32, CursorIcon, Rect, Sense, Stroke, Vec2};
use rpg_edit::{AddTextBlockCmd, UpdateImageCmd, UpdateTextBlockCmd};
use rpg_model::{EditableImage, EditableTextBlock, PageIndex, PageRect, TextBlockStyle};
use rpg_render::RenderTheme;

/// Geometry snapshot passed to [`show_page_edit_overlay`] for one visible page.
#[derive(Clone, Copy)]
pub(crate) struct EditOverlayArgs {
    pub page: PageIndex,
    pub page_screen: Rect,
    pub canvas_clip: Rect,
    pub zoom: f32,
    pub edit_tool: EditTool,
    pub can_edit: bool,
    pub render_theme: RenderTheme,
    pub locale: Locale,
    pub palette: Palette,
}

/// Paint and handle interactive direct PDF text & image editing on `args.page`.
pub(crate) fn show_page_edit_overlay(
    ui: &mut egui::Ui,
    tab: &mut DocumentTab,
    args: EditOverlayArgs,
) -> Option<Cmd> {
    let painter = ui.painter().with_clip_rect(args.canvas_clip);
    let page_bounds = tab
        .doc
        .page_metrics(args.page)
        .map(|m| PageRect::new(0.0, 0.0, m.width_pt, m.height_pt))
        .unwrap_or_else(|_| PageRect::new(0.0, 0.0, 612.0, 792.0));
    let mask_bg = match args.render_theme {
        RenderTheme::Normal => Color32::WHITE,
        RenderTheme::Sepia => Color32::from_rgb(248, 240, 220),
        RenderTheme::DarkInvert => Color32::from_rgb(30, 32, 38),
    };

    let all_blocks: Vec<EditableTextBlock> = tab
        .overlay
        .page_all_text_blocks(args.page)
        .into_iter()
        .cloned()
        .collect();
    let all_images: Vec<EditableImage> = tab
        .overlay
        .page_all_editable_images(args.page)
        .into_iter()
        .cloned()
        .collect();

    // 1. Mask original bounding boxes of dirty or deleted native images & text blocks.
    for img in &all_images {
        if let Some(orig) = img.orig_rect
            && (img.deleted || tab.overlay.is_editable_image_dirty(img.id))
        {
            let sr = page_rect_to_screen(orig, args.page_screen, args.zoom);
            painter.rect_filled(sr.expand(1.0), 0u8, mask_bg);
        }
    }
    for block in &all_blocks {
        if let Some(orig) = block.orig_rect
            && (block.deleted || tab.overlay.is_text_block_dirty(block.id))
        {
            let sr = page_rect_to_screen(orig, args.page_screen, args.zoom);
            painter.rect_filled(sr.expand(1.5), 0u8, mask_bg);
        }
    }

    // 2. Paint active editable images (live rotated texture preview + dashed outline).
    for img in &all_images {
        if img.deleted {
            continue;
        }
        let is_sel = tab.selected_edit == Some(SelectedEditObject::Image(img.id));
        let draw_page_rect = active_drag_rect(tab, is_sel, img.rect);
        let sr = page_rect_to_screen(draw_page_rect, args.page_screen, args.zoom);
        if !sr.intersects(args.canvas_clip) {
            continue;
        }
        if img.is_new() || tab.overlay.is_editable_image_dirty(img.id) {
            let tex_key = (
                img.id,
                img.replacement_bytes.as_ref().map(|b| b.as_ptr() as usize),
            );
            let tex = tab
                .edit_image_textures
                .get(&tex_key)
                .or_else(|| tab.edit_image_textures.get(&(img.id, None)));
            if let Some(tex) = tex {
                let alpha = (img.opacity.clamp(0.05, 1.0) * 255.0).round() as u8;
                let tint = Color32::from_rgba_unmultiplied(255, 255, 255, alpha);
                paint_rotated_texture(&painter, tex.id(), sr, img.rotation_deg, tint);
            }
        }
        let stroke_col = if is_sel {
            Color32::from_rgb(13, 148, 136)
        } else {
            Color32::from_rgba_unmultiplied(13, 148, 136, 130)
        };
        paint_dashed_rect(
            &painter,
            sr,
            Stroke::new(if is_sel { 1.8 } else { 1.0 }, stroke_col),
            !is_sel,
        );
        if is_sel {
            paint_resize_handles(&painter, sr, stroke_col);
        }
    }

    // 3. Paint active editable text blocks (word-wrapped WYSIWYG preview + inline editor).
    let mut text_update: Option<EditableTextBlock> = None;
    let mut active_inline_rect: Option<Rect> = None;
    for block in &all_blocks {
        if block.deleted {
            continue;
        }
        let is_sel = tab.selected_edit == Some(SelectedEditObject::Text(block.id));
        let is_inline = tab.editing_text_inline == Some(block.id);
        let draw_page_rect = active_drag_rect(tab, is_sel, block.rect);
        let sr = page_rect_to_screen(draw_page_rect, args.page_screen, args.zoom);
        if !sr.intersects(args.canvas_clip) {
            continue;
        }

        if is_inline && args.can_edit {
            let inner = Rect::from_min_size(
                sr.min,
                Vec2::new(sr.width().max(96.0), sr.height().max(28.0)),
            );
            active_inline_rect = Some(inner);
            painter.rect_filled(inner.expand(2.0), 2u8, mask_bg);
            if let Some(updated) = show_inline_text_editor(
                ui,
                block,
                inner,
                args.canvas_clip,
                args.zoom,
                &mut tab.edit_inline_focus_pending,
            ) {
                text_update = Some(updated);
            }
        } else if block.is_new() || tab.overlay.is_text_block_dirty(block.id) {
            paint_wrapped_text_preview(ui, &painter, block, sr, args.zoom);
        }

        let border_col = if is_sel {
            args.palette.accent
        } else {
            Color32::from_rgba_unmultiplied(59, 130, 246, 110)
        };
        paint_dashed_rect(
            &painter,
            sr,
            Stroke::new(if is_sel { 1.8 } else { 1.0 }, border_col),
            !is_sel,
        );
        if is_sel && !is_inline {
            paint_resize_handles(&painter, sr, border_col);
        }
    }
    if let Some(updated) = text_update {
        tab.history
            .execute(Box::new(UpdateTextBlockCmd::new(updated)), &mut tab.overlay);
    }

    if !args.can_edit {
        return None;
    }
    handle_edit_pointer(
        ui,
        tab,
        args,
        page_bounds,
        active_inline_rect,
        &all_blocks,
        &all_images,
    )
}

fn handle_edit_pointer(
    ui: &mut egui::Ui,
    tab: &mut DocumentTab,
    args: EditOverlayArgs,
    page_bounds: PageRect,
    active_inline_rect: Option<Rect>,
    blocks: &[EditableTextBlock],
    images: &[EditableImage],
) -> Option<Cmd> {
    let interact_rect = args.page_screen.intersect(args.canvas_clip);
    if !interact_rect.is_positive() {
        return None;
    }

    if let Some(inline_sr) = active_inline_rect
        && ui
            .input(|i| i.pointer.interact_pos())
            .is_some_and(|p| inline_sr.expand(2.0).contains(p))
    {
        return None;
    }

    let page_id = ui.make_persistent_id(("rpg_edit_canvas", args.page.0));
    let resp = ui.interact(interact_rect, page_id, Sense::click_and_drag());
    let pos = ui.input(|i| i.pointer.interact_pos())?;
    if !interact_rect.contains(pos) && tab.edit_drag.is_none() {
        return None;
    }
    let page_pt = screen_to_page(pos, args.page_screen, args.zoom);

    if args.edit_tool == EditTool::AddText {
        if resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::Text);
        }
        if resp.clicked() {
            let id = tab.overlay.alloc_content_edit_id();
            let w = 220.0f32.min(page_bounds.width().max(60.0));
            let h = 34.0f32.min(page_bounds.height().max(24.0));
            let x0 = page_pt
                .x
                .clamp(page_bounds.x0, (page_bounds.x1 - w).max(page_bounds.x0));
            let y0 = page_pt
                .y
                .clamp(page_bounds.y0, (page_bounds.y1 - h).max(page_bounds.y0));
            let rect = PageRect::new(
                x0,
                y0,
                (x0 + w).min(page_bounds.x1),
                (y0 + h).min(page_bounds.y1),
            );
            let block = EditableTextBlock {
                id,
                page: args.page,
                rect,
                orig_rect: None,
                text: args.locale.pick("新建文字", "New Text").to_owned(),
                style: TextBlockStyle {
                    font_size_pt: 14.0,
                    ..TextBlockStyle::default()
                },
                deleted: false,
            };
            tab.history
                .execute(Box::new(AddTextBlockCmd::new(block)), &mut tab.overlay);
            tab.selected_edit = Some(SelectedEditObject::Text(id));
            tab.editing_text_inline = Some(id);
            tab.edit_inline_focus_pending = true;
            return Some(Cmd::SetEditTool(EditTool::Select));
        }
        return None;
    }

    if let Some(drag) = tab.edit_drag.as_mut()
        && drag.page == args.page
    {
        let keep_aspect = ui.input(|i| i.modifiers.shift)
            && matches!(tab.selected_edit, Some(SelectedEditObject::Image(_)));
        drag.current_rect = compute_resized_rect(
            drag.orig_rect,
            drag.handle,
            page_pt.x - drag.start_pt.x,
            page_pt.y - drag.start_pt.y,
            page_bounds,
            keep_aspect,
        );
        if resp.drag_stopped() || !ui.input(|i| i.pointer.primary_down()) {
            let finished = tab.edit_drag.take();
            if let Some(d) = finished
                && d.current_rect != d.orig_rect
            {
                commit_edit_geometry(tab, d.current_rect);
            }
        }
        return None;
    }

    if let Some(sel) = tab.selected_edit
        && let Some(sel_rect) = selected_rect_on_page(sel, args.page, blocks, images)
    {
        let sr = page_rect_to_screen(sel_rect, args.page_screen, args.zoom);
        if let Some(handle) = hit_box_handle(sr, pos) {
            ui.ctx().set_cursor_icon(handle_cursor(handle));
            if resp.drag_started() {
                tab.editing_text_inline = None;
                tab.edit_drag = Some(BoxDragState {
                    handle,
                    page: args.page,
                    start_pt: page_pt,
                    orig_rect: sel_rect,
                    current_rect: sel_rect,
                });
                return None;
            }
        }
    }

    if resp.double_clicked() {
        if let Some(b) = blocks
            .iter()
            .rev()
            .find(|b| !b.deleted && b.rect.contains(page_pt))
        {
            tab.selected_edit = Some(SelectedEditObject::Text(b.id));
            tab.editing_text_inline = Some(b.id);
            tab.edit_inline_focus_pending = true;
        }
    } else if resp.clicked() || resp.drag_started() {
        tab.editing_text_inline = None;
        // Prefer authored (newly added) objects above native objects so newly placed images over text stay selectable!
        let hit = hit_test_edit_object(blocks, images, page_pt);
        if let Some((sel, rect)) = hit {
            tab.selected_edit = Some(sel);
            if resp.drag_started() {
                tab.edit_drag = Some(BoxDragState {
                    handle: BoxHandle::Move,
                    page: args.page,
                    start_pt: page_pt,
                    orig_rect: rect,
                    current_rect: rect,
                });
            }
        } else {
            tab.selected_edit = None;
        }
    }
    None
}

fn hit_test_edit_object(
    blocks: &[EditableTextBlock],
    images: &[EditableImage],
    pt: rpg_model::PagePoint,
) -> Option<(SelectedEditObject, PageRect)> {
    // Pass 1: newly authored objects (images & text) front-to-back.
    if let Some(im) = images
        .iter()
        .rev()
        .find(|im| !im.deleted && im.is_new() && im.rect.contains(pt))
    {
        return Some((SelectedEditObject::Image(im.id), im.rect));
    }
    if let Some(b) = blocks
        .iter()
        .rev()
        .find(|b| !b.deleted && b.is_new() && b.rect.contains(pt))
    {
        return Some((SelectedEditObject::Text(b.id), b.rect));
    }
    // Pass 2: native text blocks, then native embedded images.
    if let Some(b) = blocks
        .iter()
        .rev()
        .find(|b| !b.deleted && b.rect.contains(pt))
    {
        return Some((SelectedEditObject::Text(b.id), b.rect));
    }
    if let Some(im) = images
        .iter()
        .rev()
        .find(|im| !im.deleted && im.rect.contains(pt))
    {
        return Some((SelectedEditObject::Image(im.id), im.rect));
    }
    None
}

fn commit_edit_geometry(tab: &mut DocumentTab, next_rect: PageRect) {
    match tab.selected_edit {
        Some(SelectedEditObject::Text(id)) => {
            if let Some(mut block) = tab.overlay.text_block(id).cloned() {
                block.rect = next_rect;
                tab.history
                    .execute(Box::new(UpdateTextBlockCmd::new(block)), &mut tab.overlay);
            }
        }
        Some(SelectedEditObject::Image(id)) => {
            if let Some(mut img) = tab.overlay.editable_image(id).cloned() {
                img.rect = next_rect;
                tab.history
                    .execute(Box::new(UpdateImageCmd::new(img)), &mut tab.overlay);
            }
        }
        None => {}
    }
}

fn active_drag_rect(tab: &DocumentTab, is_selected: bool, fallback: PageRect) -> PageRect {
    if is_selected && let Some(drag) = &tab.edit_drag {
        drag.current_rect
    } else {
        fallback
    }
}

fn selected_rect_on_page(
    sel: SelectedEditObject,
    page: PageIndex,
    blocks: &[EditableTextBlock],
    images: &[EditableImage],
) -> Option<PageRect> {
    match sel {
        SelectedEditObject::Text(id) => blocks
            .iter()
            .find(|b| b.id == id && b.page == page && !b.deleted)
            .map(|b| b.rect),
        SelectedEditObject::Image(id) => images
            .iter()
            .find(|im| im.id == id && im.page == page && !im.deleted)
            .map(|im| im.rect),
    }
}
