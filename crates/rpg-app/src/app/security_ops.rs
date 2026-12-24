//! Asynchronous Security Studio handlers (encrypt, unlock, sign, cert gen, CA import, verify).

use super::RpgApp;
use super::jobs::{JobOutcome, SecurityClearKind};
use crate::chrome::security::StampCorner;
use rpg_model::{EncryptPolicy, PageIndex, PageRect, SignatureAppearance, SignatureVerification};
use rpg_pdf::PdfDocument;
use rpg_security::{
    SelfSignedCertParams, SignOptions, SigningIdentity, TrustStore, decrypt_pdf, encrypt_pdf,
    generate_self_signed_pkcs12, sign_pdf, verify_signatures_with_default_store,
};
use std::sync::{Arc, Weak};
use zeroize::{Zeroize, Zeroizing};

impl RpgApp {
    pub(super) fn pick_p12_dialog(&mut self) {
        if !self.interactive {
            return;
        }
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("PKCS#12 Keystore", &["p12", "pfx"])
            .pick_file()
        {
            self.security_state.p12_path = Some(path);
        }
    }

    pub(super) fn encrypt_active_pdf_dialog(&mut self) {
        if !self.interactive || !self.ensure_not_busy() {
            return;
        }
        let Some(tab) = self.tabs.get(self.active_tab) else {
            self.notify(
                self.locale
                    .pick("请先打开一个 PDF 文档", "Open a PDF document first"),
            );
            return;
        };
        if self.security_state.enc_user_password.is_empty()
            && self.security_state.enc_owner_password.is_empty()
        {
            self.notify(self.locale.pick(
                "请至少设置打开密码或权限密码",
                "Enter a User or Owner password first",
            ));
            return;
        }
        if !self.security_state.encrypt_passwords_confirmed() {
            self.notify(self.locale.pick(
                "两次输入的密码不一致",
                "Password confirmation does not match",
            ));
            return;
        }
        let stem = tab.title.trim_end_matches(".pdf").trim_end_matches(".PDF");
        let Some(dest) = rfd::FileDialog::new()
            .add_filter("PDF", &["pdf"])
            .set_file_name(format!("{stem}_protected.pdf"))
            .save_file()
        else {
            return;
        };

        let open_pw = Zeroizing::new(self.security_state.enc_user_password.clone());
        let policy = EncryptPolicy {
            user_password: self.security_state.enc_user_password.clone(),
            owner_password: self.security_state.enc_owner_password.clone(),
            algorithm: self.security_state.enc_algorithm,
            permissions: self.security_state.enc_permissions,
            encrypt_metadata: true,
        };
        let doc = Arc::clone(&tab.doc);
        let locale = self.locale;
        let label = locale
            .pick("正在加密 PDF...", "Encrypting PDF...")
            .to_owned();
        if !self.jobs.spawn(label, move |_token| {
            let mut policy = policy;
            let res = encrypt_pdf(&doc, &policy, None, &dest, None);
            policy.user_password.zeroize();
            policy.owner_password.zeroize();
            match res {
                Ok(_) => JobOutcome {
                    message: format!(
                        "{}: {} ({})",
                        locale.pick("已加密 PDF", "Encrypted PDF"),
                        dest.display(),
                        policy.algorithm.label()
                    ),
                    open_pdf_with_password: Some((dest, open_pw)),
                    clear_security_passwords: Some(SecurityClearKind::Encrypt),
                    ..JobOutcome::default()
                },
                Err(err) => JobOutcome {
                    message: format!("{}: {err}", locale.pick("加密失败", "Encryption failed")),
                    ..JobOutcome::default()
                },
            }
        }) {
            self.notify(locale.pick("已有后台任务正在执行", "Another background job is running"));
        }
    }

    pub(super) fn decrypt_active_pdf_dialog(&mut self) {
        if !self.interactive || !self.ensure_not_busy() {
            return;
        }
        let Some(tab) = self.tabs.get(self.active_tab) else {
            return;
        };
        if self.security_state.unlock_owner_password.is_empty() {
            self.notify(self.locale.pick(
                "请输入所有者密码以移除加密",
                "Enter the Owner password to unlock",
            ));
            return;
        }
        let stem = tab.title.trim_end_matches(".pdf").trim_end_matches(".PDF");
        let Some(dest) = rfd::FileDialog::new()
            .add_filter("PDF", &["pdf"])
            .set_file_name(format!("{stem}_unlocked.pdf"))
            .save_file()
        else {
            return;
        };

        let owner_pw = Zeroizing::new(self.security_state.unlock_owner_password.clone());
        let doc = Arc::clone(&tab.doc);
        let locale = self.locale;
        let label = locale
            .pick("正在解除加密...", "Removing PDF encryption...")
            .to_owned();
        if !self.jobs.spawn(label, move |_token| {
            match decrypt_pdf(&doc, &owner_pw, &dest, None) {
                Ok(_) => JobOutcome {
                    message: format!(
                        "{}: {}",
                        locale.pick("已移除 PDF 加密", "Unlocked PDF"),
                        dest.display()
                    ),
                    open_pdf: Some(dest),
                    clear_security_passwords: Some(SecurityClearKind::Decrypt),
                    ..JobOutcome::default()
                },
                Err(err) => JobOutcome {
                    message: format!("{}: {err}", locale.pick("解除加密失败", "Unlock failed")),
                    ..JobOutcome::default()
                },
            }
        }) {
            self.notify(locale.pick("已有后台任务正在执行", "Another background job is running"));
        }
    }

    pub(super) fn sign_active_pdf_dialog(&mut self) {
        if !self.interactive || !self.ensure_not_busy() {
            return;
        }
        let Some(tab) = self.tabs.get(self.active_tab) else {
            self.notify(
                self.locale
                    .pick("请先打开一个 PDF 文档", "Open a PDF document first"),
            );
            return;
        };
        if !tab.doc.security_info().can_fill_forms() {
            self.notify(self.locale.pick(
                "受保护文档禁止签署或填写表单域",
                "Signing/form-filling is restricted by PDF permissions",
            ));
            return;
        }
        let Some(p12_path) = self.security_state.p12_path.clone() else {
            self.notify(self.locale.pick(
                "请先选择 .p12 / .pfx 证书",
                "Select a .p12/.pfx keystore first",
            ));
            return;
        };
        let stem = tab.title.trim_end_matches(".pdf").trim_end_matches(".PDF");
        let Some(dest) = rfd::FileDialog::new()
            .add_filter("PDF", &["pdf"])
            .set_file_name(format!("{stem}_signed.pdf"))
            .save_file()
        else {
            return;
        };

        let (page, rect, field_name, existing_widget_obj) =
            resolve_sign_target(tab, &self.security_state);

        let appearance = SignatureAppearance {
            visible: self.security_state.visible_stamp,
            page,
            rect,
            reason: non_empty(&self.security_state.sign_reason),
            location: non_empty(&self.security_state.sign_location),
            contact_info: None,
        };
        let opts = SignOptions {
            sub_filter: self.security_state.sub_filter.clone(),
            appearance,
            field_name,
            existing_widget_obj,
            doc_mdp: self.security_state.doc_mdp,
            ..SignOptions::default()
        };
        let p12_pw = Zeroizing::new(self.security_state.p12_password.clone());
        let doc = Arc::clone(&tab.doc);
        let locale = self.locale;
        let label = locale
            .pick("正在数字签名 PDF...", "Signing PDF...")
            .to_owned();

        if !self.jobs.spawn(label, move |_token| {
            let res = SigningIdentity::from_pkcs12_file(&p12_path, &p12_pw)
                .and_then(|id| sign_pdf(&doc, &id, &opts, &dest, None).map(|_| id));
            match res {
                Ok(id) => JobOutcome {
                    message: format!(
                        "{}: {} ({})",
                        locale.pick("数字签名成功", "Signed PDF"),
                        dest.display(),
                        id.signer_display_name()
                    ),
                    open_pdf: Some(dest),
                    clear_security_passwords: Some(SecurityClearKind::Sign),
                    ..JobOutcome::default()
                },
                Err(err) => JobOutcome {
                    message: format!("{}: {err}", locale.pick("签名失败", "Signing failed")),
                    ..JobOutcome::default()
                },
            }
        }) {
            self.notify(locale.pick("已有后台任务正在执行", "Another background job is running"));
        }
    }

    pub(super) fn generate_self_signed_cert_dialog(&mut self) {
        if !self.interactive || !self.ensure_not_busy() {
            return;
        }
        let cn = self.security_state.gen_cn.trim().to_owned();
        if cn.is_empty() {
            return;
        }
        if !self.security_state.cert_gen_password_confirmed() {
            self.notify(self.locale.pick(
                "两次输入的证书保护密码不一致",
                "Certificate passphrase confirmation does not match",
            ));
            return;
        }
        let Some(dest) = rfd::FileDialog::new()
            .add_filter("PKCS#12 Keystore", &["p12"])
            .set_file_name("rpg_signer.p12")
            .save_file()
        else {
            return;
        };

        let params = SelfSignedCertParams {
            common_name: cn,
            organization: non_empty(&self.security_state.gen_org),
            country: Some("US".to_owned()),
            validity_days: 365,
            algorithm: self.security_state.gen_algo,
        };
        let pw = Zeroizing::new(self.security_state.gen_password.clone());
        let locale = self.locale;
        let label = locale
            .pick(
                "正在离线生成 X.509 证书...",
                "Generating X.509 certificate...",
            )
            .to_owned();
        if !self.jobs.spawn(label, move |_token| {
            let res = generate_self_signed_pkcs12(&params, &pw).and_then(|(bytes, id)| {
                write_private_key_file(&dest, &bytes)?;
                Ok(id)
            });
            match res {
                Ok(id) => JobOutcome {
                    message: format!(
                        "{}: {} ({})",
                        locale.pick("已生成 .p12 证书", "Generated .p12 certificate"),
                        dest.display(),
                        id.signer_display_name()
                    ),
                    set_p12_path: Some(dest),
                    clear_security_passwords: Some(SecurityClearKind::CertGen),
                    ..JobOutcome::default()
                },
                Err(err) => JobOutcome {
                    message: format!("{}: {err}", locale.pick("证书生成失败", "Cert gen failed")),
                    ..JobOutcome::default()
                },
            }
        }) {
            self.notify(locale.pick("已有后台任务正在执行", "Another background job is running"));
        }
    }

    pub(super) fn import_trust_ca_dialog(&mut self) {
        if !self.interactive {
            return;
        }
        let Some(src) = rfd::FileDialog::new()
            .add_filter("X.509 Certificate", &["pem", "crt", "cer", "der"])
            .pick_file()
        else {
            return;
        };
        match TrustStore::import_file_to_default_dir(&src) {
            Ok(dest) => {
                self.trust_anchor_count = TrustStore::load_default().len();
                for tab in &mut self.tabs {
                    tab.sig_verify_requested = false;
                }
                self.notify(format!(
                    "{}: {}",
                    self.locale.pick("已导入离线信任 CA", "Imported trusted CA"),
                    dest.display()
                ));
                self.request_active_sig_verification(true);
            }
            Err(err) => {
                self.notify(format!(
                    "{}: {err}",
                    self.locale.pick("导入 CA 失败", "Import CA failed")
                ));
            }
        }
    }

    /// Spawn a lightweight background thread to stream-verify all signatures in the active tab.
    pub(super) fn request_active_sig_verification(&mut self, force: bool) {
        let Some(tab) = self.tabs.get_mut(self.active_tab) else {
            return;
        };
        if !force && tab.sig_verify_requested {
            return;
        }
        if !tab.doc.has_signatures() {
            tab.sig_verify_requested = true;
            tab.signatures = Some(Vec::new());
            return;
        }
        tab.sig_verify_requested = true;
        tab.sig_verify_gen = tab.sig_verify_gen.saturating_add(1);
        let generation = tab.sig_verify_gen;
        let doc = Arc::clone(&tab.doc);
        let weak = Arc::downgrade(&doc);
        let wake_ctx = self.ctx.clone();
        let tx = self.sig_verify_tx.clone();
        let _ = std::thread::Builder::new()
            .name("rpg-sig-verify".into())
            .spawn(move || {
                let res = verify_signatures_with_default_store(&doc).map_err(|e| e.to_string());
                let _ = tx.send((weak, generation, res));
                wake_ctx.request_repaint();
            });
    }

    pub(super) fn poll_signature_verification(&mut self) {
        while let Ok((weak, generation, res)) = self.sig_verify_rx.try_recv() {
            match res {
                Ok(results) => self.install_sig_results(&weak, generation, results),
                Err(err) => {
                    self.install_sig_results(&weak, generation, Vec::new());
                    self.notify(format!(
                        "{}: {err}",
                        self.locale.pick("验签失败", "Signature verification error")
                    ));
                }
            }
        }
    }

    fn install_sig_results(
        &mut self,
        weak: &Weak<PdfDocument>,
        generation: u64,
        results: Vec<SignatureVerification>,
    ) {
        for tab in &mut self.tabs {
            if Weak::ptr_eq(&Arc::downgrade(&tab.doc), weak) && tab.sig_verify_gen == generation {
                tab.signatures = Some(results);
                break;
            }
        }
    }

    /// Synchronously verify active tab signatures against an explicit store (deterministic UI tests).
    #[cfg(test)]
    pub(crate) fn verify_active_signatures_sync(&mut self, store: &TrustStore) {
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            tab.sig_verify_gen = tab.sig_verify_gen.saturating_add(1);
            let results = rpg_security::verify_signatures(&tab.doc, store).unwrap_or_default();
            tab.sig_verify_requested = true;
            tab.signatures = Some(results);
            self.trust_anchor_count = store.len();
        }
    }
}

fn write_private_key_file(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    file.write_all(bytes)
}

fn resolve_sign_target(
    tab: &crate::tab::DocumentTab,
    state: &crate::chrome::SecurityState,
) -> (PageIndex, PageRect, String, Option<u32>) {
    if let Some(target) = state.selected_sig_field.as_deref()
        && let Some(w) = tab.overlay.form_widgets().find(|w| {
            matches!(
                w.kind,
                rpg_model::FormFieldKind::SignaturePlaceholder { signed: false }
            ) && w.field_id.0 == target
        })
    {
        let existing_obj = (!w.is_new() && w.widget_obj_num != 0).then_some(w.widget_obj_num);
        return (w.page, w.rect, w.field_id.0.clone(), existing_obj);
    }
    let page_num: u32 = state.stamp_page_input.trim().parse().unwrap_or(1);
    let max_p = tab.doc.page_count().saturating_sub(1) as u32;
    let p = PageIndex(page_num.saturating_sub(1).min(max_p));
    let r = compute_stamp_rect(&tab.doc, p, state.stamp_corner);
    (p, r, String::new(), None)
}

fn compute_stamp_rect(doc: &PdfDocument, page: PageIndex, corner: StampCorner) -> PageRect {
    let (pw, ph) = doc
        .page_metrics(page)
        .map_or((595.28, 841.89), |m| (m.width_pt, m.height_pt));
    let w = 220.0f32.min((pw - 36.0).max(120.0));
    let h = 62.0f32;
    let margin = 24.0;
    match corner {
        StampCorner::BottomRight => {
            let x0 = (pw - w - margin).max(12.0);
            let y0 = (ph - h - margin).max(12.0);
            PageRect::new(x0, y0, x0 + w, y0 + h)
        }
        StampCorner::BottomLeft => {
            let y0 = (ph - h - margin).max(12.0);
            PageRect::new(margin, y0, margin + w, y0 + h)
        }
        StampCorner::TopRight => {
            let x0 = (pw - w - margin).max(12.0);
            PageRect::new(x0, margin, x0 + w, margin + h)
        }
        StampCorner::TopLeft => PageRect::new(margin, margin, margin + w, margin + h),
    }
}

fn non_empty(s: &str) -> Option<String> {
    let t = s.trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_owned())
    }
}
