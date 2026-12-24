//! Separated In-Place Save (`Ctrl+S`) vs Save As (`Ctrl+Shift+S`), canonicalized
//! overwrite protection, post-save reload with background form extraction,
//! edit-preserving redactions, and confirmed manual Reload orchestration.

use super::RpgApp;
use super::jobs::{JobOutcome, ReloadedDocOutcome};
use super::modals::PendingClose;
use rpg_edit::{DocumentOverlay, EditError, SaveOutcome};
use rpg_io::{BackingMode, FileStamp, IoError, OpenPolicy, atomic_write};
use rpg_pdf::{PdfDocument, PdfError};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Canonicalize `path` (or its parent directory + filename when not yet created) so
/// overwrite checks remain reliable across Windows `\\?\` prefixes and symlinks.
fn canonical_compare_path(path: &Path) -> PathBuf {
    if let Ok(c) = std::fs::canonicalize(path) {
        return c;
    }
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name())
        && let Ok(cp) = std::fs::canonicalize(parent)
    {
        return cp.join(name);
    }
    path.to_path_buf()
}

pub(super) fn paths_refer_to_same_file(a: &Path, b: &Path) -> bool {
    canonical_compare_path(a) == canonical_compare_path(b)
}

impl RpgApp {
    /// Save the active document in place (`force_save_as = false`) or via Save As dialog (`true`).
    pub(super) fn save_document_dialog(
        &mut self,
        force_save_as: bool,
        bypass_sig_warning: bool,
    ) -> bool {
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            tab.flush_form_drafts();
        }
        if !self.interactive {
            return false;
        }
        if self.jobs.status_label().is_some() {
            self.notify(
                self.locale
                    .pick("已有后台任务正在执行", "Another background job is running"),
            );
            return false;
        }
        let Some(tab) = self.tabs.get(self.active_tab) else {
            return false;
        };
        let dirty = tab.overlay.is_dirty();
        let sec = tab.doc.security_info();
        if dirty
            && !(sec.can_annotate()
                || sec.can_fill_forms()
                || sec.can_assemble()
                || sec.can_modify())
        {
            self.notify(self.locale.pick(
                "受保护文档禁止保存修改",
                "Saving modifications is restricted by PDF permissions",
            ));
            return false;
        }
        if !force_save_as && !dirty {
            self.notify(
                self.locale
                    .pick("当前没有待保存的修改", "No unsaved changes"),
            );
            return false;
        }

        let has_sigs = tab.doc.has_signatures()
            || tab.signatures.as_ref().is_some_and(|sigs| !sigs.is_empty());
        let needs_rewrite = tab.overlay.requires_content_or_structural_rewrite();
        if !bypass_sig_warning && has_sigs && needs_rewrite {
            self.confirm_signed_save = true;
            return false;
        }

        let tab_path = tab.path.clone();
        let tab_title = tab.title.clone();
        let tab_stamp = tab.last_saved_stamp.or_else(|| tab.doc.stamp());
        let windows_mmap_lock = cfg!(windows) && tab.doc.backing_mode() == BackingMode::Mmap;
        let Some((dest, expected_stamp)) = self.resolve_save_destination(
            force_save_as,
            has_sigs && needs_rewrite,
            windows_mmap_lock,
            tab_path.as_deref(),
            &tab_title,
            tab_stamp,
        ) else {
            return false;
        };

        self.spawn_save_job(dest, expected_stamp, dirty)
    }

    fn resolve_save_destination(
        &mut self,
        force_save_as: bool,
        signed_rewrite: bool,
        windows_mmap_lock: bool,
        tab_path: Option<&Path>,
        tab_title: &str,
        tab_stamp: Option<FileStamp>,
    ) -> Option<(PathBuf, Option<FileStamp>)> {
        let can_in_place =
            !force_save_as && tab_path.is_some() && !signed_rewrite && !windows_mmap_lock;
        if can_in_place {
            return tab_path.map(|p| (p.to_path_buf(), tab_stamp));
        }
        if windows_mmap_lock && !force_save_as {
            self.notify(self.locale.pick(
                "大文件当前处于只读映射，请选择新路径「另存为」",
                "Large memory-mapped PDF cannot be overwritten in place on Windows; choose Save As path",
            ));
        }
        let default_name = format!(
            "{}-edited.pdf",
            tab_title.trim_end_matches(".pdf").trim_end_matches(".PDF")
        );
        let picked = rfd::FileDialog::new()
            .add_filter("PDF", &["pdf"])
            .set_file_name(&default_name)
            .save_file()?;
        if let Some(orig) = tab_path
            && paths_refer_to_same_file(orig, &picked)
        {
            if signed_rewrite {
                self.notify(self.locale.pick(
                    "已签名文档执行结构/内容重写时禁止覆盖原文件，请选择新的副本路径保存",
                    "Cannot overwrite original signed PDF with a rewrite; choose a new copy path",
                ));
                return None;
            }
            if windows_mmap_lock {
                self.notify(self.locale.pick(
                    "大文件处于内存映射锁定状态，请选择不同的副本路径保存",
                    "Cannot overwrite memory-mapped PDF in place on Windows; choose a different path",
                ));
                return None;
            }
        }
        Some((picked, None))
    }

    fn spawn_save_job(
        &mut self,
        dest: PathBuf,
        expected_stamp: Option<FileStamp>,
        dirty: bool,
    ) -> bool {
        let Some(tab) = self.tabs.get(self.active_tab) else {
            return false;
        };
        let doc = Arc::clone(&tab.doc);
        let doc_weak = Arc::downgrade(&tab.doc);
        let saved_rev = tab.overlay.revision();
        let mut overlay_snapshot = tab.overlay.clone();
        let mut limits = self.limits;
        let target_pages = overlay_snapshot
            .page_plan()
            .map_or(doc.page_count(), |p| p.len());
        limits.max_pages = limits.max_pages.max(target_pages.saturating_add(16));
        let locale = self.locale;
        let label = locale.pick("正在保存 PDF...", "Saving PDF...").to_owned();

        if !self.jobs.spawn(label, move |_| {
            let save_res = if dirty {
                overlay_snapshot.commit_save(&doc, &dest, expected_stamp)
            } else {
                // Stream in 1 MiB chunks to avoid loading multi-GB SafePaged PDFs into heap RAM.
                atomic_write(&dest, None, |w| doc.backing().stream_to(w))
                    .map(SaveOutcome::Incremental)
                    .map_err(EditError::from)
            };

            match save_res {
                Ok(outcome) => {
                    let saved_stamp = outcome.stamp();
                    let reopened = match doc.reopen_saved(&dest, OpenPolicy::Auto, &limits) {
                        Ok(d) => {
                            let preloaded_forms = d.form_widgets();
                            Some(ReloadedDocOutcome {
                                doc_weak: doc_weak.clone(),
                                saved_rev,
                                path: dest.clone(),
                                new_doc: Arc::new(d),
                                preloaded_forms,
                                saved_stamp: Some(saved_stamp),
                                force_reload: false,
                            })
                        }
                        Err(_) => None,
                    };
                    let msg = match outcome {
                        SaveOutcome::Incremental(_) => {
                            format!("{} {}", locale.pick("已保存：", "Saved:"), dest.display())
                        }
                        SaveOutcome::StructuralRewrite(_) => format!(
                            "{} {}",
                            locale.pick("已保存修改：", "Saved document:"),
                            dest.display()
                        ),
                    };
                    JobOutcome {
                        message: msg,
                        is_save_job: true,
                        clear_dirty: Some((doc_weak, saved_rev)),
                        reloaded_doc: reopened,
                        ..JobOutcome::default()
                    }
                }
                Err(err) if is_external_mod_err(&err) => JobOutcome {
                    message: locale
                        .pick(
                            "保存中止：原文件已在外部被修改，请先「重新加载」或使用「另存为」",
                            "Save aborted: file changed externally on disk; reload or use Save As",
                        )
                        .to_owned(),
                    is_save_job: true,
                    external_conflict: Some(doc_weak),
                    ..JobOutcome::default()
                },
                Err(err) => JobOutcome {
                    message: format!("{}: {err}", locale.pick("保存失败", "Save failed")),
                    is_save_job: true,
                    ..JobOutcome::default()
                },
            }
        }) {
            self.notify(locale.pick("已有后台任务正在执行", "Another background job is running"));
            return false;
        }
        true
    }

    pub(super) fn confirm_save_signed_rewrite(&mut self) {
        self.confirm_signed_save = false;
        let carried = self.pending_close_after_sig_confirm.take();
        if let Some(PendingClose::Tab(doc_id)) = carried
            && let Some(idx) = self.tabs.iter().position(|t| t.doc.doc_id() == doc_id)
        {
            self.activate_tab(idx);
        }
        if self.save_document_dialog(true, true)
            && let Some(pending) = carried
        {
            self.pending_close_after_save = Some(pending);
        }
    }

    /// Reload the active document cleanly from disk (prompts confirmation if dirty).
    pub(super) fn reload_active_document(&mut self, confirmed: bool) {
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            tab.flush_form_drafts();
        }
        let Some(tab) = self.tabs.get(self.active_tab) else {
            return;
        };
        let Some(path) = tab.path.clone() else {
            self.notify(self.locale.pick(
                "当前内存文档无关联磁盘路径",
                "Document has no backing file on disk",
            ));
            return;
        };
        if !confirmed && tab.overlay.is_dirty() {
            self.confirm_reload = true;
            return;
        }
        if self.jobs.status_label().is_some() {
            self.notify(
                self.locale
                    .pick("已有后台任务正在执行", "Another background job is running"),
            );
            return;
        }
        let doc = Arc::clone(&tab.doc);
        let doc_weak = Arc::downgrade(&tab.doc);
        let rev = tab.overlay.revision();
        let limits = self.limits;
        let locale = self.locale;
        let label = locale
            .pick("正在重新加载 PDF...", "Reloading PDF...")
            .to_owned();
        if !self.jobs.spawn(label, move |token| {
            if token.is_cancelled() {
                return JobOutcome {
                    message: locale.pick("已取消重新加载", "Reload cancelled").to_owned(),
                    ..JobOutcome::default()
                };
            }
            match doc.reopen_saved(&path, OpenPolicy::Auto, &limits) {
                Ok(new_doc) => {
                    if token.is_cancelled() {
                        return JobOutcome {
                            message: locale.pick("已取消重新加载", "Reload cancelled").to_owned(),
                            ..JobOutcome::default()
                        };
                    }
                    let preloaded_forms = new_doc.form_widgets();
                    JobOutcome {
                        message: format!(
                            "{} {}",
                            locale.pick("已重新加载：", "Reloaded:"),
                            path.display()
                        ),
                        reloaded_doc: Some(ReloadedDocOutcome {
                            doc_weak,
                            saved_rev: rev,
                            path,
                            new_doc: Arc::new(new_doc),
                            preloaded_forms,
                            saved_stamp: None,
                            force_reload: true,
                        }),
                        ..JobOutcome::default()
                    }
                }
                Err(err) => JobOutcome {
                    message: format!("{}: {err}", locale.pick("重新加载失败", "Reload failed")),
                    ..JobOutcome::default()
                },
            }
        }) {
            self.notify(locale.pick("已有后台任务正在执行", "Another background job is running"));
        }
    }

    /// Permanently apply pending redactions while preserving any other pending overlay edits.
    pub(super) fn apply_redactions_dialog(&mut self) {
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            tab.flush_form_drafts();
        }
        if !self.interactive {
            return;
        }
        let Some(tab) = self.tabs.get(self.active_tab) else {
            return;
        };
        if tab.doc.is_encrypted() {
            self.notify(self.locale.pick(
                "加密文档暂不支持直接永久脱敏，请先在「安全」中移除密码",
                "Permanent redaction requires unlocking the encrypted PDF first in Security",
            ));
            return;
        }
        if !tab.doc.security_info().can_modify() {
            self.notify(self.locale.pick(
                "受保护文档禁止永久脱敏修改",
                "Redacting content is restricted by PDF permissions",
            ));
            return;
        }
        let has_sigs = tab.doc.has_signatures()
            || tab.signatures.as_ref().is_some_and(|sigs| !sigs.is_empty());
        let tab_path = tab.path.clone();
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
        if has_sigs
            && let Some(orig) = tab_path.as_deref()
            && paths_refer_to_same_file(orig, &dest)
        {
            self.notify(self.locale.pick(
                "已签名文档执行永久脱敏时禁止覆盖原文件，请选择新的副本路径",
                "Cannot overwrite original signed PDF when applying redactions; choose a new path",
            ));
            return;
        }

        let doc = Arc::clone(&tab.doc);
        let doc_weak = Arc::downgrade(&tab.doc);
        let saved_rev = tab.overlay.revision();
        let mut overlay_snapshot = tab.overlay.clone();
        let mut limits = self.limits;
        let target_pages = overlay_snapshot
            .page_plan()
            .map_or(doc.page_count(), |p| p.len());
        limits.max_pages = limits.max_pages.max(target_pages.saturating_add(16));
        let locale = self.locale;
        let label = locale
            .pick("正在永久密文脱敏...", "Applying permanent redactions...")
            .to_owned();

        if !self.jobs.spawn(label, move |_| {
            let res =
                commit_redactions_preserving_edits(&doc, &mut overlay_snapshot, &dest, &limits);
            match res {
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
}

fn commit_redactions_preserving_edits(
    doc: &PdfDocument,
    overlay: &mut DocumentOverlay,
    dest: &Path,
    limits: &rpg_model::ResourceLimits,
) -> Result<(rpg_pdf::RedactionReport, FileStamp), EditError> {
    if !overlay.has_non_redaction_edits() {
        return overlay.commit_redactions(doc, dest, None);
    }
    // Create a randomized 0600 temporary file next to `dest` (never predictable `/tmp`),
    // immediately unlinked once loaded into RAM via `OpenPolicy::ForceMemory`.
    let dest_parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let tmp = tempfile::Builder::new()
        .prefix(".rpg_pre_redact_")
        .suffix(".pdf")
        .tempfile_in(dest_parent)
        .map_err(|source| {
            EditError::Io(IoError::Fs {
                path: dest_parent.to_path_buf(),
                source,
            })
        })?
        .into_temp_path();
    let mut pre = overlay.clone();
    pre.commit_save(doc, &tmp, None)?;
    let tmp_doc = doc.reopen_saved(&tmp, OpenPolicy::ForceMemory, limits)?;
    drop(tmp);
    let mut redact_overlay = DocumentOverlay::from_document(&tmp_doc);
    redact_overlay.commit_redactions(&tmp_doc, dest, None)
}

fn is_external_mod_err(err: &EditError) -> bool {
    matches!(
        err,
        EditError::Io(IoError::ExternalModification(_))
            | EditError::Pdf(PdfError::Io(IoError::ExternalModification(_)))
    )
}
