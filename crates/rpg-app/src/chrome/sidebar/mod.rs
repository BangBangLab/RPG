//! Minimalist self-drawn left sidebar: brand header, Open/New CTAs,
//! Open Documents & Recent Files list, 4-icon document navigator,
//! bottom utilities, and draggable width handle (`220..=360px`).

mod documents;
mod nav;
mod nav_panels;

use crate::canvas::render::RenderEnv;
use crate::commands::{Cmd, PrefCmd, SidebarTab, WorkspaceMode};
use crate::i18n::Locale;
use crate::tab::DocumentTab;
use crate::theme::{
    ActionButton, Palette, bold, bounds, divider_h, divider_v, icon_button, item_button, label,
    paint_brand_mark,
};
use eframe::egui::{CursorIcon, Rect, Sense, Ui, pos2};
use egui_phosphor::regular as ph;
use rpg_model::AnnotId;
use rpg_render::RenderTheme;
use std::path::PathBuf;

/// Persistent UI interaction state & caches owned by the left sidebar.
#[derive(Default)]
pub(crate) struct SidebarUiState {
    pub show_recent: bool,
    pub doc_list_scroll: f32,
    pub resize_start: Option<f32>,
    pub annot_cache_key: (u64, u64, usize),
    pub annot_sorted_ids: Vec<AnnotId>,
}

/// Snapshot passed to render the left sidebar.
pub(crate) struct SidebarInput<'a> {
    pub tabs: &'a mut [DocumentTab],
    pub active_tab: usize,
    pub recent_files: &'a [PathBuf],
    pub sidebar_tab: SidebarTab,
    pub render_theme: RenderTheme,
    pub locale: Locale,
    pub palette: Palette,
}

/// Render the full-height left sidebar inside `r`, updating `width_out` when resized.
pub(crate) fn show_sidebar(
    ui: &mut Ui,
    r: Rect,
    ui_state: &mut SidebarUiState,
    input: &mut SidebarInput<'_>,
    env: &mut RenderEnv<'_>,
    width_out: &mut f32,
) -> (Option<Cmd>, bool) {
    let t = input.palette;
    let locale = input.locale;
    let p = ui.painter();
    p.rect_filled(r, 0u8, t.side);
    divider_v(p, r.right() - 0.5, r.top(), r.height(), t.border);

    let pad = 14.0;
    let inner = bounds(
        r.left() + pad,
        r.top(),
        (r.width() - pad * 2.0).max(0.0),
        r.height(),
    );

    let mut cmd = show_brand_and_actions(ui, inner, locale, t);

    // Document list (Open Documents / Recent Files toggle).
    let list_top = inner.top() + 114.0;
    let doc_view = documents::DocListView {
        tabs: input.tabs,
        active_tab: input.active_tab,
        recent_files: input.recent_files,
        locale,
        palette: t,
    };
    let (nav_top, doc_cmd) =
        documents::show_document_list(ui, inner, list_top, ui_state, &doc_view);
    cmd = doc_cmd.or(cmd);

    // Bottom utility footer (`44px`).
    let footer_top = r.bottom() - 44.0;
    let foot_cmd = show_sidebar_footer(ui, inner, footer_top, input.render_theme, locale, t);
    cmd = foot_cmd.or(cmd);

    // Middle document navigation region (Thumbnails / Outline / Annotations / Search).
    let nav_rect = bounds(
        r.left(),
        nav_top,
        r.width() - 1.0,
        (footer_top - nav_top).max(0.0),
    );
    if let Some(active) = input.tabs.get_mut(input.active_tab) {
        let nav_cmd = nav::show_nav_panel(ui, nav_rect, active, input.sidebar_tab, ui_state, env);
        cmd = nav_cmd.or(cmd);
    }

    // Draggable 6px resize handle along the right border.
    let width_changed = handle_sidebar_resize(ui, r, ui_state, width_out, t);

    (cmd, width_changed)
}

fn show_brand_and_actions(ui: &Ui, inner: Rect, locale: Locale, t: Palette) -> Option<Cmd> {
    let p = ui.painter();
    let y = inner.top();
    let mut cmd = None;

    paint_brand_mark(p, bounds(inner.left(), y + 13.0, 26.0, 26.0), t);
    label(
        p,
        pos2(inner.left() + 34.0, y + 26.0),
        "RPG",
        bold(18.5),
        t.ink,
    );

    let collapse_r = bounds(inner.right() - 28.0, y + 11.0, 30.0, 30.0);
    if icon_button(
        ui,
        t,
        "sidebar_collapse",
        collapse_r,
        ph::SIDEBAR_SIMPLE,
        locale.pick("收起侧栏", "Hide Sidebar"),
        false,
    ) {
        cmd = Some(Cmd::ToggleSidebar);
    }

    let half = (inner.width() - 8.0) * 0.5;
    if item_button(
        ui,
        t,
        bounds(inner.left(), y + 58.0, half, 34.0),
        &ActionButton {
            id: "sidebar_open_btn",
            name: locale.pick("打开", "Open"),
            symbol: ph::FOLDER_OPEN,
            tip: locale.pick("打开 PDF 文档 (Ctrl+O)", "Open PDF (Ctrl+O)"),
            primary: true,
        },
    ) {
        cmd = Some(Cmd::OpenDialog);
    }
    if item_button(
        ui,
        t,
        bounds(inner.left() + half + 8.0, y + 58.0, half, 34.0),
        &ActionButton {
            id: "sidebar_new_btn",
            name: locale.pick("新建", "Create"),
            symbol: ph::PLUS,
            tip: locale.pick("从文档或图片创建 PDF", "Create PDF from files or images"),
            primary: false,
        },
    ) {
        cmd = Some(Cmd::SetWorkspaceMode(WorkspaceMode::Convert));
    }
    cmd
}

fn show_sidebar_footer(
    ui: &Ui,
    inner: Rect,
    footer_top: f32,
    render_theme: RenderTheme,
    locale: Locale,
    t: Palette,
) -> Option<Cmd> {
    let p = ui.painter();
    divider_h(p, inner, footer_top + 0.5, t.border);
    let cy = footer_top + 22.0;
    let mut cmd = None;

    if icon_button(
        ui,
        t,
        "side_ui_theme",
        bounds(inner.left() - 2.0, cy - 14.0, 28.0, 28.0),
        if t.dark { ph::SUN } else { ph::MOON },
        if t.dark {
            locale.pick("切换浅色界面", "Switch to Light UI")
        } else {
            locale.pick("切换深色界面", "Switch to Dark UI")
        },
        false,
    ) {
        cmd = Some(Cmd::ToggleUiTheme);
    }

    let (paper_sym, paper_tip) = match render_theme {
        RenderTheme::Normal => (
            ph::BOOK_OPEN,
            locale.pick(
                "纸张模式：白纸（点击切换护眼/夜读）",
                "Paper: White (click to cycle)",
            ),
        ),
        RenderTheme::Sepia => (
            ph::COFFEE,
            locale.pick(
                "纸张模式：护眼羊皮纸（点击切换夜读）",
                "Paper: Sepia (click to cycle)",
            ),
        ),
        RenderTheme::DarkInvert => (
            ph::MOON_STARS,
            locale.pick(
                "纸张模式：夜间反色（点击切回白纸）",
                "Paper: Dark Invert (click to cycle)",
            ),
        ),
    };
    if icon_button(
        ui,
        t,
        "side_paper_theme",
        bounds(inner.left() + 30.0, cy - 14.0, 28.0, 28.0),
        paper_sym,
        paper_tip,
        render_theme != RenderTheme::Normal,
    ) {
        cmd = Some(Cmd::CycleRenderTheme);
    }

    if icon_button(
        ui,
        t,
        "side_help",
        bounds(inner.left() + 62.0, cy - 14.0, 28.0, 28.0),
        ph::QUESTION,
        locale.pick("快捷键与帮助", "Shortcuts & Help"),
        false,
    ) {
        cmd = Some(Cmd::Pref(PrefCmd::ToggleHelp));
    }

    if icon_button(
        ui,
        t,
        "side_settings",
        bounds(inner.right() - 26.0, cy - 14.0, 28.0, 28.0),
        ph::GEAR_SIX,
        locale.pick("偏好设置 (Ctrl+,)", "Preferences (Ctrl+,)"),
        false,
    ) {
        cmd = Some(Cmd::Pref(PrefCmd::ToggleSettings));
    }
    cmd
}

fn handle_sidebar_resize(
    ui: &Ui,
    r: Rect,
    ui_state: &mut SidebarUiState,
    width_out: &mut f32,
    t: Palette,
) -> bool {
    let edge = bounds(r.right() - 3.0, r.top(), 6.0, r.height());
    let resp = ui
        .interact(edge, ui.scope_id().with("rpg_side_resize"), Sense::drag())
        .on_hover_and_drag_cursor(CursorIcon::ResizeHorizontal);
    if resp.hovered() || resp.dragged() {
        divider_v(ui.painter(), r.right() - 0.5, r.top(), r.height(), t.accent);
    }
    if resp.drag_started() {
        ui_state.resize_start = Some(r.width());
    }
    if resp.dragged()
        && let Some(start) = ui_state.resize_start
    {
        let dx = resp.total_drag_delta().unwrap_or_default().x;
        *width_out = (start + dx).clamp(220.0, 360.0);
    }
    if resp.drag_stopped() {
        ui_state.resize_start = None;
        return true;
    }
    false
}
