//! Right-hand action cluster for the 52px top header:
//! Find, Save (with dirty dot), `Export ▾`, `Toolbox ▾`, Settings (when sidebar hidden), and `⋯` More.

use super::header::{HeaderView, open_menu_cmd};
use crate::commands::{Cmd, MenuKind, PrefCmd};
use crate::theme::{
    Palette, bold, bounds, caption, disabled_icon_button, font, glyph, hover, icon_button, stroke,
    text_width,
};
use eframe::egui::{self, Pos2, Rect, Ui, pos2};
use egui_phosphor::regular as ph;

pub(super) fn draw_right_cluster(
    ui: &Ui,
    right: f32,
    mid: f32,
    compact: bool,
    view: &HeaderView<'_>,
) -> (f32, Option<Cmd>) {
    let t = view.palette;
    let locale = view.locale;
    let mut cmd = None;
    let mut cursor = right;

    let more_r = bounds(cursor - 30.0, mid - 15.0, 30.0, 30.0);
    if icon_button(
        ui,
        t,
        "header_more",
        more_r,
        ph::DOTS_THREE,
        locale.pick("更多操作", "More"),
        false,
    ) {
        cmd = Some(open_menu_cmd(MenuKind::More, more_r, true));
    }
    cursor = more_r.left() - 4.0;

    if !view.sidebar_visible {
        let gear_r = bounds(cursor - 30.0, mid - 15.0, 30.0, 30.0);
        if icon_button(
            ui,
            t,
            "header_settings",
            gear_r,
            ph::GEAR_SIX,
            locale.pick("偏好设置 (Ctrl+,)", "Preferences (Ctrl+,)"),
            false,
        ) {
            cmd = Some(Cmd::Pref(PrefCmd::ToggleSettings));
        }
        cursor = gear_r.left() - 6.0;
    }

    let (next_cursor, pill_cmd) = draw_toolbox_and_export_pills(ui, cursor, mid, compact, view);
    cmd = pill_cmd.or(cmd);
    let (left_bound, sf_cmd) = draw_save_and_find_icons(ui, next_cursor, mid, view);
    (left_bound, sf_cmd.or(cmd))
}

fn draw_save_and_find_icons(
    ui: &Ui,
    cursor: f32,
    mid: f32,
    view: &HeaderView<'_>,
) -> (f32, Option<Cmd>) {
    let t = view.palette;
    let locale = view.locale;
    let has_doc = view.active_tab.is_some();
    let need_doc_tip = locale.pick("请先打开 PDF 文档", "Open a PDF document first");
    let mut cmd = None;

    let save_r = bounds(cursor - 30.0, mid - 15.0, 30.0, 30.0);
    let dirty = view.active_tab.is_some_and(|tab| tab.overlay.is_dirty());
    if has_doc {
        let save_tip = if dirty {
            locale.pick("保存未保存的更改 (Ctrl+S)", "Save unsaved changes (Ctrl+S)")
        } else {
            locale.pick("保存 (Ctrl+S)", "Save (Ctrl+S)")
        };
        if icon_button(
            ui,
            t,
            "header_save",
            save_r,
            ph::FLOPPY_DISK,
            save_tip,
            false,
        ) {
            cmd = Some(Cmd::SaveDocument);
        }
        if dirty {
            ui.painter().circle_filled(
                Pos2::new(save_r.right() - 5.0, save_r.top() + 5.0),
                3.2,
                t.accent,
            );
        }
    } else {
        disabled_icon_button(
            ui,
            t,
            "header_save_dis",
            save_r,
            ph::FLOPPY_DISK,
            need_doc_tip,
        );
    }

    let find_r = bounds(save_r.left() - 34.0, mid - 15.0, 30.0, 30.0);
    if has_doc {
        if icon_button(
            ui,
            t,
            "header_find",
            find_r,
            ph::MAGNIFYING_GLASS,
            locale.pick("查找 (Ctrl+F)", "Find (Ctrl+F)"),
            view.find_visible,
        ) {
            cmd = Some(Cmd::ToggleFind);
        }
    } else {
        disabled_icon_button(
            ui,
            t,
            "header_find_dis",
            find_r,
            ph::MAGNIFYING_GLASS,
            need_doc_tip,
        );
    }
    (find_r.left(), cmd)
}

struct PillMenuSpec<'a> {
    id: &'a str,
    symbol: &'a str,
    label: &'a str,
    tip: &'a str,
    active: bool,
    enabled: bool,
    compact_icon_only: bool,
}

fn draw_dropdown_pill(ui: &Ui, rect: Rect, mid: f32, t: Palette, spec: &PillMenuSpec<'_>) -> bool {
    let p = ui.painter();
    let (hovered, clicked) = if spec.enabled {
        let resp = hover(ui, spec.id, rect, spec.tip);
        (resp.hovered(), resp.clicked())
    } else {
        let _ = ui
            .interact(
                rect,
                ui.scope_id().with((spec.id, "dis")),
                egui::Sense::hover(),
            )
            .on_hover_text(spec.tip);
        (false, false)
    };
    let fill = if !spec.enabled {
        t.code_bg
    } else if spec.active {
        t.selected
    } else if hovered {
        t.hover
    } else {
        t.paper
    };
    p.rect_filled(rect, 7u8, fill);
    stroke(p, rect, 7, if spec.active { t.marker } else { t.border });
    let fg = if !spec.enabled {
        t.muted
    } else if spec.active {
        t.accent
    } else {
        t.text
    };
    if spec.compact_icon_only {
        glyph(p, rect.center(), spec.symbol, 16.0, fg);
    } else {
        let face = if spec.active { bold(12.5) } else { font(12.5) };
        caption(
            p,
            rect.with_max_x(rect.right() - 18.0),
            spec.symbol,
            spec.label,
            face,
            fg,
        );
        glyph(
            p,
            pos2(rect.right() - 12.0, mid),
            ph::CARET_DOWN,
            11.0,
            if spec.enabled { t.minor } else { t.muted },
        );
    }
    clicked
}

fn draw_toolbox_and_export_pills(
    ui: &Ui,
    mut cursor: f32,
    mid: f32,
    compact: bool,
    view: &HeaderView<'_>,
) -> (f32, Option<Cmd>) {
    let t = view.palette;
    let locale = view.locale;
    let p = ui.painter();
    let mut cmd = None;

    let tb_label = locale.pick("工具箱", "Tools");
    let tb_w = if compact {
        34.0
    } else {
        (text_width(p, tb_label, font(13.0)) + 44.0).clamp(80.0, 102.0)
    };
    let tb_r = bounds(cursor - tb_w, mid - 15.0, tb_w, 30.0);
    if draw_dropdown_pill(
        ui,
        tb_r,
        mid,
        t,
        &PillMenuSpec {
            id: "header_toolbox",
            symbol: ph::WRENCH,
            label: tb_label,
            tip: locale.pick(
                "工具箱：格式转换、安全签章、对比、批处理",
                "Toolbox: Convert, Security, Diff, Batch",
            ),
            active: view.mode.is_toolbox(),
            enabled: true,
            compact_icon_only: compact,
        },
    ) {
        cmd = Some(open_menu_cmd(MenuKind::Toolbox, tb_r, true));
    }
    cursor = tb_r.left() - 6.0;

    let has_doc = view.active_tab.is_some();
    let ex_label = locale.pick("导出", "Export");
    let ex_w = if compact {
        34.0
    } else {
        (text_width(p, ex_label, font(13.0)) + 42.0).clamp(72.0, 92.0)
    };
    let ex_r = bounds(cursor - ex_w, mid - 15.0, ex_w, 30.0);
    if draw_dropdown_pill(
        ui,
        ex_r,
        mid,
        t,
        &PillMenuSpec {
            id: "header_export",
            symbol: ph::EXPORT,
            label: ex_label,
            tip: if has_doc {
                locale.pick(
                    "导出 Markdown、Word、Excel、图片或 PDF/A",
                    "Export document",
                )
            } else {
                locale.pick("请先打开 PDF 文档", "Open a PDF document first")
            },
            active: false,
            enabled: has_doc,
            compact_icon_only: compact,
        },
    ) {
        cmd = Some(open_menu_cmd(MenuKind::Export, ex_r, true));
    }
    cursor = ex_r.left() - 6.0;

    (cursor, cmd)
}
