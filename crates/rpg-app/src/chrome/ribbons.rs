//! Contextual mode-specific single-row action ribbons (Read, Annotate, Organize, Forms).

use crate::canvas::layout::ViewMode;
use crate::chrome::toolbar::ToolbarState;
use crate::commands::{Cmd, PointerTool};
use crate::i18n::Locale;
use crate::tab::DocumentTab;
use eframe::egui::{self, Color32, RichText, Stroke, Vec2};
use egui_phosphor::regular as ph;
use rpg_model::{AnnotColor, PageIndex, StampKind};

pub(super) fn show_read_ribbon(
    ui: &mut egui::Ui,
    tab: &DocumentTab,
    state: &ToolbarState<'_>,
    page_jump_buf: &mut String,
    cmd: &mut Option<Cmd>,
) {
    let locale = state.locale;
    if ui.button(ph::CARET_LEFT).clicked() {
        *cmd = Some(Cmd::PrevPage);
    }
    let jump_resp = ui.add(
        egui::TextEdit::singleline(page_jump_buf)
            .desired_width(44.0)
            .align(egui::Align2::CENTER_CENTER),
    );
    if jump_resp.lost_focus()
        && ui.input(|i| i.key_pressed(egui::Key::Enter))
        && let Ok(n) = page_jump_buf.trim().parse::<u32>()
        && n >= 1
    {
        *cmd = Some(Cmd::GoToPage(PageIndex(n - 1), None));
    }
    ui.label(format!("/ {}", tab.doc.page_count()));
    if ui.button(ph::CARET_RIGHT).clicked() {
        *cmd = Some(Cmd::NextPage);
    }

    ui.separator();

    if ui.button(ph::MAGNIFYING_GLASS_MINUS).clicked() {
        *cmd = Some(Cmd::ZoomOut);
    }
    ui.label(format!("{:.0}%", tab.layout.zoom * 100.0));
    if ui.button(ph::MAGNIFYING_GLASS_PLUS).clicked() {
        *cmd = Some(Cmd::ZoomIn);
    }
    if ui.button(locale.pick("适宽", "Width")).clicked() {
        *cmd = Some(Cmd::FitWidth);
    }
    if ui.button(locale.pick("整页", "Page")).clicked() {
        *cmd = Some(Cmd::FitPage);
    }
    if ui
        .selectable_label(
            tab.layout.view_mode == ViewMode::ContinuousFacing,
            ph::BOOK_OPEN,
        )
        .on_hover_text(locale.pick("单页 / 双页对照", "Single / Facing"))
        .clicked()
    {
        *cmd = Some(Cmd::ToggleFacingMode);
    }

    ui.separator();

    if ui
        .selectable_label(state.tool == PointerTool::Select, ph::TEXT_T)
        .on_hover_text(locale.pick("文本选择 (V)", "Select (V)"))
        .clicked()
    {
        *cmd = Some(Cmd::SetTool(PointerTool::Select));
    }
    if ui
        .selectable_label(state.tool == PointerTool::Hand, ph::HAND)
        .on_hover_text(locale.pick("手型拖曳 (H)", "Hand (H)"))
        .clicked()
    {
        *cmd = Some(Cmd::SetTool(PointerTool::Hand));
    }
    if ui
        .selectable_label(
            tab.search.visible,
            format!("{} {}", ph::MAGNIFYING_GLASS, locale.pick("查找", "Find")),
        )
        .clicked()
    {
        *cmd = Some(Cmd::ToggleFind);
    }

    ui.separator();

    if ui
        .button(format!("{} {}", ph::SCAN, locale.pick("OCR 本页", "OCR")))
        .clicked()
    {
        *cmd = Some(Cmd::OcrCurrentPage);
    }
    if ui
        .selectable_label(state.auto_ocr, locale.pick("自动OCR", "Auto-OCR"))
        .clicked()
    {
        *cmd = Some(Cmd::ToggleAutoOcr);
    }
    if ui
        .selectable_label(state.show_ocr_overlay, locale.pick("检视框", "Boxes"))
        .clicked()
    {
        *cmd = Some(Cmd::ToggleOcrOverlay);
    }
    show_save_button(ui, tab, locale, cmd);
}

pub(super) fn show_annotate_ribbon(
    ui: &mut egui::Ui,
    tab: &DocumentTab,
    state: &ToolbarState<'_>,
    cmd: &mut Option<Cmd>,
) {
    let locale = state.locale;
    ui.spacing_mut().item_spacing.x = 4.0;
    ui.spacing_mut().button_padding = Vec2::new(5.0, 3.0);

    show_undo_redo(ui, tab, cmd);
    ui.separator();

    for (t, icon, zh, en, tip_zh, tip_en) in [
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
            "盖章（APPROVED/DRAFT 等）",
            "Place rubber stamp",
        ),
    ] {
        let label = format!("{icon} {}", locale.pick(zh, en));
        if ui
            .selectable_label(state.tool == t, label)
            .on_hover_text(locale.pick(tip_zh, tip_en))
            .clicked()
        {
            *cmd = Some(Cmd::SetTool(t));
        }
    }

    if state.tool == PointerTool::Stamp {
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

    ui.separator();

    for swatch in [
        AnnotColor::HIGHLIGHT_YELLOW,
        AnnotColor::GREEN,
        AnnotColor::BLUE,
        AnnotColor::PINK,
        AnnotColor::RED,
    ] {
        let is_cur = state.annot_color == swatch;
        let fill = Color32::from_rgb(swatch.r, swatch.g, swatch.b);
        let btn = egui::Button::new("")
            .fill(fill)
            .min_size(Vec2::splat(16.0))
            .stroke(Stroke::new(
                if is_cur { 2.0 } else { 1.0 },
                if is_cur {
                    Color32::BLACK
                } else {
                    Color32::GRAY
                },
            ));
        if ui.add(btn).clicked() {
            *cmd = Some(Cmd::SetAnnotColor(swatch));
        }
    }

    ui.separator();

    if ui
        .selectable_label(
            state.tool == PointerTool::Redact,
            RichText::new(format!(
                "{} {}",
                ph::PROHIBIT,
                locale.pick("密文", "Redact")
            ))
            .color(Color32::from_rgb(200, 40, 36)),
        )
        .on_hover_text(locale.pick(
            "框选待永久抹除的敏感区域",
            "Mark area for permanent redaction",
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
        .fill(Color32::from_rgb(198, 36, 36));
        if ui.add(btn).clicked() {
            *cmd = Some(Cmd::PromptApplyRedactions);
        }
    }

    ui.separator();
    show_save_button(ui, tab, locale, cmd);
}

pub(super) fn show_organize_ribbon(
    ui: &mut egui::Ui,
    tab: &DocumentTab,
    locale: Locale,
    cmd: &mut Option<Cmd>,
) {
    ui.spacing_mut().item_spacing.x = 4.0;
    ui.spacing_mut().button_padding = Vec2::new(5.0, 2.5);
    show_undo_redo(ui, tab, cmd);
    ui.separator();

    let first_sel = tab.org_selected.iter().next().copied().unwrap_or(0);
    let plan_len = tab
        .overlay
        .page_plan()
        .map_or(tab.doc.page_count(), |p| p.len());
    let can_assemble = tab.doc.security_info().can_assemble();
    let struct_ok = can_assemble && !tab.doc.is_encrypted();

    if ui
        .add_enabled(
            can_assemble,
            egui::Button::new(format!(
                "{} {}",
                ph::ARROW_COUNTER_CLOCKWISE,
                locale.pick("左旋", "CCW")
            )),
        )
        .on_hover_text(locale.pick(
            "将所有选中页逆时针旋转 90°",
            "Rotate selected pages 90° CCW",
        ))
        .clicked()
    {
        *cmd = Some(Cmd::RotateSelectedOrgPages(-90));
    }
    if ui
        .add_enabled(
            can_assemble,
            egui::Button::new(format!(
                "{} {}",
                ph::ARROW_CLOCKWISE,
                locale.pick("右旋", "CW")
            )),
        )
        .on_hover_text(locale.pick("将所有选中页顺时针旋转 90°", "Rotate selected pages 90° CW"))
        .clicked()
    {
        *cmd = Some(Cmd::RotateSelectedOrgPages(90));
    }
    if ui
        .add_enabled(
            struct_ok && first_sel > 0,
            egui::Button::new(format!(
                "{} {}",
                ph::ARROW_LEFT,
                locale.pick("前移", "Left")
            )),
        )
        .clicked()
    {
        *cmd = Some(Cmd::MovePage(first_sel, first_sel - 1));
    }
    if ui
        .add_enabled(
            struct_ok && first_sel + 1 < plan_len,
            egui::Button::new(format!(
                "{} {}",
                ph::ARROW_RIGHT,
                locale.pick("后移", "Right")
            )),
        )
        .clicked()
    {
        *cmd = Some(Cmd::MovePage(first_sel, first_sel + 1));
    }
    ui.separator();

    if ui
        .add_enabled(
            struct_ok,
            egui::Button::new(format!(
                "{} {}",
                ph::FILE_PLUS,
                locale.pick("插PDF", "Insert PDF")
            )),
        )
        .on_hover_text(locale.pick(
            "从外部 PDF 选取页码范围并插入到指定位置",
            "Insert selected page range from an external PDF at exact position",
        ))
        .clicked()
    {
        *cmd = Some(Cmd::OpenExternalInsertModal(false));
    }
    if ui
        .add_enabled(
            struct_ok,
            egui::Button::new(format!(
                "{} {}",
                ph::ARROWS_CLOCKWISE,
                locale.pick("替换页", "Replace")
            )),
        )
        .on_hover_text(locale.pick(
            "使用外部 PDF 页面原地替换当前选中页",
            "Replace selected pages in-place from an external PDF",
        ))
        .clicked()
    {
        *cmd = Some(Cmd::OpenExternalInsertModal(true));
    }
    if ui
        .add_enabled(
            struct_ok,
            egui::Button::new(format!("{} {}", ph::IMAGE, locale.pick("插图页", "Image"))),
        )
        .clicked()
    {
        *cmd = Some(Cmd::InsertImagePagesDialog);
    }
    if ui
        .add_enabled(
            struct_ok,
            egui::Button::new(format!("{} {}", ph::FILE, locale.pick("空白页", "Blank"))),
        )
        .clicked()
    {
        *cmd = Some(Cmd::InsertBlankPage((first_sel + 1).min(plan_len)));
    }
    if ui
        .add_enabled(
            struct_ok && plan_len > 1,
            egui::Button::new(format!("{} {}", ph::TRASH, locale.pick("删除", "Delete"))),
        )
        .clicked()
    {
        *cmd = if tab.org_selected.len() > 1 {
            Some(Cmd::DeleteSelectedOrgPages)
        } else {
            Some(Cmd::DeletePage(first_sel))
        };
    }

    ui.separator();

    if ui
        .button(format!("{} {}", ph::FILES, locale.pick("合并", "Merge")))
        .clicked()
    {
        *cmd = Some(Cmd::MergePdfDialog);
    }
    if ui
        .button(format!("{} {}", ph::EXPORT, locale.pick("提取", "Extract")))
        .clicked()
    {
        *cmd = Some(Cmd::ExtractSelectedPages);
    }

    ui.separator();
    show_save_button(ui, tab, locale, cmd);
}

fn show_undo_redo(ui: &mut egui::Ui, tab: &DocumentTab, cmd: &mut Option<Cmd>) {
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
}

fn show_save_button(ui: &mut egui::Ui, tab: &DocumentTab, locale: Locale, cmd: &mut Option<Cmd>) {
    let dirty = tab.overlay.is_dirty();
    let label = format!("{} {}", ph::FLOPPY_DISK, locale.pick("保存", "Save"));
    if ui
        .add_enabled(dirty, egui::Button::new(label))
        .on_hover_text("Ctrl+S")
        .clicked()
    {
        *cmd = Some(Cmd::SaveDocument);
    }
}
