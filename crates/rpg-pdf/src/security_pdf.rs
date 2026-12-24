//! PDF Standard Security Handler inspection, AES-256 (V=5 R=6) / AES-128 (V=4 R=4)
//! encryption, owner-verified decryption (with ISO 32000-1 Alg 7 R2-R4 recovery),
//! and encrypted incremental-update context.

use crate::document::PdfDocument;
use crate::error::PdfError;
use crate::pdf_util::load_lopdf_guarded;
use crate::security_crypto::{recover_r2_r4_user_password_alg7, unpad_pdf_user_password};
use lopdf::encryption::crypt_filters::{Aes128CryptFilter, Aes256CryptFilter, CryptFilter};
use lopdf::encryption::{EncryptionState, EncryptionVersion, PasswordAlgorithm, Permissions};
use lopdf::{Document as LopdfDoc, LoadOptions, Object, StringFormat};
use rpg_io::{FileStamp, atomic_write};
use rpg_model::{EncryptPolicy, EncryptionAlgorithm, PdfPermissions, SecurityInfo};
use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Arc;
use zeroize::Zeroizing;

/// Internal encryption state preserved across O(1) incremental updates on encrypted PDFs.
pub(crate) struct EncryptedIncContext {
    pub state: EncryptionState,
    pub encrypt_ref: (u32, u16),
    pub file_id: Option<(Vec<u8>, Vec<u8>)>,
}

/// `lopdf::Document::load_mem` auto-decrypts PDFs with an empty user password `""`,
/// removing `/Encrypt` from the trailer and stashing parameters inside `lo.encryption_state`.
/// Re-attach the encoded `/Encrypt` dictionary so `get_encrypted()` and
/// `authenticate_owner_password()` work identically for empty-user-password PDFs.
fn ensure_encrypt_dict_present(lo: &mut LopdfDoc) -> Option<(u32, u16)> {
    if let Ok(enc_ref) = lo.trailer.get(b"Encrypt").and_then(Object::as_reference)
        && lo.get_dictionary(enc_ref).is_ok()
    {
        return Some(enc_ref);
    }
    let state = lo.encryption_state.as_ref()?;
    let enc_dict = state.encode().ok()?;
    let enc_id = lo.add_object(Object::Dictionary(enc_dict));
    lo.trailer.set(b"Encrypt", Object::Reference(enc_id));
    Some(enc_id)
}

/// Inspect `/Encrypt` dictionary, algorithm, `/P` permissions, and owner unlock status.
///
/// Zero-cost O(1) fast path for unencrypted PDFs (never invokes `lopdf`).
pub(crate) fn inspect_security_info(doc: &PdfDocument) -> SecurityInfo {
    if !doc.is_encrypted() {
        return SecurityInfo::unencrypted();
    }
    let Ok(shared) = doc.backing().to_shared_bytes() else {
        return fallback_encrypted_info();
    };
    let Ok(mut lo) = load_lopdf_guarded(shared.as_bytes(), "security inspection") else {
        return fallback_encrypted_info();
    };
    if ensure_encrypt_dict_present(&mut lo).is_none() {
        return fallback_encrypted_info();
    }
    let Ok(enc_dict) = lo.get_encrypted() else {
        return fallback_encrypted_info();
    };

    let version = enc_dict
        .get(b"V")
        .and_then(Object::as_i64)
        .unwrap_or(0)
        .clamp(0, 255) as u8;
    let revision = enc_dict
        .get(b"R")
        .and_then(Object::as_i64)
        .unwrap_or(0)
        .clamp(0, 255) as u8;
    let encrypt_metadata = enc_dict
        .get(b"EncryptMetadata")
        .and_then(Object::as_bool)
        .unwrap_or(true);
    // Fail CLOSED when `/P` is absent or malformed (ISO 32000-1 Table 21 requires `/P`).
    let permissions = enc_dict.get(b"P").and_then(Object::as_i64).map_or_else(
        |_| PdfPermissions::read_only(),
        |raw| PdfPermissions::from_pdf_p_i32(raw as i32),
    );

    let algorithm = detect_algorithm(&lo, enc_dict, version, revision);
    let pw = doc.open_password();
    let unlocked_as_owner = lo.authenticate_owner_password(pw).is_ok();
    let empty_user_ok = lo.authenticate_user_password("").is_ok();

    SecurityInfo {
        encrypted: true,
        algorithm: Some(algorithm),
        version,
        revision,
        encrypt_metadata,
        permissions,
        unlocked_as_owner,
        has_user_password: !empty_user_ok,
    }
}

/// Extract `EncryptionState`, `/Encrypt` indirect ref, and `/ID` pair for encrypted incremental updates.
pub(crate) fn extract_encryption_context(
    doc: &PdfDocument,
) -> Result<Option<EncryptedIncContext>, PdfError> {
    if !doc.is_encrypted() {
        return Ok(None);
    }
    let shared = doc.backing().to_shared_bytes()?;
    let lo = load_lopdf_guarded(shared.as_bytes(), "encrypted incremental update")?;
    let encrypt_ref = lo
        .trailer
        .get(b"Encrypt")
        .and_then(Object::as_reference)
        .ok()
        .or_else(|| crate::trailer::inspect_trailer(doc.backing()).encrypt_ref)
        .ok_or_else(|| PdfError::Invalid("trailer /Encrypt is not an indirect reference".into()))?;
    let state = if let Some(auto_state) = lo.encryption_state.clone() {
        auto_state
    } else {
        let fek_pw = resolve_fek_password_bytes(&lo, doc.open_password())?;
        EncryptionState::decode(&lo, fek_pw.as_slice())
            .map_err(|e| PdfError::Invalid(format!("failed to derive PDF encryption state: {e}")))?
    };
    let file_id = extract_file_id(&lo);

    Ok(Some(EncryptedIncContext {
        state,
        encrypt_ref,
        file_id,
    }))
}

/// Encrypt `doc` with ISO 32000-2 AES-256 (V=5 R=6) or ISO 32000-1 AES-128 (V=4 R=4)
/// and granular Table 22 permissions, writing atomically to `destination`.
pub fn encrypt_pdf(
    doc: &PdfDocument,
    policy: &EncryptPolicy,
    current_owner_password: Option<&str>,
    destination: &Path,
    expected_stamp: Option<FileStamp>,
) -> Result<FileStamp, PdfError> {
    if policy.owner_password.is_empty() && policy.user_password.is_empty() {
        return Err(PdfError::Invalid(
            "at least one of owner_password or user_password must be non-empty".into(),
        ));
    }
    let effective_owner = if policy.owner_password.is_empty() {
        policy.user_password.as_str()
    } else {
        policy.owner_password.as_str()
    };

    let shared = doc.backing().to_shared_bytes()?;
    let mut lo = if doc.is_encrypted() {
        let auth_pw = current_owner_password.unwrap_or_else(|| doc.open_password());
        load_decrypted_lopdf_for_owner(shared.as_bytes(), auth_pw)?
    } else {
        load_lopdf_guarded(shared.as_bytes(), "PDF encryption")?
    };

    ensure_file_id(&mut lo)?;
    let lopdf_perms = to_lopdf_permissions(policy.permissions);

    let state = match policy.algorithm {
        EncryptionAlgorithm::Aes256 => {
            if lo.version.as_str() < "1.7" {
                lo.version = "1.7".to_owned();
            }
            let mut fek = Zeroizing::new([0u8; 32]);
            getrandom::getrandom(fek.as_mut())
                .map_err(|e| PdfError::Invalid(format!("CSPRNG failed: {e}")))?;
            let mut filters: BTreeMap<Vec<u8>, Arc<dyn CryptFilter>> = BTreeMap::new();
            filters.insert(b"StdCF".to_vec(), Arc::new(Aes256CryptFilter));
            let ver = EncryptionVersion::V5 {
                encrypt_metadata: policy.encrypt_metadata,
                crypt_filters: filters,
                file_encryption_key: fek.as_ref(),
                stream_filter: b"StdCF".to_vec(),
                string_filter: b"StdCF".to_vec(),
                owner_password: effective_owner,
                user_password: &policy.user_password,
                permissions: lopdf_perms,
            };
            EncryptionState::try_from(ver)
                .map_err(|e| PdfError::Invalid(format!("AES-256 encryption init failed: {e}")))?
        }
        EncryptionAlgorithm::Aes128 => {
            if lo.version.as_str() < "1.6" {
                lo.version = "1.6".to_owned();
            }
            let mut filters: BTreeMap<Vec<u8>, Arc<dyn CryptFilter>> = BTreeMap::new();
            filters.insert(b"StdCF".to_vec(), Arc::new(Aes128CryptFilter));
            let ver = EncryptionVersion::V4 {
                document: &lo,
                encrypt_metadata: policy.encrypt_metadata,
                crypt_filters: filters,
                stream_filter: b"StdCF".to_vec(),
                string_filter: b"StdCF".to_vec(),
                owner_password: effective_owner,
                user_password: &policy.user_password,
                permissions: lopdf_perms,
            };
            EncryptionState::try_from(ver)
                .map_err(|e| PdfError::Invalid(format!("AES-128 encryption init failed: {e}")))?
        }
        other => {
            return Err(PdfError::Unsupported(format!(
                "encryption with legacy cipher `{}` is not supported; use AES-256 or AES-128",
                other.label()
            )));
        }
    };

    lo.encrypt(&state)
        .map_err(|e| PdfError::Invalid(format!("failed to encrypt PDF objects: {e}")))?;

    prepare_clean_trailer_for_save(&mut lo, true);

    let mut out_bytes = Vec::new();
    lo.save_to(&mut out_bytes)
        .map_err(|e| PdfError::Invalid(format!("failed to serialize encrypted PDF: {e}")))?;

    Ok(atomic_write(destination, expected_stamp, |w| {
        w.write_all(&out_bytes)?;
        Ok(())
    })?)
}

/// Remove password protection & permission restrictions from an encrypted PDF after verifying
/// the Owner password, writing an unencrypted copy atomically to `destination`.
pub fn decrypt_pdf(
    doc: &PdfDocument,
    owner_password: &str,
    destination: &Path,
    expected_stamp: Option<FileStamp>,
) -> Result<FileStamp, PdfError> {
    if !doc.is_encrypted() {
        return Err(PdfError::Invalid("document is not encrypted".into()));
    }
    let shared = doc.backing().to_shared_bytes()?;
    let mut lo = load_decrypted_lopdf_for_owner(shared.as_bytes(), owner_password)?;

    lo.encryption_state = None;
    prepare_clean_trailer_for_save(&mut lo, false);

    let mut out_bytes = Vec::new();
    lo.save_to(&mut out_bytes)
        .map_err(|e| PdfError::Invalid(format!("failed to serialize decrypted PDF: {e}")))?;

    Ok(atomic_write(destination, expected_stamp, |w| {
        w.write_all(&out_bytes)?;
        Ok(())
    })?)
}

/// Authenticate Owner password, resolve the true FEK-deriving password (running ISO 32000-1 Alg 7
/// recovery for R2–R4 when `owner_pw != user_pw`), and load all objects decrypted via `lopdf`.
fn load_decrypted_lopdf_for_owner(
    bytes: &[u8],
    owner_password: &str,
) -> Result<LopdfDoc, PdfError> {
    let mut lo_meta = load_lopdf_guarded(bytes, "PDF owner verification")?;
    if !lo_meta.is_encrypted() && !lo_meta.was_encrypted() {
        return Ok(lo_meta);
    }
    if lo_meta.was_encrypted() && !lo_meta.is_encrypted() {
        let synthetic_ref = ensure_encrypt_dict_present(&mut lo_meta)
            .ok_or_else(|| PdfError::Invalid("missing /Encrypt state for owner check".into()))?;
        verify_owner_password(&lo_meta, owner_password)?;
        lo_meta.encryption_state = None;
        lo_meta.trailer.remove(b"Encrypt");
        lo_meta.objects.remove(&synthetic_ref);
        return Ok(lo_meta);
    }
    verify_owner_password(&lo_meta, owner_password)?;

    let enc_dict = lo_meta
        .get_encrypted()
        .map_err(|e| PdfError::Invalid(format!("missing /Encrypt dict: {e}")))?;
    let revision = enc_dict.get(b"R").and_then(Object::as_i64).unwrap_or(0);

    let load_pw: Zeroizing<String> =
        if revision >= 5 || lo_meta.authenticate_user_password(owner_password).is_ok() {
            Zeroizing::new(owner_password.to_owned())
        } else {
            let alg = PasswordAlgorithm::try_from(&lo_meta)
                .map_err(|e| PdfError::Invalid(format!("cannot read /Encrypt parameters: {e}")))?;
            let san =
                Zeroizing::new(alg.sanitize_password(owner_password).map_err(|e| {
                    PdfError::Invalid(format!("password sanitization failed: {e}"))
                })?);
            let recovered = recover_r2_r4_user_password_alg7(enc_dict, revision, san.as_slice())?;
            unpad_pdf_user_password(recovered.as_slice())
        };

    let opts = LoadOptions::with_password(load_pw.as_str());
    let mut lo = catch_unwind(AssertUnwindSafe(|| {
        LopdfDoc::load_mem_with_options(bytes, opts)
    }))
    .map_err(|_| PdfError::Invalid("PDF parser panicked during decryption".into()))?
    .map_err(|e| PdfError::Invalid(format!("PDF decryption failed: {e}")))?;
    lo.encryption_state = None;
    lo.trailer.remove(b"Encrypt");
    Ok(lo)
}

/// Resolve raw password bytes suitable for `EncryptionState::decode` / `lopdf::Document::decrypt_raw`.
///
/// For ISO 32000-1 R2–R4 (AES-128 / RC4), `lopdf` derives the FEK directly from the passed
/// password without recovering the user password from `/O`; when `owner_pw != user_pw`, we
/// execute Algorithm 7 (MD5^51 + 20-round reverse RC4 over `/O`) to recover the exact 32-byte
/// padded user password.
fn resolve_fek_password_bytes(
    lo: &LopdfDoc,
    password: &str,
) -> Result<Zeroizing<Vec<u8>>, PdfError> {
    let alg = PasswordAlgorithm::try_from(lo)
        .map_err(|e| PdfError::Invalid(format!("cannot read /Encrypt parameters: {e}")))?;
    let san = Zeroizing::new(
        alg.sanitize_password(password)
            .map_err(|e| PdfError::Invalid(format!("password sanitization failed: {e}")))?,
    );

    let enc_dict = lo
        .get_encrypted()
        .map_err(|e| PdfError::Invalid(format!("missing /Encrypt dict: {e}")))?;
    let revision = enc_dict.get(b"R").and_then(Object::as_i64).unwrap_or(0);

    if revision >= 5 {
        if alg.authenticate_owner_password(lo, san.as_slice()).is_ok()
            || alg.authenticate_user_password(lo, san.as_slice()).is_ok()
        {
            return Ok(san);
        }
        if !password.is_empty() && alg.authenticate_user_password(lo, b"").is_ok() {
            return Ok(Zeroizing::new(Vec::new()));
        }
        return Err(PdfError::PasswordRequired);
    }

    // R2–R4: User password works directly; Owner password needs Algorithm 7 recovery from `/O`.
    if alg.authenticate_user_password(lo, san.as_slice()).is_ok() {
        return Ok(san);
    }
    if alg.authenticate_owner_password(lo, san.as_slice()).is_ok() {
        return recover_r2_r4_user_password_alg7(enc_dict, revision, san.as_slice());
    }
    // Mirror `hayro-syntax`: if PDF allows empty user password `""`, fall back to `""`.
    if !password.is_empty() && alg.authenticate_user_password(lo, b"").is_ok() {
        return Ok(Zeroizing::new(Vec::new()));
    }
    Err(PdfError::PasswordRequired)
}

fn prepare_clean_trailer_for_save(lo: &mut LopdfDoc, keep_encrypt: bool) {
    for key in [
        b"Prev".as_slice(),
        b"XRefStm",
        b"Type",
        b"W",
        b"Index",
        b"Length",
        b"Filter",
        b"DecodeParms",
    ] {
        lo.trailer.remove(key);
    }
    if !keep_encrypt {
        lo.trailer.remove(b"Encrypt");
    }
    lo.reference_table.cross_reference_type = lopdf::xref::XrefType::CrossReferenceTable;
    lo.max_id = lo.objects.keys().map(|(id, _)| *id).max().unwrap_or(0);
}

fn verify_owner_password(lo: &LopdfDoc, password: &str) -> Result<(), PdfError> {
    if lo.authenticate_owner_password(password).is_ok() {
        return Ok(());
    }
    Err(PdfError::PasswordRequired)
}

fn ensure_file_id(lo: &mut LopdfDoc) -> Result<(), PdfError> {
    if extract_file_id(lo).is_some() {
        return Ok(());
    }
    let mut id_bytes = [0u8; 16];
    getrandom::getrandom(&mut id_bytes)
        .map_err(|e| PdfError::Invalid(format!("CSPRNG failed generating /ID: {e}")))?;
    lo.trailer.set(
        b"ID",
        Object::Array(vec![
            Object::String(id_bytes.to_vec(), StringFormat::Hexadecimal),
            Object::String(id_bytes.to_vec(), StringFormat::Hexadecimal),
        ]),
    );
    Ok(())
}

fn extract_file_id(lo: &LopdfDoc) -> Option<(Vec<u8>, Vec<u8>)> {
    let arr = lo.trailer.get(b"ID").and_then(Object::as_array).ok()?;
    let id0 = arr.first().and_then(|o| o.as_str().ok())?.to_vec();
    let id1 = arr
        .get(1)
        .and_then(|o| o.as_str().ok())
        .map_or_else(|| id0.clone(), <[u8]>::to_vec);
    Some((id0, id1))
}

fn detect_algorithm(
    lo: &LopdfDoc,
    enc: &lopdf::Dictionary,
    version: u8,
    revision: u8,
) -> EncryptionAlgorithm {
    match version {
        1 => EncryptionAlgorithm::Rc4_40,
        2 => EncryptionAlgorithm::Rc4_128,
        5 => EncryptionAlgorithm::Aes256,
        4 => {
            let stm_name = enc
                .get(b"StmF")
                .and_then(Object::as_name)
                .unwrap_or(b"StdCF");
            let cfm = enc
                .get(b"CF")
                .ok()
                .and_then(|o| resolve_dict(lo, o))
                .and_then(|cf| cf.get(stm_name).ok())
                .and_then(|o| resolve_dict(lo, o))
                .and_then(|fd| fd.get(b"CFM").ok())
                .and_then(|m| m.as_name().ok());
            match cfm {
                Some(b"AESV2") => EncryptionAlgorithm::Aes128,
                Some(b"AESV3") => EncryptionAlgorithm::Aes256,
                Some(b"V2") => EncryptionAlgorithm::Rc4_128,
                _ => EncryptionAlgorithm::Aes128,
            }
        }
        _ => EncryptionAlgorithm::Unknown(version, revision),
    }
}

fn resolve_dict<'a>(lo: &'a LopdfDoc, obj: &'a Object) -> Option<&'a lopdf::Dictionary> {
    match obj {
        Object::Dictionary(d) => Some(d),
        Object::Reference(id) => lo.get_dictionary(*id).ok(),
        _ => None,
    }
}

fn to_lopdf_permissions(p: PdfPermissions) -> Permissions {
    let mut out = Permissions::empty();
    if p.print_low {
        out |= Permissions::PRINTABLE;
    }
    if p.modify_contents {
        out |= Permissions::MODIFIABLE;
    }
    if p.copy_extract {
        out |= Permissions::COPYABLE;
    }
    if p.annotate_forms {
        out |= Permissions::ANNOTABLE;
    }
    if p.fill_forms {
        out |= Permissions::FILLABLE;
    }
    if p.accessibility {
        out |= Permissions::COPYABLE_FOR_ACCESSIBILITY;
    }
    if p.assemble {
        out |= Permissions::ASSEMBLABLE;
    }
    if p.print_high {
        out |= Permissions::PRINTABLE_IN_HIGH_QUALITY;
    }
    out
}

fn fallback_encrypted_info() -> SecurityInfo {
    SecurityInfo {
        encrypted: true,
        algorithm: None,
        version: 0,
        revision: 0,
        encrypt_metadata: true,
        permissions: PdfPermissions::read_only(),
        unlocked_as_owner: false,
        has_user_password: true,
    }
}
