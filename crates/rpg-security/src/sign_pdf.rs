//! End-to-end streaming O(1)-RAM PDF digital signing pipeline (PKCS#7 & PAdES-B-B).

use crate::cert_util::{DigestKind, format_pdf_and_display_time};
use crate::cms_sign::{build_detached_cms_signature, digest_kind_for_identity};
use crate::error::SecurityError;
use crate::identity::SigningIdentity;
use rpg_io::{FileStamp, PdfBacking, atomic_append_copy};
use rpg_model::{DocMdpPermission, SignatureAppearance, SignatureSubFilter};
use rpg_pdf::{
    DEFAULT_SIG_PLACEHOLDER_BYTES, PdfDocument, SignatureEmitSpec,
    build_signature_incremental_tail, extract_raw_signatures,
};
use sha2::{Digest, Sha256, Sha384};
use std::path::Path;
use std::time::SystemTime;

const STREAM_CHUNK_BYTES: usize = 64 * 1024;

/// High-level options for digitally signing a PDF via incremental update.
#[derive(Debug, Clone)]
pub struct SignOptions {
    /// Target PDF signature profile (`adbe.pkcs7.detached` or `ETSI.CAdES.detached`).
    pub sub_filter: SignatureSubFilter,
    /// Visual stamp placement and metadata (`/Reason`, `/Location`, `/ContactInfo`).
    pub appearance: SignatureAppearance,
    /// Optional explicit AcroForm field name (auto-assigned when empty).
    pub field_name: String,
    /// Optional existing unsigned `/FT /Sig` widget indirect object number to sign in-place.
    pub existing_widget_obj: Option<u32>,
    /// Optional DocMDP certification permission level (`/P 1|2|3`).
    pub doc_mdp: Option<DocMdpPermission>,
    /// Binary DER bytes reserved in `/Contents` (defaults to 16 KiB).
    pub placeholder_bytes: usize,
}

impl Default for SignOptions {
    fn default() -> Self {
        Self {
            sub_filter: SignatureSubFilter::EtsiCadesDetached,
            appearance: SignatureAppearance::default(),
            field_name: String::new(),
            existing_widget_obj: None,
            doc_mdp: None,
            placeholder_bytes: DEFAULT_SIG_PLACEHOLDER_BYTES,
        }
    }
}

/// Digitally sign `doc` with `identity` using an O(1)-RAM incremental update written atomically
/// to `destination`. Supports both unencrypted and encrypted PDFs as well as multi-signature
/// countersigning (unless an existing DocMDP `/P 1` signature locks the document).
pub fn sign_pdf(
    doc: &PdfDocument,
    identity: &SigningIdentity,
    options: &SignOptions,
    destination: &Path,
    expected_stamp: Option<FileStamp>,
) -> Result<FileStamp, SecurityError> {
    // 1. Enforce PDF signing permission and DocMDP `/P 1` lock on previously certified PDFs.
    if !doc.security_info().can_fill_forms() {
        return Err(SecurityError::InvalidPolicy(
            "document permissions forbid filling form/signature fields".into(),
        ));
    }
    let existing = extract_raw_signatures(doc)?;
    if let Some(locked) = existing
        .iter()
        .find(|s| s.doc_mdp == Some(DocMdpPermission::NoChangesAllowed))
    {
        return Err(SecurityError::DocMdpLocked(format!(
            "existing signature `{}` forbids further modifications or countersigning",
            locked.field_name
        )));
    }
    if options.doc_mdp.is_some() && !existing.is_empty() {
        return Err(SecurityError::InvalidPolicy(
            "DocMDP certification signature must be the first signature in the document".into(),
        ));
    }

    // 2. Build incremental revision with fixed-width `/ByteRange` and `/Contents` placeholders.
    let (pdf_date, display_date) = format_pdf_and_display_time(SystemTime::now());
    let spec = SignatureEmitSpec {
        field_name: options.field_name.clone(),
        signer_name: identity.signer_display_name(),
        sub_filter: options.sub_filter.clone(),
        pdf_date,
        display_date,
        appearance: options.appearance.clone(),
        doc_mdp: options.doc_mdp,
        existing_widget_obj: options.existing_widget_obj,
        placeholder_bytes: options.placeholder_bytes.max(4096),
    };
    let mut prepared = build_signature_incremental_tail(doc, &spec)?;

    // 3. Stream-hash `/ByteRange` in O(1) RAM (ByteRange is already patched by `finish_for_signature`).
    let digest_kind = digest_kind_for_identity(identity);
    let digest = stream_hash_base_and_tail(
        doc.backing(),
        prepared.tail_pre_contents(),
        prepared.tail_post_contents(),
        digest_kind,
    )?;

    // 4. Build detached CMS / PAdES DER and splice into `/Contents <HEX...>`.
    let cms_der = build_detached_cms_signature(identity, &digest, options.sub_filter.clone())?;
    prepared.patch_signature_der(&cms_der)?;

    // 5. Atomically stream-copy base PDF + final signature tail to destination (O(1) RAM).
    let stamp = atomic_append_copy(
        doc.backing(),
        destination,
        expected_stamp,
        &prepared.tail_bytes,
    )?;
    Ok(stamp)
}

fn stream_hash_base_and_tail(
    backing: &PdfBacking,
    tail_pre: &[u8],
    tail_post: &[u8],
    kind: DigestKind,
) -> Result<Vec<u8>, SecurityError> {
    let mut buf = vec![0u8; STREAM_CHUNK_BYTES];
    match kind {
        DigestKind::Sha384 => {
            let mut h = Sha384::new();
            stream_backing(backing, &mut buf, |chunk| h.update(chunk))?;
            h.update(tail_pre);
            h.update(tail_post);
            Ok(h.finalize().to_vec())
        }
        _ => {
            let mut h = Sha256::new();
            stream_backing(backing, &mut buf, |chunk| h.update(chunk))?;
            h.update(tail_pre);
            h.update(tail_post);
            Ok(h.finalize().to_vec())
        }
    }
}

fn stream_backing(
    backing: &PdfBacking,
    buf: &mut [u8],
    mut on_chunk: impl FnMut(&[u8]),
) -> Result<(), SecurityError> {
    let total = backing.len();
    let mut off = 0u64;
    while off < total {
        let take = (total - off).min(buf.len() as u64) as usize;
        backing.read_exact_at(off, &mut buf[..take])?;
        on_chunk(&buf[..take]);
        off += take as u64;
    }
    Ok(())
}
