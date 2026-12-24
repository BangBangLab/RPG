//! Minimalist 40px contextual secondary bar shown ONLY in `Edit`, `Annotate`,
//! `Organize`, and `Forms` modes (0px hidden in `Read` mode for distraction-free reading).

use crate::chrome::edit_guard::show_edit_ribbon;
use crate::chrome::form_designer::show_forms_mode_ribbon;
use crate::chrome::organizer_bar::show_organize_controls;
use crate::commands::{Cmd, EditTool, FormDesignTool, FormMode, PointerTool, WorkspaceMode};
use crate::i18n::Locale;
use crate::tab::DocumentTab;
use crate::theme::{Palette, annot_to_color32, divider_h};
use eframe::egui::{self, Color32, Rect, RichText, Stroke, Ui, UiBuilder, Vec2};
use egui_phosphor::regular as ph;
use rpg_model::{AnnotColor, StampKind};

/// Snapshot of contextual tool state for the 40px secondary bar.
pub(crate) struct ContextBarState<'a> {
    pub mode: WorkspaceMode,
    pub edit_tool: EditTool,
    pub form_mode: FormMode,
    pub form_design_tool: FormDesignTool,
    pub tool: PointerTool,
    pub annot_color: AnnotColor,
    pub stamp_kind: &'a StampKind,
    pub locale: Locale,
    pub palette: Palette,
}

/// Draw the 40px contextual bar strictly inside `r` with a clean 1px bottom divider.
pub(crate) fn show_context_bar(
    ui: &mut Ui,
    r: Rect,
    tab: &DocumentTab,
    state: &ContextBarState<'_>,
) -> Option<Cmd> {
    let t = state.palette;
    let p = ui.painter();
    p.rect_filled(r, 0u8, t.paper);
    divider_h(p, r, r.bottom() - 0.5, t.border);

    let mut cmd = None;
    let inner = r.shrink2(Vec2::new(12.0, 4.0));
    ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
        ui.set_clip_rect(inner);
        egui::ScrollArea::horizontal()
            .id_salt(("rpg_ctx_bar_scroll", state.mode))
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    ui.spacing_mut().button_padding = Vec2::new(7.0, 3.0);
                    match state.mode {
                        WorkspaceMode::Edit => {
                            show_edit_ribbon(ui, tab, state.edit_tool, state.locale, &mut cmd);
                        }
                        WorkspaceMode::Annotate => {
                            show_annotate_controls(ui, tab, state, &mut cmd);
                        }
                        WorkspaceMode::Organize => {
                            show_organize_controls(ui, tab, state.locale, &mut cmd);
                        }
                        WorkspaceMode::Forms => {
                            show_forms_mode_ribbon(
                                ui,
                                tab,
                                state.form_mode,
                                state.form_design_tool,
                                state.locale,
                                t,
                                &mut cmd,
                            );
                        }
                        _ => {}
                    }
                });
            });
    });
    cmd
}

pub(super) fn show_undo_redo(
    ui: &mut Ui,
    tab: &DocumentTab,
    locale: Locale,
    cmd: &mut Option<Cmd>,
) {
    if ui
        .add_enabled(
            tab.history.can_undo(),
            egui::Button::new(ph::ARROW_U_UP_LEFT),
        )
        .on_hover_text(locale.pick("撤销 (Ctrl+Z)", "Undo (Ctrl+Z)"))
        .on_disabled_hover_text(locale.pick("暂无可撤销的更改", "Nothing to undo"))
        .clicked()
    {
        *cmd = Some(Cmd::Undo);
    }
    if ui
        .add_enabled(
            tab.history.can_redo(),
            egui::Button::new(ph::ARROW_U_UP_RIGHT),
        )
        .on_hover_text(locale.pick("重做 (Ctrl+Y)", "Redo (Ctrl+Y)"))
        .on_disabled_hover_text(locale.pick("暂无可重做的更改", "Nothing to redo"))
        .clicked()
    {
        *cmd = Some(Cmd::Redo);
    }
}

fn show_annotate_controls(
    ui: &mut Ui,
    tab: &DocumentTab,
    state: &ContextBarState<'_>,
    cmd: &mut Option<Cmd>,
) {
    show_undo_redo(ui, tab, state.locale, cmd);
    ui.separator();
    let can_annotate = tab.doc.security_info().can_annotate();
    show_annotate_tool_buttons(ui, can_annotate, state, cmd);
    show_annotate_swatches_and_redact(ui, tab, state, cmd);
}

const ANNOT_TOOLS: &[(PointerTool, &str, &str, &str, &str, &str)] = &[
    (
        PointerTool::Select,
        ph::CURSOR,
        "选择",
        "Sel",
        "选择文本或批注",
        "Select text or annotations",
    ),
    (
        PointerTool::Highlight,
        ph::HIGHLIGHTER,
        "高亮",
        "Hi",
        "高亮标记",
        "Highlight markup",
    ),
    (
        PointerTool::Underline,
        ph::TEXT_UNDERLINE,
        "下划",
        "Un",
        "下划线标记",
        "Underline markup",
    ),
    (
        PointerTool::StrikeOut,
        ph::TEXT_STRIKETHROUGH,
        "删除",
        "St",
        "删除线标记",
        "Strikeout markup",
    ),
    (
        PointerTool::StickyNote,
        ph::NOTE,
        "便签",
        "Note",
        "添加便签批注",
        "Add sticky note",
    ),
    (
        PointerTool::FreeText,
        ph::TEXTBOX,
        "文本",
        "Text",
        "添加文本框",
        "Add free text box",
    ),
    (
        PointerTool::Ink,
        ph::PEN_NIB,
        "墨迹",
        "Ink",
        "自由手绘墨迹",
        "Freehand ink",
    ),
    (
        PointerTool::Rectangle,
        ph::RECTANGLE,
        "矩形",
        "Rect",
        "绘制矩形框",
        "Draw rectangle",
    ),
    (
        PointerTool::Ellipse,
        ph::CIRCLE,
        "椭圆",
        "Oval",
        "绘制椭圆框",
        "Draw ellipse",
    ),
    (
        PointerTool::Arrow,
        ph::ARROW_UP_RIGHT,
        "箭头",
        "Arr",
        "绘制指向箭头",
        "Draw arrow",
    ),
    (
        PointerTool::Stamp,
        ph::STAMP,
        "图章",
        "Stamp",
        "盖章",
        "Place rubber stamp",
    ),
];

fn show_annotate_tool_buttons(
    ui: &mut Ui,
    can_annotate: bool,
    state: &ContextBarState<'_>,
    cmd: &mut Option<Cmd>,
) {
    let locale = state.locale;
    let locked_tip = locale.pick(
        "当前文档权限禁止添加或修改批注",
        "Document permissions disallow adding or editing annotations",
    );
    for &(tool, sym, zh, en, tip_zh, tip_en) in ANNOT_TOOLS {
        let lbl = format!("{sym} {}", locale.pick(zh, en));
        let enabled = !tool.is_annot_tool() || can_annotate;
        if ui
            .add_enabled(enabled, egui::Button::selectable(state.tool == tool, lbl))
            .on_hover_text(locale.pick(tip_zh, tip_en))
            .on_disabled_hover_text(locked_tip)
            .clicked()
        {
            *cmd = Some(Cmd::SetTool(tool));
        }
    }

    if state.tool == PointerTool::Stamp && can_annotate {
        ui.separator();
        for kind in [
            StampKind::Approved,
            StampKind::Draft,
            StampKind::Confidential,
            StampKind::Reviewed,
        ] {
            if ui
                .selectable_label(state.stamp_kind == &kind, kind.label())
                .clicked()
            {
                *cmd = Some(Cmd::SetStampKind(kind));
            }
        }
    }
}

fn show_annotate_swatches_and_redact(
    ui: &mut Ui,
    tab: &DocumentTab,
    state: &ContextBarState<'_>,
    cmd: &mut Option<Cmd>,
) {
    let locale = state.locale;
    let t = state.palette;
    let sec = tab.doc.security_info();
    ui.separator();
    for swatch in [
        AnnotColor::HIGHLIGHT_YELLOW,
        AnnotColor::GREEN,
        AnnotColor::BLUE,
        AnnotColor::PINK,
        AnnotColor::RED,
        AnnotColor::BLACK,
    ] {
        let is_cur = state.annot_color.r == swatch.r
            && state.annot_color.g == swatch.g
            && state.annot_color.b == swatch.b;
        let (slot, sresp) = ui.allocate_exact_size(Vec2::splat(20.0), egui::Sense::click());
        let sresp = sresp.on_hover_cursor(egui::CursorIcon::PointingHand);
        let sr = Rect::from_center_size(slot.center(), Vec2::splat(15.0));
        let p = ui.painter();
        p.rect_filled(sr, 4u8, annot_to_color32(swatch));
        if is_cur {
            p.rect_stroke(
                sr.expand(1.0),
                5u8,
                Stroke::new(1.5, t.paper),
                egui::StrokeKind::Outside,
            );
            p.rect_stroke(
                sr.expand(2.5),
                6u8,
                Stroke::new(1.6, t.ink),
                egui::StrokeKind::Outside,
            );
        } else {
            p.rect_stroke(
                sr,
                4u8,
                Stroke::new(1.0, t.control_border),
                egui::StrokeKind::Inside,
            );
        }
        if sresp.clicked() {
            *cmd = Some(Cmd::SetAnnotColor(swatch));
        }
    }

    ui.separator();
    if ui
        .add_enabled(
            sec.can_modify(),
            egui::Button::selectable(
                state.tool == PointerTool::Redact,
                RichText::new(format!(
                    "{} {}",
                    ph::PROHIBIT,
                    locale.pick("密文", "Redact")
                ))
                .color(t.error),
            ),
        )
        .on_hover_text(locale.pick(
            "框选待永久抹除的敏感区域",
            "Mark area for permanent redaction",
        ))
        .on_disabled_hover_text(locale.pick(
            "当前文档权限禁止修改内容或脱敏",
            "Document permissions disallow modifying or redacting content",
        ))
        .clicked()
    {
        *cmd = Some(Cmd::SetTool(PointerTool::Redact));
    }

    let pending_redacts = tab.overlay.pending_redaction_count();
    if pending_redacts > 0 {
        let btn = egui::Button::new(
            RichText::new(format!(
                "{} {} ({pending_redacts})",
                ph::SHIELD_WARNING,
                locale.pick("应用脱敏", "Apply")
            ))
            .color(Color32::WHITE),
        )
        .fill(t.button)
        .corner_radius(6u8);
        if ui.add(btn).clicked() {
            *cmd = Some(Cmd::PromptApplyRedactions);
        }
    }
}
