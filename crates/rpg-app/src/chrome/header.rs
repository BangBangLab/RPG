//! Minimalist 52px self-drawn top header: Document Title menu, animated 5-mode
//! segmented switcher, Find, Save, `Export ▾`, `Toolbox ▾`, and `⋯` More menu.

use super::header_actions::draw_right_cluster;
use crate::commands::{Cmd, MenuKind, OpenMenu, WorkspaceMode};
use crate::i18n::Locale;
use crate::tab::DocumentTab;
use crate::theme::{
    Palette, bold, bounds, caption, divider_h, font, glyph, hover, icon_button, short, stroke,
    text_width,
};
use eframe::egui::{Rect, Ui, pos2, vec2};
use egui_phosphor::regular as ph;

/// Snapshot of state required to render the 52px top header bar.
pub(crate) struct HeaderView<'a> {
    pub active_tab: Option<&'a DocumentTab>,
    pub mode: WorkspaceMode,
    pub sidebar_visible: bool,
    pub narrow_window: bool,
    pub find_visible: bool,
    pub locale: Locale,
    pub palette: Palette,
}

pub(super) fn open_menu_cmd(kind: MenuKind, anchor_rect: Rect, align_right: bool) -> Cmd {
    let mut pos = if align_right {
        anchor_rect.right_bottom()
    } else {
        anchor_rect.left_bottom()
    };
    pos.y += 5.0;
    Cmd::OpenMenu(OpenMenu {
        kind,
        anchor: pos,
        align_right,
    })
}

/// Draw the 52px minimalist Acrobat Crimson top header.
pub(crate) fn show_header(ui: &Ui, r: Rect, view: &HeaderView<'_>) -> Option<Cmd> {
    let t = view.palette;
    let locale = view.locale;
    let p = ui.painter();
    p.rect_filled(r, 0u8, t.paper);
    divider_h(p, r, r.bottom() - 0.5, t.border);

    let mut cmd = None;
    let mid = r.center().y;
    let left = r.left() + 12.0;
    let right = r.right() - 12.0;
    // Account for the extra left/right header buttons shown when the sidebar is collapsed.
    let compact = r.width() < if view.sidebar_visible { 760.0 } else { 840.0 };

    let mut cursor_x = left;
    if !view.sidebar_visible {
        let side_btn = bounds(cursor_x, mid - 15.0, 30.0, 30.0);
        let (sym, tip) = if view.narrow_window {
            (ph::LIST, locale.pick("文档列表", "Documents"))
        } else {
            (
                ph::SIDEBAR_SIMPLE,
                locale.pick("展开左侧栏", "Show Sidebar"),
            )
        };
        if icon_button(ui, t, "header_side_toggle", side_btn, sym, tip, false) {
            cmd = Some(if view.narrow_window {
                open_menu_cmd(MenuKind::Docs, side_btn, false)
            } else {
                Cmd::ToggleSidebar
            });
        }
        cursor_x = side_btn.right() + 6.0;
    }

    let (right_bound, right_cmd) = draw_right_cluster(ui, right, mid, compact, view);
    cmd = right_cmd.or(cmd);

    let mode_w = compute_mode_width(p, r.width(), right_bound - cursor_x, compact, locale);
    let ideal_left = (r.center().x - mode_w * 0.5)
        .min(right_bound - mode_w - 10.0)
        .max(cursor_x + 120.0);
    let mode_rect = bounds(ideal_left, mid - 16.0, mode_w, 32.0);
    if mode_rect.right() <= right_bound - 6.0 && mode_rect.width() >= 150.0 {
        cmd = draw_mode_switcher(
            ui,
            mode_rect,
            view.mode,
            view.active_tab.is_some(),
            compact,
            locale,
            t,
        )
        .or(cmd);
    }

    let title_max_w = (mode_rect.left() - cursor_x - 10.0).clamp(80.0, 236.0);
    let title_rect = bounds(cursor_x, mid - 15.0, title_max_w, 30.0);
    cmd = draw_doc_title_button(ui, title_rect, mid, view).or(cmd);
    cmd
}

fn draw_doc_title_button(ui: &Ui, rect: Rect, mid: f32, view: &HeaderView<'_>) -> Option<Cmd> {
    let t = view.palette;
    let p = ui.painter();
    let title = view.active_tab.map_or("RPG", |tab| tab.title.as_str());
    let tip = view.active_tab.map_or_else(
        || view.locale.pick("文件菜单", "File Menu").to_owned(),
        |tab| {
            format!(
                "{} · {}",
                tab.title,
                view.locale.pick("点击打开文件菜单", "Click for File Menu")
            )
        },
    );
    let resp = hover(ui, "header_doc_title", rect, &tip);
    if resp.hovered() {
        p.rect_filled(rect, 6u8, t.hover);
    }
    let icon_col = if view.active_tab.is_some() {
        t.accent
    } else {
        t.muted
    };
    glyph(
        p,
        pos2(rect.left() + 13.0, mid),
        ph::FILE_PDF,
        17.0,
        icon_col,
    );
    let text_x = rect.left() + 28.0;
    let max_text = (rect.width() - 48.0).max(20.0);
    let measured = text_width(p, title, bold(13.5)).min(max_text);
    short(p, pos2(text_x, mid), title, bold(13.5), t.ink, max_text);
    glyph(
        p,
        pos2((text_x + measured + 10.0).min(rect.right() - 9.0), mid),
        ph::CARET_DOWN,
        11.0,
        t.muted,
    );
    resp.clicked()
        .then(|| open_menu_cmd(MenuKind::File, rect, false))
}

fn compute_mode_width(
    p: &eframe::egui::Painter,
    total_w: f32,
    avail_w: f32,
    compact: bool,
    locale: Locale,
) -> f32 {
    if compact {
        return (avail_w - 130.0).clamp(165.0, 215.0);
    }
    let labels = [
        locale.pick("阅读", "Read"),
        locale.pick("编辑", "Edit"),
        locale.pick("批注", "Annot"),
        locale.pick("页面", "Pages"),
        locale.pick("表单", "Forms"),
    ];
    let widest = labels
        .into_iter()
        .map(|s| text_width(p, s, bold(13.0)))
        .fold(0.0_f32, f32::max);
    let ideal = 5.0 * (widest + 34.0) + 6.0;
    ideal.clamp(290.0, (total_w - 490.0).clamp(290.0, 420.0))
}

fn draw_mode_switcher(
    ui: &Ui,
    r: Rect,
    mode: WorkspaceMode,
    has_doc: bool,
    compact: bool,
    locale: Locale,
    t: Palette,
) -> Option<Cmd> {
    let p = ui.painter();
    p.rect_filled(r, 8u8, t.code_bg);

    let modes = [
        (WorkspaceMode::Read, ph::BOOK_OPEN_TEXT, "阅读", "Read"),
        (WorkspaceMode::Edit, ph::PENCIL_LINE, "编辑", "Edit"),
        (
            WorkspaceMode::Annotate,
            ph::HIGHLIGHTER_CIRCLE,
            "批注",
            "Annot",
        ),
        (WorkspaceMode::Organize, ph::SQUARES_FOUR, "页面", "Pages"),
        (
            WorkspaceMode::Forms,
            ph::CHECK_SQUARE_OFFSET,
            "表单",
            "Forms",
        ),
    ];
    let active_idx = modes.iter().position(|(m, _, _, _)| *m == mode);
    let part = (r.width() - 6.0) / 5.0;
    let seg_rect = |idx: f32| bounds(r.left() + 3.0 + idx * part, r.top() + 3.0, part, 26.0);

    if let Some(idx) = active_idx {
        let anim =
            ui.ctx()
                .animate_value_with_time(ui.scope_id().with("rpg_mode_seg"), idx as f32, 0.12);
        let pill = seg_rect(anim);
        p.rect_filled(pill.translate(vec2(0.0, 1.0)), 6u8, t.page_shadow);
        p.rect_filled(pill, 6u8, t.panel);
        stroke(p, pill, 6, t.border);
    }

    let need_doc_tip = locale.pick("请先打开 PDF 文档", "Open a PDF document first");
    let mut cmd = None;
    for (i, (m, sym, zh, en)) in modes.into_iter().enumerate() {
        let rect = seg_rect(i as f32);
        let active = active_idx == Some(i);
        let enabled = has_doc || m == WorkspaceMode::Read;
        let label = locale.pick(zh, en);
        let (hovered, clicked) = if enabled {
            let resp = hover(ui, ("header_mode", i), rect, label);
            (resp.hovered(), resp.clicked())
        } else {
            let _ = ui
                .interact(
                    rect,
                    ui.scope_id().with(("header_mode_dis", i)),
                    eframe::egui::Sense::hover(),
                )
                .on_hover_text(need_doc_tip);
            (false, false)
        };
        let fg = if !enabled {
            t.muted
        } else if active {
            t.accent
        } else if hovered {
            t.ink
        } else {
            t.minor
        };
        if compact {
            glyph(p, rect.center(), sym, 16.5, fg);
        } else {
            caption(
                p,
                rect,
                sym,
                label,
                if active { bold(12.5) } else { font(12.5) },
                fg,
            );
        }
        if clicked {
            cmd = Some(Cmd::SetWorkspaceMode(m));
        }
    }
    cmd
}
