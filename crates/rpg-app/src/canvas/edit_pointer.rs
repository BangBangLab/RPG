//! Pointer hit-testing, drag-to-move/resize, click-to-place new text, and
//! Acrobat-style click-to-drop-caret entry for [`super::edit_overlay`].

use super::edit_overlay::EditOverlayArgs;
use crate::canvas::box_handles::{
    compute_resized_rect, handle_cursor, hit_box_handle, rotate_box_handle, unrotate_box_handle,
};
use crate::canvas::layout::screen_to_page_rot;
use crate::canvas::wysiwyg::WysiwygSession;
use crate::canvas::wysiwyg::mapped::MappedBlock;
use crate::commands::{Cmd, ContextMenuTarget, EditTool, MenuKind, OpenMenu};
use crate::tab::{BoxDragState, BoxHandle, DocumentTab, SelectedEditObject};
use eframe::egui::{self, CursorIcon, Pos2, Rect, Sense};
use rpg_edit::{AddTextBlockCmd, EditOpKind, UpdateImageCmd, UpdateTextBlockCmd};
use rpg_model::{EditableImage, EditableTextBlock, PageIndex, PagePoint, PageRect, TextBlockStyle};

pub(super) fn handle_edit_pointer(
    ui: &mut egui::Ui,
    tab: &mut DocumentTab,
    args: EditOverlayArgs,
    page_bounds: PageRect,
    blocked_rects: &[Rect],
    blocks: &[EditableTextBlock],
    images: &[EditableImage],
) -> Option<Cmd> {
    let interact_rect = args.page_screen.intersect(args.canvas_clip);
    if !interact_rect.is_positive() {
        return None;
    }
    if ui
        .input(|i| i.pointer.interact_pos())
        .is_some_and(|p| blocked_rects.iter().any(|r| r.expand(2.0).contains(p)))
    {
        return None;
    }

    let page_id = ui.make_persistent_id(("rpg_edit_canvas", args.page.0));
    let resp = ui.interact(interact_rect, page_id, Sense::click_and_drag());
    let pos = ui.input(|i| i.pointer.interact_pos())?;
    if !interact_rect.contains(pos) && tab.edit_drag.is_none() {
        return None;
    }
    let page_pt = screen_to_page_rot(
        pos,
        args.metrics.width_pt,
        args.metrics.height_pt,
        args.page_screen,
        args.zoom,
        args.view_rotation,
    );

    if resp.secondary_clicked() {
        if tab.wysiwyg.take().is_some() {
            tab.history.seal_coalescing();
        }
        if let Some((sel, _)) = hit_test_edit_object(blocks, images, page_pt) {
            tab.selected_edit = Some(sel);
            return Some(Cmd::OpenMenu(OpenMenu {
                kind: MenuKind::Context(ContextMenuTarget::EditObject(sel)),
                anchor: pos,
                align_right: false,
            }));
        }
        return Some(Cmd::OpenMenu(OpenMenu {
            kind: MenuKind::Context(ContextMenuTarget::CanvasBlank),
            anchor: pos,
            align_right: false,
        }));
    }

    if args.edit_tool == EditTool::AddText {
        return handle_add_text_click(ui, tab, &resp, args, page_bounds, page_pt);
    }
    if handle_active_box_drag(ui, tab, &resp, args, page_bounds, page_pt) {
        return None;
    }
    if handle_resize_handle_hover(ui, tab, &resp, args, blocks, images, pos, page_pt) {
        return None;
    }
    handle_select_or_enter_wysiwyg(ui, tab, &resp, args, blocks, images, pos, page_pt);
    None
}

fn handle_add_text_click(
    ui: &egui::Ui,
    tab: &mut DocumentTab,
    resp: &egui::Response,
    args: EditOverlayArgs,
    page_bounds: PageRect,
    page_pt: PagePoint,
) -> Option<Cmd> {
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::Text);
    }
    if !resp.clicked() {
        return None;
    }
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
    let block = EditableTextBlock::new_plain(
        id,
        args.page,
        rect,
        None,
        args.locale.pick("新建文字", "New Text"),
        TextBlockStyle {
            font_size_pt: 14.0,
            ..TextBlockStyle::default()
        },
    );
    let now = ui.input(|i| i.time);
    let mut sess = WysiwygSession::enter(&block, block.text.len(), now);
    sess.anchor = 0;
    tab.history
        .execute(Box::new(AddTextBlockCmd::new(block)), &mut tab.overlay);
    tab.selected_edit = Some(SelectedEditObject::Text(id));
    tab.wysiwyg = Some(sess);
    Some(Cmd::SetEditTool(EditTool::Select))
}

fn handle_active_box_drag(
    ui: &egui::Ui,
    tab: &mut DocumentTab,
    resp: &egui::Response,
    args: EditOverlayArgs,
    page_bounds: PageRect,
    page_pt: PagePoint,
) -> bool {
    let Some(drag) = tab.edit_drag.as_mut() else {
        return false;
    };
    if drag.page != args.page {
        return false;
    }
    let cursor = if drag.handle == BoxHandle::Move {
        CursorIcon::Grabbing
    } else {
        handle_cursor(rotate_box_handle(drag.handle, args.view_rotation))
    };
    ui.ctx().set_cursor_icon(cursor);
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
    if (resp.drag_stopped() || !ui.input(|i| i.pointer.primary_down()))
        && let Some(d) = tab.edit_drag.take()
        && d.current_rect != d.orig_rect
    {
        commit_edit_geometry(tab, d.current_rect);
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn handle_resize_handle_hover(
    ui: &egui::Ui,
    tab: &mut DocumentTab,
    resp: &egui::Response,
    args: EditOverlayArgs,
    blocks: &[EditableTextBlock],
    images: &[EditableImage],
    pos: Pos2,
    page_pt: PagePoint,
) -> bool {
    let Some(sel) = tab.selected_edit else {
        return false;
    };
    let Some(sel_rect) = selected_rect_on_page(sel, args.page, blocks, images) else {
        return false;
    };
    let sr = args.rect_to_screen(sel_rect);
    let Some(screen_handle) = hit_box_handle(sr, pos) else {
        return false;
    };
    let page_handle = unrotate_box_handle(screen_handle, args.view_rotation);
    ui.ctx().set_cursor_icon(handle_cursor(screen_handle));
    if resp.drag_started() {
        if tab.wysiwyg.take().is_some() {
            tab.history.seal_coalescing();
        }
        tab.edit_drag = Some(BoxDragState {
            handle: page_handle,
            page: args.page,
            start_pt: page_pt,
            orig_rect: sel_rect,
            current_rect: sel_rect,
        });
        return true;
    }
    false
}

#[allow(clippy::too_many_arguments)]
fn handle_select_or_enter_wysiwyg(
    ui: &egui::Ui,
    tab: &mut DocumentTab,
    resp: &egui::Response,
    args: EditOverlayArgs,
    blocks: &[EditableTextBlock],
    images: &[EditableImage],
    pos: Pos2,
    page_pt: PagePoint,
) {
    let enter_block = |tab: &mut DocumentTab, b: &EditableTextBlock| {
        let sr = args.rect_to_screen(b.rect);
        let mapped = MappedBlock::layout(
            ui,
            b,
            sr,
            args.zoom,
            args.view_rotation,
            args.render_theme,
            None,
        );
        let click_byte = mapped.hit_test(pos);
        if tab.wysiwyg.as_ref().is_some_and(|s| s.block_id != b.id) {
            tab.history.seal_coalescing();
        }
        tab.selected_edit = Some(SelectedEditObject::Text(b.id));
        tab.wysiwyg = Some(WysiwygSession::enter(b, click_byte, ui.input(|i| i.time)));
    };

    if resp.double_clicked() {
        if let Some(b) = blocks
            .iter()
            .rev()
            .find(|b| !b.deleted && b.rect.contains(page_pt))
        {
            enter_block(tab, b);
        }
    } else if resp.clicked() || resp.drag_started() {
        let hit = hit_test_edit_object(blocks, images, page_pt);
        if resp.clicked()
            && let Some((SelectedEditObject::Text(id), _)) = hit
            && tab.selected_edit == Some(SelectedEditObject::Text(id))
            && let Some(b) = blocks.iter().find(|b| b.id == id && !b.deleted)
        {
            enter_block(tab, b);
            return;
        }
        if tab.wysiwyg.take().is_some() {
            tab.history.seal_coalescing();
        }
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
}

fn hit_test_edit_object(
    blocks: &[EditableTextBlock],
    images: &[EditableImage],
    pt: PagePoint,
) -> Option<(SelectedEditObject, PageRect)> {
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
                let dy = next_rect.y0 - block.rect.y0;
                block.rect = next_rect;
                if let Some(fb) = block.first_baseline_y.as_mut() {
                    *fb += dy;
                }
                tab.history.execute(
                    Box::new(UpdateTextBlockCmd::with_kind(block, EditOpKind::Geometry)),
                    &mut tab.overlay,
                );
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
