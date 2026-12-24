//! Background worker polling and asynchronous result reconciliation for [`RpgApp`].

use super::RpgApp;
use super::jobs::{JobOutcome, SecurityClearKind};
use super::modals::PendingClose;
use rpg_ocr::OcrEvent;
use std::sync::Arc;
use std::time::Instant;
use zeroize::Zeroize;

impl RpgApp {
    /// Drain all background render, OCR, job, signature, batch, diff, edit-inspect,
    /// and non-blocking external file-stamp channels.
    pub(super) fn poll_background(&mut self) {
        for resp in self.scheduler.poll_ready() {
            if let Ok(bmp) = resp.result {
                let doc_id = bmp.key.doc_id;
                let still_live = self.tabs.iter().any(|t| {
                    t.doc.doc_id() == doc_id
                        || t.ext_pdf_docs.values().any(|e| e.doc_id() == doc_id)
                });
                if still_live {
                    self.textures.upload(&self.ctx, &bmp);
                }
            }
        }
        self.drain_async_search_results();
        self.poll_ocr_events();
        if let Some(outcome) = self.jobs.poll() {
            self.apply_job_outcome(outcome);
        }
        self.poll_signature_verification();
        self.poll_batch_events();
        self.poll_diff_preview();
        self.poll_edit_inspections();
        self.poll_external_stamp_checks();
        if let Some(t) = &self.toast
            && Instant::now() >= t.until
        {
            self.toast = None;
        }
    }

    pub(super) fn handle_ocr_event(&mut self, event: OcrEvent) {
        match event {
            OcrEvent::Completed { doc_id, result } => {
                let page_num = result.page.to_number();
                let lines = result.layer.lines.len();
                let ms = result.elapsed_ms;
                let Some(tab) = self.tabs.iter_mut().find(|t| t.doc.doc_id() == doc_id) else {
                    return;
                };
                tab.install_ocr_result(result);
                self.notify(format!(
                    "OCR P.{page_num}: {lines} {} ({ms} ms)",
                    self.locale.pick("行已识别", "lines")
                ));
            }
            OcrEvent::Failed {
                doc_id,
                page,
                error,
            } => {
                let Some(tab) = self.tabs.iter_mut().find(|t| t.doc.doc_id() == doc_id) else {
                    return;
                };
                tab.ocr_requested.remove(&page);
                tab.ocr_explicit_pages.remove(&page);
                tab.ocr_failed.insert(page, error.clone());
                self.notify(format!("OCR P.{}: {error}", page.to_number()));
            }
        }
    }

    fn poll_ocr_events(&mut self) {
        for event in self.ocr_scheduler.poll_events() {
            self.handle_ocr_event(event);
        }
    }

    pub(super) fn apply_job_outcome(&mut self, mut outcome: JobOutcome) {
        let mut saved_clean_doc_id: Option<u64> = None;
        if let Some((doc_weak, rev)) = outcome.clear_dirty.take() {
            for tab in &mut self.tabs {
                if std::sync::Weak::ptr_eq(&Arc::downgrade(&tab.doc), &doc_weak) {
                    tab.overlay.mark_clean_at(rev);
                    if tab.overlay.revision() == rev && !tab.overlay.is_dirty() {
                        saved_clean_doc_id = Some(tab.doc.doc_id());
                    }
                }
            }
        }
        if let Some(reloaded) = outcome.reloaded_doc.take() {
            self.apply_reloaded_document(reloaded, &mut saved_clean_doc_id);
        }
        if let Some(p) = outcome.print_temp_cleanup.take() {
            self.temp_print_files.push(p);
        }
        if let Some(doc_weak) = outcome.external_conflict.take() {
            for tab in &mut self.tabs {
                if std::sync::Weak::ptr_eq(&Arc::downgrade(&tab.doc), &doc_weak) {
                    tab.external_changed = true;
                    tab.external_change_dismissed = false;
                }
            }
        }
        if let Some((doc_weak, rev)) = outcome.clear_redactions.take() {
            for tab in &mut self.tabs {
                if std::sync::Weak::ptr_eq(&Arc::downgrade(&tab.doc), &doc_weak) {
                    tab.overlay.clear_redactions_if_matching(rev);
                }
            }
        }
        self.apply_studio_job_payloads(&mut outcome);
        let mut notify_msg = Some(outcome.message);
        if let Some((session_gen, err)) = outcome.external_pdf_error {
            self.ext_insert_modal
                .set_load_error_for_session(session_gen, err);
        }
        if let Some((session_gen, ext_path, ext_doc)) = outcome.external_pdf_loaded
            && !self
                .ext_insert_modal
                .set_loaded_source_for_session(session_gen, ext_path, ext_doc)
        {
            notify_msg = None;
        }
        if let Some(msg) = notify_msg {
            self.notify(msg);
        }
        if let Some((doc_weak, replace_sel, payload)) = outcome.edit_image_loaded {
            self.apply_loaded_edit_image(doc_weak, replace_sel, payload);
        }
        if let Some((doc_weak, payloads)) = outcome.org_images_loaded {
            self.apply_loaded_org_images(doc_weak, payloads);
        }
        if let Some((path, pw)) = outcome.open_pdf_with_password {
            self.open_path(path, &pw);
        } else if let Some(path) = outcome.open_pdf {
            self.open_path(path, "");
        }
        // AsyncJobRunner is single-slot: any job completion (success, error, or worker panic)
        // while `pending_close_after_save` is armed terminates that close-save attempt.
        let clean_for_close = outcome.is_save_job.then_some(saved_clean_doc_id).flatten();
        self.finish_pending_close_after_save(clean_for_close);
    }

    fn apply_reloaded_document(
        &mut self,
        reloaded: super::jobs::ReloadedDocOutcome,
        saved_clean_doc_id: &mut Option<u64>,
    ) {
        let Some(idx) = self
            .tabs
            .iter()
            .position(|t| std::sync::Weak::ptr_eq(&Arc::downgrade(&t.doc), &reloaded.doc_weak))
        else {
            return;
        };
        let old_doc_id = self.tabs[idx].doc.doc_id();
        // Never silently wipe newer edits made while a background save or reload was in flight.
        if self.tabs[idx].overlay.revision() != reloaded.saved_rev {
            if let Some(stamp) = reloaded.saved_stamp
                && self.tabs[idx]
                    .path
                    .as_deref()
                    .is_some_and(|p| super::save_ops::paths_refer_to_same_file(p, &reloaded.path))
            {
                // Record our own in-place write stamp so we don't fire a false external-change alert.
                self.tabs[idx].last_saved_stamp = Some(stamp);
            }
            if !reloaded.force_reload {
                return;
            }
        }
        let wake_ctx = self.ctx.clone();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || wake_ctx.request_repaint());
        let limits = self.limits;
        let new_doc_id = reloaded.new_doc.doc_id();
        let evicted_ext = self.tabs[idx].reload_from_document(
            reloaded.new_doc,
            Some(reloaded.path.clone()),
            Some(reloaded.preloaded_forms),
            &limits,
            Some(wake),
        );
        self.ocr_scheduler.cancel_doc(old_doc_id);
        self.scheduler.cancel_doc(old_doc_id);
        self.scheduler.clear_failed_for_doc(old_doc_id);
        self.textures.evict_doc(old_doc_id);
        for ext_id in evicted_ext {
            self.scheduler.cancel_doc(ext_id);
            self.scheduler.clear_failed_for_doc(ext_id);
            self.textures.evict_doc(ext_id);
        }
        self.scheduler.advance_generation();
        self.prefs.data.push_recent(reloaded.path);
        self.prefs.mark_dirty();
        if *saved_clean_doc_id == Some(old_doc_id) {
            *saved_clean_doc_id = Some(new_doc_id);
        }
        if idx == self.active_tab {
            self.convert_state.sync_active_doc(Some(new_doc_id));
            self.request_active_sig_verification(false);
        }
    }

    fn apply_studio_job_payloads(&mut self, outcome: &mut JobOutcome) {
        if let Some(p12) = outcome.set_p12_path.take() {
            self.security_state.p12_path = Some(p12);
        }
        if let Some(kind) = outcome.clear_security_passwords.take() {
            match kind {
                SecurityClearKind::Encrypt => {
                    self.security_state.enc_user_password.zeroize();
                    self.security_state.enc_user_confirm.zeroize();
                    self.security_state.enc_owner_password.zeroize();
                    self.security_state.enc_owner_confirm.zeroize();
                }
                SecurityClearKind::Decrypt => {
                    self.security_state.unlock_owner_password.zeroize();
                }
                SecurityClearKind::Sign => {
                    self.security_state.p12_password.zeroize();
                }
                SecurityClearKind::CertGen => {
                    self.security_state.gen_password.zeroize();
                    self.security_state.gen_password_confirm.zeroize();
                }
            }
        }
        let active_doc_id = self.tabs.get(self.active_tab).map(|t| t.doc.doc_id());
        self.convert_state.sync_active_doc(active_doc_id);
        if let Some((doc_id, audit)) = outcome.pdfa_audit.take()
            && Some(doc_id) == active_doc_id
        {
            self.convert_state.pdfa_doc_id = Some(doc_id);
            self.convert_state.pdfa_audit_report = Some(audit);
        }
        if let Some((doc_id, path)) = outcome.pdfa_exported.take()
            && Some(doc_id) == active_doc_id
        {
            self.convert_state.pdfa_doc_id = Some(doc_id);
            self.convert_state.pdfa_last_exported = Some((doc_id, path));
        }
        if let Some((is_a, name, path, doc)) = outcome.diff_doc_loaded.take() {
            if is_a {
                self.diff_state.doc_a = Some(doc);
                self.diff_state.doc_a_label = name;
                self.diff_state.doc_a_path = Some(path);
            } else {
                self.diff_state.doc_b = Some(doc);
                self.diff_state.doc_b_label = name;
                self.diff_state.doc_b_path = Some(path);
            }
            self.diff_state.invalidate_results();
            self.invalidate_diff_preview_gen();
        }
        if let Some((id_a, id_b, diff_rep)) = outcome.diff_report.take() {
            let cur_a = self.diff_state.doc_a.as_ref().map(|d| d.doc_id());
            let cur_b = self.diff_state.doc_b.as_ref().map(|d| d.doc_id());
            if cur_a == Some(id_a) && cur_b == Some(id_b) {
                self.diff_state.active_slot = diff_rep
                    .pages
                    .iter()
                    .position(|p| p.status != rpg_model::PageDiffStatus::Identical)
                    .unwrap_or(0);
                self.diff_state.report = Some(diff_rep);
                self.diff_state.requested_preview = None;
                self.diff_state.tex_a = None;
                self.diff_state.tex_b = None;
                self.diff_state.tex_heatmap = None;
                self.invalidate_diff_preview_gen();
            }
        }
    }

    pub(super) fn finish_pending_close_after_save(&mut self, saved_clean_doc_id: Option<u64>) {
        let Some(pending) = self.pending_close_after_save.take() else {
            return;
        };
        let Some(clean_id) = saved_clean_doc_id else {
            return;
        };
        match pending {
            PendingClose::Tab(target_doc_id) => {
                // `saved_clean_doc_id` may have advanced if in-place save reloaded the tab doc.
                let idx = self.tabs.iter().position(|t| {
                    (t.doc.doc_id() == target_doc_id || t.doc.doc_id() == clean_id)
                        && !t.overlay.is_dirty()
                });
                if let Some(idx) = idx {
                    self.force_close_tab(idx);
                }
            }
            PendingClose::AppExit => {
                if let Some(next_dirty) = self.tabs.iter().position(|t| t.overlay.is_dirty()) {
                    self.activate_tab(next_dirty);
                    self.pending_close = Some(PendingClose::AppExit);
                } else {
                    self.allow_app_close = true;
                    self.ctx
                        .send_viewport_cmd(eframe::egui::ViewportCommand::Close);
                }
            }
        }
    }
}
