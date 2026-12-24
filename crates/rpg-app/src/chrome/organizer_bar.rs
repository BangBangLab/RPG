//! Contextual secondary toolbar controls for `WorkspaceMode::Organize`
//! extracted from [`super::context_bar`] to keep each chrome bar focused and concise.

use crate::commands::Cmd;
use crate::i18n::Locale;
use crate::tab::DocumentTab;
use eframe::egui::{self, Ui};
use egui_phosphor::regular as ph;

struct OrgBarCtx<'a> {
    tab: &'a DocumentTab,
    first_sel: usize,
    plan_len: usize,
    can_assemble: bool,
    struct_ok: bool,
    locked_tip: &'a str,
    locale: Locale,
}

pub(super) fn show_organize_controls(
    ui: &mut Ui,
    tab: &DocumentTab,
    locale: Locale,
    cmd: &mut Option<Cmd>,
) {
    super::context_bar::show_undo_redo(ui, tab, locale, cmd);
    ui.separator();

    let first_sel = tab.org_selected.iter().next().copied().unwrap_or(0);
    let plan_len = tab
        .overlay
        .page_plan()
        .map_or(tab.doc.page_count(), |p| p.len());
    let can_assemble = tab.doc.security_info().can_assemble();
    let struct_ok = can_assemble && !tab.doc.is_encrypted();
    let locked_tip = locale.pick(
        "受限或加密文档需先解锁后才能调整页面结构",
        "Unlock encrypted or restricted PDF to modify page structure",
    );
    let octx = OrgBarCtx {
        tab,
        first_sel,
        plan_len,
        can_assemble,
        struct_ok,
        locked_tip,
        locale,
    };

    show_organize_transform_buttons(ui, &octx, cmd);
    ui.separator();
    show_organize_insert_and_split_buttons(ui, &octx, cmd);
}

fn show_organize_transform_buttons(ui: &mut Ui, c: &OrgBarCtx<'_>, cmd: &mut Option<Cmd>) {
    let l = c.locale;
    let last_sel = c.tab.org_selected.iter().next_back().copied().unwrap_or(0);
    let multi = c.tab.org_selected.len() > 1;
    let move_left_cmd = if multi {
        Cmd::MoveSelectedOrgPages(c.first_sel.saturating_sub(1))
    } else {
        Cmd::MovePage(c.first_sel, c.first_sel.saturating_sub(1))
    };
    let move_right_cmd = if multi {
        Cmd::MoveSelectedOrgPages((last_sel + 1).min(c.plan_len.saturating_sub(1)))
    } else {
        Cmd::MovePage(c.first_sel, c.first_sel + 1)
    };
    let left_tip = if !c.struct_ok {
        c.locked_tip
    } else {
        l.pick("已是第一页", "Already first page")
    };
    let right_tip = if !c.struct_ok {
        c.locked_tip
    } else {
        l.pick("已是最后一页", "Already last page")
    };
    for (enabled, tip, dis_tip, sym, action) in [
        (
            c.can_assemble,
            l.pick("逆时针旋转选中页 90°", "Rotate selected 90° CCW"),
            c.locked_tip,
            ph::ARROW_COUNTER_CLOCKWISE,
            Cmd::RotateSelectedOrgPages(-90),
        ),
        (
            c.can_assemble,
            l.pick("顺时针旋转选中页 90°", "Rotate selected 90° CW"),
            c.locked_tip,
            ph::ARROW_CLOCKWISE,
            Cmd::RotateSelectedOrgPages(90),
        ),
        (
            c.struct_ok && c.first_sel > 0,
            l.pick("前移选中页", "Move selected earlier"),
            left_tip,
            ph::ARROW_LEFT,
            move_left_cmd,
        ),
        (
            c.struct_ok && last_sel + 1 < c.plan_len,
            l.pick("后移选中页", "Move selected later"),
            right_tip,
            ph::ARROW_RIGHT,
            move_right_cmd,
        ),
    ] {
        if ui
            .add_enabled(enabled, egui::Button::new(sym))
            .on_hover_text(tip)
            .on_disabled_hover_text(dis_tip)
            .clicked()
        {
            *cmd = Some(action);
        }
    }
    if ui
        .add_enabled(
            c.can_assemble && !c.tab.org_selected.is_empty(),
            egui::Button::new(format!("{} {}", ph::CROP, l.pick("裁剪", "Crop"))),
        )
        .on_disabled_hover_text(c.locked_tip)
        .clicked()
    {
        *cmd = Some(Cmd::OpenCropModal);
    }
}

fn show_organize_insert_and_split_buttons(ui: &mut Ui, c: &OrgBarCtx<'_>, cmd: &mut Option<Cmd>) {
    let l = c.locale;
    for (enabled, sym, zh, en, action) in [
        (
            c.struct_ok,
            ph::COPY,
            "复制",
            "Dup",
            Cmd::DuplicateSelectedOrgPages,
        ),
        (
            c.struct_ok,
            ph::FILE_PLUS,
            "插PDF",
            "PDF",
            Cmd::OpenExternalInsertModal(false),
        ),
        (
            c.struct_ok,
            ph::ARROWS_CLOCKWISE,
            "替换",
            "Replace",
            Cmd::OpenExternalInsertModal(true),
        ),
        (
            c.struct_ok,
            ph::IMAGE,
            "插图",
            "Image",
            Cmd::InsertImagePagesDialog,
        ),
        (
            c.struct_ok,
            ph::FILE,
            "空白",
            "Blank",
            Cmd::InsertBlankPage((c.first_sel + 1).min(c.plan_len)),
        ),
    ] {
        if ui
            .add_enabled(
                enabled,
                egui::Button::new(format!("{sym} {}", l.pick(zh, en))),
            )
            .on_disabled_hover_text(c.locked_tip)
            .clicked()
        {
            *cmd = Some(action);
        }
    }
    let del_tip = if !c.struct_ok {
        c.locked_tip
    } else {
        l.pick("至少保留一页", "Cannot delete the last page")
    };
    if ui
        .add_enabled(
            c.struct_ok && c.plan_len > 1,
            egui::Button::new(format!("{} {}", ph::TRASH, l.pick("删除", "Delete"))),
        )
        .on_disabled_hover_text(del_tip)
        .clicked()
    {
        *cmd = if c.tab.org_selected.len() > 1 {
            Some(Cmd::DeleteSelectedOrgPages)
        } else {
            Some(Cmd::DeletePage(c.first_sel))
        };
    }

    ui.separator();
    show_organize_multi_doc_buttons(ui, c, cmd);
}

fn show_organize_multi_doc_buttons(ui: &mut Ui, c: &OrgBarCtx<'_>, cmd: &mut Option<Cmd>) {
    let l = c.locale;
    if ui
        .button(format!(
            "{} {}",
            ph::SELECTION_INVERSE,
            l.pick("反选", "Invert")
        ))
        .on_hover_text(l.pick(
            "反选页面 (全选: Ctrl+A)",
            "Invert selection (Select All: Ctrl+A)",
        ))
        .clicked()
    {
        *cmd = Some(Cmd::InvertOrgSelection);
    }
    if ui
        .add_enabled(
            c.struct_ok && c.plan_len > 1,
            egui::Button::new(format!("{} {}", ph::SCISSORS, l.pick("拆分", "Split"))),
        )
        .on_disabled_hover_text(if !c.struct_ok {
            c.locked_tip
        } else {
            l.pick("至少需要 2 页才能拆分", "Need at least 2 pages to split")
        })
        .clicked()
    {
        *cmd = Some(Cmd::OpenSplitModal);
    }
    if ui
        .button(format!("{} {}", ph::FILES, l.pick("合并", "Merge")))
        .clicked()
    {
        *cmd = Some(Cmd::MergePdfDialog);
    }
    if ui
        .button(format!("{} {}", ph::EXPORT, l.pick("提取", "Extract")))
        .clicked()
    {
        *cmd = Some(Cmd::ExtractSelectedPages);
    }
}
