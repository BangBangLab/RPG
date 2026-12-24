//! High-level PDF digital signature verification entrypoints.

use crate::cms_verify::verify_single_signature;
use crate::error::SecurityError;
use crate::trust::TrustStore;
use rpg_model::SignatureVerification;
use rpg_pdf::{PdfDocument, extract_raw_signatures};
use std::time::SystemTime;

/// Verify all digital signatures in `doc` against `store` at the current system time.
pub fn verify_signatures(
    doc: &PdfDocument,
    store: &TrustStore,
) -> Result<Vec<SignatureVerification>, SecurityError> {
    verify_signatures_at(doc, store, SystemTime::now())
}

/// Verify all digital signatures in `doc` against `store` at an explicit evaluation timestamp `now`.
pub fn verify_signatures_at(
    doc: &PdfDocument,
    store: &TrustStore,
    now: SystemTime,
) -> Result<Vec<SignatureVerification>, SecurityError> {
    let raw_sigs = extract_raw_signatures(doc)?;
    Ok(raw_sigs
        .iter()
        .map(|raw| verify_single_signature(doc, raw, store, now))
        .collect())
}

/// Verify all digital signatures in `doc` against the default offline trust store (`~/.config/rpg/trust/`).
pub fn verify_signatures_with_default_store(
    doc: &PdfDocument,
) -> Result<Vec<SignatureVerification>, SecurityError> {
    let store = TrustStore::load_default();
    verify_signatures(doc, &store)
}
