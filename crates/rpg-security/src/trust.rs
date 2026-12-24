//! Offline X.509 CA trust store and pure-Rust RFC 5280 certificate chain validation
//! (zero network I/O, bounded DFS backtracking, KeyUsage/BasicConstraints/pathLen enforcement).

use crate::cert_util::{
    cert_allows_cert_sign, cert_allows_document_signing, cert_basic_constraints, cert_summary,
    cert_unhandled_critical_ext, cert_weakness_warnings, verify_cert_signature_by_issuer,
    x509_time_to_system_time,
};
use crate::error::SecurityError;
use crate::identity::parse_pem_certificates;
use der::{Decode, Encode, EncodePem, pem::LineEnding};
use rpg_model::{CertSummary, TrustStatus};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use x509_cert::Certificate;

const MAX_CHAIN_DEPTH: usize = 8;
const MAX_EMBEDDED_CERTS: usize = 32;

/// Offline store of trusted CA and explicitly pinned signer certificates.
#[derive(Debug, Default, Clone)]
pub struct TrustStore {
    certs: Vec<Certificate>,
    fingerprints: HashSet<[u8; 32]>,
}

impl TrustStore {
    /// Create an empty trust store.
    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }

    /// Return the default offline trust directory (`%APPDATA%\rpg\trust`, `$XDG_CONFIG_HOME/rpg/trust`, or `~/.config/rpg/trust`).
    #[must_use]
    pub fn default_trust_dir() -> PathBuf {
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
            && !xdg.trim().is_empty()
        {
            return PathBuf::from(xdg).join("rpg").join("trust");
        }
        if let Ok(appdata) = std::env::var("APPDATA")
            && !appdata.trim().is_empty()
        {
            return PathBuf::from(appdata).join("rpg").join("trust");
        }
        if let Ok(home) = std::env::var("HOME")
            && !home.trim().is_empty()
        {
            return PathBuf::from(home)
                .join(".config")
                .join("rpg")
                .join("trust");
        }
        PathBuf::from(".rpg_trust")
    }

    /// Load all `.pem`, `.crt`, `.cer`, and `.der` certificates from [`Self::default_trust_dir`].
    #[must_use]
    pub fn load_default() -> Self {
        let dir = Self::default_trust_dir();
        Self::load_from_dir(&dir).unwrap_or_default()
    }

    /// Load all PEM or DER certificates found in `dir` (missing directory yields an empty store).
    pub fn load_from_dir(dir: &Path) -> Result<Self, SecurityError> {
        let mut store = Self::empty();
        if !dir.is_dir() {
            return Ok(store);
        }
        for entry in std::fs::read_dir(dir)? {
            let path = entry?.path();
            if !path.is_file() {
                continue;
            }
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase);
            if !matches!(ext.as_deref(), Some("pem" | "crt" | "cer" | "der")) {
                continue;
            }
            let _ = store.add_file(&path);
        }
        Ok(store)
    }

    /// Add one or more certificates from a PEM or DER file on disk.
    pub fn add_file(&mut self, path: &Path) -> Result<usize, SecurityError> {
        let raw = std::fs::read(path)?;
        if let Ok(text) = std::str::from_utf8(&raw)
            && text.contains("-----BEGIN CERTIFICATE-----")
        {
            return self.add_pem_str(text);
        }
        self.add_der_bytes(&raw)?;
        Ok(1)
    }

    /// Parse and insert all certificates from a PEM string.
    pub fn add_pem_str(&mut self, pem: &str) -> Result<usize, SecurityError> {
        let certs = parse_pem_certificates(pem)?;
        let mut added = 0usize;
        for c in certs {
            if self.insert_cert(c) {
                added += 1;
            }
        }
        Ok(added)
    }

    /// Parse and insert a single DER-encoded X.509 certificate.
    pub fn add_der_bytes(&mut self, der: &[u8]) -> Result<(), SecurityError> {
        let cert = Certificate::from_der(der)
            .map_err(|e| SecurityError::Certificate(format!("invalid DER certificate: {e}")))?;
        self.insert_cert(cert);
        Ok(())
    }

    /// Validate and copy a PEM/DER CA certificate into the default offline trust directory using
    /// a fingerprint-derived `.pem` filename (never collides with or overwrites existing CAs).
    pub fn import_file_to_default_dir(src_path: &Path) -> Result<PathBuf, SecurityError> {
        let mut probe = Self::empty();
        let count = probe.add_file(src_path)?;
        if count == 0 {
            return Err(SecurityError::Certificate(
                "file contains no valid X.509 certificates".into(),
            ));
        }
        let dir = Self::default_trust_dir();
        std::fs::create_dir_all(&dir)?;

        let mut pem_bundle = String::new();
        for c in &probe.certs {
            let pem = c
                .to_pem(LineEnding::LF)
                .map_err(|e| SecurityError::Certificate(format!("PEM encode failed: {e}")))?;
            pem_bundle.push_str(&pem);
            if !pem_bundle.ends_with('\n') {
                pem_bundle.push('\n');
            }
        }
        let fp = Sha256::digest(pem_bundle.as_bytes());
        let mut hex_prefix = String::with_capacity(16);
        for &b in &fp[..8] {
            use std::fmt::Write as _;
            let _ = write!(hex_prefix, "{b:02x}");
        }
        let dest = dir.join(format!("rpg_ca_{hex_prefix}.pem"));
        std::fs::write(&dest, pem_bundle)?;
        Ok(dest)
    }

    /// Number of unique certificates loaded in the store.
    #[must_use]
    pub fn len(&self) -> usize {
        self.certs.len()
    }

    /// Return true when the store contains no certificates.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.certs.is_empty()
    }

    /// Return UI summaries for all loaded trust anchors.
    #[must_use]
    pub fn summaries(&self) -> Vec<CertSummary> {
        self.certs.iter().map(cert_summary).collect()
    }

    fn insert_cert(&mut self, cert: Certificate) -> bool {
        let fp = cert_sha256(&cert);
        if self.fingerprints.insert(fp) {
            self.certs.push(cert);
            true
        } else {
            false
        }
    }

    fn contains_cert(&self, cert: &Certificate) -> bool {
        self.fingerprints.contains(&cert_sha256(cert))
    }
}

/// Evaluate the X.509 trust chain for `leaf` against `embedded_certs` and offline `store` at `now`.
pub(crate) fn evaluate_trust(
    leaf: &Certificate,
    embedded_certs: &[Certificate],
    store: &TrustStore,
    now: SystemTime,
) -> (TrustStatus, Vec<CertSummary>, Vec<String>) {
    let mut warnings = cert_weakness_warnings(leaf);
    let leaf_summary = vec![cert_summary(leaf)];

    // 1. Check leaf validity window.
    let nb = x509_time_to_system_time(&leaf.tbs_certificate.validity.not_before);
    let na = x509_time_to_system_time(&leaf.tbs_certificate.validity.not_after);
    if now < nb {
        warnings.push("Signer certificate is not yet valid.".into());
        return (TrustStatus::NotYetValid, leaf_summary, warnings);
    }
    if now > na {
        warnings.push("Signer certificate has expired.".into());
        return (TrustStatus::Expired, leaf_summary, warnings);
    }

    // 2. Enforce RFC 5280 critical extensions & leaf KeyUsage (must allow digitalSignature/nonRepudiation).
    if let Some(oid) = cert_unhandled_critical_ext(leaf) {
        let msg = format!("Signer certificate contains unsupported critical extension OID {oid}.");
        warnings.push(msg.clone());
        return (TrustStatus::UntrustedChain(msg), leaf_summary, warnings);
    }
    match cert_allows_document_signing(leaf) {
        Ok(true) => {}
        Ok(false) => {
            let msg =
                "Signer certificate KeyUsage does not permit digitalSignature or nonRepudiation."
                    .to_owned();
            warnings.push(msg.clone());
            return (TrustStatus::UntrustedChain(msg), leaf_summary, warnings);
        }
        Err(()) => {
            let msg = "Signer certificate has malformed KeyUsage extension.".to_owned();
            warnings.push(msg.clone());
            return (TrustStatus::UntrustedChain(msg), leaf_summary, warnings);
        }
    }

    // 3. Direct pinned trust anchor match (supports explicitly pinned leaf/self-signed certs).
    if store.contains_cert(leaf) {
        return (TrustStatus::TrustedByStore, leaf_summary, warnings);
    }

    // 4. Bounded DFS backtracking chain discovery (capped embedded pool to prevent CPU DoS).
    let capped_embedded = &embedded_certs[..embedded_certs.len().min(MAX_EMBEDDED_CERTS)];
    let mut visited = HashSet::new();
    visited.insert(cert_sha256(leaf));
    let mut search = ChainSearch {
        embedded: capped_embedded,
        store,
        now,
        visited,
        path: vec![leaf.clone()],
        best_untrusted: vec![leaf.clone()],
    };

    if search.dfs(leaf, 0) {
        for c in &search.path[1..] {
            warnings.extend(cert_weakness_warnings(c));
        }
        let summaries = search.path.iter().map(cert_summary).collect();
        return (TrustStatus::TrustedByStore, summaries, warnings);
    }

    let summaries: Vec<CertSummary> = search.best_untrusted.iter().map(cert_summary).collect();
    if leaf.tbs_certificate.subject == leaf.tbs_certificate.issuer {
        if verify_cert_signature_by_issuer(leaf, leaf).unwrap_or(false) {
            return (TrustStatus::SelfSigned, summaries, warnings);
        }
        warnings.push("Self-signed certificate failed self-signature verification.".into());
    }

    (
        TrustStatus::UntrustedChain(
            "Issuer chain does not anchor to any valid trusted CA in the offline trust store."
                .into(),
        ),
        summaries,
        warnings,
    )
}

struct ChainSearch<'a> {
    embedded: &'a [Certificate],
    store: &'a TrustStore,
    now: SystemTime,
    visited: HashSet<[u8; 32]>,
    path: Vec<Certificate>,
    best_untrusted: Vec<Certificate>,
}

impl ChainSearch<'_> {
    fn dfs(&mut self, current: &Certificate, non_self_issued_intermediates: usize) -> bool {
        if self.path.len() > self.best_untrusted.len() {
            self.best_untrusted = self.path.clone();
        }
        if self.path.len() > MAX_CHAIN_DEPTH
            || current.tbs_certificate.subject == current.tbs_certificate.issuer
        {
            return false;
        }

        // Try direct TrustStore anchors first (shortest valid trusted path).
        for cand in &self.store.certs {
            if is_valid_ca_issuer(
                current,
                cand,
                non_self_issued_intermediates,
                self.now,
                &self.visited,
            ) {
                self.path.push(cand.clone());
                return true;
            }
        }

        // Backtrack over embedded intermediate CA candidates.
        for cand in self.embedded {
            let fp = cert_sha256(cand);
            if !is_valid_ca_issuer(
                current,
                cand,
                non_self_issued_intermediates,
                self.now,
                &self.visited,
            ) {
                continue;
            }
            if self.store.contains_cert(cand) {
                self.path.push(cand.clone());
                return true;
            }
            self.visited.insert(fp);
            self.path.push(cand.clone());
            let is_self_issued = cand.tbs_certificate.subject == cand.tbs_certificate.issuer;
            let next_inter = non_self_issued_intermediates + usize::from(!is_self_issued);
            if self.dfs(cand, next_inter) {
                return true;
            }
            self.path.pop();
            self.visited.remove(&fp);
        }
        false
    }
}

fn is_valid_ca_issuer(
    child: &Certificate,
    cand: &Certificate,
    intermediates_below: usize,
    now: SystemTime,
    visited: &HashSet<[u8; 32]>,
) -> bool {
    if cand.tbs_certificate.subject != child.tbs_certificate.issuer {
        return false;
    }
    if visited.contains(&cert_sha256(cand)) {
        return false;
    }
    // Check issuer validity window at `now`.
    let nb = x509_time_to_system_time(&cand.tbs_certificate.validity.not_before);
    let na = x509_time_to_system_time(&cand.tbs_certificate.validity.not_after);
    if now < nb || now > na {
        return false;
    }
    // Fail closed on unknown critical extensions, non-CA BasicConstraints, pathLen violation, or KeyUsage.
    if cert_unhandled_critical_ext(cand).is_some() {
        return false;
    }
    let Ok(Some(bc)) = cert_basic_constraints(cand) else {
        return false;
    };
    if !bc.ca {
        return false;
    }
    if let Some(max_len) = bc.path_len_constraint
        && intermediates_below > usize::from(max_len)
    {
        return false;
    }
    if !cert_allows_cert_sign(cand).unwrap_or(false) {
        return false;
    }
    verify_cert_signature_by_issuer(child, cand).unwrap_or(false)
}

fn cert_sha256(cert: &Certificate) -> [u8; 32] {
    let der = cert.to_der().unwrap_or_default();
    Sha256::digest(&der).into()
}
