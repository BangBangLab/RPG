//! Left sidebar Open Documents & Recent Files list (`34px` rounded pills,
//! crimson active bar, dirty dot -> close `×` morph on hover, middle-click close).

use super::SidebarUiState;
use crate::commands::{Cmd, ContextMenuTarget, MenuKind, OpenMenu};
use crate::i18n::Locale;
use crate::tab::DocumentTab;
use crate::theme::{Palette, bold, bounds, font, glyph, hover, icon_button, label, short};
use eframe::egui::{PointerButton, Rect, Ui, pos2, vec2};
use egui_phosphor::regular as ph;
use std::path::{Path, PathBuf};

const ROW_H: f32 = 34.0;
const ROW_STEP: f32 = 36.0;

pub(super) struct DocListView<'a> {
    pub tabs: &'a [DocumentTab],
    pub active_tab: usize,
    pub recent_files: &'a [PathBuf],
    pub locale: Locale,
    pub palette: Palette,
}

pub(super) fn show_document_list(
    ui: &Ui,
    inner: Rect,
    dy: f32,
    ui_state: &mut SidebarUiState,
    view: &DocListView<'_>,
) -> (f32, Option<Cmd>) {
    let t = view.palette;
    let locale = view.locale;
    let show_recent = ui_state.show_recent;

    let heading = if show_recent {
        locale.pick("最近打开", "RECENT")
    } else {
        locale.pick("打开的文档", "DOCUMENTS")
    };
    short(
        ui.painter(),
        pos2(inner.left() + 2.0, dy),
        heading,
        bold(11.5),
        t.muted,
        inner.width() - 34.0,
    );

    if icon_button(
        ui,
        t,
        "sidebar_recent_toggle",
        bounds(inner.right() - 24.0, dy - 12.0, 24.0, 24.0),
        if show_recent {
            ph::FILES
        } else {
            ph::CLOCK_COUNTER_CLOCKWISE
        },
        if show_recent {
            locale.pick("返回已打开文档", "Show Open Documents")
        } else {
            locale.pick("查看最近打开", "Show Recent Files")
        },
        show_recent,
    ) {
        ui_state.show_recent = !show_recent;
        ui_state.doc_list_scroll = 0.0;
    }

    let count = if show_recent {
        view.recent_files.len()
    } else {
        view.tabs.len()
    };
    let max_list_h = (inner.height() * 0.28).clamp(72.0, 220.0);
    let list_h = (count.max(1) as f32 * ROW_STEP).min(max_list_h);
    let list = bounds(inner.left() - 4.0, dy + 16.0, inner.width() + 8.0, list_h);

    if ui.rect_contains_pointer(list) {
        ui_state.doc_list_scroll -= ui.input(|i| i.smooth_scroll_delta.y);
    }
    ui_state.doc_list_scroll = ui_state
        .doc_list_scroll
        .clamp(0.0, (count as f32 * ROW_STEP - list_h).max(0.0));

    let cmd = render_doc_rows(ui, inner, list, ui_state, view);
    (list.bottom() + 10.0, cmd)
}

fn render_doc_rows(
    ui: &Ui,
    inner: Rect,
    list: Rect,
    ui_state: &SidebarUiState,
    view: &DocListView<'_>,
) -> Option<Cmd> {
    let t = view.palette;
    let lp = ui.painter().with_clip_rect(list);
    let count = if ui_state.show_recent {
        view.recent_files.len()
    } else {
        view.tabs.len()
    };
    if count == 0 {
        let empty = if ui_state.show_recent {
            view.locale.pick("暂无最近文件", "No recent files")
        } else {
            view.locale.pick("尚未打开文档", "No open documents")
        };
        label(
            &lp,
            pos2(inner.left() + 2.0, list.center().y),
            empty,
            font(12.5),
            t.muted,
        );
        return None;
    }

    let mut cmd = None;
    for i in 0..count {
        let row = bounds(
            list.left(),
            list.top() + i as f32 * ROW_STEP - ui_state.doc_list_scroll,
            list.width(),
            ROW_H,
        );
        if !list.intersects(row) {
            continue;
        }
        if ui_state.show_recent {
            if let Some(path) = view.recent_files.get(i) {
                cmd = draw_recent_row(ui, &lp, list, row, i, path, t).or(cmd);
            }
        } else if let Some(tab) = view.tabs.get(i) {
            cmd = draw_open_doc_row(ui, &lp, list, row, i, tab, view).or(cmd);
        }
    }
    cmd
}

fn draw_recent_row(
    ui: &Ui,
    lp: &eframe::egui::Painter,
    list: Rect,
    row: Rect,
    idx: usize,
    path: &Path,
    t: Palette,
) -> Option<Cmd> {
    let name = path.file_name().map_or_else(
        || path.display().to_string(),
        |s| s.to_string_lossy().into_owned(),
    );
    let tip = path.display().to_string();
    let resp = hover(ui, ("side_recent", idx), row.intersect(list), &tip);
    if resp.hovered() {
        lp.rect_filled(row, 7u8, t.hover);
    }
    glyph(
        lp,
        pos2(row.left() + 18.0, row.center().y),
        ph::CLOCK_COUNTER_CLOCKWISE,
        15.5,
        t.minor,
    );
    short(
        lp,
        pos2(row.left() + 34.0, row.center().y),
        &name,
        font(13.0),
        t.text,
        row.width() - 44.0,
    );
    resp.clicked().then(|| Cmd::OpenRecent(path.to_path_buf()))
}

fn draw_open_doc_row(
    ui: &Ui,
    lp: &eframe::egui::Painter,
    list: Rect,
    row: Rect,
    idx: usize,
    tab: &DocumentTab,
    view: &DocListView<'_>,
) -> Option<Cmd> {
    let t = view.palette;
    let is_active = idx == view.active_tab;
    let clipped = row.intersect(list);
    let close_r =
        Rect::from_center_size(pos2(row.right() - 16.0, row.center().y), vec2(24.0, 24.0));
    let close_hit = close_r.intersect(list);
    let over = ui.rect_contains_pointer(clipped);

    // Full-row hit target (no dead strip) + always-registered 24x24 close target on top.
    let resp = hover(ui, ("side_doc", idx), clipped, &tab.title);
    let close_resp = hover(
        ui,
        ("side_doc_close", idx),
        close_hit,
        view.locale.pick("关闭文档", "Close document"),
    );

    if is_active || over {
        lp.rect_filled(row, 7u8, if is_active { t.selected } else { t.hover });
    }
    if is_active {
        let bar = Rect::from_center_size(pos2(row.left() + 2.5, row.center().y), vec2(3.0, 14.0));
        lp.rect_filled(bar, 2u8, t.accent);
    }

    let icon_col = if is_active { t.accent } else { t.minor };
    glyph(
        lp,
        pos2(row.left() + 18.0, row.center().y),
        ph::FILE_PDF,
        16.0,
        icon_col,
    );
    short(
        lp,
        pos2(row.left() + 34.0, row.center().y),
        &tab.title,
        if is_active { bold(13.0) } else { font(13.0) },
        if is_active { t.accent } else { t.text },
        (row.width() - 64.0).max(20.0),
    );

    let dirty = tab.overlay.is_dirty();
    if over {
        if close_resp.hovered() {
            lp.rect_filled(close_r, 5u8, t.panel);
        }
        glyph(
            lp,
            close_r.center(),
            ph::X,
            12.5,
            if close_resp.hovered() { t.ink } else { t.minor },
        );
    } else if dirty {
        lp.circle_filled(close_r.center(), 3.5, t.accent);
    }

    if close_resp.clicked()
        || resp.clicked_by(PointerButton::Middle)
        || close_resp.clicked_by(PointerButton::Middle)
    {
        return Some(Cmd::CloseTab(idx));
    }
    if resp.secondary_clicked()
        && let Some(pos) = ui.input(|i| i.pointer.interact_pos())
    {
        return Some(Cmd::OpenMenu(OpenMenu {
            kind: MenuKind::Context(ContextMenuTarget::SidebarDoc(idx)),
            anchor: pos,
            align_right: false,
        }));
    }
    if resp.clicked() && !is_active {
        return Some(Cmd::SwitchTab(idx));
    }
    None
}
