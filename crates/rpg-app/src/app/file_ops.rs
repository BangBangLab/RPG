//! File open, tab lifecycle, OCR promotion, PDF merge, and page-extract dialogs
//! executing heavy disk I/O asynchronously via [`super::jobs::AsyncJobRunner`].
//! Save, Save As, Reload, Redaction, and Print live in [`super::save_ops`].

use super::RpgApp;
use super::jobs::JobOutcome;
use super::modals::{PasswordPrompt, PendingClose};
use eframe::egui;
use rpg_io::OpenPolicy;
use rpg_model::PagePlan;
use rpg_pdf::{PdfDocument, PdfError, apply_page_plan_rewrite, merge_pdfs};
use std::path::PathBuf;
use std::sync::Arc;

/// Strip Windows `std::fs::canonicalize` verbatim prefixes (`\\?\C:\...` -> `C:\...`,
/// `\\?\UNC\server\share` -> `\\server\share`) so paths display cleanly and work with `explorer.exe`.
pub(super) fn strip_win_verbatim(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(s) = path.to_str() {
            if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
                return PathBuf::from(format!(r"\\{unc}"));
            }
            if let Some(rest) = s.strip_prefix(r"\\?\") {
                return PathBuf::from(rest);
            }
        }
    }
    path
}

impl RpgApp {
    /// Switch active tab cleanly while flushing/clearing transient interactions on the old tab.
    pub(super) fn activate_tab(&mut self, idx: usize) {
        if idx >= self.tabs.len() || idx == self.active_tab {
            return;
        }
        if let Some(prev) = self.tabs.get_mut(self.active_tab) {
            prev.flush_form_drafts();
            prev.clear_transient_interactions();
        }
        self.active_tab = idx;
        self.convert_state
            .sync_active_doc(self.tabs.get(self.active_tab).map(|t| t.doc.doc_id()));
        self.scheduler.advance_generation();
    }

    /// Open a PDF file from disk into a new tab (prompting for password if encrypted).
    pub fn open_path(&mut self, path: PathBuf, password: &str) {
        let canonical = strip_win_verbatim(std::fs::canonicalize(&path).unwrap_or(path));
        match PdfDocument::open(&canonical, password, OpenPolicy::Auto, &self.limits) {
            Ok(doc) => {
                let title = canonical
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "Untitled.pdf".to_owned());
                self.prefs.data.push_recent(canonical.clone());
                self.prefs.mark_dirty();
                self.push_document(title, Some(canonical), Arc::new(doc));
                if self.mode.is_toolbox() {
                    self.mode = crate::commands::WorkspaceMode::Read;
                }
                self.password_prompt = None;
            }
            Err(PdfError::PasswordRequired) => {
                self.password_prompt = Some(PasswordPrompt {
                    path: canonical,
                    password: String::new(),
                    error: if password.is_empty() {
                        None
                    } else {
                        Some(
                            self.locale
                                .pick("密码不正确，请重试。", "Incorrect password.")
                                .to_owned(),
                        )
                    },
                    focus_requested: true,
                });
            }
            Err(err) => {
                self.notify(format!(
                    "{}: {err}",
                    self.locale.pick("无法打开 PDF", "Failed to open PDF")
                ));
            }
        }
    }

    pub(super) fn request_close_tab(&mut self, idx: usize) {
        if let Some(tab) = self.tabs.get_mut(idx) {
            tab.flush_form_drafts();
        }
        let Some(tab) = self.tabs.get(idx) else {
            return;
        };
        if tab.overlay.is_dirty() {
            self.pending_close = Some(PendingClose::Tab(tab.doc.doc_id()));
            return;
        }
        self.force_close_tab(idx);
    }

    pub(super) fn close_other_tabs(&mut self, keep_idx: usize) {
        let Some(keep_id) = self.tabs.get(keep_idx).map(|t| t.doc.doc_id()) else {
            return;
        };
        for tab in &mut self.tabs {
            if tab.doc.doc_id() != keep_id {
                tab.flush_form_drafts();
            }
        }
        let mut i = self.tabs.len();
        while i > 0 {
            i -= 1;
            if self.tabs[i].doc.doc_id() == keep_id {
                continue;
            }
            if !self.tabs[i].overlay.is_dirty() {
                self.force_close_tab(i);
            }
        }
        // If any remaining other tab has unsaved changes, prompt cleanly instead of discarding.
        if let Some(dirty_idx) = self
            .tabs
            .iter()
            .position(|t| t.doc.doc_id() != keep_id && t.overlay.is_dirty())
        {
            self.activate_tab(dirty_idx);
            self.request_close_tab(dirty_idx);
        } else if let Some(new_keep) = self.tabs.iter().position(|t| t.doc.doc_id() == keep_id) {
            self.activate_tab(new_keep);
        }
    }

    pub(super) fn force_close_tab(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        let closed = self.tabs.remove(idx);
        let doc_id = closed.doc.doc_id();
        self.ocr_scheduler.cancel_doc(doc_id);
        self.scheduler.cancel_doc(doc_id);
        self.scheduler.clear_failed_for_doc(doc_id);
        self.textures.evict_doc(doc_id);
        for ext in closed.ext_pdf_docs.values() {
            self.scheduler.cancel_doc(ext.doc_id());
            self.scheduler.clear_failed_for_doc(ext.doc_id());
            self.textures.evict_doc(ext.doc_id());
        }
        if self.pending_close == Some(PendingClose::Tab(doc_id)) {
            self.pending_close = None;
        }
        if self.pending_close_after_save == Some(PendingClose::Tab(doc_id)) {
            self.pending_close_after_save = None;
        }
        if self.pending_close_after_sig_confirm == Some(PendingClose::Tab(doc_id)) {
            self.pending_close_after_sig_confirm = None;
        }
        if idx < self.active_tab {
            self.active_tab = self.active_tab.saturating_sub(1);
        } else if self.active_tab >= self.tabs.len() {
            self.active_tab = self.tabs.len().saturating_sub(1);
        }
        if self.tabs.is_empty() {
            self.focus_mode = false;
        }
        self.convert_state
            .sync_active_doc(self.tabs.get(self.active_tab).map(|t| t.doc.doc_id()));
        self.scheduler.advance_generation();
    }

    pub(super) fn confirm_close_discard(&mut self) {
        let Some(pending) = self.pending_close.take() else {
            return;
        };
        if self.pending_close_after_save == Some(pending) || pending == PendingClose::AppExit {
            self.pending_close_after_save = None;
        }
        if self.pending_close_after_sig_confirm == Some(pending) || pending == PendingClose::AppExit
        {
            self.pending_close_after_sig_confirm = None;
        }
        match pending {
            PendingClose::Tab(doc_id) => {
                if let Some(idx) = self.tabs.iter().position(|t| t.doc.doc_id() == doc_id) {
                    self.force_close_tab(idx);
                }
            }
            PendingClose::AppExit => {
                self.allow_app_close = true;
                self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    pub(super) fn confirm_close_save(&mut self) {
        let Some(pending) = self.pending_close.take() else {
            return;
        };
        let target_idx = match pending {
            PendingClose::Tab(doc_id) => self.tabs.iter().position(|t| t.doc.doc_id() == doc_id),
            PendingClose::AppExit => self.tabs.iter().position(|t| t.overlay.is_dirty()),
        };
        let Some(idx) = target_idx else {
            if matches!(pending, PendingClose::AppExit) {
                self.allow_app_close = true;
                self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            return;
        };
        self.activate_tab(idx);
        self.confirm_signed_save = false;
        if self.save_document_dialog(false, false) {
            self.pending_close_after_save = Some(pending);
        } else if self.confirm_signed_save {
            self.pending_close_after_sig_confirm = Some(pending);
        } else {
            self.pending_close_after_save = None;
            self.pending_close_after_sig_confirm = None;
        }
    }

    pub(super) fn promote_ocr_layer_and_save(&mut self) {
        let Some(tab) = self.tabs.get(self.active_tab) else {
            return;
        };
        let sec = tab.doc.security_info();
        if !(sec.can_annotate() || sec.can_fill_forms() || sec.can_assemble() || sec.can_modify()) {
            self.notify(self.locale.pick(
                "受保护文档禁止嵌入或保存 OCR 文字层",
                "Embedding/saving OCR text layers is restricted by PDF permissions",
            ));
            return;
        }
        let promoted = self.tabs[self.active_tab].promote_session_ocr_to_overlay();
        if promoted == 0 && !self.tabs[self.active_tab].overlay.is_dirty() {
            self.notify(self.locale.pick(
                "当前文档尚无待嵌入的离线 OCR 文字层",
                "No session OCR text layers pending embedding",
            ));
            return;
        }
        if promoted > 0 {
            self.notify(format!(
                "{} {promoted} {}",
                self.locale.pick("已准备嵌入", "Promoted"),
                self.locale
                    .pick("页 OCR 文字层", "OCR page layer(s) for saving")
            ));
        }
        self.save_document_dialog(false, false);
    }

    pub(super) fn merge_pdfs_dialog(&mut self) {
        if !self.interactive || !self.ensure_not_busy() {
            return;
        }
        let Some(inputs) = rfd::FileDialog::new()
            .add_filter("PDF", &["pdf"])
            .pick_files()
        else {
            return;
        };
        if inputs.len() < 2 {
            self.notify(self.locale.pick(
                "请至少选择两个 PDF 文件进行合并",
                "Select at least 2 PDF files to merge",
            ));
            return;
        }
        let Some(dest) = rfd::FileDialog::new()
            .add_filter("PDF", &["pdf"])
            .set_file_name("merged.pdf")
            .save_file()
        else {
            return;
        };

        let locale = self.locale;
        let label = locale.pick("正在合并 PDF...", "Merging PDFs...").to_owned();
        if !self.jobs.spawn(label, move |_| {
            let refs: Vec<&std::path::Path> = inputs.iter().map(PathBuf::as_path).collect();
            match merge_pdfs(&refs, &dest) {
                Ok(_) => JobOutcome {
                    message: format!(
                        "{} {}",
                        locale.pick("已合并 PDF：", "Merged PDF:"),
                        dest.display()
                    ),
                    open_pdf: Some(dest),
                    ..JobOutcome::default()
                },
                Err(err) => JobOutcome {
                    message: format!("{}: {err}", locale.pick("合并失败", "Merge failed")),
                    ..JobOutcome::default()
                },
            }
        }) {
            self.notify(locale.pick("已有后台任务正在执行", "Another background job is running"));
        }
    }

    pub(super) fn extract_selected_dialog(&mut self) {
        if !self.interactive || !self.ensure_not_busy() {
            return;
        }
        let Some(tab) = self.tabs.get_mut(self.active_tab) else {
            return;
        };
        let sec = tab.doc.security_info();
        if !(sec.can_assemble() || sec.can_copy()) {
            self.notify(self.locale.pick(
                "受保护文档禁止提取页面",
                "Extracting pages is restricted by PDF permissions",
            ));
            return;
        }
        let total = tab.doc.page_count();
        let all_entries = tab.overlay.page_plan_mut(total).entries().to_vec();
        let selected: Vec<_> = tab
            .org_selected
            .iter()
            .filter_map(|&idx| all_entries.get(idx).cloned())
            .collect();
        if selected.is_empty() {
            self.notify(
                self.locale
                    .pick("请先选择要提取的页面", "Select pages to extract first"),
            );
            return;
        }
        let Some(dest) = rfd::FileDialog::new()
            .add_filter("PDF", &["pdf"])
            .set_file_name("extracted.pdf")
            .save_file()
        else {
            return;
        };

        let doc = Arc::clone(&tab.doc);
        let plan = PagePlan::from_entries(selected);
        let locale = self.locale;
        let label = locale
            .pick("正在提取页面...", "Extracting selected pages...")
            .to_owned();
        if !self.jobs.spawn(label, move |_| {
            match apply_page_plan_rewrite(&doc, &plan, &dest, None) {
                Ok(_) => JobOutcome {
                    message: format!(
                        "{} {}",
                        locale.pick("已提取页面至：", "Extracted pages to:"),
                        dest.display()
                    ),
                    open_pdf: Some(dest),
                    ..JobOutcome::default()
                },
                Err(err) => JobOutcome {
                    message: format!("{}: {err}", locale.pick("提取失败", "Extract failed")),
                    ..JobOutcome::default()
                },
            }
        }) {
            self.notify(locale.pick("已有后台任务正在执行", "Another background job is running"));
        }
    }
}
