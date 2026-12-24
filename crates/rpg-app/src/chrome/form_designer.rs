//! AcroForm Fill / Prepare Form ribbon and right-hand Field Properties Inspector.
//!
//! Uses per-session draft buffers for Field Name (`/T`) and Dropdown Options so
//! users can freely clear text, press Enter, and type multi-word options before
//! committing cleanly on focus loss, and syncs radio group siblings atomically.

use crate::canvas::form_design_ui::sync_radio_group_options;
use crate::commands::{Cmd, FormDesignTool, FormMode};
use crate::i18n::Locale;
use crate::tab::DocumentTab;
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText, Stroke};
use egui_phosphor::regular as ph;
use rpg_edit::SetFormFieldCmd;
use rpg_model::{FormFieldId, FormFieldKind, FormWidget};

/// Contextual ribbon for `WorkspaceMode::Forms` with Fill <-> Prepare Form mode switch.
pub(crate) fn show_forms_mode_ribbon(
    ui: &mut egui::Ui,
    tab: &DocumentTab,
    form_mode: FormMode,
    design_tool: FormDesignTool,
    locale: Locale,
    cmd: &mut Option<Cmd>,
) {
    ui.spacing_mut().item_spacing.x = 5.0;
    if ui
        .add_enabled(
            tab.history.can_undo(),
            egui::Button::new(ph::ARROW_U_UP_LEFT),
        )
        .clicked()
    {
        *cmd = Some(Cmd::Undo);
    }
    if ui
        .add_enabled(
            tab.history.can_redo(),
            egui::Button::new(ph::ARROW_U_UP_RIGHT),
        )
        .clicked()
    {
        *cmd = Some(Cmd::Redo);
    }
    ui.separator();

    if ui
        .selectable_label(
            form_mode == FormMode::Fill,
            format!(
                "{} {}",
                ph::PENCIL_SIMPLE,
                locale.pick("填写表单", "Fill Form")
            ),
        )
        .clicked()
    {
        *cmd = Some(Cmd::SetFormMode(FormMode::Fill));
    }
    let can_design = tab.doc.security_info().can_annotate();
    let design_btn = ui
        .add_enabled(
            can_design,
            egui::Button::selectable(
                form_mode == FormMode::Design && can_design,
                format!("{} {}", ph::WRENCH, locale.pick("设计表单", "Prepare Form")),
            ),
        )
        .on_disabled_hover_text(locale.pick(
            "当前文档权限禁止新建或修改表单字段",
            "Document permissions disallow designing or modifying form fields",
        ));
    if design_btn.clicked() {
        *cmd = Some(Cmd::SetFormMode(FormMode::Design));
    }

    ui.separator();

    if form_mode == FormMode::Design && can_design {
        for (tool, icon, zh, en) in [
            (FormDesignTool::Select, ph::CURSOR, "选择", "Select"),
            (FormDesignTool::Text, ph::TEXTBOX, "文本框", "Text"),
            (
                FormDesignTool::Checkbox,
                ph::CHECK_SQUARE,
                "复选框",
                "Check",
            ),
            (FormDesignTool::Radio, ph::RADIO_BUTTON, "单选框", "Radio"),
            (
                FormDesignTool::Choice,
                ph::CARET_CIRCLE_DOWN,
                "下拉框",
                "Dropdown",
            ),
            (
                FormDesignTool::Signature,
                ph::SIGNATURE,
                "签名域",
                "Signature",
            ),
        ] {
            if ui
                .selectable_label(
                    design_tool == tool,
                    format!("{icon} {}", locale.pick(zh, en)),
                )
                .clicked()
            {
                *cmd = Some(Cmd::SetFormDesignTool(tool));
            }
        }
        if tab.selected_form_key.is_some()
            && ui
                .button(format!(
                    "{} {}",
                    ph::TRASH,
                    locale.pick("删除字段", "Delete")
                ))
                .clicked()
        {
            *cmd = Some(Cmd::DeleteSelectedFormField);
        }
    } else {
        let count = tab.overlay.form_widgets().count();
        ui.label(format!(
            "{} {count} {}",
            ph::CHECK_SQUARE_OFFSET,
            locale.pick("个交互式表单字段", "interactive form fields")
        ));
    }

    ui.separator();
    let dirty = tab.overlay.is_dirty();
    if ui
        .add_enabled(
            dirty,
            egui::Button::new(format!(
                "{} {}",
                ph::FLOPPY_DISK,
                locale.pick("保存", "Save")
            )),
        )
        .on_hover_text("Ctrl+S")
        .clicked()
    {
        *cmd = Some(Cmd::SaveDocument);
    }
}

/// Right-hand Field Properties Inspector displayed when `FormMode::Design` is active.
pub(crate) fn show_form_inspector(
    ui: &mut egui::Ui,
    tab: &mut DocumentTab,
    locale: Locale,
    palette: Palette,
) -> Option<Cmd> {
    let mut cmd = None;
    let can_design = tab.doc.security_info().can_annotate();

    egui::Panel::right("rpg_form_inspector")
        .resizable(true)
        .default_size(258.0)
        .size_range(220.0..=340.0)
        .frame(
            egui::Frame::new()
                .fill(palette.panel_bg)
                .inner_margin(egui::Margin::same(12))
                .stroke(Stroke::new(1.0, palette.border)),
        )
        .show(ui, |ui| {
            ui.strong(format!(
                "{} {}",
                ph::SLIDERS_HORIZONTAL,
                locale.pick("表单字段属性", "Field Properties")
            ));
            ui.separator();

            if !can_design {
                ui.colored_label(
                    Color32::from_rgb(198, 92, 16),
                    locale.pick(
                        "受保护文档权限禁止设计或修改表单字段。",
                        "Document permissions disallow modifying form fields.",
                    ),
                );
                return;
            }

            let Some(sel_key) = tab.selected_form_key else {
                ui.colored_label(
                    palette.text_muted,
                    locale.pick(
                        "在上方工具栏选择字段类型并点击页面放置，或选中任意已有字段调整名称、位置、大小与选项。",
                        "Pick a field tool above and click the page to place, or select any field to configure it.",
                    ),
                );
                ui.add_space(8.0);
                ui.label(format!(
                    "{}: {}",
                    locale.pick("文档总字段数", "Total fields"),
                    tab.overlay.form_widgets().count()
                ));
                return;
            };

            let Some(widget) = tab.overlay.form_widget(sel_key).cloned() else {
                return;
            };
            cmd = show_selected_field_controls(ui, tab, sel_key, widget, locale, palette);
        });
    cmd
}

fn show_selected_field_controls(
    ui: &mut egui::Ui,
    tab: &mut DocumentTab,
    sel_key: u64,
    mut widget: FormWidget,
    locale: Locale,
    palette: Palette,
) -> Option<Cmd> {
    let mut cmd = None;
    let mut changed = false;
    let mut sync_radio_groups: Vec<String> = Vec::new();
    let old_field_name = widget.field_id.0.clone();

    // Draft-buffered Field Name (/T) so users can clear & retype freely before committing.
    ui.label(RichText::new(locale.pick("字段名称 (/T)", "Field Name (/T)")).strong());
    let name_buf = match &mut tab.form_name_draft {
        Some((k, s)) if *k == sel_key => s,
        slot => &mut slot.insert((sel_key, widget.field_id.0.clone())).1,
    };
    let name_resp = ui.add(
        egui::TextEdit::singleline(name_buf)
            .id_salt(("rpg_fi_name", sel_key))
            .desired_width(f32::INFINITY),
    );
    if name_resp.lost_focus()
        || (name_resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
    {
        let trimmed = name_buf.trim().to_owned();
        if trimmed.is_empty() {
            *name_buf = widget.field_id.0.clone();
        } else if trimmed != widget.field_id.0 {
            widget.field_id = FormFieldId(trimmed.clone());
            changed = true;
            if matches!(widget.kind, FormFieldKind::Radio { .. }) {
                sync_radio_groups.push(old_field_name);
                sync_radio_groups.push(trimmed);
            }
        }
    }

    let is_radio = matches!(widget.kind, FormFieldKind::Radio { .. });
    if !is_radio {
        let dup = tab
            .overlay
            .form_widgets()
            .any(|w| w.session_key() != sel_key && w.field_id == widget.field_id);
        if dup {
            ui.colored_label(
                Color32::from_rgb(205, 110, 16),
                locale.pick("注意：与其他字段重名", "Warning: duplicate field name"),
            );
        }
    }

    ui.add_space(6.0);
    ui.label(locale.pick("提示标签 (/TU)", "Tooltip Label (/TU)"));
    if ui
        .add(
            egui::TextEdit::singleline(&mut widget.label)
                .id_salt(("rpg_fi_label", sel_key))
                .desired_width(f32::INFINITY),
        )
        .changed()
    {
        changed = true;
    }

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if ui
            .checkbox(&mut widget.required, locale.pick("必填", "Required"))
            .changed()
        {
            changed = true;
        }
        if ui
            .checkbox(&mut widget.read_only, locale.pick("只读", "Read-only"))
            .changed()
        {
            changed = true;
        }
    });

    ui.add_space(6.0);
    match &mut widget.kind {
        FormFieldKind::Text {
            value, multiline, ..
        } => {
            if ui
                .checkbox(multiline, locale.pick("多行文本", "Multiline"))
                .changed()
            {
                changed = true;
            }
            ui.label(locale.pick("默认值", "Default Value"));
            if ui
                .add(
                    egui::TextEdit::singleline(value)
                        .id_salt(("rpg_fi_val", sel_key))
                        .desired_width(f32::INFINITY),
                )
                .changed()
            {
                changed = true;
            }
        }
        FormFieldKind::Checkbox { checked, on_state } => {
            if ui
                .checkbox(checked, locale.pick("默认勾选", "Checked by default"))
                .changed()
            {
                changed = true;
            }
            ui.label(locale.pick("导出值", "Export Value"));
            if ui
                .add(
                    egui::TextEdit::singleline(on_state)
                        .id_salt(("rpg_fi_cb_on", sel_key))
                        .desired_width(f32::INFINITY),
                )
                .changed()
                && !on_state.trim().is_empty()
                && !on_state.eq_ignore_ascii_case("Off")
            {
                changed = true;
            }
        }
        FormFieldKind::Radio { option_value, .. } => {
            ui.label(locale.pick("本项导出值", "Radio Option Value"));
            let resp = ui.add(
                egui::TextEdit::singleline(option_value)
                    .id_salt(("rpg_fi_rad_opt", sel_key))
                    .desired_width(f32::INFINITY),
            );
            if resp.lost_focus()
                && !option_value.trim().is_empty()
                && !option_value.eq_ignore_ascii_case("Off")
            {
                changed = true;
                sync_radio_groups.push(widget.field_id.0.clone());
            }
            ui.colored_label(
                palette.text_muted,
                locale.pick(
                    "提示：将多个单选框设为相同「字段名称 (/T)」即可自动组成互斥单选组。",
                    "Tip: Share the same Field Name (/T) across radio buttons to form one group.",
                ),
            );
        }
        FormFieldKind::Choice {
            selected,
            options,
            editable,
        } => {
            if ui
                .checkbox(
                    editable,
                    locale.pick("允许自定义输入", "Allow custom entry"),
                )
                .changed()
            {
                changed = true;
            }
            ui.label(locale.pick("下拉选项（每行一项）", "Options (one per line)"));
            let opts_buf = match &mut tab.form_opts_draft {
                Some((k, s)) if *k == sel_key => s,
                slot => &mut slot.insert((sel_key, options.join("\n"))).1,
            };
            let opts_resp = ui.add(
                egui::TextEdit::multiline(opts_buf)
                    .id_salt(("rpg_fi_opts", sel_key))
                    .desired_rows(4)
                    .desired_width(f32::INFINITY),
            );
            if opts_resp.lost_focus() {
                let parsed: Vec<String> = opts_buf
                    .lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect();
                if parsed != *options {
                    *options = parsed;
                    if let Some(sel) = selected.as_ref()
                        && !options.contains(sel)
                    {
                        *selected = options.first().cloned();
                    }
                    changed = true;
                }
            }
        }
        FormFieldKind::SignaturePlaceholder { signed } => {
            ui.colored_label(
                if *signed {
                    Color32::from_rgb(22, 163, 74)
                } else {
                    palette.accent
                },
                if *signed {
                    locale.pick("此签名域已完成数字签名", "Signature field is signed")
                } else {
                    locale.pick(
                        "未签名的数字签名占位域（保存后可在「安全」模块签署）",
                        "Unsigned signature placeholder (sign in Security studio after saving)",
                    )
                },
            );
        }
    }

    ui.add_space(8.0);
    ui.colored_label(
        palette.text_muted,
        format!(
            "P.{} · X:{:.0} Y:{:.0} {:.0}×{:.0} pt",
            widget.page.to_number(),
            widget.rect.x0,
            widget.rect.y0,
            widget.rect.width(),
            widget.rect.height()
        ),
    );
    ui.add_space(6.0);
    if ui
        .button(format!(
            "{} {}",
            ph::TRASH,
            locale.pick("删除此字段", "Delete Field")
        ))
        .clicked()
    {
        cmd = Some(Cmd::DeleteSelectedFormField);
    }

    if changed {
        tab.history
            .execute(Box::new(SetFormFieldCmd::new(widget)), &mut tab.overlay);
        for grp in sync_radio_groups {
            sync_radio_group_options(tab, &grp);
        }
    }
    cmd
}
