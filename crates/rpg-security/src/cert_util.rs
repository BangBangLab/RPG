//! Pure-Rust X.509 certificate inspection, RFC 5280 extension checks, RSA/PSS/ECDSA
//! signature verification, and time formatting helpers.

use crate::error::SecurityError;
use const_oid::ObjectIdentifier;
use der::{DateTime, Decode, Encode, Sequence, Tag, Tagged, oid::db::rfc5912};
use p256::ecdsa::signature::hazmat::PrehashVerifier as _;
use rpg_model::CertSummary;
use rsa::pkcs8::DecodePublicKey as _;
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha384, Sha512};
use signature::Verifier as _;
use spki::{AlgorithmIdentifierOwned, SubjectPublicKeyInfoOwned};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use x509_cert::Certificate;
use x509_cert::ext::pkix::{BasicConstraints, KeyUsage, KeyUsages};
use x509_cert::name::Name;
use x509_cert::time::Time;

/// OID for `rsaEncryption` (`1.2.840.113549.1.1.1`).
pub(crate) const OID_RSA_ENCRYPTION: ObjectIdentifier = rfc5912::RSA_ENCRYPTION;
/// OID for `id-RSASSA-PSS` (`1.2.840.113549.1.1.10`).
pub(crate) const OID_RSASSA_PSS: ObjectIdentifier =
    ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.10");
/// OID for `id-mgf1` (`1.2.840.113549.1.1.8`).
const OID_MGF1: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.8");
/// OID for `sha1WithRSAEncryption` (`1.2.840.113549.1.1.5`).
pub(crate) const OID_SHA1_WITH_RSA: ObjectIdentifier = rfc5912::SHA_1_WITH_RSA_ENCRYPTION;
/// OID for `sha256WithRSAEncryption` (`1.2.840.113549.1.1.11`).
pub(crate) const OID_SHA256_WITH_RSA: ObjectIdentifier = rfc5912::SHA_256_WITH_RSA_ENCRYPTION;
/// OID for `sha384WithRSAEncryption` (`1.2.840.113549.1.1.12`).
pub(crate) const OID_SHA384_WITH_RSA: ObjectIdentifier = rfc5912::SHA_384_WITH_RSA_ENCRYPTION;
/// OID for `sha512WithRSAEncryption` (`1.2.840.113549.1.1.13`).
pub(crate) const OID_SHA512_WITH_RSA: ObjectIdentifier = rfc5912::SHA_512_WITH_RSA_ENCRYPTION;
/// OID for `id-ecPublicKey` (`1.2.840.10045.2.1`).
pub(crate) const OID_EC_PUBLIC_KEY: ObjectIdentifier = rfc5912::ID_EC_PUBLIC_KEY;
/// OID for `ecdsa-with-SHA256` (`1.2.840.10045.4.3.2`).
pub(crate) const OID_ECDSA_SHA256: ObjectIdentifier = rfc5912::ECDSA_WITH_SHA_256;
/// OID for `ecdsa-with-SHA384` (`1.2.840.10045.4.3.3`).
pub(crate) const OID_ECDSA_SHA384: ObjectIdentifier = rfc5912::ECDSA_WITH_SHA_384;
/// OID for `ecdsa-with-SHA512` (`1.2.840.10045.4.3.4`).
pub(crate) const OID_ECDSA_SHA512: ObjectIdentifier = rfc5912::ECDSA_WITH_SHA_512;
/// OID for `ecdsa-with-SHA1` (`1.2.840.10045.4.1`).
pub(crate) const OID_ECDSA_SHA1: ObjectIdentifier =
    ObjectIdentifier::new_unwrap("1.2.840.10045.4.1");
/// OID for `secp256r1` / P-256 (`1.2.840.10045.3.1.7`).
pub(crate) const OID_SECP256R1: ObjectIdentifier = rfc5912::SECP_256_R_1;
/// OID for `secp384r1` / P-384 (`1.3.132.0.34`).
pub(crate) const OID_SECP384R1: ObjectIdentifier = rfc5912::SECP_384_R_1;
/// OID for `id-sha1` (`1.3.14.3.2.26`).
pub(crate) const OID_SHA1: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.14.3.2.26");
/// OID for `id-sha256` (`2.16.840.1.101.3.4.2.1`).
pub(crate) const OID_SHA256: ObjectIdentifier =
    ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.2.1");
/// OID for `id-sha384` (`2.16.840.1.101.3.4.2.2`).
pub(crate) const OID_SHA384: ObjectIdentifier =
    ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.2.2");
/// OID for `id-sha512` (`2.16.840.1.101.3.4.2.3`).
pub(crate) const OID_SHA512: ObjectIdentifier =
    ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.2.3");

/// RFC 4055 `RSASSA-PSS-params`.
#[derive(Sequence)]
struct RsaSsaPssParams {
    #[asn1(context_specific = "0", tag_mode = "EXPLICIT", optional = "true")]
    hash_algorithm: Option<AlgorithmIdentifierOwned>,
    #[asn1(context_specific = "1", tag_mode = "EXPLICIT", optional = "true")]
    mask_gen_algorithm: Option<AlgorithmIdentifierOwned>,
    #[asn1(context_specific = "2", tag_mode = "EXPLICIT", optional = "true")]
    salt_length: Option<u32>,
    #[asn1(context_specific = "3", tag_mode = "EXPLICIT", optional = "true")]
    trailer_field: Option<u32>,
}

/// Digest algorithm kinds supported by RPG signature verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DigestKind {
    Sha1,
    Sha256,
    Sha384,
    Sha512,
}

impl DigestKind {
    pub(crate) fn from_oid(oid: ObjectIdentifier) -> Option<Self> {
        if oid == OID_SHA256 {
            Some(Self::Sha256)
        } else if oid == OID_SHA384 {
            Some(Self::Sha384)
        } else if oid == OID_SHA512 {
            Some(Self::Sha512)
        } else if oid == OID_SHA1 {
            Some(Self::Sha1)
        } else {
            None
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Sha1 => "SHA-1",
            Self::Sha256 => "SHA-256",
            Self::Sha384 => "SHA-384",
            Self::Sha512 => "SHA-512",
        }
    }

    pub(crate) fn hash_slice(self, data: &[u8]) -> Vec<u8> {
        match self {
            Self::Sha1 => Sha1::digest(data).to_vec(),
            Self::Sha256 => Sha256::digest(data).to_vec(),
            Self::Sha384 => Sha384::digest(data).to_vec(),
            Self::Sha512 => Sha512::digest(data).to_vec(),
        }
    }
}

/// Convert an X.509 [`Certificate`] into a UI/JSON-ready [`CertSummary`].
pub fn cert_summary(cert: &Certificate) -> CertSummary {
    let tbs = &cert.tbs_certificate;
    let subject = extract_rdn_attr(&tbs.subject, const_oid::db::rfc4519::CN)
        .unwrap_or_else(|| tbs.subject.to_string());
    let issuer = extract_rdn_attr(&tbs.issuer, const_oid::db::rfc4519::CN)
        .unwrap_or_else(|| tbs.issuer.to_string());

    let der_bytes = cert.to_der().unwrap_or_default();
    let fp = Sha256::digest(&der_bytes);
    let sha256_fingerprint = format_colon_hex(&fp);
    let serial_hex = format_plain_hex(tbs.serial_number.as_bytes());
    let is_ca = cert_basic_constraints(cert)
        .ok()
        .flatten()
        .is_some_and(|bc| bc.ca);

    CertSummary {
        subject,
        issuer,
        serial_hex,
        not_before: format_x509_time(&tbs.validity.not_before),
        not_after: format_x509_time(&tbs.validity.not_after),
        sha256_fingerprint,
        is_ca,
    }
}

/// Extract the first matching RDN attribute string (UTF-8 or UTF-16BE `BMPString`) from a [`Name`].
pub(crate) fn extract_rdn_attr(name: &Name, attr_oid: ObjectIdentifier) -> Option<String> {
    for rdn in name.0.iter() {
        for atv in rdn.0.iter() {
            if atv.oid != attr_oid {
                continue;
            }
            let decoded = if atv.value.tag() == Tag::BmpString {
                let bytes = atv.value.value();
                let (pairs, rem) = bytes.as_chunks::<2>();
                if rem.is_empty() {
                    let units: Vec<u16> = pairs
                        .iter()
                        .map(|&[hi, lo]| u16::from_be_bytes([hi, lo]))
                        .collect();
                    String::from_utf16(&units).ok()
                } else {
                    None
                }
            } else {
                std::str::from_utf8(atv.value.value())
                    .ok()
                    .map(str::to_owned)
            };
            if let Some(s) = decoded {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_owned());
                }
            }
        }
    }
    None
}

/// Parse `BasicConstraints` strictly (returns `Err(())` on malformed DER — fail CLOSED).
pub(crate) fn cert_basic_constraints(cert: &Certificate) -> Result<Option<BasicConstraints>, ()> {
    let Some(exts) = &cert.tbs_certificate.extensions else {
        return Ok(None);
    };
    for ext in exts {
        if ext.extn_id == const_oid::db::rfc5280::ID_CE_BASIC_CONSTRAINTS {
            return BasicConstraints::from_der(ext.extn_value.as_bytes())
                .map(Some)
                .map_err(|_| ());
        }
    }
    Ok(None)
}

/// Check `KeyUsage` for CA certificate signing (returns `Err(())` on malformed DER — fail CLOSED).
pub(crate) fn cert_allows_cert_sign(cert: &Certificate) -> Result<bool, ()> {
    let Some(exts) = &cert.tbs_certificate.extensions else {
        return Ok(true);
    };
    for ext in exts {
        if ext.extn_id == const_oid::db::rfc5280::ID_CE_KEY_USAGE {
            let ku = KeyUsage::from_der(ext.extn_value.as_bytes()).map_err(|_| ())?;
            return Ok(ku.0.contains(KeyUsages::KeyCertSign));
        }
    }
    Ok(true)
}

/// Check `KeyUsage` for end-entity PDF document signing (`DigitalSignature` or `NonRepudiation`).
pub(crate) fn cert_allows_document_signing(cert: &Certificate) -> Result<bool, ()> {
    let Some(exts) = &cert.tbs_certificate.extensions else {
        return Ok(true);
    };
    for ext in exts {
        if ext.extn_id == const_oid::db::rfc5280::ID_CE_KEY_USAGE {
            let ku = KeyUsage::from_der(ext.extn_value.as_bytes()).map_err(|_| ())?;
            return Ok(ku.0.contains(KeyUsages::DigitalSignature)
                || ku.0.contains(KeyUsages::NonRepudiation));
        }
    }
    Ok(true)
}

/// RFC 5280 §4.2: return the first unrecognized critical extension OID (must fail closed).
pub(crate) fn cert_unhandled_critical_ext(cert: &Certificate) -> Option<ObjectIdentifier> {
    let exts = cert.tbs_certificate.extensions.as_ref()?;
    for ext in exts {
        if !ext.critical {
            continue;
        }
        let oid = ext.extn_id;
        let known = oid == const_oid::db::rfc5280::ID_CE_BASIC_CONSTRAINTS
            || oid == const_oid::db::rfc5280::ID_CE_KEY_USAGE
            || oid == const_oid::db::rfc5280::ID_CE_EXT_KEY_USAGE
            || oid == const_oid::db::rfc5280::ID_CE_SUBJECT_KEY_IDENTIFIER
            || oid == const_oid::db::rfc5280::ID_CE_AUTHORITY_KEY_IDENTIFIER
            || oid == const_oid::db::rfc5280::ID_CE_SUBJECT_ALT_NAME;
        if !known {
            return Some(oid);
        }
    }
    None
}

/// Collect weak-cryptography warnings for a certificate (SHA-1 cert signature or RSA < 2048 bits).
pub(crate) fn cert_weakness_warnings(cert: &Certificate) -> Vec<String> {
    let mut warnings = Vec::new();
    let alg = cert.signature_algorithm.oid;
    if alg == OID_SHA1_WITH_RSA || alg == OID_ECDSA_SHA1 {
        warnings.push(format!(
            "Certificate `{}` uses legacy SHA-1 signature algorithm.",
            cert_summary(cert).subject
        ));
    }
    if cert.tbs_certificate.subject_public_key_info.algorithm.oid == OID_RSA_ENCRYPTION
        && let Ok(der) = cert.tbs_certificate.subject_public_key_info.to_der()
        && let Ok(pk) = rsa::RsaPublicKey::from_public_key_der(&der)
    {
        let bits = rsa::traits::PublicKeyParts::size(&pk) * 8;
        if bits < 2048 {
            warnings.push(format!(
                "Certificate `{}` uses weak RSA-{bits} key (< 2048 bits).",
                cert_summary(cert).subject
            ));
        }
    }
    warnings
}

/// Convert an X.509 [`Time`] to a [`SystemTime`].
pub(crate) fn x509_time_to_system_time(t: &Time) -> SystemTime {
    let dt = match t {
        Time::UtcTime(u) => u.to_date_time(),
        Time::GeneralTime(g) => g.to_date_time(),
    };
    UNIX_EPOCH + Duration::from_secs(dt.unix_duration().as_secs())
}

/// Format an X.509 [`Time`] as `YYYY-MM-DDTHH:MM:SSZ`.
pub(crate) fn format_x509_time(t: &Time) -> String {
    let dt = match t {
        Time::UtcTime(u) => u.to_date_time(),
        Time::GeneralTime(g) => g.to_date_time(),
    };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        dt.year(),
        dt.month(),
        dt.day(),
        dt.hour(),
        dt.minutes(),
        dt.seconds()
    )
}

/// Format `now` as `(pdf_date "D:YYYYMMDDHHMMSSZ", display_date "YYYY-MM-DD HH:MM UTC")`.
pub(crate) fn format_pdf_and_display_time(now: SystemTime) -> (String, String) {
    let dt = DateTime::from_system_time(now)
        .or_else(|_| DateTime::from_unix_duration(Duration::ZERO))
        .unwrap_or_else(|_| {
            DateTime::new(1970, 1, 1, 0, 0, 0)
                .ok()
                .unwrap_or_else(|| unreachable!())
        });
    let pdf = format!(
        "D:{:04}{:02}{:02}{:02}{:02}{:02}Z",
        dt.year(),
        dt.month(),
        dt.day(),
        dt.hour(),
        dt.minutes(),
        dt.seconds()
    );
    let display = format!(
        "{:04}-{:02}-{:02} {:02}:{:02} UTC",
        dt.year(),
        dt.month(),
        dt.day(),
        dt.hour(),
        dt.minutes()
    );
    (pdf, display)
}

/// Human-readable description of an X.509 SubjectPublicKeyInfo (e.g. `RSA-2048`, `ECDSA P-256`).
pub(crate) fn describe_spki(spki: &SubjectPublicKeyInfoOwned) -> String {
    let alg = spki.algorithm.oid;
    if alg == OID_RSA_ENCRYPTION || alg == OID_RSASSA_PSS {
        if let Ok(der) = spki.to_der()
            && let Ok(pk) = rsa::RsaPublicKey::from_public_key_der(&der)
        {
            return format!("RSA-{}", rsa::traits::PublicKeyParts::size(&pk) * 8);
        }
        return "RSA".to_owned();
    }
    if alg == OID_EC_PUBLIC_KEY {
        if let Some(params) = &spki.algorithm.parameters
            && let Ok(curve_oid) = ObjectIdentifier::from_der(&params.to_der().unwrap_or_default())
        {
            if curve_oid == OID_SECP256R1 {
                return "ECDSA P-256".to_owned();
            }
            if curve_oid == OID_SECP384R1 {
                return "ECDSA P-384".to_owned();
            }
        }
        return "ECDSA".to_owned();
    }
    format!("OID({alg})")
}

/// Verify that `child`'s TBSCertificate signature was produced by `issuer`'s public key.
pub(crate) fn verify_cert_signature_by_issuer(
    child: &Certificate,
    issuer: &Certificate,
) -> Result<bool, SecurityError> {
    let tbs_der = child
        .tbs_certificate
        .to_der()
        .map_err(|e| SecurityError::Certificate(format!("TBSCertificate DER encode: {e}")))?;
    verify_signature_with_spki(
        &issuer.tbs_certificate.subject_public_key_info,
        &child.signature_algorithm,
        None,
        &tbs_der,
        child.signature.raw_bytes(),
    )
}

/// Verify a signature over `message` using `spki` and `sig_alg` (enforcing `digest_hint` agreement).
pub(crate) fn verify_signature_with_spki(
    spki: &SubjectPublicKeyInfoOwned,
    sig_alg: &AlgorithmIdentifierOwned,
    digest_hint: Option<DigestKind>,
    message: &[u8],
    sig_bytes: &[u8],
) -> Result<bool, SecurityError> {
    let spki_der = spki
        .to_der()
        .map_err(|e| SecurityError::Crypto(format!("SPKI DER encode: {e}")))?;
    let alg_oid = sig_alg.oid;

    // 1. RSA PKCS#1 v1.5
    if alg_oid == OID_SHA256_WITH_RSA
        || alg_oid == OID_SHA384_WITH_RSA
        || alg_oid == OID_SHA512_WITH_RSA
        || alg_oid == OID_SHA1_WITH_RSA
        || alg_oid == OID_RSA_ENCRYPTION
    {
        let pub_key = rsa::RsaPublicKey::from_public_key_der(&spki_der)
            .map_err(|e| SecurityError::Crypto(format!("invalid RSA public key: {e}")))?;
        let Ok(sig) = rsa::pkcs1v15::Signature::try_from(sig_bytes) else {
            return Ok(false);
        };
        let digest = resolve_explicit_or_hint_digest(
            alg_oid,
            digest_hint,
            OID_RSA_ENCRYPTION,
            OID_SHA1_WITH_RSA,
            OID_SHA256_WITH_RSA,
            OID_SHA384_WITH_RSA,
            OID_SHA512_WITH_RSA,
        )?;
        let ok = match digest {
            DigestKind::Sha256 => rsa::pkcs1v15::VerifyingKey::<Sha256>::new(pub_key)
                .verify(message, &sig)
                .is_ok(),
            DigestKind::Sha384 => rsa::pkcs1v15::VerifyingKey::<Sha384>::new(pub_key)
                .verify(message, &sig)
                .is_ok(),
            DigestKind::Sha512 => rsa::pkcs1v15::VerifyingKey::<Sha512>::new(pub_key)
                .verify(message, &sig)
                .is_ok(),
            DigestKind::Sha1 => rsa::pkcs1v15::VerifyingKey::<Sha1>::new(pub_key)
                .verify(message, &sig)
                .is_ok(),
        };
        return Ok(ok);
    }

    // 2. RSA-PSS (full RFC 4055 RSASSA-PSS-params parsing)
    if alg_oid == OID_RSASSA_PSS {
        return verify_rsa_pss(&spki_der, sig_alg, digest_hint, message, sig_bytes);
    }

    // 3. ECDSA P-256 / P-384
    if alg_oid == OID_ECDSA_SHA256
        || alg_oid == OID_ECDSA_SHA384
        || alg_oid == OID_ECDSA_SHA512
        || alg_oid == OID_ECDSA_SHA1
        || alg_oid == OID_EC_PUBLIC_KEY
    {
        let digest = resolve_explicit_or_hint_digest(
            alg_oid,
            digest_hint,
            OID_EC_PUBLIC_KEY,
            OID_ECDSA_SHA1,
            OID_ECDSA_SHA256,
            OID_ECDSA_SHA384,
            OID_ECDSA_SHA512,
        )?;
        let prehash = digest.hash_slice(message);

        if let Ok(vk) = p256::ecdsa::VerifyingKey::from_public_key_der(&spki_der) {
            let Ok(sig) = p256::ecdsa::DerSignature::from_bytes(sig_bytes) else {
                return Ok(false);
            };
            return Ok(vk.verify_prehash(&prehash, &sig).is_ok());
        }
        if let Ok(vk) = p384::ecdsa::VerifyingKey::from_public_key_der(&spki_der) {
            let Ok(sig) = p384::ecdsa::DerSignature::from_bytes(sig_bytes) else {
                return Ok(false);
            };
            return Ok(vk.verify_prehash(&prehash, &sig).is_ok());
        }
        return Err(SecurityError::Crypto(
            "unsupported EC curve (supported: NIST P-256, P-384)".into(),
        ));
    }

    Err(SecurityError::Crypto(format!(
        "unsupported signature algorithm OID: {alg_oid}"
    )))
}

fn verify_rsa_pss(
    spki_der: &[u8],
    sig_alg: &AlgorithmIdentifierOwned,
    digest_hint: Option<DigestKind>,
    message: &[u8],
    sig_bytes: &[u8],
) -> Result<bool, SecurityError> {
    let pub_key = rsa::RsaPublicKey::from_public_key_der(spki_der)
        .map_err(|e| SecurityError::Crypto(format!("invalid RSA public key: {e}")))?;
    let Ok(sig) = rsa::pss::Signature::try_from(sig_bytes) else {
        return Ok(false);
    };

    let (digest, salt_len) = if let Some(params_any) = &sig_alg.parameters {
        let p_der = params_any
            .to_der()
            .map_err(|e| SecurityError::Crypto(format!("RSASSA-PSS-params DER: {e}")))?;
        let params = RsaSsaPssParams::from_der(&p_der)
            .map_err(|e| SecurityError::Crypto(format!("invalid RSASSA-PSS-params: {e}")))?;
        if params.trailer_field.unwrap_or(1) != 1 {
            return Err(SecurityError::Crypto(
                "unsupported RSASSA-PSS trailerField (expected 1)".into(),
            ));
        }
        let hash = match &params.hash_algorithm {
            Some(alg) => DigestKind::from_oid(alg.oid).ok_or_else(|| {
                SecurityError::Crypto(format!("unsupported PSS hash {}", alg.oid))
            })?,
            None => DigestKind::Sha1, // RFC 4055 §3.1 DEFAULT sha1
        };
        if let Some(mgf) = &params.mask_gen_algorithm {
            if mgf.oid != OID_MGF1 {
                return Err(SecurityError::Crypto(format!(
                    "unsupported PSS MGF OID {}",
                    mgf.oid
                )));
            }
            if let Some(mgf_p) = &mgf.parameters {
                let mp_der = mgf_p
                    .to_der()
                    .map_err(|e| SecurityError::Crypto(format!("MGF1 params DER: {e}")))?;
                let mgf_hash = AlgorithmIdentifierOwned::from_der(&mp_der)
                    .map_err(|e| SecurityError::Crypto(format!("invalid MGF1 hash alg: {e}")))?;
                let mgf_kind = DigestKind::from_oid(mgf_hash.oid).ok_or_else(|| {
                    SecurityError::Crypto(format!("unsupported MGF1 hash {}", mgf_hash.oid))
                })?;
                if mgf_kind != hash {
                    return Err(SecurityError::Crypto(
                        "RSASSA-PSS hashAlgorithm and MGF1 hashAlgorithm mismatch".into(),
                    ));
                }
            }
        }
        let salt = params.salt_length.unwrap_or(20) as usize; // RFC 4055 §3.1 DEFAULT 20
        (hash, salt)
    } else {
        let d = digest_hint.unwrap_or(DigestKind::Sha256);
        let default_salt = match d {
            DigestKind::Sha1 => 20,
            DigestKind::Sha256 => 32,
            DigestKind::Sha384 => 48,
            DigestKind::Sha512 => 64,
        };
        (d, default_salt)
    };

    if let Some(hint) = digest_hint
        && hint != digest
    {
        return Ok(false);
    }

    let ok = match digest {
        DigestKind::Sha256 => {
            rsa::pss::VerifyingKey::<Sha256>::new_with_salt_len(pub_key, salt_len)
                .verify(message, &sig)
                .is_ok()
        }
        DigestKind::Sha384 => {
            rsa::pss::VerifyingKey::<Sha384>::new_with_salt_len(pub_key, salt_len)
                .verify(message, &sig)
                .is_ok()
        }
        DigestKind::Sha512 => {
            rsa::pss::VerifyingKey::<Sha512>::new_with_salt_len(pub_key, salt_len)
                .verify(message, &sig)
                .is_ok()
        }
        DigestKind::Sha1 => rsa::pss::VerifyingKey::<Sha1>::new_with_salt_len(pub_key, salt_len)
            .verify(message, &sig)
            .is_ok(),
    };
    Ok(ok)
}

fn resolve_explicit_or_hint_digest(
    alg_oid: ObjectIdentifier,
    hint: Option<DigestKind>,
    generic_oid: ObjectIdentifier,
    sha1_oid: ObjectIdentifier,
    sha256_oid: ObjectIdentifier,
    sha384_oid: ObjectIdentifier,
    sha512_oid: ObjectIdentifier,
) -> Result<DigestKind, SecurityError> {
    if alg_oid == generic_oid {
        return hint.ok_or_else(|| {
            SecurityError::Crypto("generic signature algorithm requires explicit digest OID".into())
        });
    }
    let explicit = if alg_oid == sha256_oid {
        DigestKind::Sha256
    } else if alg_oid == sha384_oid {
        DigestKind::Sha384
    } else if alg_oid == sha512_oid {
        DigestKind::Sha512
    } else if alg_oid == sha1_oid {
        DigestKind::Sha1
    } else {
        return Err(SecurityError::Crypto(format!(
            "unsupported signature OID {alg_oid}"
        )));
    };
    if let Some(h) = hint
        && h != explicit
    {
        return Err(SecurityError::Crypto(format!(
            "CMS digestAlgorithm ({}) disagrees with signatureAlgorithm ({})",
            h.label(),
            explicit.label()
        )));
    }
    Ok(explicit)
}

fn format_colon_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 3);
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 {
            out.push(':');
        }
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02X}");
    }
    out
}

fn format_plain_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02X}");
    }
    out
}
