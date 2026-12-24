//! Non-blocking Edit-mode restricted-document guard banner & contextual ribbon.

use crate::commands::{Cmd, EditTool, NavCmd, WorkspaceMode};
use crate::i18n::Locale;
use crate::tab::{DocumentTab, SelectedEditObject};
use crate::theme::{
    Palette, bold, bounds, darken_opaque, divider_h, font, glyph, hover, short, stroke, text_width,
};
use eframe::egui::{self, Align2, Color32, Rect, Ui, pos2};
use egui_phosphor::regular as ph;

pub(crate) const EDIT_GUARD_BANNER_HEIGHT: f32 = 36.0;

/// Returns `true` when Edit mode should display a non-blocking guard banner
/// (encrypted, permission-restricted, or digitally signed PDF).
#[must_use]
pub(crate) fn should_show_edit_guard_banner(tab: &DocumentTab, mode: WorkspaceMode) -> bool {
    if mode != WorkspaceMode::Edit {
        return false;
    }
    let encrypted = tab.doc.is_encrypted();
    let disallow_mod = !tab.doc.security_info().can_modify();
    let signed = tab.doc.has_signatures() || tab.signatures.as_ref().is_some_and(|s| !s.is_empty());
    encrypted || disallow_mod || signed
}

/// Non-blocking top banner guiding users on encrypted, read-only, or signed documents in Edit mode.
pub(crate) fn show_edit_guard_banner(
    ui: &Ui,
    r: Rect,
    tab: &DocumentTab,
    locale: Locale,
    t: Palette,
) -> Option<Cmd> {
    let encrypted = tab.doc.is_encrypted();
    let disallow_mod = !tab.doc.security_info().can_modify();
    let p = ui.painter();
    p.rect_filled(r, 0u8, t.warn_bg);
    divider_h(p, r, r.bottom() - 0.5, t.border);

    let mid = r.center().y;
    glyph(
        p,
        pos2(r.left() + 20.0, mid),
        if encrypted || disallow_mod {
            ph::LOCK_SIMPLE
        } else {
            ph::SEAL_WARNING
        },
        15.5,
        t.warn,
    );

    let (cmd, btn_left) = draw_guard_action_btn(ui, r, mid, encrypted, disallow_mod, locale, t);
    let msg = if encrypted {
        locale.pick(
            "加密 PDF 当前处于只读保护，请先解密后再进行原位内容编辑。",
            "Encrypted PDF is read-only for content editing. Decrypt first to unlock.",
        )
    } else if disallow_mod {
        locale.pick(
            "文档权限限制内容修改，请前往安全面板使用所有者密码解锁权限。",
            "Document permissions restrict content editing. Unlock with the owner password in Security.",
        )
    } else {
        locale.pick(
            "此文档包含数字签名：编辑并保存时将自动另存为新副本，以保护原签章完整。",
            "Document is digitally signed: saving content edits creates a new copy to keep the original signature intact.",
        )
    };
    short(
        p,
        pos2(r.left() + 34.0, mid),
        msg,
        font(12.5),
        t.warn,
        (btn_left - r.left() - 40.0).max(40.0),
    );
    cmd
}

fn draw_guard_action_btn(
    ui: &Ui,
    r: Rect,
    mid: f32,
    encrypted: bool,
    disallow_mod: bool,
    locale: Locale,
    t: Palette,
) -> (Option<Cmd>, f32) {
    let p = ui.painter();
    let right_edge = r.right() - 12.0;
    if encrypted || disallow_mod {
        let txt = if encrypted {
            locale.pick("解密并解锁编辑", "Decrypt to Edit")
        } else {
            locale.pick("前往解锁权限", "Unlock Permissions")
        };
        let w = text_width(p, txt, bold(12.0)) + 18.0;
        let btn_r = bounds(right_edge - w, mid - 12.0, w, 24.0);
        let resp = hover(ui, "edit_guard_decrypt", btn_r, txt);
        let bg = if resp.hovered() {
            darken_opaque(t.button, 0.88)
        } else {
            t.button
        };
        p.rect_filled(btn_r, 6u8, bg);
        p.text(
            btn_r.center(),
            Align2::CENTER_CENTER,
            txt,
            bold(12.0),
            Color32::WHITE,
        );
        let cmd = resp
            .clicked()
            .then_some(Cmd::SetWorkspaceMode(WorkspaceMode::Security));
        (cmd, btn_r.left() - 8.0)
    } else {
        let txt = locale.pick("另存副本…", "Save Copy…");
        let w = text_width(p, txt, bold(12.0)) + 16.0;
        let btn_r = bounds(right_edge - w, mid - 12.0, w, 24.0);
        let resp = hover(ui, "edit_guard_copy", btn_r, txt);
        p.rect_filled(btn_r, 6u8, if resp.hovered() { t.hover } else { t.panel });
        stroke(p, btn_r, 6, t.control_border);
        p.text(
            btn_r.center(),
            Align2::CENTER_CENTER,
            txt,
            bold(12.0),
            t.text,
        );
        let cmd = resp.clicked().then_some(Cmd::Nav(NavCmd::SaveDocumentAs));
        (cmd, btn_r.left() - 8.0)
    }
}

/// Single-row contextual ribbon displayed when `WorkspaceMode::Edit` is active.
pub(crate) fn show_edit_ribbon(
    ui: &mut Ui,
    tab: &DocumentTab,
    edit_tool: EditTool,
    locale: Locale,
    cmd: &mut Option<Cmd>,
) {
    if ui
        .add_enabled(
            tab.history.can_undo(),
            egui::Button::new(ph::ARROW_U_UP_LEFT),
        )
        .on_hover_text(locale.pick("撤销 (Ctrl+Z)", "Undo (Ctrl+Z)"))
        .on_disabled_hover_text(locale.pick("暂无可撤销操作", "Nothing to undo"))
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
        .on_disabled_hover_text(locale.pick("暂无可重做操作", "Nothing to redo"))
        .clicked()
    {
        *cmd = Some(Cmd::Redo);
    }
    ui.separator();

    let editable = !tab.doc.is_encrypted() && tab.doc.security_info().can_modify();
    let readonly_reason = if tab.doc.is_encrypted() {
        locale.pick(
            "加密文档需先解密后再编辑内容",
            "Decrypt this PDF before editing content",
        )
    } else {
        locale.pick(
            "当前文档权限禁止修改内容",
            "Document permissions restrict content editing",
        )
    };
    if ui
        .selectable_label(
            edit_tool == EditTool::Select,
            format!(
                "{} {}",
                ph::CURSOR,
                locale.pick("选择与编辑", "Edit Object")
            ),
        )
        .on_hover_text(locale.pick(
            "单击选中、拖动位置/缩放；再次点击或双击直接落入富文本光标",
            "Click to select/move/resize; click again or double-click to edit rich text inline",
        ))
        .clicked()
    {
        *cmd = Some(Cmd::SetEditTool(EditTool::Select));
    }
    if ui
        .add_enabled(
            editable,
            egui::Button::selectable(
                edit_tool == EditTool::AddText,
                format!("{} {}", ph::TEXT_T, locale.pick("添加文字", "Add Text")),
            ),
        )
        .on_hover_text(locale.pick("点击页面空白处插入新文本框", "Click page to add a text box"))
        .on_disabled_hover_text(readonly_reason)
        .clicked()
    {
        *cmd = Some(Cmd::SetEditTool(EditTool::AddText));
    }
    if ui
        .add_enabled(
            editable,
            egui::Button::new(format!(
                "{} {}",
                ph::IMAGE,
                locale.pick("添加图片…", "Add Image…")
            )),
        )
        .on_hover_text(locale.pick("向当前页插入本地图片", "Insert image onto current page"))
        .on_disabled_hover_text(readonly_reason)
        .clicked()
    {
        *cmd = Some(Cmd::InsertEditImageDialog);
    }
    show_edit_ribbon_tail(ui, tab, editable, readonly_reason, locale, cmd);
}

fn show_edit_ribbon_tail(
    ui: &mut Ui,
    tab: &DocumentTab,
    editable: bool,
    readonly_reason: &str,
    locale: Locale,
    cmd: &mut Option<Cmd>,
) {
    if matches!(tab.selected_edit, Some(SelectedEditObject::Image(_)))
        && ui
            .add_enabled(
                editable,
                egui::Button::new(format!(
                    "{} {}",
                    ph::ARROWS_CLOCKWISE,
                    locale.pick("替换图片…", "Replace Image…")
                )),
            )
            .on_hover_text(locale.pick("用新图片替换选中图像", "Replace selected image"))
            .on_disabled_hover_text(readonly_reason)
            .clicked()
    {
        *cmd = Some(Cmd::ReplaceSelectedEditImageDialog);
    }
    if tab.selected_edit.is_some()
        && ui
            .add_enabled(
                editable,
                egui::Button::new(format!(
                    "{} {}",
                    ph::TRASH,
                    locale.pick("删除对象", "Delete")
                )),
            )
            .on_hover_text(locale.pick("删除选中的文字块或图像", "Delete selected object"))
            .on_disabled_hover_text(readonly_reason)
            .clicked()
    {
        *cmd = Some(Cmd::DeleteSelectedEditObject);
    }
    ui.separator();
    if ui
        .add_enabled(
            tab.overlay.is_dirty(),
            egui::Button::new(format!(
                "{} {}",
                ph::FLOPPY_DISK,
                locale.pick("保存", "Save")
            )),
        )
        .on_hover_text(locale.pick("保存全部编辑改动 (Ctrl+S)", "Save all edits (Ctrl+S)"))
        .on_disabled_hover_text(locale.pick("当前没有未保存的改动", "No unsaved changes"))
        .clicked()
    {
        *cmd = Some(Cmd::SaveDocument);
    }
}
