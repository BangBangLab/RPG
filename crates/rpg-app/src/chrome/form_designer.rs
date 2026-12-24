//! AcroForm Fill / Prepare Form ribbon and right-hand Field Properties Inspector.
//!
//! Uses per-session draft buffers for Field Name (`/T`) and Dropdown Options so
//! users can freely clear text, press Enter, and type multi-word options before
//! committing cleanly on focus loss, and syncs radio group siblings atomically.

use crate::app::{is_ime_busy, is_overlay_active};
use crate::canvas::form_atomic::{radio_option_conflicts, update_form_widget_atomic};
use crate::chrome::form_designer_fields::show_field_kind_controls;
use crate::commands::{Cmd, FormDesignTool, FormMode, WorkspaceMode};
use crate::i18n::Locale;
use crate::tab::DocumentTab;
use crate::theme::Palette;
use eframe::egui::{self, RichText, Stroke, Vec2};
use egui_phosphor::regular as ph;
use rpg_model::{FormFieldId, FormFieldKind, FormWidget};

/// Contextual ribbon for `WorkspaceMode::Forms` with Fill <-> Prepare Form mode switch.
pub(crate) fn show_forms_mode_ribbon(
    ui: &mut egui::Ui,
    tab: &DocumentTab,
    form_mode: FormMode,
    design_tool: FormDesignTool,
    locale: Locale,
    palette: Palette,
    cmd: &mut Option<Cmd>,
) {
    super::context_bar::show_undo_redo(ui, tab, locale, cmd);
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
    let sec = tab.doc.security_info();
    let can_design = sec.can_annotate() && sec.can_modify();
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
        show_form_design_tools(ui, tab, design_tool, locale, palette, cmd);
    } else {
        let count = tab.overlay.form_widget_count();
        ui.label(format!(
            "{} {count} {}",
            ph::CHECK_SQUARE_OFFSET,
            locale.pick("个交互式表单字段", "interactive form fields")
        ));
    }
}

fn show_form_design_tools(
    ui: &mut egui::Ui,
    tab: &DocumentTab,
    design_tool: FormDesignTool,
    locale: Locale,
    palette: Palette,
    cmd: &mut Option<Cmd>,
) {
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
            .button(
                RichText::new(format!(
                    "{} {}",
                    ph::TRASH,
                    locale.pick("删除字段", "Delete")
                ))
                .color(palette.error),
            )
            .clicked()
    {
        *cmd = Some(Cmd::DeleteSelectedFormField);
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
    let sec = tab.doc.security_info();
    let can_design = sec.can_annotate() && sec.can_modify();

    egui::ScrollArea::vertical()
        .id_salt("rpg_form_inspector_scroll")
        .show(ui, |ui| {
            ui.strong(format!(
                "{} {}",
                ph::SLIDERS_HORIZONTAL,
                locale.pick("表单字段属性", "Field Properties")
            ));
            ui.separator();

            if !can_design {
                ui.colored_label(
                    palette.warn,
                    locale.pick(
                        "受保护文档权限禁止设计或修改表单字段。",
                        "Document permissions disallow modifying form fields.",
                    ),
                );
                return;
            }

            let Some(sel_key) = tab.selected_form_key else {
                ui.colored_label(
                    palette.muted,
                    locale.pick(
                        "在上方工具栏选择字段类型并点击或拖拽页面放置，或选中任意已有字段调整名称、位置、大小与选项。",
                        "Pick a field tool above and click or drag on the page to place, or select any field to configure it.",
                    ),
                );
                ui.add_space(8.0);
                ui.label(format!(
                    "{}: {}",
                    locale.pick("文档总字段数", "Total fields"),
                    tab.overlay.form_widget_count()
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
    let old_field_name = widget.field_id.0.clone();
    let mut changed = show_field_identity_controls(ui, tab, sel_key, &mut widget, locale, palette);

    ui.add_space(6.0);
    if show_field_kind_controls(ui, tab, sel_key, &mut widget, locale, palette) {
        changed = true;
    }

    ui.add_space(8.0);
    if show_geometry_controls(ui, tab, sel_key, &mut widget, locale, palette) {
        changed = true;
    }
    if matches!(
        widget.kind,
        FormFieldKind::SignaturePlaceholder { signed: false }
    ) {
        ui.add_space(8.0);
        let sig_btn = egui::Button::new(
            RichText::new(format!(
                "{} {}",
                ph::SEAL_CHECK,
                locale.pick("前往「安全」工作台签章", "Sign in Security Studio")
            ))
            .color(palette.ink),
        )
        .fill(palette.code_bg)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(6u8)
        .min_size(Vec2::new(ui.available_width(), 28.0));
        if ui.add(sig_btn).clicked() {
            cmd = Some(Cmd::SetWorkspaceMode(WorkspaceMode::Security));
        }
    }
    ui.add_space(6.0);
    let del_btn = egui::Button::new(
        RichText::new(format!(
            "{} {}",
            ph::TRASH,
            locale.pick("删除此字段", "Delete Field")
        ))
        .color(palette.error),
    )
    .fill(palette.error_bg)
    .stroke(Stroke::new(1.0, palette.error_border))
    .corner_radius(6u8)
    .min_size(Vec2::new(ui.available_width(), 28.0));
    if ui.add(del_btn).clicked() {
        cmd = Some(Cmd::DeleteSelectedFormField);
    }

    if changed {
        update_form_widget_atomic(tab, widget, &old_field_name);
    }
    cmd
}

fn show_geometry_controls(
    ui: &mut egui::Ui,
    tab: &DocumentTab,
    sel_key: u64,
    widget: &mut FormWidget,
    locale: Locale,
    palette: Palette,
) -> bool {
    let (pw, ph_pt) = tab
        .doc
        .page_metrics(widget.page)
        .map_or((595.0, 842.0), |m| (m.width_pt, m.height_pt));
    ui.colored_label(
        palette.muted,
        format!(
            "{} P.{} (pt)",
            locale.pick("位置与尺寸", "Geometry"),
            widget.page.to_number()
        ),
    );
    let (mut x, mut y) = (widget.rect.x0, widget.rect.y0);
    let (mut w, mut h) = (
        widget.rect.width().max(10.0),
        widget.rect.height().max(10.0),
    );
    let mut changed = false;
    ui.push_id(("rpg_fi_geom", sel_key), |ui| {
        ui.horizontal(|ui| {
            ui.label("X");
            changed |= ui
                .add(
                    egui::DragValue::new(&mut x)
                        .range(0.0..=(pw - w).max(0.0))
                        .speed(1.0)
                        .fixed_decimals(0),
                )
                .changed();
            ui.add_space(8.0);
            ui.label("Y");
            changed |= ui
                .add(
                    egui::DragValue::new(&mut y)
                        .range(0.0..=(ph_pt - h).max(0.0))
                        .speed(1.0)
                        .fixed_decimals(0),
                )
                .changed();
        });
        ui.horizontal(|ui| {
            ui.label("W");
            changed |= ui
                .add(
                    egui::DragValue::new(&mut w)
                        .range(10.0..=(pw - x).max(10.0))
                        .speed(1.0)
                        .fixed_decimals(0),
                )
                .changed();
            ui.add_space(8.0);
            ui.label("H");
            changed |= ui
                .add(
                    egui::DragValue::new(&mut h)
                        .range(10.0..=(ph_pt - y).max(10.0))
                        .speed(1.0)
                        .fixed_decimals(0),
                )
                .changed();
        });
    });
    if changed {
        let clamped_w = w.clamp(10.0, pw.max(10.0));
        let clamped_h = h.clamp(10.0, ph_pt.max(10.0));
        let nx0 = x.clamp(0.0, (pw - clamped_w).max(0.0));
        let ny0 = y.clamp(0.0, (ph_pt - clamped_h).max(0.0));
        widget.rect = rpg_model::PageRect::new(
            nx0,
            ny0,
            (nx0 + clamped_w).min(pw),
            (ny0 + clamped_h).min(ph_pt),
        );
    }
    changed
}

fn show_field_identity_controls(
    ui: &mut egui::Ui,
    tab: &mut DocumentTab,
    sel_key: u64,
    widget: &mut FormWidget,
    locale: Locale,
    palette: Palette,
) -> bool {
    let mut changed = false;

    ui.label(RichText::new(locale.pick("字段名称", "Field Name")).strong());
    let ime_busy = is_ime_busy(ui.ctx());
    let enter = !ime_busy && ui.input(|i| i.key_pressed(egui::Key::Enter));
    let mut name_buf = match &tab.form_name_draft {
        Some((k, s)) if *k == sel_key => s.clone(),
        _ => widget.field_id.0.clone(),
    };
    let overlay_active = is_overlay_active(ui.ctx());
    let name_resp = ui.add(
        egui::TextEdit::singleline(&mut name_buf)
            .id(egui::Id::NULL.with(("rpg_fi_name", sel_key)))
            .desired_width(f32::INFINITY),
    );
    if !overlay_active
        && !ime_busy
        && name_resp.lost_focus()
        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        name_buf.clone_from(&widget.field_id.0);
    } else if name_resp.lost_focus() || (!overlay_active && name_resp.has_focus() && enter) {
        let trimmed = name_buf.trim().to_owned();
        let radio_conflict = match &widget.kind {
            FormFieldKind::Radio { option_value, .. } if trimmed != widget.field_id.0 => {
                radio_option_conflicts(tab, sel_key, &trimmed, option_value)
            }
            _ => false,
        };
        if trimmed.is_empty() || radio_conflict {
            name_buf.clone_from(&widget.field_id.0);
        } else {
            name_buf.clone_from(&trimmed);
            if trimmed != widget.field_id.0 {
                widget.field_id = FormFieldId(trimmed);
                changed = true;
            }
        }
    }
    tab.form_name_draft = Some((sel_key, name_buf));

    if !matches!(widget.kind, FormFieldKind::Radio { .. }) {
        let dup = tab
            .overlay
            .form_widgets()
            .any(|w| w.session_key() != sel_key && w.field_id == widget.field_id);
        if dup {
            ui.colored_label(
                palette.warn,
                locale.pick("注意：与其他字段重名", "Warning: duplicate field name"),
            );
        }
    }

    ui.add_space(6.0);
    ui.label(locale.pick("提示标签", "Tooltip Label"));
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
        changed |= ui
            .checkbox(&mut widget.required, locale.pick("必填", "Required"))
            .changed();
        ui.add_space(10.0);
        changed |= ui
            .checkbox(&mut widget.read_only, locale.pick("只读", "Read-only"))
            .changed();
    });
    changed
}
