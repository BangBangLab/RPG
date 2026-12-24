//! Pure-Rust offline X.509 v3 certificate & AES-256 PKCS#12 keystore generator.

use crate::error::SecurityError;
use crate::identity::{KeyAlgorithm, SigningIdentity, SigningKey};
use der::{Decode, Encode};
use p12_keystore::{Certificate as P12Cert, KeyStore, KeyStoreEntry, PrivateKeyChain};
use pkcs8::EncodePrivateKey as _;
use rand_core::OsRng;
use rsa::RsaPrivateKey;
use spki::{EncodePublicKey as _, SubjectPublicKeyInfoOwned};
use std::str::FromStr;
use std::time::{Duration, SystemTime};
use x509_cert::Certificate;
use x509_cert::builder::{Builder as _, CertificateBuilder, Profile};
use x509_cert::name::Name;
use x509_cert::serial_number::SerialNumber;
use x509_cert::time::{Time, Validity};
use zeroize::Zeroizing;

/// Parameters for generating an offline self-signed X.509 signing certificate & `.p12` keystore.
#[derive(Debug, Clone)]
pub struct SelfSignedCertParams {
    /// Subject Common Name (`CN=...`).
    pub common_name: String,
    /// Optional Subject Organization (`O=...`).
    pub organization: Option<String>,
    /// Optional 2-letter Subject Country (`C=...`).
    pub country: Option<String>,
    /// Certificate validity duration in days (default: `365`).
    pub validity_days: u32,
    /// Asymmetric key algorithm (default: [`KeyAlgorithm::P256`]).
    pub algorithm: KeyAlgorithm,
}

impl Default for SelfSignedCertParams {
    fn default() -> Self {
        Self {
            common_name: "RPG Local Signer".to_owned(),
            organization: Some("RPG Offline".to_owned()),
            country: Some("US".to_owned()),
            validity_days: 365,
            algorithm: KeyAlgorithm::P256,
        }
    }
}

/// Generate a pure-Rust self-signed X.509 v3 signing certificate and pack it into an AES-256 `.p12`.
pub fn generate_self_signed_pkcs12(
    params: &SelfSignedCertParams,
    p12_password: &str,
) -> Result<(Vec<u8>, SigningIdentity), SecurityError> {
    let now = SystemTime::now();
    let days = u64::from(params.validity_days.max(1));
    let not_before = now
        .checked_sub(Duration::from_secs(60))
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let not_after = now
        .checked_add(Duration::from_secs(days.saturating_mul(86_400)))
        .ok_or_else(|| SecurityError::InvalidPolicy("validity duration overflow".into()))?;
    generate_self_signed_pkcs12_with_validity(params, not_before, not_after, p12_password)
}

/// Generate a pure-Rust self-signed `.p12` with an explicit validity window (useful for testing).
pub fn generate_self_signed_pkcs12_with_validity(
    params: &SelfSignedCertParams,
    not_before: SystemTime,
    not_after: SystemTime,
    p12_password: &str,
) -> Result<(Vec<u8>, SigningIdentity), SecurityError> {
    let subject = build_dn(
        &params.common_name,
        params.organization.as_deref(),
        params.country.as_deref(),
    )?;
    let (key, spki, pkcs8_der) = generate_keypair(params.algorithm)?;
    let validity = make_validity(not_before, not_after)?;
    let profile = Profile::Leaf {
        issuer: subject.clone(),
        enable_key_agreement: false,
        enable_key_encipherment: false,
    };
    let cert = sign_certificate(profile, validity, subject, spki, &key)?;
    let p12 = pack_pkcs12(&params.common_name, &pkcs8_der, &cert, &[], p12_password)?;
    Ok((
        p12,
        SigningIdentity {
            leaf_cert: cert,
            chain: Vec::new(),
            key,
        },
    ))
}

/// Generate a pure-Rust offline Root CA identity (`BasicConstraints CA:TRUE`, `KeyCertSign`).
pub fn generate_root_ca_identity(
    params: &SelfSignedCertParams,
) -> Result<SigningIdentity, SecurityError> {
    let subject = build_dn(
        &params.common_name,
        params.organization.as_deref(),
        params.country.as_deref(),
    )?;
    let (key, spki, _pkcs8) = generate_keypair(params.algorithm)?;
    let now = SystemTime::now();
    let days = u64::from(params.validity_days.max(1));
    let validity = make_validity(
        now.checked_sub(Duration::from_secs(60))
            .unwrap_or(SystemTime::UNIX_EPOCH),
        now + Duration::from_secs(days.saturating_mul(86_400)),
    )?;
    let cert = sign_certificate(Profile::Root, validity, subject, spki, &key)?;
    Ok(SigningIdentity {
        leaf_cert: cert,
        chain: Vec::new(),
        key,
    })
}

/// Issue a leaf PDF signing certificate signed by `issuer_ca` and pack it (with CA chain) into `.p12`.
pub fn issue_signed_pkcs12(
    issuer_ca: &SigningIdentity,
    params: &SelfSignedCertParams,
    p12_password: &str,
) -> Result<(Vec<u8>, SigningIdentity), SecurityError> {
    let subject = build_dn(
        &params.common_name,
        params.organization.as_deref(),
        params.country.as_deref(),
    )?;
    let (key, spki, pkcs8_der) = generate_keypair(params.algorithm)?;
    let now = SystemTime::now();
    let days = u64::from(params.validity_days.max(1));
    let validity = make_validity(
        now.checked_sub(Duration::from_secs(60))
            .unwrap_or(SystemTime::UNIX_EPOCH),
        now + Duration::from_secs(days.saturating_mul(86_400)),
    )?;
    let profile = Profile::Leaf {
        issuer: issuer_ca.leaf_cert.tbs_certificate.subject.clone(),
        enable_key_agreement: false,
        enable_key_encipherment: false,
    };
    let leaf_cert = sign_certificate(profile, validity, subject, spki, &issuer_ca.key)?;
    let mut chain = vec![issuer_ca.leaf_cert.clone()];
    chain.extend(issuer_ca.chain.iter().cloned());
    let p12 = pack_pkcs12(
        &params.common_name,
        &pkcs8_der,
        &leaf_cert,
        &chain,
        p12_password,
    )?;
    Ok((
        p12,
        SigningIdentity {
            leaf_cert,
            chain,
            key,
        },
    ))
}

fn generate_keypair(
    algorithm: KeyAlgorithm,
) -> Result<(SigningKey, SubjectPublicKeyInfoOwned, Zeroizing<Vec<u8>>), SecurityError> {
    let mut rng = OsRng;
    match algorithm {
        KeyAlgorithm::Rsa2048 => {
            let priv_key = RsaPrivateKey::new(&mut rng, 2048)
                .map_err(|e| SecurityError::Crypto(format!("RSA-2048 keygen failed: {e}")))?;
            let pub_der = priv_key
                .to_public_key()
                .to_public_key_der()
                .map_err(|e| SecurityError::Crypto(format!("RSA SPKI encode failed: {e}")))?;
            let spki = SubjectPublicKeyInfoOwned::from_der(pub_der.as_bytes())
                .map_err(|e| SecurityError::Crypto(format!("RSA SPKI decode failed: {e}")))?;
            let pkcs8 = priv_key
                .to_pkcs8_der()
                .map_err(|e| SecurityError::Crypto(format!("RSA PKCS#8 encode failed: {e}")))?;
            Ok((
                SigningKey::Rsa(Box::new(priv_key)),
                spki,
                Zeroizing::new(pkcs8.as_bytes().to_vec()),
            ))
        }
        KeyAlgorithm::P256 => {
            let secret = p256::SecretKey::random(&mut rng);
            let pub_der = secret
                .public_key()
                .to_public_key_der()
                .map_err(|e| SecurityError::Crypto(format!("P-256 SPKI encode failed: {e}")))?;
            let spki = SubjectPublicKeyInfoOwned::from_der(pub_der.as_bytes())
                .map_err(|e| SecurityError::Crypto(format!("P-256 SPKI decode failed: {e}")))?;
            let pkcs8 = secret
                .to_pkcs8_der()
                .map_err(|e| SecurityError::Crypto(format!("P-256 PKCS#8 encode failed: {e}")))?;
            Ok((
                SigningKey::P256(secret),
                spki,
                Zeroizing::new(pkcs8.as_bytes().to_vec()),
            ))
        }
        KeyAlgorithm::P384 => {
            let secret = p384::SecretKey::random(&mut rng);
            let pub_der = secret
                .public_key()
                .to_public_key_der()
                .map_err(|e| SecurityError::Crypto(format!("P-384 SPKI encode failed: {e}")))?;
            let spki = SubjectPublicKeyInfoOwned::from_der(pub_der.as_bytes())
                .map_err(|e| SecurityError::Crypto(format!("P-384 SPKI decode failed: {e}")))?;
            let pkcs8 = secret
                .to_pkcs8_der()
                .map_err(|e| SecurityError::Crypto(format!("P-384 PKCS#8 encode failed: {e}")))?;
            Ok((
                SigningKey::P384(secret),
                spki,
                Zeroizing::new(pkcs8.as_bytes().to_vec()),
            ))
        }
    }
}

fn sign_certificate(
    profile: Profile,
    validity: Validity,
    subject: Name,
    spki: SubjectPublicKeyInfoOwned,
    issuer_key: &SigningKey,
) -> Result<Certificate, SecurityError> {
    let mut serial_bytes = [0u8; 16];
    getrandom::getrandom(&mut serial_bytes)
        .map_err(|e| SecurityError::Crypto(format!("CSPRNG failed: {e}")))?;
    serial_bytes[0] &= 0x7F;
    serial_bytes[0] |= 0x01;
    let serial = SerialNumber::new(&serial_bytes)
        .map_err(|e| SecurityError::Certificate(format!("invalid serial number: {e}")))?;

    match issuer_key {
        SigningKey::Rsa(priv_key) => {
            let signer = rsa::pkcs1v15::SigningKey::<sha2::Sha256>::new((**priv_key).clone());
            let builder =
                CertificateBuilder::new(profile, serial, validity, subject, spki, &signer)
                    .map_err(|e| SecurityError::Certificate(format!("cert builder init: {e}")))?;
            builder
                .build::<rsa::pkcs1v15::Signature>()
                .map_err(|e| SecurityError::Certificate(format!("RSA cert sign failed: {e}")))
        }
        SigningKey::P256(secret) => {
            let signer = p256::ecdsa::SigningKey::from(secret);
            let builder =
                CertificateBuilder::new(profile, serial, validity, subject, spki, &signer)
                    .map_err(|e| SecurityError::Certificate(format!("cert builder init: {e}")))?;
            builder
                .build::<p256::ecdsa::DerSignature>()
                .map_err(|e| SecurityError::Certificate(format!("P-256 cert sign failed: {e}")))
        }
        SigningKey::P384(secret) => {
            let signer = p384::ecdsa::SigningKey::from(secret);
            let builder =
                CertificateBuilder::new(profile, serial, validity, subject, spki, &signer)
                    .map_err(|e| SecurityError::Certificate(format!("cert builder init: {e}")))?;
            builder
                .build::<p384::ecdsa::DerSignature>()
                .map_err(|e| SecurityError::Certificate(format!("P-384 cert sign failed: {e}")))
        }
    }
}

fn pack_pkcs12(
    alias: &str,
    pkcs8_der: &[u8],
    leaf: &Certificate,
    chain: &[Certificate],
    password: &str,
) -> Result<Vec<u8>, SecurityError> {
    let mut p12_chain = Vec::with_capacity(1 + chain.len());
    let leaf_der = leaf
        .to_der()
        .map_err(|e| SecurityError::Certificate(format!("leaf DER encode: {e}")))?;
    p12_chain.push(
        P12Cert::from_der(&leaf_der)
            .map_err(|e| SecurityError::Pkcs12(format!("P12 leaf wrap: {e}")))?,
    );
    for c in chain {
        let der = c
            .to_der()
            .map_err(|e| SecurityError::Certificate(format!("chain DER encode: {e}")))?;
        p12_chain.push(
            P12Cert::from_der(&der)
                .map_err(|e| SecurityError::Pkcs12(format!("P12 chain wrap: {e}")))?,
        );
    }

    let mut local_key_id = [0u8; 16];
    getrandom::getrandom(&mut local_key_id)
        .map_err(|e| SecurityError::Crypto(format!("CSPRNG failed: {e}")))?;

    let mut ks = KeyStore::new();
    let entry_name = if alias.trim().is_empty() {
        "rpg-signer"
    } else {
        alias.trim()
    };
    ks.add_entry(
        entry_name,
        KeyStoreEntry::PrivateKeyChain(PrivateKeyChain::new(pkcs8_der, local_key_id, p12_chain)),
    );
    ks.writer(password)
        .write()
        .map_err(|e| SecurityError::Pkcs12(format!("PKCS#12 serialization failed: {e}")))
}

fn build_dn(
    common_name: &str,
    organization: Option<&str>,
    country: Option<&str>,
) -> Result<Name, SecurityError> {
    let cn = sanitize_dn_value(common_name);
    if cn.is_empty() {
        return Err(SecurityError::InvalidPolicy(
            "certificate Common Name (CN) cannot be empty".into(),
        ));
    }
    let mut parts = vec![format!("CN={cn}")];
    if let Some(org) = organization {
        let o = sanitize_dn_value(org);
        if !o.is_empty() {
            parts.push(format!("O={o}"));
        }
    }
    if let Some(cc) = country {
        let c = sanitize_dn_value(cc);
        if c.len() == 2 && c.bytes().all(|b| b.is_ascii_alphabetic()) {
            parts.push(format!("C={}", c.to_ascii_uppercase()));
        }
    }
    Name::from_str(&parts.join(","))
        .map_err(|e| SecurityError::Certificate(format!("invalid subject DN: {e}")))
}

fn sanitize_dn_value(s: &str) -> String {
    s.trim()
        .chars()
        .filter(|&c| {
            !matches!(
                c,
                ',' | '+' | '"' | '\\' | '<' | '>' | ';' | '=' | '\r' | '\n'
            )
        })
        .take(64)
        .collect()
}

fn make_validity(not_before: SystemTime, not_after: SystemTime) -> Result<Validity, SecurityError> {
    let nb = Time::try_from(not_before)
        .map_err(|e| SecurityError::Certificate(format!("invalid notBefore time: {e}")))?;
    let na = Time::try_from(not_after)
        .map_err(|e| SecurityError::Certificate(format!("invalid notAfter time: {e}")))?;
    Ok(Validity {
        not_before: nb,
        not_after: na,
    })
}
