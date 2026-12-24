//! Streaming O(1)-RAM PDF CMS/PKCS#7/PAdES cryptographic verifier.

use crate::byte_range::{
    extract_and_validate_gap_contents, stream_hash_byte_range, validate_der_bounds_and_padding,
};
use crate::cert_util::{DigestKind, describe_spki, format_x509_time, verify_signature_with_spki};
use crate::cms_sign::{OID_SIGNING_CERTIFICATE_V1, OID_SIGNING_CERTIFICATE_V2};
use crate::trust::{TrustStore, evaluate_trust};
use cms::cert::CertificateChoices;
use cms::content_info::ContentInfo;
use cms::signed_data::{SignedData, SignerIdentifier, SignerInfo};
use const_oid::ObjectIdentifier;
use der::asn1::OctetString;
use der::{Any, Decode, Encode, Sequence};
use rpg_model::{
    DocMdpPermission, IntegrityStatus, RevisionCoverage, SignatureSubFilter, SignatureVerification,
    TrustStatus,
};
use rpg_pdf::{PdfDocument, RawPdfSignature};
use spki::AlgorithmIdentifierOwned;
use std::time::SystemTime;
use x509_cert::Certificate;
use x509_cert::ext::pkix::SubjectKeyIdentifier;
use x509_cert::ext::pkix::name::GeneralName;
use x509_cert::serial_number::SerialNumber;
use x509_cert::time::Time;

#[derive(Sequence)]
struct EssIssuerSerialParsed {
    issuer: Vec<GeneralName>,
    serial_number: SerialNumber,
}

#[derive(Sequence)]
struct EssCertIdV2Parsed {
    hash_algorithm: Option<AlgorithmIdentifierOwned>,
    cert_hash: OctetString,
    issuer_serial: Option<EssIssuerSerialParsed>,
}

#[derive(Sequence)]
struct SigningCertificateV2Parsed {
    certs: Vec<EssCertIdV2Parsed>,
    _policies: Option<Any>,
}

#[derive(Sequence)]
struct EssCertIdV1Parsed {
    cert_hash: OctetString,
    issuer_serial: Option<EssIssuerSerialParsed>,
}

#[derive(Sequence)]
struct SigningCertificateV1Parsed {
    certs: Vec<EssCertIdV1Parsed>,
    _policies: Option<Any>,
}

/// Cryptographically verify a single extracted PDF digital signature against `doc` and `store`.
#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
pub(crate) fn verify_single_signature(
    doc: &PdfDocument,
    raw: &RawPdfSignature,
    store: &TrustStore,
    now: SystemTime,
) -> SignatureVerification {
    let mut warnings = Vec::new();
    let file_len = doc.backing().len();

    let Some(br) = raw.byte_range else {
        return make_failed(
            raw,
            [0; 4],
            IntegrityStatus::Malformed("Missing or invalid /ByteRange array.".into()),
            RevisionCoverage::WholeFile,
            warnings,
        );
    };

    // 1. Validate ByteRange bounds strictly with overflow-safe arithmetic.
    let [b0, b1, b2, b3] = br;
    let (Some(gap_start), Some(signed_end)) = (b0.checked_add(b1), b2.checked_add(b3)) else {
        return make_failed(
            raw,
            br,
            IntegrityStatus::Malformed("Arithmetic overflow in /ByteRange bounds.".into()),
            RevisionCoverage::WholeFile,
            warnings,
        );
    };
    if b0 != 0 || b1 == 0 || gap_start >= b2 || signed_end > file_len {
        return make_failed(
            raw,
            br,
            IntegrityStatus::Tampered(format!(
                "Invalid /ByteRange [{b0}, {b1}, {b2}, {b3}] for {file_len}-byte PDF."
            )),
            RevisionCoverage::WholeFile,
            warnings,
        );
    }

    let coverage = if signed_end == file_len {
        RevisionCoverage::WholeFile
    } else {
        let doc_mdp_violated = raw.doc_mdp == Some(DocMdpPermission::NoChangesAllowed);
        if doc_mdp_violated {
            warnings.push(
                "DocMDP /P 1 violation: document was modified after a No-Changes certification signature."
                    .into(),
            );
        }
        RevisionCoverage::IncrementalUpdatesAfterSignature { doc_mdp_violated }
    };

    // 2. Reject unsupported /SubFilter profiles explicitly.
    if !matches!(
        raw.sub_filter,
        SignatureSubFilter::AdbePkcs7Detached | SignatureSubFilter::EtsiCadesDetached
    ) {
        return make_failed(
            raw,
            br,
            IntegrityStatus::UnsupportedAlgorithm(format!(
                "Unsupported PDF signature /SubFilter `{}` (supported: adbe.pkcs7.detached, ETSI.CAdES.detached).",
                raw.sub_filter.as_pdf_name()
            )),
            coverage,
            warnings,
        );
    }

    // 3. Strict ByteRange gap inspection (bound to `/Type /Sig` object) & DER padding validation.
    let contents_bytes =
        match extract_and_validate_gap_contents(doc.backing(), doc.is_encrypted(), raw, br) {
            Ok(bytes) => bytes,
            Err(msg) => {
                return make_failed(raw, br, IntegrityStatus::Tampered(msg), coverage, warnings);
            }
        };
    let der_slice = match validate_der_bounds_and_padding(&contents_bytes) {
        Ok(slice) => slice,
        Err(msg) => {
            return make_failed(raw, br, IntegrityStatus::Tampered(msg), coverage, warnings);
        }
    };

    // 4. Parse CMS ContentInfo -> SignedData (detached, single SignerInfo).
    let signed_data = match parse_detached_signed_data(der_slice) {
        Ok(sd) => sd,
        Err(msg) => {
            return make_failed(raw, br, IntegrityStatus::Malformed(msg), coverage, warnings);
        }
    };

    let signer_info = &signed_data.signer_infos.0.as_slice()[0];
    let embedded_certs = extract_embedded_certs(&signed_data);
    let Some(signer_cert) = find_signer_cert(signer_info, &embedded_certs) else {
        return make_failed(
            raw,
            br,
            IntegrityStatus::Malformed(
                "Signer certificate not found in CMS SignedData certificates set.".into(),
            ),
            coverage,
            warnings,
        );
    };

    // 5. Evaluate X.509 trust chain & derive authenticated signer identity from certificate CN first.
    let (trust, cert_chain, trust_warnings) =
        evaluate_trust(&signer_cert, &embedded_certs, store, now);
    warnings.extend(trust_warnings);

    let signer_name = cert_chain
        .first()
        .map(|c| c.subject.clone())
        .or_else(|| raw.name.clone())
        .unwrap_or_else(|| "Unknown Signer".to_owned());
    let issuer_name = cert_chain
        .first()
        .map(|c| c.issuer.clone())
        .unwrap_or_else(|| "Unknown Issuer".to_owned());
    let signature_algorithm = describe_spki(&signer_cert.tbs_certificate.subject_public_key_info);

    let mut report = make_base_report(raw, br, coverage, trust, cert_chain);
    report.signer_name = signer_name;
    report.issuer_name = issuer_name;
    report.signature_algorithm = signature_algorithm;

    // 6. Stream PDF ByteRange into declared digest algorithm (O(1) RAM).
    let Some(digest_kind) = DigestKind::from_oid(signer_info.digest_alg.oid) else {
        let alg_str = signer_info.digest_alg.oid.to_string();
        report.digest_algorithm = alg_str.clone();
        report.integrity = IntegrityStatus::UnsupportedAlgorithm(format!(
            "Unsupported or weak CMS digest OID `{alg_str}`."
        ));
        report.warnings = warnings;
        return report;
    };
    report.digest_algorithm = if digest_kind == DigestKind::Sha1 {
        warnings.push("Legacy SHA-1 digest algorithm detected (cryptographically weak).".into());
        "SHA-1 (weak)".to_owned()
    } else {
        digest_kind.label().to_owned()
    };

    let computed_digest = match stream_hash_byte_range(doc.backing(), br, digest_kind) {
        Ok(d) => d,
        Err(msg) => {
            report.integrity = IntegrityStatus::Malformed(msg);
            report.warnings = warnings;
            return report;
        }
    };

    // 7. Verify CMS SignerInfo signedAttrs + messageDigest + contentType + PAdES ESSCertIDv2 + signature.
    let (integrity, cms_time, cms_warnings) = verify_signer_info(
        signer_info,
        &signer_cert,
        signed_data.encap_content_info.econtent_type,
        digest_kind,
        &computed_digest,
        &raw.sub_filter,
    );
    warnings.extend(cms_warnings);
    report.signing_time = raw.signing_time.clone().or(cms_time);
    report.integrity = integrity;
    report.warnings = warnings;
    report
}

fn parse_detached_signed_data(der_slice: &[u8]) -> Result<SignedData, String> {
    let ci = ContentInfo::from_der(der_slice)
        .map_err(|_| "Failed to parse CMS ContentInfo DER.".to_owned())?;
    if ci.content_type != const_oid::db::rfc5911::ID_SIGNED_DATA {
        return Err(format!(
            "CMS ContentInfo type `{}` is not id-signedData.",
            ci.content_type
        ));
    }
    let sd_der = ci
        .content
        .to_der()
        .map_err(|_| "Failed to extract CMS SignedData body.".to_owned())?;
    let sd = SignedData::from_der(&sd_der)
        .map_err(|_| "Failed to decode CMS SignedData ASN.1.".to_owned())?;
    if sd.encap_content_info.econtent.is_some() {
        return Err(
            "Detached PDF CMS SignedData unexpectedly embeds encapsulated eContent.".to_owned(),
        );
    }
    let n = sd.signer_infos.0.as_slice().len();
    if n != 1 {
        return Err(format!(
            "Detached PDF CMS SignedData must contain exactly 1 SignerInfo (found {n})."
        ));
    }
    Ok(sd)
}

#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
fn verify_signer_info(
    signer_info: &SignerInfo,
    signer_cert: &Certificate,
    econtent_type: ObjectIdentifier,
    digest_kind: DigestKind,
    computed_digest: &[u8],
    sub_filter: &SignatureSubFilter,
) -> (IntegrityStatus, Option<String>, Vec<String>) {
    let mut warnings = Vec::new();
    let mut cms_time = None;

    let Some(signed_attrs) = &signer_info.signed_attrs else {
        return (
            IntegrityStatus::Malformed(
                "CMS SignerInfo lacks signedAttrs (required for PKCS#7/PAdES).".into(),
            ),
            None,
            warnings,
        );
    };

    let mut md_count = 0usize;
    let mut ct_count = 0usize;
    let mut sc_count = 0usize;

    for attr in signed_attrs.iter() {
        if attr.oid == const_oid::db::rfc5911::ID_MESSAGE_DIGEST {
            md_count += 1;
            if md_count > 1 || attr.values.len() != 1 {
                return (
                    IntegrityStatus::Malformed(
                        "Duplicate or multi-valued messageDigest signed attribute.".into(),
                    ),
                    cms_time,
                    warnings,
                );
            }
            let Some(val) = attr.values.iter().next() else {
                return (
                    IntegrityStatus::Malformed("Empty messageDigest attribute.".into()),
                    cms_time,
                    warnings,
                );
            };
            let Ok(oct) = val.to_der().and_then(|d| OctetString::from_der(&d)) else {
                return (
                    IntegrityStatus::Malformed("Malformed messageDigest OCTET STRING.".into()),
                    cms_time,
                    warnings,
                );
            };
            if oct.as_bytes() != computed_digest {
                return (
                    IntegrityStatus::Tampered(
                        "ByteRange digest mismatch: PDF bytes were modified after signing.".into(),
                    ),
                    cms_time,
                    warnings,
                );
            }
        } else if attr.oid == const_oid::db::rfc5911::ID_CONTENT_TYPE {
            ct_count += 1;
            if ct_count > 1 || attr.values.len() != 1 {
                return (
                    IntegrityStatus::Malformed(
                        "Duplicate or multi-valued contentType signed attribute.".into(),
                    ),
                    cms_time,
                    warnings,
                );
            }
            let Some(val) = attr.values.iter().next() else {
                return (
                    IntegrityStatus::Malformed("Empty contentType attribute.".into()),
                    cms_time,
                    warnings,
                );
            };
            let Ok(oid) = val.to_der().and_then(|d| ObjectIdentifier::from_der(&d)) else {
                return (
                    IntegrityStatus::Malformed("Malformed contentType OID.".into()),
                    cms_time,
                    warnings,
                );
            };
            if oid != econtent_type {
                return (
                    IntegrityStatus::Tampered(
                        "contentType attribute disagrees with encapsulated content type.".into(),
                    ),
                    cms_time,
                    warnings,
                );
            }
        } else if attr.oid == const_oid::db::rfc5911::ID_SIGNING_TIME {
            if let Some(val) = attr.values.iter().next()
                && let Ok(t) = val.to_der().and_then(|d| Time::from_der(&d))
            {
                cms_time = Some(format_x509_time(&t));
            }
        } else if attr.oid == OID_SIGNING_CERTIFICATE_V2 || attr.oid == OID_SIGNING_CERTIFICATE_V1 {
            sc_count += 1;
            if sc_count > 1 || attr.values.len() != 1 {
                return (
                    IntegrityStatus::Malformed(
                        "Duplicate or multi-valued signingCertificate attribute.".into(),
                    ),
                    cms_time,
                    warnings,
                );
            }
            let res = if attr.oid == OID_SIGNING_CERTIFICATE_V2 {
                verify_signing_cert_v2(attr, signer_cert)
            } else {
                verify_signing_cert_v1(attr, signer_cert)
            };
            match res {
                Ok(true) => {}
                Ok(false) => {
                    return (
                        IntegrityStatus::Tampered(
                            "PAdES signingCertificate hash or IssuerSerial mismatches signer cert."
                                .into(),
                        ),
                        cms_time,
                        warnings,
                    );
                }
                Err(msg) => return (IntegrityStatus::Malformed(msg), cms_time, warnings),
            }
        }
    }

    if md_count != 1 || ct_count != 1 {
        return (
            IntegrityStatus::Malformed(
                "CMS signedAttrs missing required messageDigest or contentType.".into(),
            ),
            cms_time,
            warnings,
        );
    }
    if *sub_filter == SignatureSubFilter::EtsiCadesDetached && sc_count == 0 {
        warnings.push(
            "PAdES signature (`ETSI.CAdES.detached`) is missing RFC 5035 signingCertificateV2."
                .into(),
        );
    }

    // Re-encode SignedAttributes with canonical `SET OF` (0x31) tag per RFC 5652 §5.4.
    let Ok(signed_attrs_der) = signed_attrs.to_der() else {
        return (
            IntegrityStatus::Malformed("Failed to encode CMS signedAttrs to DER.".into()),
            cms_time,
            warnings,
        );
    };

    match verify_signature_with_spki(
        &signer_cert.tbs_certificate.subject_public_key_info,
        &signer_info.signature_algorithm,
        Some(digest_kind),
        &signed_attrs_der,
        signer_info.signature.as_bytes(),
    ) {
        Ok(true) => (IntegrityStatus::Valid, cms_time, warnings),
        Ok(false) => (
            IntegrityStatus::Tampered(
                "Cryptographic signature verification failed against signer public key.".into(),
            ),
            cms_time,
            warnings,
        ),
        Err(e) => (
            IntegrityStatus::UnsupportedAlgorithm(format!("{e}")),
            cms_time,
            warnings,
        ),
    }
}

fn verify_signing_cert_v2(
    attr: &x509_cert::attr::Attribute,
    signer_cert: &Certificate,
) -> Result<bool, String> {
    let val = attr
        .values
        .iter()
        .next()
        .ok_or_else(|| "Empty SigningCertificateV2 attribute.".to_owned())?;
    let val_der = val
        .to_der()
        .map_err(|e| format!("SigningCertificateV2 DER encode: {e}"))?;
    let scv2 = SigningCertificateV2Parsed::from_der(&val_der)
        .map_err(|e| format!("Malformed SigningCertificateV2 ASN.1: {e}"))?;
    let first = scv2
        .certs
        .first()
        .ok_or_else(|| "SigningCertificateV2 contains no ESSCertIDv2 entries.".to_owned())?;
    let alg = match &first.hash_algorithm {
        None => DigestKind::Sha256,
        Some(a) => DigestKind::from_oid(a.oid)
            .ok_or_else(|| format!("Unsupported ESSCertIDv2 digest OID `{}`.", a.oid))?,
    };
    let cert_der = signer_cert
        .to_der()
        .map_err(|e| format!("Signer cert DER encode: {e}"))?;
    if first.cert_hash.as_bytes() != alg.hash_slice(&cert_der).as_slice() {
        return Ok(false);
    }
    if let Some(is) = &first.issuer_serial
        && !issuer_serial_matches(is, signer_cert)
    {
        return Ok(false);
    }
    Ok(true)
}

fn verify_signing_cert_v1(
    attr: &x509_cert::attr::Attribute,
    signer_cert: &Certificate,
) -> Result<bool, String> {
    let val = attr
        .values
        .iter()
        .next()
        .ok_or_else(|| "Empty SigningCertificate attribute.".to_owned())?;
    let val_der = val
        .to_der()
        .map_err(|e| format!("SigningCertificate DER encode: {e}"))?;
    let scv1 = SigningCertificateV1Parsed::from_der(&val_der)
        .map_err(|e| format!("Malformed SigningCertificate ASN.1: {e}"))?;
    let first = scv1
        .certs
        .first()
        .ok_or_else(|| "SigningCertificate contains no ESSCertID entries.".to_owned())?;
    let cert_der = signer_cert
        .to_der()
        .map_err(|e| format!("Signer cert DER encode: {e}"))?;
    if first.cert_hash.as_bytes() != DigestKind::Sha1.hash_slice(&cert_der).as_slice() {
        return Ok(false);
    }
    if let Some(is) = &first.issuer_serial
        && !issuer_serial_matches(is, signer_cert)
    {
        return Ok(false);
    }
    Ok(true)
}

fn issuer_serial_matches(is: &EssIssuerSerialParsed, cert: &Certificate) -> bool {
    if is.serial_number != cert.tbs_certificate.serial_number {
        return false;
    }
    is.issuer.iter().any(|gn| match gn {
        GeneralName::DirectoryName(dn) => *dn == cert.tbs_certificate.issuer,
        _ => false,
    })
}

fn extract_embedded_certs(sd: &SignedData) -> Vec<Certificate> {
    let Some(cert_set) = &sd.certificates else {
        return Vec::new();
    };
    cert_set
        .0
        .iter()
        .filter_map(|choice| match choice {
            CertificateChoices::Certificate(c) => Some(c.clone()),
            _ => None,
        })
        .collect()
}

fn find_signer_cert(si: &SignerInfo, certs: &[Certificate]) -> Option<Certificate> {
    match &si.sid {
        SignerIdentifier::IssuerAndSerialNumber(ias) => certs
            .iter()
            .find(|c| {
                c.tbs_certificate.issuer == ias.issuer
                    && c.tbs_certificate.serial_number == ias.serial_number
            })
            .cloned(),
        SignerIdentifier::SubjectKeyIdentifier(ski) => certs
            .iter()
            .find(|c| {
                c.tbs_certificate.extensions.as_ref().is_some_and(|exts| {
                    exts.iter().any(|ext| {
                        ext.extn_id == const_oid::db::rfc5280::ID_CE_SUBJECT_KEY_IDENTIFIER
                            && SubjectKeyIdentifier::from_der(ext.extn_value.as_bytes())
                                .is_ok_and(|parsed| parsed.0.as_bytes() == ski.0.as_bytes())
                    })
                })
            })
            .cloned(),
    }
}

fn make_base_report(
    raw: &RawPdfSignature,
    byte_range: [u64; 4],
    coverage: RevisionCoverage,
    trust: TrustStatus,
    cert_chain: Vec<rpg_model::CertSummary>,
) -> SignatureVerification {
    SignatureVerification {
        field_name: raw.field_name.clone(),
        signer_name: raw
            .name
            .clone()
            .unwrap_or_else(|| "Unknown Signer".to_owned()),
        issuer_name: "Unknown".to_owned(),
        signing_time: raw.signing_time.clone(),
        reason: raw.reason.clone(),
        location: raw.location.clone(),
        sub_filter: raw.sub_filter.clone(),
        digest_algorithm: "Unknown".to_owned(),
        signature_algorithm: "Unknown".to_owned(),
        byte_range,
        coverage,
        integrity: IntegrityStatus::Malformed("Unverified".into()),
        trust,
        warnings: Vec::new(),
        cert_chain,
        doc_mdp: raw.doc_mdp,
        widget: raw.widget,
    }
}

fn make_failed(
    raw: &RawPdfSignature,
    byte_range: [u64; 4],
    integrity: IntegrityStatus,
    coverage: RevisionCoverage,
    warnings: Vec<String>,
) -> SignatureVerification {
    let mut rep = make_base_report(
        raw,
        byte_range,
        coverage,
        TrustStatus::UntrustedChain("Certificate unavailable due to verification error.".into()),
        Vec::new(),
    );
    rep.integrity = integrity;
    rep.warnings = warnings;
    rep
}
