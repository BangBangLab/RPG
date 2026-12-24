//! Pure-Rust signing identities loaded from PKCS#12 (`.p12`/`.pfx`) or PEM files,
//! verifying private-key-to-certificate SPKI binding and deduplicating certificate chains.

use crate::cert_util::{cert_summary, extract_rdn_attr};
use crate::error::SecurityError;
use der::{Decode, Encode, EncodePem, pem::LineEnding};
use p12_keystore::KeyStore;
use pkcs1::DecodeRsaPrivateKey as _;
use pkcs8::DecodePrivateKey as _;
use rpg_model::CertSummary;
use rsa::RsaPrivateKey;
use sha2::{Digest, Sha256};
use spki::EncodePublicKey as _;
use std::collections::HashSet;
use std::fmt;
use std::path::Path;
use x509_cert::Certificate;
use zeroize::Zeroizing;

/// Supported asymmetric key algorithms for offline certificate generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAlgorithm {
    /// RSA 2048-bit key with SHA-256 PKCS#1 v1.5 signing.
    Rsa2048,
    /// NIST P-256 (secp256r1) ECDSA key with SHA-256 signing.
    P256,
    /// NIST P-384 (secp384r1) ECDSA key with SHA-384 signing.
    P384,
}

impl KeyAlgorithm {
    /// Human-readable label for CLI and UI.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Rsa2048 => "RSA-2048",
            Self::P256 => "ECDSA P-256",
            Self::P384 => "ECDSA P-384",
        }
    }
}

/// Private signing key (all variants zeroize secret material on drop).
pub(crate) enum SigningKey {
    Rsa(Box<RsaPrivateKey>),
    P256(p256::SecretKey),
    P384(p384::SecretKey),
}

impl SigningKey {
    /// Derive canonical DER-encoded `SubjectPublicKeyInfo` for key-to-certificate matching.
    pub(crate) fn public_key_spki_der(&self) -> Result<Vec<u8>, SecurityError> {
        let doc = match self {
            Self::Rsa(k) => k
                .to_public_key()
                .to_public_key_der()
                .map_err(|e| SecurityError::Crypto(format!("RSA SPKI encode failed: {e}")))?,
            Self::P256(k) => k
                .public_key()
                .to_public_key_der()
                .map_err(|e| SecurityError::Crypto(format!("P-256 SPKI encode failed: {e}")))?,
            Self::P384(k) => k
                .public_key()
                .to_public_key_der()
                .map_err(|e| SecurityError::Crypto(format!("P-384 SPKI encode failed: {e}")))?,
        };
        Ok(doc.as_bytes().to_vec())
    }
}

impl fmt::Debug for SigningKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rsa(_) => f.write_str("SigningKey::Rsa(<REDACTED>)"),
            Self::P256(_) => f.write_str("SigningKey::P256(<REDACTED>)"),
            Self::P384(_) => f.write_str("SigningKey::P384(<REDACTED>)"),
        }
    }
}

/// Loaded X.509 certificate chain and matching private signing key.
#[derive(Debug)]
pub struct SigningIdentity {
    /// End-entity signer certificate (verified to match `key`'s public key).
    pub(crate) leaf_cert: Certificate,
    /// Deduplicated intermediate and root CA certificates bundled into CMS `SignedData`.
    pub(crate) chain: Vec<Certificate>,
    /// Private key matching `leaf_cert`.
    pub(crate) key: SigningKey,
}

impl SigningIdentity {
    /// Load a signing identity from raw PKCS#12 (`.p12` / `.pfx`) bytes.
    pub fn from_pkcs12_bytes(bytes: &[u8], password: &str) -> Result<Self, SecurityError> {
        let ks = KeyStore::from_pkcs12(bytes, password)
            .map_err(|e| SecurityError::Pkcs12(format!("failed to unlock PKCS#12: {e}")))?;
        let (_, chain_entry) = ks.private_key_chain().ok_or_else(|| {
            SecurityError::Pkcs12("PKCS#12 keystore contains no private key chain".into())
        })?;
        let p12_certs = chain_entry.chain();
        if p12_certs.is_empty() {
            return Err(SecurityError::Pkcs12(
                "PKCS#12 private key has no associated certificate".into(),
            ));
        }

        let mut parsed_certs = Vec::with_capacity(p12_certs.len());
        for c in p12_certs {
            let parsed = Certificate::from_der(c.as_der()).map_err(|e| {
                SecurityError::Certificate(format!("invalid certificate DER in PKCS#12: {e}"))
            })?;
            parsed_certs.push(parsed);
        }
        let key = parse_private_key_der(chain_entry.key())?;
        Self::bind_key_and_certs(key, parsed_certs)
    }

    /// Load a signing identity from a `.p12` / `.pfx` file on disk.
    pub fn from_pkcs12_file(path: &Path, password: &str) -> Result<Self, SecurityError> {
        let bytes = Zeroizing::new(std::fs::read(path)?);
        Self::from_pkcs12_bytes(&bytes, password)
    }

    /// Load a signing identity from a PEM certificate (or fullchain PEM) and PEM private key file.
    pub fn from_pem_files(
        cert_pem_path: &Path,
        key_pem_path: &Path,
        key_password: Option<&str>,
    ) -> Result<Self, SecurityError> {
        let cert_pem = std::fs::read_to_string(cert_pem_path)?;
        let key_pem = Zeroizing::new(std::fs::read_to_string(key_pem_path)?);
        let certs = parse_pem_certificates(&cert_pem)?;
        if certs.is_empty() {
            return Err(SecurityError::Certificate(
                "PEM file contains no X.509 certificates".into(),
            ));
        }
        let key = parse_private_key_pem(&key_pem, key_password)?;
        Self::bind_key_and_certs(key, certs)
    }

    /// Verify that `key` matches one of `certs`, select that cert as `leaf_cert`, and deduplicate `chain`.
    fn bind_key_and_certs(key: SigningKey, certs: Vec<Certificate>) -> Result<Self, SecurityError> {
        let expected_spki = key.public_key_spki_der()?;
        let leaf_idx = certs
            .iter()
            .position(|c| {
                c.tbs_certificate
                    .subject_public_key_info
                    .to_der()
                    .is_ok_and(|spki| spki == expected_spki)
            })
            .ok_or_else(|| {
                SecurityError::Certificate(
                    "private key does not match the public key of any provided certificate".into(),
                )
            })?;

        let leaf_cert = certs[leaf_idx].clone();
        let mut seen = HashSet::new();
        if let Ok(der) = leaf_cert.to_der() {
            seen.insert(Sha256::digest(&der));
        }

        let mut chain = Vec::new();
        for (idx, c) in certs.into_iter().enumerate() {
            if idx == leaf_idx {
                continue;
            }
            if let Ok(der) = c.to_der()
                && seen.insert(Sha256::digest(&der))
            {
                chain.push(c);
            }
        }

        Ok(Self {
            leaf_cert,
            chain,
            key,
        })
    }

    /// Return the parsed end-entity certificate.
    #[must_use]
    pub fn leaf_cert(&self) -> &Certificate {
        &self.leaf_cert
    }

    /// Return the certificate summary for display in CLI and UI.
    #[must_use]
    pub fn cert_summary(&self) -> CertSummary {
        cert_summary(&self.leaf_cert)
    }

    /// Return the human-readable signer display name (Subject CN fallback to full Subject).
    #[must_use]
    pub fn signer_display_name(&self) -> String {
        extract_rdn_attr(
            &self.leaf_cert.tbs_certificate.subject,
            const_oid::db::rfc4519::CN,
        )
        .unwrap_or_else(|| self.leaf_cert.tbs_certificate.subject.to_string())
    }

    /// Export the end-entity certificate as PEM text (e.g., to share or import into a TrustStore).
    pub fn leaf_cert_pem(&self) -> Result<String, SecurityError> {
        self.leaf_cert
            .to_pem(LineEnding::LF)
            .map_err(|e| SecurityError::Certificate(format!("PEM encode failed: {e}")))
    }

    /// Export the end-entity certificate as DER bytes.
    pub fn leaf_cert_der(&self) -> Result<Vec<u8>, SecurityError> {
        self.leaf_cert
            .to_der()
            .map_err(|e| SecurityError::Certificate(format!("DER encode failed: {e}")))
    }
}

/// Parse one or more X.509 certificates from a PEM text string.
pub(crate) fn parse_pem_certificates(pem_text: &str) -> Result<Vec<Certificate>, SecurityError> {
    Certificate::load_pem_chain(pem_text.as_bytes())
        .map_err(|e| SecurityError::Certificate(format!("failed to parse PEM certificate(s): {e}")))
}

fn parse_private_key_der(der_bytes: &[u8]) -> Result<SigningKey, SecurityError> {
    if let Ok(k) = RsaPrivateKey::from_pkcs8_der(der_bytes) {
        return Ok(SigningKey::Rsa(Box::new(k)));
    }
    if let Ok(k) = p256::SecretKey::from_pkcs8_der(der_bytes) {
        return Ok(SigningKey::P256(k));
    }
    if let Ok(k) = p384::SecretKey::from_pkcs8_der(der_bytes) {
        return Ok(SigningKey::P384(k));
    }
    if let Ok(k) = RsaPrivateKey::from_pkcs1_der(der_bytes) {
        return Ok(SigningKey::Rsa(Box::new(k)));
    }
    if let Ok(k) = p256::SecretKey::from_sec1_der(der_bytes) {
        return Ok(SigningKey::P256(k));
    }
    if let Ok(k) = p384::SecretKey::from_sec1_der(der_bytes) {
        return Ok(SigningKey::P384(k));
    }
    Err(SecurityError::Crypto(
        "unsupported or invalid private key DER (supported: RSA, ECDSA P-256, ECDSA P-384)".into(),
    ))
}

fn parse_private_key_pem(
    pem_text: &str,
    password: Option<&str>,
) -> Result<SigningKey, SecurityError> {
    if let Some(pw) = password
        && !pw.is_empty()
        && pem_text.contains("ENCRYPTED PRIVATE KEY")
    {
        if let Ok(k) = RsaPrivateKey::from_pkcs8_encrypted_pem(pem_text, pw) {
            return Ok(SigningKey::Rsa(Box::new(k)));
        }
        if let Ok((_, secret_doc)) = pkcs8::SecretDocument::from_pem(pem_text)
            && let Ok(enc) = pkcs8::EncryptedPrivateKeyInfo::try_from(secret_doc.as_bytes())
            && let Ok(dec) = enc.decrypt(pw)
        {
            return parse_private_key_der(dec.as_bytes());
        }
        return Err(SecurityError::Crypto(
            "failed to decrypt encrypted PKCS#8 PEM private key (check password)".into(),
        ));
    }
    if let Ok(k) = RsaPrivateKey::from_pkcs8_pem(pem_text) {
        return Ok(SigningKey::Rsa(Box::new(k)));
    }
    if let Ok(k) = p256::SecretKey::from_pkcs8_pem(pem_text) {
        return Ok(SigningKey::P256(k));
    }
    if let Ok(k) = p384::SecretKey::from_pkcs8_pem(pem_text) {
        return Ok(SigningKey::P384(k));
    }
    if let Ok(k) = RsaPrivateKey::from_pkcs1_pem(pem_text) {
        return Ok(SigningKey::Rsa(Box::new(k)));
    }
    if let Ok(k) = p256::SecretKey::from_sec1_pem(pem_text) {
        return Ok(SigningKey::P256(k));
    }
    if let Ok(k) = p384::SecretKey::from_sec1_pem(pem_text) {
        return Ok(SigningKey::P384(k));
    }
    Err(SecurityError::Crypto(
        "unsupported or invalid PEM private key (supported: PKCS#8/PKCS#1/SEC1 RSA, P-256, P-384)"
            .into(),
    ))
}
