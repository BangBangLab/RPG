//! Unified dimmed-backdrop modals for Preferences Settings and Keyboard Shortcuts Help.

use crate::commands::{Cmd, PrefCmd};
use crate::i18n::Locale;
use crate::theme::{
    AccentTheme, Palette, UiTheme, bold, dialog_button, font, mono, stroke, styled_modal,
    text_width,
};
use eframe::egui::{self, RichText, Sense, Ui, Vec2};
use rpg_render::RenderTheme;

/// Snapshot for the Preferences modal.
pub(crate) struct SettingsView {
    pub ui_theme: UiTheme,
    pub accent_theme: AccentTheme,
    pub render_theme: RenderTheme,
    pub locale: Locale,
    pub palette: Palette,
}

/// Show the dimmed-backdrop Preferences Settings modal.
pub(crate) fn show_settings_modal(
    ctx: &egui::Context,
    open: &mut bool,
    esc_close: bool,
    view: &SettingsView,
) -> Option<Cmd> {
    if !*open {
        return None;
    }
    if esc_close {
        *open = false;
        return None;
    }

    let t = view.palette;
    let l = view.locale;
    let mut cmd: Option<Cmd> = None;

    let resp = styled_modal("rpg_settings_modal", t).show(ctx, |ui| {
        ui.set_width(472.0_f32.min(ui.ctx().content_rect().width() - 48.0));
        ui.spacing_mut().item_spacing = Vec2::new(10.0, 12.0);
        ui.label(
            RichText::new(l.pick("偏好设置", "Preferences"))
                .font(bold(18.0))
                .color(t.ink),
        );
        if let Some(c) = show_appearance_and_accent_controls(ui, view) {
            cmd = Some(c);
        }
        if let Some(c) = show_paper_and_locale_controls(ui, view) {
            cmd = Some(c);
        }
        ui.add_space(6.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if dialog_button(ui, t, l.pick("完成", "Done"), true, true).clicked() {
                *open = false;
            }
        });
    });

    if resp.backdrop_response.clicked() {
        *open = false;
    }
    cmd
}

fn show_appearance_and_accent_controls(ui: &mut Ui, view: &SettingsView) -> Option<Cmd> {
    let t = view.palette;
    let l = view.locale;
    let is_zh = l == Locale::ZhCn;
    let mut cmd = None;

    ui.label(
        RichText::new(l.pick("界面外观", "Appearance"))
            .font(bold(13.0))
            .color(t.text),
    );
    ui.horizontal(|ui| {
        for (theme, zh, en) in [
            (UiTheme::Light, "浅色模式", "Light"),
            (UiTheme::Dark, "深色模式", "Dark"),
        ] {
            let active = view.ui_theme == theme;
            if ui.selectable_label(active, l.pick(zh, en)).clicked() && !active {
                cmd = Some(Cmd::ToggleUiTheme);
            }
        }
    });

    ui.label(
        RichText::new(l.pick("主题强调色", "Accent Color"))
            .font(bold(13.0))
            .color(t.text),
    );
    ui.horizontal_wrapped(|ui| {
        for accent in AccentTheme::ALL {
            let active = view.accent_theme == accent;
            let text_font = if active { bold(12.0) } else { font(12.0) };
            let text_str = accent.label(is_zh);
            let chip_w = (text_width(ui.painter(), text_str, text_font.clone()) + 38.0).max(88.0);
            let (rect, r) = ui.allocate_exact_size(Vec2::new(chip_w, 30.0), Sense::click());
            let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
            let p = ui.painter();
            let fill = if active {
                t.selected
            } else if r.hovered() {
                t.hover
            } else {
                t.code_bg
            };
            p.rect_filled(rect, 7u8, fill);
            stroke(p, rect, 7, if active { t.accent } else { t.border });
            p.circle_filled(
                egui::pos2(rect.left() + 14.0, rect.center().y),
                5.5,
                accent.swatch(t.dark),
            );
            p.text(
                egui::pos2(rect.left() + 26.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                text_str,
                text_font,
                if active { t.accent } else { t.text },
            );
            if r.clicked() && !active {
                cmd = Some(Cmd::Pref(PrefCmd::SetAccentTheme(accent)));
            }
        }
    });
    cmd
}

fn show_paper_and_locale_controls(ui: &mut Ui, view: &SettingsView) -> Option<Cmd> {
    let t = view.palette;
    let l = view.locale;
    let mut cmd = None;

    ui.label(
        RichText::new(l.pick("纸张阅读模式", "Paper Reading Mode"))
            .font(bold(13.0))
            .color(t.text),
    );
    ui.horizontal(|ui| {
        for (rt, zh, en) in [
            (RenderTheme::Normal, "纯净白纸", "White"),
            (RenderTheme::Sepia, "护眼羊皮纸", "Sepia"),
            (RenderTheme::DarkInvert, "夜间反色", "Dark Paper"),
        ] {
            let active = view.render_theme == rt;
            if ui.selectable_label(active, l.pick(zh, en)).clicked() && !active {
                cmd = Some(Cmd::Pref(PrefCmd::SetRenderTheme(rt)));
            }
        }
    });

    ui.label(
        RichText::new(l.pick("界面语言", "Language"))
            .font(bold(13.0))
            .color(t.text),
    );
    ui.horizontal(|ui| {
        if ui.selectable_label(l == Locale::ZhCn, "简体中文").clicked() && l != Locale::ZhCn {
            cmd = Some(Cmd::ToggleLocale);
        }
        if ui.selectable_label(l == Locale::En, "English").clicked() && l != Locale::En {
            cmd = Some(Cmd::ToggleLocale);
        }
    });
    cmd
}

/// Show the dimmed-backdrop Keyboard Shortcuts & Help modal.
pub(crate) fn show_help_modal(
    ctx: &egui::Context,
    open: &mut bool,
    esc_close: bool,
    locale: Locale,
    t: Palette,
) {
    if !*open {
        return;
    }
    if esc_close {
        *open = false;
        return;
    }

    let l = locale;
    let rows = [
        (l.pick("打开 PDF 文档", "Open PDF"), "Ctrl + O"),
        (l.pick("保存文档", "Save Document"), "Ctrl + S"),
        (l.pick("查找全文", "Find in Document"), "Ctrl + F"),
        (l.pick("命令面板", "Command Palette"), "Ctrl + Shift + P"),
        (l.pick("文档属性", "Document Properties"), "Ctrl + D"),
        (l.pick("偏好设置", "Preferences"), "Ctrl + ,"),
        (l.pick("专注阅读模式", "Focus Mode"), "F8 / Esc"),
        (l.pick("放大 / 缩小", "Zoom In / Out"), "Ctrl + = / -"),
        (
            l.pick("适合页宽 / 适合整页", "Fit Width / Fit Page"),
            "Ctrl + 1 / 0",
        ),
        (
            l.pick("上一页 / 下一页", "Previous / Next Page"),
            "PageUp / PageDown",
        ),
        (l.pick("文本选择 / 抓手工具", "Select / Hand Tool"), "V / H"),
        (l.pick("撤销 / 重做", "Undo / Redo"), "Ctrl + Z / Y"),
        (l.pick("删除选中对象", "Delete Selected"), "Delete"),
    ];

    let resp = styled_modal("rpg_help_modal", t).show(ctx, |ui| {
        ui.set_width(440.0_f32.min(ui.ctx().content_rect().width() - 48.0));
        ui.spacing_mut().item_spacing = Vec2::new(10.0, 10.0);
        ui.label(
            RichText::new(l.pick("键盘快捷键", "Keyboard Shortcuts"))
                .font(bold(18.0))
                .color(t.ink),
        );
        egui::ScrollArea::vertical()
            .max_height(340.0)
            .show(ui, |ui| {
                egui::Grid::new("rpg_help_shortcuts_grid")
                    .num_columns(2)
                    .spacing([28.0, 8.0])
                    .show(ui, |ui| {
                        for (desc, keys) in rows {
                            ui.label(RichText::new(desc).font(font(13.0)).color(t.text));
                            ui.label(RichText::new(keys).font(mono(12.5)).color(t.accent));
                            ui.end_row();
                        }
                    });
            });
        ui.add_space(4.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if dialog_button(ui, t, l.pick("关闭", "Close"), true, true).clicked() {
                *open = false;
            }
        });
    });

    if resp.backdrop_response.clicked() {
        *open = false;
    }
}
