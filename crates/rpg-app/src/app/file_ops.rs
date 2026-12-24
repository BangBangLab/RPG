//! File open/save/redact/merge/extract dialogs executing heavy disk I/O
//! asynchronously via [`super::jobs::AsyncJobRunner`].

use super::RpgApp;
use super::jobs::JobOutcome;
use super::modals::PasswordPrompt;
use rpg_edit::SaveOutcome;
use rpg_io::OpenPolicy;
use rpg_model::PagePlan;
use rpg_pdf::{PdfDocument, PdfError, apply_page_plan_rewrite, merge_pdfs};
use std::path::PathBuf;
use std::sync::Arc;

impl RpgApp {
    /// Open a PDF file from disk into a new tab (prompting for password if encrypted).
    pub fn open_path(&mut self, path: PathBuf, password: &str) {
        match PdfDocument::open(&path, password, OpenPolicy::Auto, &self.limits) {
            Ok(doc) => {
                let title = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "Untitled.pdf".to_owned());
                self.push_document(title, Some(path), Arc::new(doc));
                self.password_prompt = None;
            }
            Err(PdfError::PasswordRequired) => {
                self.password_prompt = Some(PasswordPrompt {
                    path,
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

    pub(super) fn save_document_dialog(&mut self, bypass_sig_warning: bool) {
        if !self.interactive {
            return;
        }
        let Some(tab) = self.tabs.get(self.active_tab) else {
            return;
        };
        let sec = tab.doc.security_info();
        if !(sec.can_annotate() || sec.can_fill_forms() || sec.can_assemble() || sec.can_modify()) {
            self.notify(self.locale.pick(
                "受保护文档禁止保存修改",
                "Saving modifications is restricted by PDF permissions",
            ));
            return;
        }
        if !tab.overlay.is_dirty() {
            self.notify(
                self.locale
                    .pick("当前没有待保存的修改", "No unsaved changes"),
            );
            return;
        }
        // Use synchronous O(1) `has_signatures()` alongside async results to eliminate race bypasses.
        let has_existing_sigs = tab.doc.has_signatures()
            || tab.signatures.as_ref().is_some_and(|sigs| !sigs.is_empty());
        if !bypass_sig_warning
            && has_existing_sigs
            && tab.overlay.requires_content_or_structural_rewrite()
        {
            self.confirm_signed_save = true;
            return;
        }
        let default_name = format!(
            "{}-edited.pdf",
            tab.title.trim_end_matches(".pdf").trim_end_matches(".PDF")
        );
        let Some(dest) = rfd::FileDialog::new()
            .add_filter("PDF", &["pdf"])
            .set_file_name(&default_name)
            .save_file()
        else {
            return;
        };
        if has_existing_sigs
            && tab.overlay.requires_content_or_structural_rewrite()
            && tab.path.as_deref() == Some(dest.as_path())
        {
            self.notify(self.locale.pick(
                "已签名文档执行结构/内容重写时禁止覆盖原文件，请选择新的副本路径保存",
                "Cannot overwrite original signed PDF with a content/structural rewrite; choose a new copy path",
            ));
            return;
        }

        let doc = Arc::clone(&tab.doc);
        let doc_weak = Arc::downgrade(&tab.doc);
        let saved_rev = tab.overlay.revision();
        let mut overlay_snapshot = tab.overlay.clone();
        let locale = self.locale;
        let label = locale.pick("正在保存 PDF...", "Saving PDF...").to_owned();

        if !self.jobs.spawn(label, move |_| {
            match overlay_snapshot.commit_save(&doc, &dest, None) {
                Ok(SaveOutcome::Incremental(_)) => JobOutcome {
                    message: format!(
                        "{} {}",
                        locale.pick("已 O(1) 增量保存：", "Saved incrementally (O(1)):"),
                        dest.display()
                    ),
                    clear_dirty: Some((doc_weak, saved_rev)),
                    ..JobOutcome::default()
                },
                Ok(SaveOutcome::StructuralRewrite(_)) => JobOutcome {
                    message: format!(
                        "{} {}",
                        locale.pick("已结构重写保存：", "Saved structural rewrite:"),
                        dest.display()
                    ),
                    clear_dirty: Some((doc_weak, saved_rev)),
                    ..JobOutcome::default()
                },
                Err(err) => JobOutcome {
                    message: format!("{}: {err}", locale.pick("保存失败", "Save failed")),
                    ..JobOutcome::default()
                },
            }
        }) {
            self.notify(locale.pick("已有后台任务正在执行", "Another background job is running"));
        }
    }

    pub(super) fn apply_redactions_dialog(&mut self) {
        if !self.interactive {
            return;
        }
        let Some(tab) = self.tabs.get(self.active_tab) else {
            return;
        };
        if !tab.doc.security_info().can_modify() {
            self.notify(self.locale.pick(
                "受保护文档禁止永久脱敏修改",
                "Redacting content is restricted by PDF permissions",
            ));
            return;
        }
        let default_name = format!(
            "{}-redacted.pdf",
            tab.title.trim_end_matches(".pdf").trim_end_matches(".PDF")
        );
        let Some(dest) = rfd::FileDialog::new()
            .add_filter("PDF", &["pdf"])
            .set_file_name(&default_name)
            .save_file()
        else {
            return;
        };

        let doc = Arc::clone(&tab.doc);
        let doc_weak = Arc::downgrade(&tab.doc);
        let saved_rev = tab.overlay.revision();
        let mut overlay_snapshot = tab.overlay.clone();
        let locale = self.locale;
        let label = locale
            .pick("正在永久密文脱敏...", "Applying permanent redactions...")
            .to_owned();

        if !self.jobs.spawn(label, move |_| {
            match overlay_snapshot.commit_redactions(&doc, &dest, None) {
                Ok((report, _)) => JobOutcome {
                    message: format!(
                        "{}: {} {} / {} {} / {} {}",
                        locale.pick("已永久密文脱敏", "Redacted permanently"),
                        report.pages_touched,
                        locale.pick("页", "pages"),
                        report.text_ops_redacted,
                        locale.pick("文字指令", "text ops"),
                        report.images_scrubbed,
                        locale.pick("图像像素区", "images"),
                    ),
                    open_pdf: Some(dest),
                    clear_redactions: Some((doc_weak, saved_rev)),
                    ..JobOutcome::default()
                },
                Err(err) => JobOutcome {
                    message: format!("{}: {err}", locale.pick("脱敏失败", "Redaction failed")),
                    ..JobOutcome::default()
                },
            }
        }) {
            self.notify(locale.pick("已有后台任务正在执行", "Another background job is running"));
        }
    }

    pub(super) fn merge_pdfs_dialog(&mut self) {
        if !self.interactive {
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
        if !self.interactive {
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
