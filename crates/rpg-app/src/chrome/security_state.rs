//! Persistent UI configuration and password buffers for Security & Signatures Studio.

use crate::i18n::Locale;
use crate::theme::Palette;
use rpg_model::{
    DocMdpPermission, EncryptionAlgorithm, PageIndex, PdfPermissions, SecurityInfo,
    SignatureSubFilter, SignatureVerification,
};
use rpg_security::KeyAlgorithm;
use std::path::PathBuf;
use zeroize::Zeroize;

/// Corner preset for placing a visible signature seal on the target PDF page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum StampCorner {
    #[default]
    BottomRight,
    BottomLeft,
    TopRight,
    TopLeft,
}

/// Persistent UI configuration and password buffers for Security Studio.
#[derive(Clone)]
pub(crate) struct SecurityState {
    // Encryption / Permissions form
    pub enc_algorithm: EncryptionAlgorithm,
    pub enc_user_password: String,
    pub enc_user_confirm: String,
    pub enc_owner_password: String,
    pub enc_owner_confirm: String,
    pub show_enc_passwords: bool,
    pub enc_permissions: PdfPermissions,
    pub unlock_owner_password: String,
    pub show_unlock_password: bool,

    // Digital signing form
    pub p12_path: Option<PathBuf>,
    pub p12_password: String,
    pub show_p12_password: bool,
    pub sub_filter: SignatureSubFilter,
    pub visible_stamp: bool,
    pub stamp_page_input: String,
    pub stamp_corner: StampCorner,
    pub selected_sig_field: Option<String>,
    pub sign_reason: String,
    pub sign_location: String,
    pub doc_mdp: Option<DocMdpPermission>,

    // One-click offline self-signed certificate form
    pub gen_cn: String,
    pub gen_org: String,
    pub gen_algo: KeyAlgorithm,
    pub gen_password: String,
    pub gen_password_confirm: String,
    pub show_gen_password: bool,
}

impl SecurityState {
    /// Returns `true` when both User and Owner confirm-password fields match their entries.
    #[must_use]
    pub fn encrypt_passwords_confirmed(&self) -> bool {
        let user_ok =
            self.enc_user_password.is_empty() || self.enc_user_password == self.enc_user_confirm;
        let owner_ok =
            self.enc_owner_password.is_empty() || self.enc_owner_password == self.enc_owner_confirm;
        user_ok && owner_ok
    }

    /// Returns `true` when the `.p12` generation passphrase confirmation matches.
    #[must_use]
    pub fn cert_gen_password_confirmed(&self) -> bool {
        self.gen_password.is_empty() || self.gen_password == self.gen_password_confirm
    }
}

impl Default for SecurityState {
    fn default() -> Self {
        Self {
            enc_algorithm: EncryptionAlgorithm::Aes256,
            enc_user_password: String::new(),
            enc_user_confirm: String::new(),
            enc_owner_password: String::new(),
            enc_owner_confirm: String::new(),
            show_enc_passwords: false,
            enc_permissions: PdfPermissions::all(),
            unlock_owner_password: String::new(),
            show_unlock_password: false,
            p12_path: None,
            p12_password: String::new(),
            show_p12_password: false,
            sub_filter: SignatureSubFilter::EtsiCadesDetached,
            visible_stamp: true,
            stamp_page_input: "1".to_owned(),
            stamp_corner: StampCorner::BottomRight,
            selected_sig_field: None,
            sign_reason: "Approved & Reviewed".to_owned(),
            sign_location: "Offline Workstation".to_owned(),
            doc_mdp: None,
            gen_cn: "RPG Local Signer".to_owned(),
            gen_org: "RPG Offline".to_owned(),
            gen_algo: KeyAlgorithm::P256,
            gen_password: String::new(),
            gen_password_confirm: String::new(),
            show_gen_password: false,
        }
    }
}

impl std::fmt::Debug for SecurityState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SecurityState")
            .field("enc_algorithm", &self.enc_algorithm)
            .field("enc_passwords", &"<REDACTED>")
            .field("p12_path", &self.p12_path)
            .field("sub_filter", &self.sub_filter)
            .finish()
    }
}

impl Drop for SecurityState {
    fn drop(&mut self) {
        self.enc_user_password.zeroize();
        self.enc_user_confirm.zeroize();
        self.enc_owner_password.zeroize();
        self.enc_owner_confirm.zeroize();
        self.unlock_owner_password.zeroize();
        self.p12_password.zeroize();
        self.gen_password.zeroize();
        self.gen_password_confirm.zeroize();
    }
}

/// Snapshot passed into `show_security_studio`.
pub(crate) struct SecurityStudioContext<'a> {
    pub active_doc_title: Option<&'a str>,
    pub active_doc_pages: usize,
    pub security_info: Option<&'a SecurityInfo>,
    pub signatures: Option<&'a [SignatureVerification]>,
    pub unsigned_sig_fields: Vec<(String, PageIndex)>,
    pub trust_anchor_count: usize,
    pub locale: Locale,
    pub palette: Palette,
    pub active_job: Option<&'a str>,
}
