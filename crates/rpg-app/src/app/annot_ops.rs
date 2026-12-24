//! Annotation, single/cross-page text-selection copy/markup, and redaction handlers for [`RpgApp`].

use super::RpgApp;
use crate::commands::{Cmd, PointerTool, WorkspaceMode};
use rpg_edit::{AddAnnotationCmd, CompositeCmd, DeleteAnnotationCmd, EditCommand};
use rpg_model::{AnnotColor, Annotation, AnnotationKind};

impl RpgApp {
    pub(super) fn apply_annotation_cmd(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::SetTool(t) => {
                if matches!(self.mode, WorkspaceMode::Read | WorkspaceMode::Annotate) {
                    if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                        tab.draw_draft = crate::tab::DrawDraft::default();
                        tab.annot_drag = None;
                    }
                    self.tool = t;
                }
            }
            Cmd::SetAnnotColor(c) => self.annot_color = c,
            Cmd::SetStampKind(k) => self.stamp_kind = k,
            Cmd::CopySelection => self.copy_active_selection(),
            Cmd::MarkupSelection(tool) => self.markup_active_selection(tool),
            Cmd::DeleteAnnotation(id) => {
                if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                    if !tab.doc.security_info().can_annotate() {
                        self.notify(self.locale.pick(
                            "受保护文档禁止修改或删除批注",
                            "Modifying annotations is restricted by PDF permissions",
                        ));
                        return;
                    }
                    tab.history
                        .execute(Box::new(DeleteAnnotationCmd::new(id)), &mut tab.overlay);
                    if tab.selected_annot == Some(id) {
                        tab.selected_annot = None;
                    }
                }
            }
            Cmd::PromptApplyRedactions => {
                if let Some(tab) = self.tabs.get(self.active_tab)
                    && !tab.doc.security_info().can_modify()
                {
                    self.notify(self.locale.pick(
                        "受保护文档禁止修改内容或脱敏",
                        "Document modification/redaction is restricted by PDF permissions",
                    ));
                    return;
                }
                if self
                    .tabs
                    .get(self.active_tab)
                    .is_some_and(|t| t.overlay.pending_redaction_count() > 0)
                {
                    self.confirm_redact = true;
                } else {
                    self.notify(self.locale.pick(
                        "尚未标记任何密文脱敏区域",
                        "No pending redaction boxes marked",
                    ));
                }
            }
            Cmd::ConfirmApplyRedactions => {
                self.confirm_redact = false;
                self.apply_redactions_dialog();
            }
            _ => {}
        }
    }

    fn markup_active_selection(&mut self, tool: PointerTool) {
        let Some(tab) = self.tabs.get_mut(self.active_tab) else {
            return;
        };
        let allowed = if tool == PointerTool::Redact {
            tab.doc.security_info().can_modify()
        } else {
            tab.doc.security_info().can_annotate()
        };
        if !allowed {
            self.notify(self.locale.pick(
                "受保护文档禁止批注或修改内容",
                "Annotating or modifying is restricted by PDF permissions",
            ));
            return;
        }
        let can_copy = tab.doc.security_info().can_copy();
        let Some(sel) = tab.selection.take() else {
            return;
        };
        let mut cmds: Vec<Box<dyn EditCommand>> = Vec::new();
        let mut first_id = None;
        for (idx, (page, quads)) in sel.per_page_rects.into_iter().enumerate() {
            if quads.is_empty() {
                continue;
            }
            let mut bbox = quads[0];
            for r in &quads[1..] {
                bbox = bbox.union(*r);
            }
            let id = tab.overlay.alloc_annot_id();
            if first_id.is_none() {
                first_id = Some(id);
            }
            let copied_text = if can_copy && idx == 0 {
                sel.text.clone()
            } else {
                String::new()
            };
            let (kind, color, contents) =
                build_selection_markup(tool, quads, self.annot_color, copied_text);
            let annot = Annotation {
                id,
                pdf_obj_num: None,
                page,
                rect: bbox,
                kind,
                color,
                author: "RPG".to_owned(),
                contents,
                modified: String::new(),
            };
            cmds.push(Box::new(AddAnnotationCmd::new(annot)));
        }
        if cmds.len() == 1 {
            if let Some(single) = cmds.pop() {
                tab.history.execute(single, &mut tab.overlay);
            }
        } else if !cmds.is_empty() {
            tab.history.execute(
                Box::new(CompositeCmd::new("Markup selection", cmds)),
                &mut tab.overlay,
            );
        }
        tab.selected_annot = first_id;
    }

    fn copy_active_selection(&mut self) {
        if let Some(tab) = self.tabs.get(self.active_tab)
            && !tab.doc.security_info().can_copy()
        {
            self.notify(self.locale.pick(
                "受保护文档禁止复制文本内容",
                "Copying text is restricted by PDF permissions",
            ));
            return;
        }
        let text = self
            .tabs
            .get(self.active_tab)
            .and_then(|t| t.selection.as_ref())
            .map(|s| s.text.clone())
            .filter(|s| !s.is_empty());
        if let Some(text) = text {
            if self.interactive
                && let Ok(mut cb) = arboard::Clipboard::new()
            {
                let _ = cb.set_text(text.clone());
            }
            self.ctx.copy_text(text);
            self.notify(self.locale.pick("已复制所选文字", "Copied selected text"));
        }
    }
}

fn build_selection_markup(
    tool: PointerTool,
    quads: Vec<rpg_model::PageRect>,
    annot_color: AnnotColor,
    copied_text: String,
) -> (AnnotationKind, AnnotColor, String) {
    match tool {
        PointerTool::Underline => (
            AnnotationKind::Underline { quads },
            annot_color,
            copied_text,
        ),
        PointerTool::StrikeOut => (
            AnnotationKind::StrikeOut { quads },
            AnnotColor::RED,
            copied_text,
        ),
        // Never copy confidential text into `/Contents` of a pending redaction marker!
        PointerTool::Redact => (
            AnnotationKind::Redaction {
                overlay_text: Some("REDACTED".to_owned()),
                fill_color: AnnotColor::BLACK,
            },
            AnnotColor::RED,
            "Marked for Redaction".to_owned(),
        ),
        _ => (
            AnnotationKind::Highlight { quads },
            annot_color,
            copied_text,
        ),
    }
}
