//! Master single-surface minimalist shell cut mathematically from `ui.max_rect()`
//! (zero double-bordered `egui::Panel` seams), plus Drag-and-Drop overlay & floating Toast.

use crate::commands::{Cmd, PrefCmd, WorkspaceMode};
use crate::i18n::Locale;
use crate::theme::{Palette, bold, bounds, divider_h, font, glyph, hover, icon_button, stroke};
use eframe::egui::{self, Align2, Pos2, Rect, Stroke, Ui, pos2, vec2};
use egui_phosphor::regular as ph;

/// Heights of the fixed minimalist shell tracks.
pub(crate) const HEADER_HEIGHT: f32 = 52.0;
pub(crate) const CONTEXT_BAR_HEIGHT: f32 = 40.0;
pub(crate) const STATUS_HEIGHT: f32 = 32.0;
pub(crate) const SIDEBAR_MIN_WINDOW_WIDTH: f32 = 860.0;

/// Computed layout slices for a single desktop frame.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ShellRects {
    pub sidebar: Option<Rect>,
    pub header: Option<Rect>,
    pub context_bar: Option<Rect>,
    pub status: Option<Rect>,
    pub workspace: Rect,
}

/// Compute exact non-overlapping rectangles for sidebar, header, context strip,
/// workspace, and always-visible bottom status bar directly from `full`.
#[must_use]
pub(crate) fn compute_shell_rects(
    full: Rect,
    sidebar_open: bool,
    sidebar_width: f32,
    focus_mode: bool,
    show_context_bar: bool,
) -> ShellRects {
    let show_sidebar = sidebar_open && !focus_mode && full.width() >= SIDEBAR_MIN_WINDOW_WIDTH;
    let sw = if show_sidebar {
        sidebar_width.clamp(220.0, (full.width() - 520.0).clamp(220.0, 360.0))
    } else {
        0.0
    };
    let sidebar = show_sidebar.then(|| bounds(full.left(), full.top(), sw, full.height()));
    let main_x = full.left() + sw;
    let main_w = (full.width() - sw).max(0.0);

    if focus_mode {
        return ShellRects {
            sidebar: None,
            header: None,
            context_bar: None,
            status: None,
            workspace: bounds(main_x, full.top(), main_w, full.height()),
        };
    }

    let header_r = bounds(main_x, full.top(), main_w, HEADER_HEIGHT);
    let ctx_h = if show_context_bar {
        CONTEXT_BAR_HEIGHT
    } else {
        0.0
    };
    let context_bar = show_context_bar.then(|| bounds(main_x, header_r.bottom(), main_w, ctx_h));
    let status_r = bounds(main_x, full.bottom() - STATUS_HEIGHT, main_w, STATUS_HEIGHT);
    let ws_top = header_r.bottom() + ctx_h;
    let ws_h = (status_r.top() - ws_top).max(0.0);

    ShellRects {
        sidebar,
        header: Some(header_r),
        context_bar,
        status: Some(status_r),
        workspace: bounds(main_x, ws_top, main_w, ws_h),
    }
}

/// Draw the subtle bottom-right floating button to exit Focus Mode (`F8 / Esc`),
/// anchored on `Order::Foreground` clear of top banners, Find Bar, and Inspectors.
pub(crate) fn show_focus_exit_button(
    ui: &Ui,
    area: Rect,
    overlay_active: bool,
    locale: Locale,
    t: Palette,
) -> Option<Cmd> {
    if overlay_active {
        return None;
    }
    let pos = pos2(area.right() - 46.0, area.bottom() - 46.0);
    let mut clicked = false;
    egui::Area::new(egui::Id::NULL.with("rpg_focus_exit_area"))
        .fixed_pos(pos)
        .order(egui::Order::Foreground)
        .movable(false)
        .show(ui.ctx(), |ui| {
            let (r, _) = ui.allocate_exact_size(vec2(32.0, 32.0), egui::Sense::hover());
            let p = ui.painter();
            p.rect_filled(r.translate(vec2(0.0, 2.0)), 8u8, t.page_shadow);
            p.rect_filled(r, 8u8, t.panel);
            stroke(p, r, 8, t.border);
            clicked = icon_button(
                ui,
                t,
                "exit_focus_mode",
                r,
                ph::CORNERS_IN,
                locale.pick("退出专注模式 (F8 / Esc)", "Exit Focus Mode (F8 / Esc)"),
                false,
            );
        });
    clicked.then_some(Cmd::Pref(PrefCmd::ToggleFocusMode))
}

/// Slim return bar displayed at the top of any Toolbox studio (`Convert`, `Security`, `Diff`, `Batch`).
pub(crate) fn show_studio_bar(
    ui: &Ui,
    r: Rect,
    mode: WorkspaceMode,
    has_doc: bool,
    locale: Locale,
    t: Palette,
) -> Option<Cmd> {
    let p = ui.painter();
    p.rect_filled(r, 0u8, t.paper);
    divider_h(p, r, r.bottom() - 0.5, t.border);

    let mut cmd = None;
    let mid = r.center().y;
    let back_txt = if has_doc {
        locale.pick("返回文档", "Back to Document")
    } else {
        locale.pick("返回主页", "Back to Home")
    };
    let w = (crate::theme::text_width(p, back_txt, bold(12.5)) + 34.0).max(96.0);
    let btn = bounds(r.left() + 14.0, mid - 14.0, w, 28.0);
    let resp = hover(ui, "studio_back_doc", btn, back_txt);
    p.rect_filled(btn, 6u8, if resp.hovered() { t.hover } else { t.code_bg });
    stroke(p, btn, 6, if resp.hovered() { t.marker } else { t.border });
    glyph(
        p,
        pos2(btn.left() + 14.0, mid),
        ph::ARROW_LEFT,
        14.0,
        t.accent,
    );
    p.text(
        pos2(btn.left() + 26.0, mid),
        Align2::LEFT_CENTER,
        back_txt,
        bold(12.5),
        t.ink,
    );
    if resp.clicked() {
        cmd = Some(Cmd::SetWorkspaceMode(WorkspaceMode::Read));
    }
    let x = btn.right() + 14.0;

    let (sym, title) = match mode {
        WorkspaceMode::Convert => (
            ph::ARROWS_LEFT_RIGHT,
            locale.pick("格式转换与 PDF/A 归档", "Convert & PDF/A Archive"),
        ),
        WorkspaceMode::Security => (
            ph::SHIELD_CHECK,
            locale.pick("安全加密与数字签名", "Security & Digital Signatures"),
        ),
        WorkspaceMode::Diff => (ph::GIT_DIFF, locale.pick("多文档对比", "Document Compare")),
        WorkspaceMode::Batch => (ph::STACK, locale.pick("批处理工作台", "Batch Studio")),
        _ => (ph::SQUARES_FOUR, ""),
    };
    glyph(p, pos2(x + 8.0, mid), sym, 16.0, t.accent);
    p.text(
        pos2(x + 22.0, mid),
        Align2::LEFT_CENTER,
        title,
        bold(13.5),
        t.ink,
    );
    cmd
}

/// Paint a centered floating Toast notification with a semantic status dot above the status bar.
pub(crate) fn show_floating_toast(ui: &Ui, area: Rect, text: &str, is_error: bool, t: Palette) {
    let p = ui.painter();
    let max_w = (area.width() - 96.0).clamp(120.0, 520.0);
    let galley = p.layout(text.to_owned(), font(13.0), t.paper, max_w);
    let pad_x = 16.0;
    let dot_space = 14.0;
    let size = vec2(
        galley.size().x + pad_x * 2.0 + dot_space,
        galley.size().y + 16.0,
    );
    let rect = Rect::from_center_size(
        Pos2::new(area.center().x, area.bottom() - 28.0 - size.y * 0.5),
        size,
    );
    p.rect_filled(rect.translate(vec2(0.0, 2.0)), 9u8, t.page_shadow);
    p.rect_filled(rect, 9u8, t.ink);
    let dot_col = if is_error { t.error } else { t.ok };
    p.circle_filled(
        pos2(rect.left() + pad_x + 3.0, rect.center().y),
        3.5,
        dot_col,
    );
    p.galley(
        pos2(
            rect.left() + pad_x + dot_space,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        t.paper,
    );
}

/// Full-window translucent dashed drop zone shown while external files are dragged over RPG.
pub(crate) fn show_drag_drop_overlay(
    ui: &Ui,
    full: Rect,
    mode: WorkspaceMode,
    locale: Locale,
    t: Palette,
) {
    let p = ui.painter();
    p.rect_filled(full, 0u8, t.backdrop);
    let card = Rect::from_center_size(full.center(), vec2(380.0, 172.0));
    p.rect_filled(card, 14u8, t.panel);
    p.rect_stroke(
        card,
        14u8,
        Stroke::new(2.0, t.accent),
        egui::StrokeKind::Inside,
    );
    glyph(
        p,
        pos2(card.center().x, card.top() + 56.0),
        ph::FILE_ARROW_DOWN,
        36.0,
        t.accent,
    );
    let msg = if mode == WorkspaceMode::Batch {
        locale.pick(
            "松开以将文件加入批处理队列",
            "Drop files to add to Batch queue",
        )
    } else {
        locale.pick("松开以打开 PDF 文档", "Drop PDF document to open")
    };
    p.text(
        pos2(card.center().x, card.top() + 108.0),
        Align2::CENTER_CENTER,
        msg,
        bold(16.0),
        t.ink,
    );
    p.text(
        pos2(card.center().x, card.top() + 136.0),
        Align2::CENTER_CENTER,
        locale.pick("支持同时拖入多个文件", "Multiple files supported"),
        font(12.5),
        t.muted,
    );
}
