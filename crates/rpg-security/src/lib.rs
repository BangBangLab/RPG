//! Pure-Rust PDF security, PKCS#7 / PAdES digital signing, and offline X.509 verification.
//!
//! Layer 2 domain crate: depends only on Layer 0 (`rpg-model`, `rpg-io`), Layer 1 (`rpg-pdf`),
//! and 100% pure-Rust RustCrypto crates with zero network I/O and zero `unsafe` code.
#![forbid(unsafe_code)]

mod byte_range;
pub mod cert_gen;
mod cert_util;
mod cms_sign;
mod cms_verify;
pub mod error;
pub mod identity;
pub mod sign_pdf;
pub mod trust;
pub mod verify_pdf;

pub use cert_gen::{
    SelfSignedCertParams, generate_root_ca_identity, generate_self_signed_pkcs12,
    generate_self_signed_pkcs12_with_validity, issue_signed_pkcs12,
};
pub use cert_util::cert_summary;
pub use error::SecurityError;
pub use identity::{KeyAlgorithm, SigningIdentity};
pub use rpg_pdf::{decrypt_pdf, encrypt_pdf};
pub use sign_pdf::{SignOptions, sign_pdf};
pub use trust::TrustStore;
pub use verify_pdf::{
    verify_signatures, verify_signatures_at, verify_signatures_with_default_store,
};
