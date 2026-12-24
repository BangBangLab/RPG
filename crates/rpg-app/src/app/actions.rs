//! Unified in-memory `Cmd` routing and workspace command handlers for [`RpgApp`].

use super::RpgApp;
use crate::canvas::layout::FitMode;
use crate::commands::{Cmd, PointerTool, SidebarTab, WorkspaceMode};
use crate::theme::next_render_theme;
use rpg_edit::{
    AddAnnotationCmd, DeleteAnnotationCmd, DeletePageCmd, InsertBlankPageCmd, MovePageCmd,
    RotatePageCmd,
};
use rpg_model::{AnnotColor, Annotation, AnnotationKind, PageIndex};

impl RpgApp {
    /// Execute one unified [`Cmd`].
    pub fn apply(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::OpenDialog => {
                if self.interactive
                    && let Some(path) = rfd::FileDialog::new()
                        .add_filter("PDF", &["pdf"])
                        .pick_file()
                {
                    self.open_path(path, "");
                }
            }
            Cmd::CloseTab(idx) => {
                if idx < self.tabs.len() {
                    self.tabs.remove(idx);
                    self.ocr_scheduler.clear_pending();
                    if self.active_tab >= self.tabs.len() {
                        self.active_tab = self.tabs.len().saturating_sub(1);
                    }
                }
            }
            Cmd::SetWorkspaceMode(mode) => self.switch_workspace_mode(mode),
            Cmd::PrevPage
            | Cmd::NextPage
            | Cmd::GoToPage(_, _)
            | Cmd::ZoomIn
            | Cmd::ZoomOut
            | Cmd::ZoomReset
            | Cmd::FitWidth
            | Cmd::FitPage
            | Cmd::ToggleFacingMode => self.apply_navigation(cmd),
            Cmd::ToggleSidebar => self.sidebar_open = !self.sidebar_open,
            Cmd::SetSidebarTab(t) => {
                self.sidebar_tab = t;
                self.sidebar_open = true;
            }
            Cmd::ToggleFind => {
                if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                    tab.search.visible = !tab.search.visible;
                    if tab.search.visible {
                        self.sidebar_tab = SidebarTab::Search;
                    }
                }
            }
            Cmd::FindNext => {
                if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                    tab.step_search_hit(1);
                    self.scheduler.set_generation(tab.viewport_generation);
                }
            }
            Cmd::FindPrev => {
                if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                    tab.step_search_hit(-1);
                    self.scheduler.set_generation(tab.viewport_generation);
                }
            }
            Cmd::SetTool(t) => {
                if matches!(self.mode, WorkspaceMode::Read | WorkspaceMode::Annotate) {
                    self.tool = t;
                }
            }
            Cmd::SetEditTool(_)
            | Cmd::InsertEditImageDialog
            | Cmd::ReplaceSelectedEditImageDialog
            | Cmd::DeleteSelectedEditObject
            | Cmd::SetFormMode(_)
            | Cmd::SetFormDesignTool(_)
            | Cmd::DeleteSelectedFormField
            | Cmd::DeleteSelectedOrgPages
            | Cmd::RotateSelectedOrgPages(_)
            | Cmd::DeleteSelectedContext
            | Cmd::EscapeContext
            | Cmd::OpenExternalInsertModal(_)
            | Cmd::PickExternalInsertPdf
            | Cmd::ConfirmExternalInsertPdf
            | Cmd::InsertImagePagesDialog => self.apply_m6_cmd(cmd),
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
            Cmd::RotatePage(_, _)
            | Cmd::MovePage(_, _)
            | Cmd::DeletePage(_)
            | Cmd::InsertBlankPage(_) => self.apply_organizer_cmd(cmd),
            Cmd::MergePdfDialog => self.merge_pdfs_dialog(),
            Cmd::ExtractSelectedPages => self.extract_selected_dialog(),
            Cmd::OcrCurrentPage => self.trigger_ocr_current_page(),
            Cmd::OcrWholeDocument => self.trigger_ocr_whole_document(),
            Cmd::ToggleAutoOcr => {
                self.auto_ocr = !self.auto_ocr;
                self.notify(if self.auto_ocr {
                    self.locale
                        .pick("已开启扫描页视口自动 OCR", "Viewport Auto-OCR enabled")
                } else {
                    self.locale
                        .pick("已关闭扫描页视口自动 OCR", "Viewport Auto-OCR disabled")
                });
            }
            Cmd::ToggleOcrOverlay => self.show_ocr_overlay = !self.show_ocr_overlay,
            Cmd::SaveDocument => self.save_document_dialog(false),
            Cmd::ConfirmSaveSignedRewrite => {
                self.confirm_signed_save = false;
                self.save_document_dialog(true);
            }
            Cmd::ExportActivePdf => self.export_active_pdf_dialog(),
            Cmd::CreatePdfFromDocuments => self.create_pdf_from_documents_dialog(),
            Cmd::CreatePdfFromImages => self.create_pdf_from_images_dialog(),
            Cmd::RunPdfAAudit => {
                self.mode = WorkspaceMode::Convert;
                self.convert_state.active_tab = crate::chrome::ConvertStudioTab::PdfA;
                self.run_pdfa_audit_active();
            }
            Cmd::ExportActivePdfA => self.export_active_pdfa_dialog(),
            Cmd::PickPdfAAttachment => self.pick_pdfa_attachment_dialog(),
            Cmd::DiffPickDocA => self.diff_pick_doc_dialog(true),
            Cmd::DiffPickDocB => self.diff_pick_doc_dialog(false),
            Cmd::DiffUseActiveAsA => self.diff_use_active_as_a(),
            Cmd::DiffRunCompare => self.diff_run_compare(),
            Cmd::DiffExportHtml => self.diff_export_report(false),
            Cmd::DiffExportPdf => self.diff_export_report(true),
            Cmd::BatchAddFiles => self.batch_add_files_dialog(),
            Cmd::BatchAddFolder => self.batch_add_folder_dialog(),
            Cmd::BatchPickOutputDir => self.batch_pick_out_dir_dialog(),
            Cmd::BatchLoadRecipe => self.batch_load_recipe_dialog(),
            Cmd::BatchSaveRecipe => self.batch_save_recipe_dialog(),
            Cmd::BatchRun => self.batch_start_run(),
            Cmd::BatchCancel => self.batch_cancel_run(),
            Cmd::BatchExportCsv => self.batch_export_report(true),
            Cmd::BatchExportJson => self.batch_export_report(false),
            Cmd::EncryptActivePdf => self.encrypt_active_pdf_dialog(),
            Cmd::DecryptActivePdf => self.decrypt_active_pdf_dialog(),
            Cmd::SignActivePdf => self.sign_active_pdf_dialog(),
            Cmd::VerifyActiveSignatures => {
                self.request_active_sig_verification(true);
                self.notify(
                    self.locale
                        .pick("正在重新验签...", "Re-verifying signatures..."),
                );
            }
            Cmd::GenerateSelfSignedCert => self.generate_self_signed_cert_dialog(),
            Cmd::ImportTrustCa => self.import_trust_ca_dialog(),
            Cmd::PickP12File => self.pick_p12_dialog(),
            Cmd::CancelActiveJob => {
                self.jobs.cancel();
                self.notify(self.locale.pick("正在取消后台任务...", "Cancelling job..."));
            }
            Cmd::Undo => {
                if let Some(tab) = self.tabs.get_mut(self.active_tab)
                    && let Some(label) = tab.history.undo(&mut tab.overlay)
                {
                    tab.reconcile_after_history();
                    self.notify(format!("{}: {label}", self.locale.pick("已撤销", "Undid")));
                }
            }
            Cmd::Redo => {
                if let Some(tab) = self.tabs.get_mut(self.active_tab)
                    && let Some(label) = tab.history.redo(&mut tab.overlay)
                {
                    tab.reconcile_after_history();
                    self.notify(format!("{}: {label}", self.locale.pick("已重做", "Redid")));
                }
            }
            Cmd::ToggleUiTheme => {
                self.ui_theme = self.ui_theme.toggled();
                self.ui_theme.apply(&self.ctx);
            }
            Cmd::CycleRenderTheme => {
                self.render_theme = next_render_theme(self.render_theme);
                if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                    let g = tab.bump_generation();
                    self.scheduler.set_generation(g);
                }
            }
            Cmd::ToggleLocale => self.locale = self.locale.toggled(),
            Cmd::TogglePalette => {
                if self.palette_modal.visible {
                    self.palette_modal.close();
                } else {
                    self.palette_modal.open();
                }
            }
            Cmd::ShowProperties => self.show_properties = !self.show_properties,
        }
    }

    fn apply_navigation(&mut self, cmd: Cmd) {
        if matches!(cmd, Cmd::GoToPage(_, _))
            && matches!(self.mode, WorkspaceMode::Organize | WorkspaceMode::Security)
        {
            self.mode = WorkspaceMode::Read;
        }
        let Some(tab) = self.tabs.get_mut(self.active_tab) else {
            return;
        };
        match cmd {
            Cmd::PrevPage => {
                let target = PageIndex(tab.current_page.0.saturating_sub(1));
                tab.jump_to(target, None);
            }
            Cmd::NextPage => {
                let max = tab.doc.page_count().saturating_sub(1) as u32;
                let target = PageIndex((tab.current_page.0 + 1).min(max));
                tab.jump_to(target, None);
            }
            Cmd::GoToPage(page, top_y) => tab.jump_to(page, top_y),
            Cmd::ZoomIn => tab.set_zoom(tab.layout.zoom * 1.2),
            Cmd::ZoomOut => tab.set_zoom(tab.layout.zoom / 1.2),
            Cmd::ZoomReset => tab.set_zoom(1.0),
            Cmd::FitWidth => tab.set_fit(FitMode::FitWidth),
            Cmd::FitPage => tab.set_fit(FitMode::FitPage),
            Cmd::ToggleFacingMode => tab.toggle_facing(),
            _ => return,
        }
        self.scheduler.set_generation(tab.viewport_generation);
    }

    fn apply_organizer_cmd(&mut self, cmd: Cmd) {
        let Some(tab) = self.tabs.get_mut(self.active_tab) else {
            return;
        };
        if !tab.doc.security_info().can_assemble() {
            self.notify(self.locale.pick(
                "受保护文档禁止重组或旋转页面",
                "Page assembly is restricted by PDF permissions",
            ));
            return;
        }
        let total = tab.doc.page_count();
        match cmd {
            Cmd::RotatePage(pos, delta) => {
                tab.history.execute(
                    Box::new(RotatePageCmd::new(pos, total, delta)),
                    &mut tab.overlay,
                );
            }
            Cmd::MovePage(from, to) => {
                tab.history.execute(
                    Box::new(MovePageCmd::new(from, to, total)),
                    &mut tab.overlay,
                );
                tab.org_selected.clear();
                tab.org_selected.insert(to);
            }
            Cmd::DeletePage(pos) => {
                tab.history
                    .execute(Box::new(DeletePageCmd::new(pos, total)), &mut tab.overlay);
                let remaining = tab
                    .overlay
                    .page_plan()
                    .map_or(total, |p| p.len())
                    .saturating_sub(1);
                tab.org_selected.clear();
                tab.org_selected.insert(pos.min(remaining));
            }
            Cmd::InsertBlankPage(pos) => {
                let (w, h) = tab
                    .doc
                    .page_metrics(tab.current_page)
                    .map_or((595.28, 841.89), |pm| (pm.width_pt, pm.height_pt));
                tab.history.execute(
                    Box::new(InsertBlankPageCmd::new(pos, total, w, h)),
                    &mut tab.overlay,
                );
                tab.org_selected.clear();
                tab.org_selected.insert(pos);
            }
            _ => {}
        }
    }

    fn switch_workspace_mode(&mut self, mode: WorkspaceMode) {
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            tab.clear_transient_interactions();
        }
        self.mode = mode;
        match mode {
            WorkspaceMode::Read | WorkspaceMode::Forms => {
                if self.tool.is_annot_tool() {
                    self.tool = PointerTool::Select;
                }
            }
            WorkspaceMode::Edit => {
                self.tool = PointerTool::Select;
                if let Some(tab) = self.tabs.get(self.active_tab) {
                    let cur_p = tab.current_page;
                    self.request_edit_page_inspection(cur_p);
                }
            }
            WorkspaceMode::Annotate => {
                if self.tool == PointerTool::Hand {
                    self.tool = PointerTool::Highlight;
                }
                if self.sidebar_open {
                    self.sidebar_tab = SidebarTab::Annotations;
                }
            }
            WorkspaceMode::Organize
            | WorkspaceMode::Convert
            | WorkspaceMode::Security
            | WorkspaceMode::Diff
            | WorkspaceMode::Batch => {
                if mode == WorkspaceMode::Security {
                    self.request_active_sig_verification(false);
                } else if mode == WorkspaceMode::Diff && self.diff_state.doc_a.is_none() {
                    self.diff_use_active_as_a();
                }
            }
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
        let Some(sel) = tab.selection.take() else {
            return;
        };
        if sel.result.rects.is_empty() {
            return;
        }
        let mut bbox = sel.result.rects[0];
        for r in &sel.result.rects[1..] {
            bbox = bbox.union(*r);
        }
        let id = tab.overlay.alloc_annot_id();
        let (kind, color) = match tool {
            PointerTool::Underline => (
                AnnotationKind::Underline {
                    quads: sel.result.rects,
                },
                self.annot_color,
            ),
            PointerTool::StrikeOut => (
                AnnotationKind::StrikeOut {
                    quads: sel.result.rects,
                },
                AnnotColor::RED,
            ),
            PointerTool::Redact => (
                AnnotationKind::Redaction {
                    overlay_text: Some("REDACTED".to_owned()),
                    fill_color: AnnotColor::BLACK,
                },
                AnnotColor::RED,
            ),
            _ => (
                AnnotationKind::Highlight {
                    quads: sel.result.rects,
                },
                self.annot_color,
            ),
        };
        let annot = Annotation {
            id,
            pdf_obj_num: None,
            page: sel.page,
            rect: bbox,
            kind,
            color,
            author: "RPG".to_owned(),
            contents: sel.result.text,
            modified: String::new(),
        };
        tab.history
            .execute(Box::new(AddAnnotationCmd::new(annot)), &mut tab.overlay);
        tab.selected_annot = Some(id);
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
            .map(|s| s.result.text.clone())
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
