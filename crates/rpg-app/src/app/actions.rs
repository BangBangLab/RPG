//! Unified in-memory `Cmd` routing and workspace command handlers for [`RpgApp`].

use super::RpgApp;
use crate::canvas::layout::FitMode;
use crate::commands::{Cmd, PointerTool, PrefCmd, SidebarTab, WorkspaceMode};
use crate::theme::next_render_theme;

impl RpgApp {
    /// Execute one unified [`Cmd`] (compiler-exhaustive: every variant is explicitly routed).
    pub fn apply(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::OpenDialog
            | Cmd::OpenRecent(_)
            | Cmd::SwitchTab(_)
            | Cmd::CloseTab(_)
            | Cmd::SetWorkspaceMode(_)
            | Cmd::PrevPage
            | Cmd::NextPage
            | Cmd::GoToPage(_, _)
            | Cmd::ZoomIn
            | Cmd::ZoomOut
            | Cmd::SetZoom(_)
            | Cmd::FitWidth
            | Cmd::FitPage
            | Cmd::ToggleFacingMode
            | Cmd::Nav(_)
            | Cmd::BlockedUri(_) => self.apply_nav_and_tabs_cmd(cmd),
            Cmd::ToggleSidebar
            | Cmd::SetSidebarTab(_)
            | Cmd::ToggleFind
            | Cmd::FindNext
            | Cmd::FindPrev
            | Cmd::ToggleUiTheme
            | Cmd::CycleRenderTheme
            | Cmd::ToggleLocale
            | Cmd::TogglePalette
            | Cmd::ShowProperties
            | Cmd::Pref(_)
            | Cmd::OpenMenu(_) => self.apply_ui_and_search_cmd(cmd),
            Cmd::SetEditTool(_)
            | Cmd::InsertEditImageDialog
            | Cmd::ReplaceSelectedEditImageDialog
            | Cmd::DeleteSelectedEditObject
            | Cmd::SetFormMode(_)
            | Cmd::SetFormDesignTool(_)
            | Cmd::DeleteSelectedFormField
            | Cmd::MoveSelectedOrgPages(_)
            | Cmd::DuplicateSelectedOrgPages
            | Cmd::InvertOrgSelection
            | Cmd::OpenSplitModal
            | Cmd::ConfirmSplitPdf
            | Cmd::OpenCropModal
            | Cmd::ConfirmCropOrgPages
            | Cmd::ResetSelectedOrgCrop
            | Cmd::DeleteSelectedOrgPages
            | Cmd::RotateSelectedOrgPages(_)
            | Cmd::DeleteSelectedContext
            | Cmd::EscapeContext
            | Cmd::OpenExternalInsertModal(_)
            | Cmd::PickExternalInsertPdf
            | Cmd::ConfirmExternalInsertPdf
            | Cmd::InsertImagePagesDialog => self.apply_m6_cmd(cmd),
            Cmd::SetTool(_)
            | Cmd::SetAnnotColor(_)
            | Cmd::SetStampKind(_)
            | Cmd::CopySelection
            | Cmd::MarkupSelection(_)
            | Cmd::DeleteAnnotation(_)
            | Cmd::PromptApplyRedactions
            | Cmd::ConfirmApplyRedactions => self.apply_annotation_cmd(cmd),
            other => self.apply_doc_or_studio_cmd(other),
        }
    }

    fn apply_doc_or_studio_cmd(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::RotatePage(_, _)
            | Cmd::MovePage(_, _)
            | Cmd::DeletePage(_)
            | Cmd::InsertBlankPage(_)
            | Cmd::MergePdfDialog
            | Cmd::ExtractSelectedPages
            | Cmd::OcrCurrentPage
            | Cmd::OcrWholeDocument
            | Cmd::PromoteOcrLayer
            | Cmd::ToggleAutoOcr
            | Cmd::ToggleOcrOverlay
            | Cmd::SaveDocument
            | Cmd::ConfirmSaveSignedRewrite
            | Cmd::ConfirmCloseSave
            | Cmd::ConfirmCloseDiscard
            | Cmd::CancelActiveJob
            | Cmd::Undo
            | Cmd::Redo => self.apply_doc_and_history_cmd(cmd),
            Cmd::QuickExport(_)
            | Cmd::ExportActivePdf
            | Cmd::CreatePdfFromDocuments
            | Cmd::CreatePdfFromImages
            | Cmd::RunPdfAAudit
            | Cmd::ExportActivePdfA
            | Cmd::OpenExportedPdfA
            | Cmd::PickPdfAAttachment
            | Cmd::DiffPickDocA
            | Cmd::DiffPickDocB
            | Cmd::DiffSwapDocs
            | Cmd::DiffUseActiveAsA
            | Cmd::DiffRunCompare
            | Cmd::DiffExportHtml
            | Cmd::DiffExportPdf
            | Cmd::Batch(_)
            | Cmd::EncryptActivePdf
            | Cmd::DecryptActivePdf
            | Cmd::SignActivePdf
            | Cmd::VerifyActiveSignatures
            | Cmd::GenerateSelfSignedCert
            | Cmd::ImportTrustCa
            | Cmd::PickP12File => self.apply_studio_cmd(cmd),
            _ => {}
        }
    }

    fn apply_nav_and_tabs_cmd(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::OpenDialog => self.open_pdf_dialog(),
            Cmd::OpenRecent(path) => {
                if !path.exists() {
                    if self.prefs.data.remove_recent(&path) {
                        self.prefs.mark_dirty();
                    }
                    self.notify(format!(
                        "{}: {}",
                        self.locale.pick(
                            "文件不存在，已从最近列表移除",
                            "File not found; removed from recent"
                        ),
                        path.display()
                    ));
                } else {
                    self.open_path(path, "");
                }
            }
            Cmd::SwitchTab(idx) => {
                if idx < self.tabs.len() && idx != self.active_tab {
                    self.activate_tab(idx);
                    self.request_active_sig_verification(false);
                }
            }
            Cmd::CloseTab(idx) => self.request_close_tab(idx),
            Cmd::SetWorkspaceMode(mode) => self.switch_workspace_mode(mode),
            Cmd::Nav(ncmd) => self.apply_nav_cmd(ncmd),
            Cmd::BlockedUri(url) => {
                let preview: String = url.chars().take(64).collect();
                self.notify(format!(
                    "{}: {preview}",
                    self.locale.pick(
                        "已阻止不安全的外部链接协议",
                        "Blocked unsafe external URI scheme"
                    )
                ));
            }
            other => self.apply_navigation(other),
        }
    }

    fn open_pdf_dialog(&mut self) {
        if self.interactive
            && let Some(paths) = rfd::FileDialog::new()
                .add_filter("PDF", &["pdf"])
                .pick_files()
        {
            for path in paths {
                self.open_path(path, "");
            }
        }
    }

    fn apply_ui_and_search_cmd(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::ToggleSidebar => {
                self.sidebar_open = !self.sidebar_open;
                self.sync_and_mark_prefs_dirty();
            }
            Cmd::SetSidebarTab(t) => {
                self.sidebar_tab = t;
                self.sidebar_open = true;
                self.sync_and_mark_prefs_dirty();
            }
            Cmd::ToggleFind => {
                if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                    tab.search.visible = !tab.search.visible;
                    if tab.search.visible {
                        tab.search.focus_requested = true;
                    }
                }
            }
            Cmd::FindNext => {
                if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                    tab.step_search_hit(1);
                    self.scheduler.advance_generation();
                }
            }
            Cmd::FindPrev => {
                if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                    tab.step_search_hit(-1);
                    self.scheduler.advance_generation();
                }
            }
            Cmd::ToggleUiTheme => {
                self.ui_theme = self.ui_theme.toggled();
                self.ui_theme
                    .apply_with_accent(self.accent_theme, &self.ctx);
                self.sync_and_mark_prefs_dirty();
            }
            Cmd::CycleRenderTheme => {
                self.render_theme = next_render_theme(self.render_theme);
                self.scheduler.advance_generation();
                self.sync_and_mark_prefs_dirty();
            }
            Cmd::ToggleLocale => {
                self.locale = self.locale.toggled();
                self.sync_and_mark_prefs_dirty();
            }
            Cmd::TogglePalette => {
                self.open_menu = None;
                if self.palette_modal.visible {
                    self.palette_modal.close();
                } else {
                    self.palette_modal.open();
                }
            }
            Cmd::ShowProperties => {
                self.open_menu = None;
                self.show_properties = !self.show_properties;
            }
            Cmd::Pref(pcmd) => self.apply_pref_cmd(pcmd),
            Cmd::OpenMenu(menu) => {
                if self.open_menu.as_ref().is_some_and(|m| m.kind == menu.kind) {
                    self.open_menu = None;
                } else {
                    self.open_menu = Some(menu);
                }
            }
            _ => {}
        }
    }

    fn apply_pref_cmd(&mut self, pcmd: PrefCmd) {
        match pcmd {
            PrefCmd::ToggleFocusMode => {
                if self.focus_mode || !self.tabs.is_empty() {
                    self.focus_mode = !self.focus_mode;
                }
            }
            PrefCmd::SetAccentTheme(accent) => {
                self.accent_theme = accent;
                self.ui_theme
                    .apply_with_accent(self.accent_theme, &self.ctx);
                self.sync_and_mark_prefs_dirty();
            }
            PrefCmd::SetRenderTheme(rt) => {
                self.render_theme = rt;
                self.scheduler.advance_generation();
                self.sync_and_mark_prefs_dirty();
            }
            PrefCmd::ToggleSettings => {
                self.open_menu = None;
                self.show_settings = !self.show_settings;
            }
            PrefCmd::ToggleHelp => {
                self.open_menu = None;
                self.show_help = !self.show_help;
            }
        }
    }

    fn apply_doc_and_history_cmd(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::RotatePage(_, _)
            | Cmd::MovePage(_, _)
            | Cmd::DeletePage(_)
            | Cmd::InsertBlankPage(_) => self.apply_organizer_cmd(cmd),
            Cmd::MergePdfDialog => self.merge_pdfs_dialog(),
            Cmd::ExtractSelectedPages => self.extract_selected_dialog(),
            Cmd::OcrCurrentPage => self.trigger_ocr_current_page(),
            Cmd::OcrWholeDocument => self.trigger_ocr_whole_document(),
            Cmd::PromoteOcrLayer => self.promote_ocr_layer_and_save(),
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
            Cmd::SaveDocument => {
                self.pending_close_after_save = None;
                self.pending_close_after_sig_confirm = None;
                self.save_document_dialog(false, false);
            }
            Cmd::ConfirmSaveSignedRewrite => self.confirm_save_signed_rewrite(),
            Cmd::ConfirmCloseSave => self.confirm_close_save(),
            Cmd::ConfirmCloseDiscard => self.confirm_close_discard(),
            Cmd::CancelActiveJob => {
                self.jobs.cancel();
                self.notify(self.locale.pick("正在取消后台任务...", "Cancelling job..."));
            }
            Cmd::Undo => {
                if let Some(tab) = self.tabs.get_mut(self.active_tab)
                    && let Some(label) = tab.history.undo(&mut tab.overlay)
                {
                    tab.reconcile_after_history();
                    if let Some(sess) = tab.wysiwyg.as_mut() {
                        sess.focus_pending = true;
                    }
                    self.notify(format!("{}: {label}", self.locale.pick("已撤销", "Undid")));
                }
            }
            Cmd::Redo => {
                if let Some(tab) = self.tabs.get_mut(self.active_tab)
                    && let Some(label) = tab.history.redo(&mut tab.overlay)
                {
                    tab.reconcile_after_history();
                    if let Some(sess) = tab.wysiwyg.as_mut() {
                        sess.focus_pending = true;
                    }
                    self.notify(format!("{}: {label}", self.locale.pick("已重做", "Redid")));
                }
            }
            _ => {}
        }
    }

    fn apply_navigation(&mut self, cmd: Cmd) {
        if matches!(cmd, Cmd::GoToPage(_, _))
            && (matches!(self.mode, WorkspaceMode::Organize) || self.mode.is_toolbox())
        {
            self.mode = WorkspaceMode::Read;
        }
        let Some(tab) = self.tabs.get_mut(self.active_tab) else {
            return;
        };
        let total = tab.doc.page_count();
        match cmd {
            Cmd::PrevPage => {
                let target = tab.layout.step_page(tab.current_page, -1, total);
                tab.jump_to(target, None);
            }
            Cmd::NextPage => {
                let target = tab.layout.step_page(tab.current_page, 1, total);
                tab.jump_to(target, None);
            }
            Cmd::GoToPage(page, top_y) => tab.jump_to(page, top_y),
            Cmd::ZoomIn => tab.set_zoom(tab.layout.zoom * 1.2),
            Cmd::ZoomOut => tab.set_zoom(tab.layout.zoom / 1.2),
            Cmd::SetZoom(z) => tab.set_zoom(z),
            Cmd::FitWidth => tab.set_fit(FitMode::FitWidth),
            Cmd::FitPage => tab.set_fit(FitMode::FitPage),
            Cmd::ToggleFacingMode => tab.toggle_facing(),
            _ => return,
        }
        self.scheduler.advance_generation();
    }

    fn switch_workspace_mode(&mut self, mode: WorkspaceMode) {
        if self.tabs.is_empty()
            && matches!(
                mode,
                WorkspaceMode::Edit
                    | WorkspaceMode::Annotate
                    | WorkspaceMode::Organize
                    | WorkspaceMode::Forms
            )
        {
            return;
        }
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            tab.clear_transient_interactions();
            if !matches!(mode, WorkspaceMode::Read | WorkspaceMode::Annotate) {
                tab.selected_annot = None;
            }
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
}
