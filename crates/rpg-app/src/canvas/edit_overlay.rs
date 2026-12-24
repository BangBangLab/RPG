//! Acrobat-grade direct PDF content editing canvas overlay.
//!
//! Renders minimalist dashed bounding boxes around detected native rich-text blocks
//! and embedded images, masks modified/deleted native lines using off-thread sampled
//! local background colors adapted to the active [`RenderTheme`], and drives the
//! Rabbit-Markdown-inspired [`crate::canvas::wysiwyg`] inline rich-text editor and
//! anti-occlusion floating formatting toolbars.

use crate::canvas::box_handles::{paint_dashed_rect, paint_resize_handles};
use crate::canvas::edit_paint::paint_rotated_texture;
use crate::canvas::edit_pointer::handle_edit_pointer;
use crate::canvas::layout::page_rect_to_screen_rot;
use crate::canvas::wysiwyg::{
    WysiwygEditorArgs, expand_block_height_if_needed, paint_rich_block_preview,
    resolve_block_mask_color, show_floating_format_bar, show_floating_image_bar,
    show_wysiwyg_inline_editor,
};
use crate::commands::{Cmd, EditTool};
use crate::i18n::Locale;
use crate::tab::{DocumentTab, SelectedEditObject};
use crate::theme::{CanvasPalette, Palette, with_alpha};
use eframe::egui::{self, Color32, Rect, Stroke};
use rpg_edit::{EditOpKind, UpdateImageCmd, UpdateTextBlockCmd};
use rpg_model::{EditableImage, EditableTextBlock, PageIndex, PageMetrics, PageRect, Rotation};
use rpg_render::RenderTheme;

/// Geometry snapshot passed to [`show_page_edit_overlay`] for one visible page.
#[derive(Clone, Copy)]
pub(crate) struct EditOverlayArgs {
    pub page: PageIndex,
    pub metrics: PageMetrics,
    pub view_rotation: Rotation,
    pub page_screen: Rect,
    pub canvas_clip: Rect,
    pub zoom: f32,
    pub edit_tool: EditTool,
    pub can_edit: bool,
    pub block_pointer: bool,
    pub render_theme: RenderTheme,
    pub locale: Locale,
    pub palette: Palette,
}

impl EditOverlayArgs {
    pub(super) fn rect_to_screen(self, r: PageRect) -> Rect {
        page_rect_to_screen_rot(
            r,
            self.metrics.width_pt,
            self.metrics.height_pt,
            self.page_screen,
            self.zoom,
            self.view_rotation,
        )
    }
}

/// Paint and handle interactive direct PDF text & image editing on `args.page`.
pub(crate) fn show_page_edit_overlay(
    ui: &mut egui::Ui,
    tab: &mut DocumentTab,
    args: EditOverlayArgs,
) -> Option<Cmd> {
    let cp = CanvasPalette::for_render_theme(args.render_theme);
    let page_bounds = PageRect::new(0.0, 0.0, args.metrics.width_pt, args.metrics.height_pt);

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

    paint_native_masks(ui, tab, &all_images, &all_blocks, args, cp);
    let (img_cmd, mut blocked_rects) = paint_editable_images(ui, tab, &all_images, args, cp);
    if img_cmd.is_some() {
        return img_cmd;
    }

    let (text_cmd, text_rects) =
        paint_and_drive_text_blocks(ui, tab, &all_blocks, page_bounds, args, cp);
    blocked_rects.extend(text_rects);
    if text_cmd.is_some() {
        return text_cmd;
    }

    if !args.can_edit || args.block_pointer {
        return None;
    }
    handle_edit_pointer(
        ui,
        tab,
        args,
        page_bounds,
        &blocked_rects,
        &all_blocks,
        &all_images,
    )
}

fn paint_native_masks(
    ui: &egui::Ui,
    tab: &mut DocumentTab,
    all_images: &[EditableImage],
    all_blocks: &[EditableTextBlock],
    args: EditOverlayArgs,
    cp: CanvasPalette,
) {
    let painter = ui.painter().with_clip_rect(args.canvas_clip);
    for img in all_images {
        if let Some(orig) = img.orig_rect
            && (img.deleted || tab.overlay.is_editable_image_dirty(img.id))
        {
            painter.rect_filled(args.rect_to_screen(orig).expand(1.0), 0u8, cp.paper_bg);
        }
    }
    let active_inline_id = tab.wysiwyg.as_ref().map(|s| s.block_id);
    for block in all_blocks {
        let should_mask = block.deleted
            || tab.overlay.is_text_block_dirty(block.id)
            || active_inline_id == Some(block.id);
        let Some(orig) = block.orig_rect else {
            continue;
        };
        if !should_mask {
            continue;
        }
        let mask_col = resolve_block_mask_color(tab, block.id, args.render_theme);
        let pad = if block.has_embedded_non_text {
            0.75
        } else {
            1.5
        };
        if !block.orig_line_rects.is_empty() {
            for &lr in &block.orig_line_rects {
                painter.rect_filled(args.rect_to_screen(lr).expand(pad), 0u8, mask_col);
            }
        } else {
            painter.rect_filled(args.rect_to_screen(orig).expand(pad), 0u8, mask_col);
        }
    }
}

fn paint_editable_images(
    ui: &egui::Ui,
    tab: &mut DocumentTab,
    all_images: &[EditableImage],
    args: EditOverlayArgs,
    cp: CanvasPalette,
) -> (Option<Cmd>, Vec<Rect>) {
    let painter = ui.painter().with_clip_rect(args.canvas_clip);
    let mut blocked = Vec::new();
    let mut updated_img: Option<EditableImage> = None;
    let mut emitted_cmd: Option<Cmd> = None;

    for img in all_images {
        if img.deleted {
            continue;
        }
        let is_sel = tab.selected_edit == Some(SelectedEditObject::Image(img.id));
        let sr = args.rect_to_screen(active_drag_rect(tab, is_sel, img.rect));
        if !sr.intersects(args.canvas_clip) {
            continue;
        }
        if (img.is_new() || tab.overlay.is_editable_image_dirty(img.id))
            && let Some(tex) =
                tab.get_edit_image_texture(ui.ctx(), img.id, img.replacement_bytes.as_ref())
        {
            let alpha = (img.opacity.clamp(0.05, 1.0) * 255.0).round() as u8;
            let tint = with_alpha(Color32::WHITE, alpha);
            let total_rot = img.rotation_deg + args.view_rotation.degrees() as i16;
            paint_rotated_texture(&painter, tex.id(), sr, total_rot, tint);
        }
        let stroke_col = if is_sel {
            cp.edit_image_active
        } else {
            cp.edit_image_idle
        };
        paint_dashed_rect(
            &painter,
            sr,
            Stroke::new(if is_sel { 1.8 } else { 1.0 }, stroke_col),
            !is_sel,
        );
        if is_sel {
            paint_resize_handles(&painter, sr, stroke_col);
            if args.can_edit && tab.edit_drag.is_none() {
                let res = show_floating_image_bar(
                    ui,
                    img,
                    sr,
                    args.canvas_clip,
                    args.locale,
                    args.palette,
                );
                blocked.push(res.bar_rect);
                if res.updated_image.is_some() {
                    updated_img = res.updated_image;
                }
                if res.command.is_some() {
                    emitted_cmd = res.command;
                }
            }
        }
    }

    if let Some(next_im) = updated_img {
        tab.history
            .execute(Box::new(UpdateImageCmd::new(next_im)), &mut tab.overlay);
    }
    (emitted_cmd, blocked)
}

fn paint_and_drive_text_blocks(
    ui: &mut egui::Ui,
    tab: &mut DocumentTab,
    all_blocks: &[EditableTextBlock],
    page_bounds: PageRect,
    args: EditOverlayArgs,
    cp: CanvasPalette,
) -> (Option<Cmd>, Vec<Rect>) {
    let mut text_update: Option<(EditableTextBlock, EditOpKind)> = None;
    let mut emitted_cmd: Option<Cmd> = None;
    let mut exit_inline = false;
    let mut seal_coalescing = false;
    let mut blocked_rects = Vec::new();
    let overlay_rev = tab.overlay.revision();

    for block in all_blocks {
        if block.deleted {
            continue;
        }
        let is_sel = tab.selected_edit == Some(SelectedEditObject::Text(block.id));
        let is_inline = tab.wysiwyg.as_ref().is_some_and(|s| s.block_id == block.id);
        let sr = args.rect_to_screen(active_drag_rect(tab, is_sel, block.rect));
        if !sr.intersects(args.canvas_clip) {
            continue;
        }

        if is_inline && args.can_edit {
            if let Some(mut session) = tab.wysiwyg.take() {
                let res = show_wysiwyg_inline_editor(
                    ui,
                    &mut session,
                    block,
                    &mut tab.edit_props_popover_open,
                    WysiwygEditorArgs {
                        sr,
                        canvas_clip: args.canvas_clip,
                        page_bounds,
                        zoom: args.zoom,
                        view_rotation: args.view_rotation,
                        overlay_rev,
                        render_theme: args.render_theme,
                        locale: args.locale,
                        palette: args.palette,
                    },
                );
                blocked_rects.extend(res.interactive_rects);
                if res.updated_block.is_some() {
                    text_update = res.updated_block;
                }
                if res.command.is_some() {
                    emitted_cmd = res.command;
                }
                exit_inline = res.exit_inline;
                seal_coalescing |= res.seal_coalescing;
                if !exit_inline {
                    tab.wysiwyg = Some(session);
                }
            }
        } else {
            paint_inactive_text_block(
                ui,
                tab,
                block,
                is_sel,
                sr,
                page_bounds,
                args,
                cp,
                &mut text_update,
                &mut emitted_cmd,
                &mut blocked_rects,
            );
        }
    }

    if let Some((updated, kind)) = text_update {
        tab.history.execute(
            Box::new(UpdateTextBlockCmd::with_kind(updated, kind)),
            &mut tab.overlay,
        );
    }
    if exit_inline {
        tab.wysiwyg = None;
        tab.history.seal_coalescing();
    } else if seal_coalescing {
        tab.history.seal_coalescing();
    }
    (emitted_cmd, blocked_rects)
}

#[allow(clippy::too_many_arguments)]
fn paint_inactive_text_block(
    ui: &mut egui::Ui,
    tab: &mut DocumentTab,
    block: &EditableTextBlock,
    is_sel: bool,
    sr: Rect,
    page_bounds: PageRect,
    args: EditOverlayArgs,
    cp: CanvasPalette,
    text_update: &mut Option<(EditableTextBlock, EditOpKind)>,
    emitted_cmd: &mut Option<Cmd>,
    blocked_rects: &mut Vec<Rect>,
) {
    if block.is_new() || tab.overlay.is_text_block_dirty(block.id) {
        let painter = ui.painter().with_clip_rect(args.canvas_clip);
        paint_rich_block_preview(
            ui,
            &painter,
            block,
            sr,
            args.zoom,
            args.view_rotation,
            args.render_theme,
        );
    }
    let painter = ui.painter().with_clip_rect(args.canvas_clip);
    let border_col = if is_sel {
        cp.canvas_accent
    } else {
        cp.edit_text_idle
    };
    paint_dashed_rect(
        &painter,
        sr,
        Stroke::new(if is_sel { 1.6 } else { 1.0 }, border_col),
        !is_sel,
    );
    if !is_sel {
        return;
    }
    paint_resize_handles(&painter, sr, border_col);
    if !args.can_edit || tab.edit_drag.is_some() {
        return;
    }
    let bar_res = show_floating_format_bar(
        ui,
        block,
        None,
        &mut tab.edit_props_popover_open,
        sr,
        args.canvas_clip,
        args.locale,
        args.palette,
    );
    blocked_rects.push(bar_res.bar_rect);
    if let Some(pop_r) = bar_res.popover_rect {
        blocked_rects.push(pop_r);
    }
    if let Some((mut blk, kind)) = bar_res.updated_block {
        expand_block_height_if_needed(ui, &mut blk, sr, args.zoom, args.view_rotation, page_bounds);
        *text_update = Some((blk, kind));
    }
    if bar_res.command.is_some() {
        *emitted_cmd = bar_res.command;
    }
}

fn active_drag_rect(tab: &DocumentTab, is_selected: bool, fallback: PageRect) -> PageRect {
    if is_selected && let Some(drag) = &tab.edit_drag {
        drag.current_rect
    } else {
        fallback
    }
}
