//! Right-side navigation controls for the 32px bottom status bar:
//! Focus Mode toggle, Zoom presets, Single/Facing toggle, and Page Jump input.

use super::status::StatusInfo;
use crate::canvas::layout::ViewMode;
use crate::commands::{Cmd, MenuKind, NavCmd, OpenMenu, PrefCmd};
use crate::tab::DocumentTab;
use crate::theme::{
    bounds, disabled_icon_button, divider_v, glyph, hover, icon_button, mono, text_width,
};
use eframe::egui::{self, Align2, Rect, Ui, UiBuilder, Vec2, pos2};
use egui_phosphor::regular as ph;
use rpg_model::PageIndex;

pub(super) fn draw_right_nav_controls(
    ui: &mut Ui,
    r: Rect,
    tab: Option<&DocumentTab>,
    info: &StatusInfo<'_>,
    page_jump_buf: &mut String,
) -> (f32, Option<Cmd>) {
    let t = info.palette;
    let locale = info.locale;
    let y = r.center().y;
    let mut right = r.right() - 10.0;
    let mut cmd = None;

    let focus_r = bounds(right - 26.0, y - 12.0, 26.0, 24.0);
    if tab.is_some() {
        if icon_button(
            ui,
            t,
            "status_focus",
            focus_r,
            ph::CORNERS_OUT,
            locale.pick("专注模式 (F8)", "Focus Mode (F8)"),
            false,
        ) {
            cmd = Some(Cmd::Pref(PrefCmd::ToggleFocusMode));
        }
    } else {
        disabled_icon_button(
            ui,
            t,
            "status_focus_dis",
            focus_r,
            ph::CORNERS_OUT,
            locale.pick("请先打开 PDF 文档", "Open a PDF document first"),
        );
    }
    right = focus_r.left() - 6.0;

    let Some(tab) = tab else {
        return (right, cmd);
    };

    let (next_right, zoom_cmd) = draw_zoom_controls(ui, right, y, tab, info);
    cmd = zoom_cmd.or(cmd);
    right = next_right;

    if r.width() >= 560.0 {
        let (next_right, view_cmd) = draw_view_and_rotation_controls(ui, right, y, tab, info);
        cmd = view_cmd.or(cmd);
        right = next_right;
    }

    divider_v(ui.painter(), right, y - 8.0, 16.0, t.border);
    right -= 8.0;

    let (limit_x, page_cmd) = draw_page_controls(ui, right, y, tab, info, page_jump_buf);
    (limit_x, page_cmd.or(cmd))
}

fn draw_view_and_rotation_controls(
    ui: &Ui,
    mut right: f32,
    y: f32,
    tab: &DocumentTab,
    info: &StatusInfo<'_>,
) -> (f32, Option<Cmd>) {
    let t = info.palette;
    let locale = info.locale;
    let mut cmd = None;
    divider_v(ui.painter(), right, y - 8.0, 16.0, t.border);
    right -= 8.0;

    let rotated = tab.layout.view_rotation != rpg_model::Rotation::Deg0;
    let rot_r = bounds(right - 26.0, y - 12.0, 26.0, 24.0);
    let rot_tip = if rotated {
        match locale {
            crate::i18n::Locale::ZhCn => format!(
                "阅读视图已旋转 {}°（点击继续顺时针旋转 90°）",
                tab.layout.view_rotation.degrees()
            ),
            crate::i18n::Locale::En => format!(
                "View rotated {}° (click to rotate 90° CW)",
                tab.layout.view_rotation.degrees()
            ),
        }
    } else {
        locale
            .pick("阅读视图顺时针旋转 90°", "Rotate View 90° CW")
            .to_owned()
    };
    if icon_button(
        ui,
        t,
        "status_rotate_view",
        rot_r,
        ph::ARROW_CLOCKWISE,
        &rot_tip,
        rotated,
    ) {
        cmd = Some(Cmd::Nav(NavCmd::RotateView(90)));
    }
    right = rot_r.left() - 4.0;

    let (sym, tip, active) = match tab.layout.view_mode {
        ViewMode::ContinuousSingle => (
            ph::SCROLL,
            locale.pick(
                "当前：连续单页（点击切换双页对开）",
                "View: Continuous Single (click for Facing)",
            ),
            false,
        ),
        ViewMode::ContinuousFacing => (
            ph::COLUMNS,
            locale.pick(
                "当前：双页对开（点击切换封面双页）",
                "View: Facing Spread (click for Cover Facing)",
            ),
            true,
        ),
        ViewMode::ContinuousFacingCover => (
            ph::BOOK_OPEN_TEXT,
            locale.pick(
                "当前：封面双页对开（点击切换单页视图）",
                "View: Cover Facing (click for Single Page)",
            ),
            true,
        ),
        ViewMode::SinglePage => (
            ph::FILE,
            locale.pick(
                "当前：单页视图（点击切换连续单页）",
                "View: Single Page (click for Continuous)",
            ),
            true,
        ),
    };
    let face_r = bounds(right - 26.0, y - 12.0, 26.0, 24.0);
    if icon_button(ui, t, "status_facing", face_r, sym, tip, active) {
        cmd = Some(Cmd::ToggleFacingMode);
    }
    (face_r.left() - 8.0, cmd)
}

fn draw_zoom_controls(
    ui: &Ui,
    right: f32,
    y: f32,
    tab: &DocumentTab,
    info: &StatusInfo<'_>,
) -> (f32, Option<Cmd>) {
    let t = info.palette;
    let locale = info.locale;
    let mut cmd = None;

    let zin_r = bounds(right - 24.0, y - 12.0, 24.0, 24.0);
    if icon_button(
        ui,
        t,
        "status_zoom_in",
        zin_r,
        ph::PLUS,
        locale.pick("放大 (Ctrl+=)", "Zoom In (Ctrl+=)"),
        false,
    ) {
        cmd = Some(Cmd::ZoomIn);
    }
    let zoom_txt = format!("{:.0}%", tab.layout.zoom * 100.0);
    let zw = (text_width(ui.painter(), &zoom_txt, mono(11.5)) + 20.0).max(52.0);
    let zoom_r = bounds(zin_r.left() - zw - 2.0, y - 12.0, zw, 24.0);
    let z_resp = hover(
        ui,
        "status_zoom_menu",
        zoom_r,
        locale.pick("选择缩放比例", "Zoom presets"),
    );
    if z_resp.hovered() {
        ui.painter().rect_filled(zoom_r, 5u8, t.hover);
    }
    ui.painter().text(
        pos2(zoom_r.center().x - 4.0, y),
        Align2::CENTER_CENTER,
        &zoom_txt,
        mono(11.5),
        t.text,
    );
    glyph(
        ui.painter(),
        pos2(zoom_r.right() - 7.0, y),
        ph::CARET_DOWN,
        9.5,
        t.muted,
    );
    if z_resp.clicked() {
        cmd = Some(Cmd::OpenMenu(OpenMenu {
            kind: MenuKind::Zoom,
            anchor: pos2(zoom_r.right(), zoom_r.top() - 4.0),
            align_right: true,
        }));
    }
    let zout_r = bounds(zoom_r.left() - 26.0, y - 12.0, 24.0, 24.0);
    if icon_button(
        ui,
        t,
        "status_zoom_out",
        zout_r,
        ph::MINUS,
        locale.pick("缩小 (Ctrl+-)", "Zoom Out (Ctrl+-)"),
        false,
    ) {
        cmd = Some(Cmd::ZoomOut);
    }
    (zout_r.left() - 8.0, cmd)
}

fn draw_page_controls(
    ui: &mut Ui,
    right: f32,
    y: f32,
    tab: &DocumentTab,
    info: &StatusInfo<'_>,
    page_jump_buf: &mut String,
) -> (f32, Option<Cmd>) {
    let t = info.palette;
    let locale = info.locale;
    let mut cmd = None;

    let next_r = bounds(right - 24.0, y - 12.0, 24.0, 24.0);
    if icon_button(
        ui,
        t,
        "status_next_page",
        next_r,
        ph::CARET_RIGHT,
        locale.pick("下一页", "Next Page"),
        false,
    ) {
        cmd = Some(Cmd::NextPage);
    }
    let total_txt = format!("/ {}", tab.doc.page_count());
    let total_w = text_width(ui.painter(), &total_txt, mono(11.5)) + 6.0;
    let total_x = next_r.left() - total_w - 2.0;
    ui.painter().text(
        pos2(total_x, y),
        Align2::LEFT_CENTER,
        &total_txt,
        mono(11.5),
        t.minor,
    );

    let input_r = bounds(total_x - 42.0, y - 11.0, 38.0, 22.0);
    let mut jump_target: Option<u32> = None;
    let overlay_active = crate::app::is_overlay_active(ui.ctx());
    let input_id = egui::Id::NULL.with(("rpg_status_page_jump", tab.doc.doc_id()));
    ui.scope_builder(UiBuilder::new().max_rect(input_r), |ui| {
        let resp = ui.add(
            egui::TextEdit::singleline(page_jump_buf)
                .id(input_id)
                .font(mono(11.5))
                .desired_width(36.0)
                .align(egui::Align2::CENTER_CENTER)
                .margin(Vec2::new(2.0, 1.0)),
        );
        if resp.gained_focus()
            && let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), input_id)
        {
            let range = egui::text::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(page_jump_buf.chars().count()),
            );
            state.cursor.set_char_range(Some(range));
            state.store(ui.ctx(), input_id);
        }
        if !overlay_active
            && resp.lost_focus()
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            *page_jump_buf = tab.current_page.to_number().to_string();
        } else if !overlay_active
            && resp.lost_focus()
            && ui.input(|i| i.key_pressed(egui::Key::Enter))
        {
            if let Ok(n) = page_jump_buf.trim().parse::<u32>()
                && n >= 1
            {
                jump_target = Some(n);
            } else {
                *page_jump_buf = tab.current_page.to_number().to_string();
            }
        } else if resp.lost_focus() {
            *page_jump_buf = tab.current_page.to_number().to_string();
        }
    });
    if let Some(n) = jump_target {
        cmd = Some(Cmd::GoToPage(PageIndex(n - 1), None));
    }

    let prev_r = bounds(input_r.left() - 28.0, y - 12.0, 24.0, 24.0);
    if icon_button(
        ui,
        t,
        "status_prev_page",
        prev_r,
        ph::CARET_LEFT,
        locale.pick("上一页", "Prev Page"),
        false,
    ) {
        cmd = Some(Cmd::PrevPage);
    }
    (prev_r.left() - 8.0, cmd)
}
