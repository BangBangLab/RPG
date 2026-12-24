//! Kind-specific AcroForm field editors (Text, Checkbox, Radio, Choice, Signature)
//! with draft-buffered export values, Esc revert, duplicate-radio validation, and option lists.

use crate::app::{is_ime_busy, is_overlay_active};
use crate::canvas::form_atomic::radio_option_conflicts;
use crate::i18n::Locale;
use crate::tab::DocumentTab;
use crate::theme::Palette;
use eframe::egui;
use rpg_model::{FormFieldKind, FormWidget};

pub(super) fn show_field_kind_controls(
    ui: &mut egui::Ui,
    tab: &mut DocumentTab,
    sel_key: u64,
    widget: &mut FormWidget,
    locale: Locale,
    palette: Palette,
) -> bool {
    let group_name = widget.field_id.0.clone();
    match &mut widget.kind {
        FormFieldKind::Text {
            value, multiline, ..
        } => show_text_kind_controls(ui, sel_key, value, multiline, locale),
        FormFieldKind::Checkbox { checked, on_state } => show_checkbox_kind_controls(
            ui,
            &mut tab.form_export_draft,
            sel_key,
            checked,
            on_state,
            locale,
        ),
        FormFieldKind::Radio { option_value, .. } => {
            show_radio_kind_controls(ui, tab, sel_key, &group_name, option_value, locale, palette)
        }
        FormFieldKind::Choice {
            selected,
            options,
            editable,
        } => show_choice_kind_controls(
            ui,
            &mut tab.form_opts_draft,
            sel_key,
            selected,
            options,
            editable,
            locale,
        ),
        FormFieldKind::SignaturePlaceholder { signed } => {
            show_signature_kind_info(ui, *signed, locale, palette);
            false
        }
    }
}

fn show_text_kind_controls(
    ui: &mut egui::Ui,
    sel_key: u64,
    value: &mut String,
    multiline: &mut bool,
    locale: Locale,
) -> bool {
    let mut changed = ui
        .checkbox(multiline, locale.pick("多行文本", "Multiline"))
        .changed();
    ui.label(locale.pick("默认值", "Default Value"));
    changed |= ui
        .add(
            egui::TextEdit::singleline(value)
                .id_salt(("rpg_fi_val", sel_key))
                .desired_width(f32::INFINITY),
        )
        .changed();
    changed
}

fn show_checkbox_kind_controls(
    ui: &mut egui::Ui,
    draft_slot: &mut Option<(u64, String)>,
    sel_key: u64,
    checked: &mut bool,
    on_state: &mut String,
    locale: Locale,
) -> bool {
    let mut changed = ui
        .checkbox(checked, locale.pick("默认勾选", "Checked by default"))
        .changed();
    ui.label(locale.pick("导出值", "Export Value"));
    changed |=
        edit_export_value_draft(ui, draft_slot, sel_key, "rpg_fi_cb_on", on_state, |_| false);
    changed
}

fn show_radio_kind_controls(
    ui: &mut egui::Ui,
    tab: &mut DocumentTab,
    sel_key: u64,
    group_name: &str,
    option_value: &mut String,
    locale: Locale,
    palette: Palette,
) -> bool {
    ui.label(locale.pick("本项导出值", "Radio Option Value"));
    let mut draft_slot = tab.form_export_draft.take();
    let changed = edit_export_value_draft(
        ui,
        &mut draft_slot,
        sel_key,
        "rpg_fi_rad_opt",
        option_value,
        |cand| radio_option_conflicts(tab, sel_key, group_name, cand),
    );
    tab.form_export_draft = draft_slot;
    ui.colored_label(
        palette.muted,
        locale.pick(
            "提示：同组单选框需使用唯一导出值（不可为空或 Off）。",
            "Tip: Radio buttons in one group require unique export values (non-empty, not Off).",
        ),
    );
    changed
}

fn show_choice_kind_controls(
    ui: &mut egui::Ui,
    draft_slot: &mut Option<(u64, String)>,
    sel_key: u64,
    selected: &mut Option<String>,
    options: &mut Vec<String>,
    editable: &mut bool,
    locale: Locale,
) -> bool {
    let mut changed = ui
        .checkbox(
            editable,
            locale.pick("允许自定义输入", "Allow custom entry"),
        )
        .changed();
    changed |= show_choice_options_editor(ui, draft_slot, sel_key, selected, options, locale);
    changed
}

fn show_signature_kind_info(ui: &mut egui::Ui, signed: bool, locale: Locale, palette: Palette) {
    let color = if signed { palette.ok } else { palette.accent };
    ui.colored_label(
        color,
        if signed {
            locale.pick("此签名域已完成数字签名", "Signature field is signed")
        } else {
            locale.pick(
                "未签名的数字签名占位域（保存后可在「安全」工作台签署）",
                "Unsigned signature placeholder (sign in Security Studio after saving)",
            )
        },
    );
}

fn edit_export_value_draft(
    ui: &mut egui::Ui,
    draft_slot: &mut Option<(u64, String)>,
    sel_key: u64,
    id_tag: &str,
    target: &mut String,
    conflicts: impl Fn(&str) -> bool,
) -> bool {
    let draft = match draft_slot {
        Some((k, s)) if *k == sel_key => s,
        slot => &mut slot.insert((sel_key, target.clone())).1,
    };
    let overlay_active = is_overlay_active(ui.ctx());
    let ime_busy = is_ime_busy(ui.ctx());
    let enter = !ime_busy && ui.input(|i| i.key_pressed(egui::Key::Enter));
    let resp = ui.add(
        egui::TextEdit::singleline(draft)
            .id_salt((id_tag, sel_key))
            .desired_width(f32::INFINITY),
    );
    if !overlay_active
        && !ime_busy
        && resp.lost_focus()
        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        *draft = target.clone();
        return false;
    }
    if resp.lost_focus() || (!overlay_active && resp.has_focus() && enter) {
        let trimmed = draft.trim().to_owned();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("Off") || conflicts(&trimmed) {
            *draft = target.clone();
        } else {
            *draft = trimmed.clone();
            if trimmed != *target {
                *target = trimmed;
                return true;
            }
        }
    }
    false
}

fn show_choice_options_editor(
    ui: &mut egui::Ui,
    draft_slot: &mut Option<(u64, String)>,
    sel_key: u64,
    selected: &mut Option<String>,
    options: &mut Vec<String>,
    locale: Locale,
) -> bool {
    ui.label(locale.pick("下拉选项（每行一项）", "Options (one per line)"));
    let opts_buf = match draft_slot {
        Some((k, s)) if *k == sel_key => s,
        slot => &mut slot.insert((sel_key, options.join("\n"))).1,
    };
    let overlay_active = is_overlay_active(ui.ctx());
    let ime_busy = is_ime_busy(ui.ctx());
    let opts_resp = ui.add(
        egui::TextEdit::multiline(opts_buf)
            .id_salt(("rpg_fi_opts", sel_key))
            .desired_rows(4)
            .desired_width(f32::INFINITY),
    );
    if !overlay_active
        && !ime_busy
        && opts_resp.lost_focus()
        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        *opts_buf = options.join("\n");
        return false;
    }
    if opts_resp.lost_focus() {
        let parsed: Vec<String> = opts_buf
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        *opts_buf = parsed.join("\n");
        if parsed != *options {
            *options = parsed;
            if let Some(sel) = selected.as_ref()
                && !options.contains(sel)
            {
                *selected = options.first().cloned();
            }
            return true;
        }
    }
    false
}
