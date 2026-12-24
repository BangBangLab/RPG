//! Centered minimalist Welcome empty state with Acrobat Crimson primary CTA,
//! create/convert shortcut, and clickable Recent Files list.

use crate::commands::{Cmd, WorkspaceMode};
use crate::i18n::Locale;
use crate::theme::{
    ActionButton, Palette, bold, bounds, font, glyph, hover, item_button, paint_brand_mark, short,
    stroke,
};
use eframe::egui::{Align2, Rect, Ui, pos2, vec2};
use egui_phosphor::regular as ph;
use std::path::PathBuf;

/// Paint the true vertically & horizontally centered Welcome screen inside `area`.
pub(crate) fn show_welcome(
    ui: &Ui,
    area: Rect,
    recent_files: &[PathBuf],
    locale: Locale,
    t: Palette,
) -> Option<Cmd> {
    let p = ui.painter();
    p.rect_filled(area, 0u8, t.canvas);

    let recent_count = recent_files.len().min(5);
    let card_w = 460.0_f32.min((area.width() - 48.0).max(280.0));
    let recent_block_h = if recent_count == 0 {
        0.0
    } else {
        36.0 + recent_count as f32 * 34.0
    };
    let card_h = (224.0 + recent_block_h).min((area.height() - 32.0).max(200.0));
    let card = Rect::from_center_size(area.center(), vec2(card_w, card_h));

    p.rect_filled(card.translate(vec2(0.0, 3.0)), 14u8, t.page_shadow);
    p.rect_filled(card, 14u8, t.panel);
    stroke(p, card, 14, t.border);

    let (next_y, mut cmd) = draw_welcome_header_and_actions(ui, card, locale, t);
    if recent_count > 0 && next_y + 48.0 < card.bottom() {
        cmd =
            draw_welcome_recent(ui, card, next_y, &recent_files[..recent_count], locale, t).or(cmd);
    }
    cmd
}

fn draw_welcome_header_and_actions(
    ui: &Ui,
    card: Rect,
    locale: Locale,
    t: Palette,
) -> (f32, Option<Cmd>) {
    let p = ui.painter();
    let cx = card.center().x;
    let mut y = card.top() + 30.0;

    paint_brand_mark(p, bounds(cx - 22.0, y, 44.0, 44.0), t);
    y += 62.0;
    p.text(pos2(cx, y), Align2::CENTER_CENTER, "RPG", bold(22.0), t.ink);
    y += 26.0;
    p.text(
        pos2(cx, y),
        Align2::CENTER_CENTER,
        locale.pick(
            "打开或拖入 PDF 文档开始阅读与编辑",
            "Open or drop a PDF document to read and edit",
        ),
        font(13.5),
        t.minor,
    );
    y += 30.0;

    let btn_w = ((card.width() - 72.0) * 0.5).clamp(120.0, 178.0);
    let gap = 12.0;
    let left_x = cx - btn_w - gap * 0.5;
    let mut cmd = None;

    if item_button(
        ui,
        t,
        bounds(left_x, y, btn_w, 38.0),
        &ActionButton {
            id: "welcome_open_pdf",
            name: locale.pick("打开 PDF", "Open PDF"),
            symbol: ph::FOLDER_OPEN,
            tip: locale.pick(
                "选择本地 PDF 文档 (Ctrl+O)",
                "Choose a local PDF file (Ctrl+O)",
            ),
            primary: true,
        },
    ) {
        cmd = Some(Cmd::OpenDialog);
    }
    if item_button(
        ui,
        t,
        bounds(left_x + btn_w + gap, y, btn_w, 38.0),
        &ActionButton {
            id: "welcome_create_pdf",
            name: locale.pick("新建 / 转换", "Create / Convert"),
            symbol: ph::ARROWS_LEFT_RIGHT,
            tip: locale.pick("从文档或图片创建 PDF", "Create PDF from files or images"),
            primary: false,
        },
    ) {
        cmd = Some(Cmd::SetWorkspaceMode(WorkspaceMode::Convert));
    }
    (y + 58.0, cmd)
}

fn draw_welcome_recent(
    ui: &Ui,
    card: Rect,
    mut y: f32,
    recent: &[PathBuf],
    locale: Locale,
    t: Palette,
) -> Option<Cmd> {
    let p = ui.painter();
    let list_x = card.left() + 28.0;
    let list_w = card.width() - 56.0;
    p.text(
        pos2(list_x + 4.0, y),
        Align2::LEFT_CENTER,
        locale.pick("最近打开", "RECENT FILES"),
        bold(11.5),
        t.muted,
    );
    y += 16.0;
    let mut cmd = None;
    for (i, path) in recent.iter().enumerate() {
        if y + 32.0 > card.bottom() - 12.0 {
            break;
        }
        let row = bounds(list_x, y, list_w, 32.0);
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |s| s.to_string_lossy().into_owned(),
        );
        let tip = path.display().to_string();
        let resp = hover(ui, ("welcome_recent", i), row, &tip);
        if resp.hovered() {
            p.rect_filled(row, 7u8, t.hover);
        }
        glyph(
            p,
            pos2(row.left() + 16.0, row.center().y),
            ph::FILE_PDF,
            15.5,
            t.accent,
        );
        short(
            p,
            pos2(row.left() + 34.0, row.center().y),
            &name,
            font(13.0),
            t.ink,
            row.width() - 44.0,
        );
        if resp.clicked() {
            cmd = Some(Cmd::OpenRecent(path.clone()));
        }
        y += 34.0;
    }
    cmd
}
