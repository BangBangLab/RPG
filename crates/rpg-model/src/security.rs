//! Pure domain models for PDF encryption, ISO 32000 Table 22 permissions,
//! digital signatures, and offline X.509 trust verification.

use crate::coords::PageRect;
use crate::page::PageIndex;
use serde::{Deserialize, Serialize};

/// Granular ISO 32000-1 Table 22 PDF document access permissions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PdfPermissions {
    /// Bit 3 (`1 << 2`): Print document (possibly low-resolution unless `print_high` is set).
    pub print_low: bool,
    /// Bit 4 (`1 << 3`): Modify document contents outside annotations/forms/assembly.
    pub modify_contents: bool,
    /// Bit 5 (`1 << 4`): Copy or extract text and graphics.
    pub copy_extract: bool,
    /// Bit 6 (`1 << 5`): Add/modify annotations, fill forms, and create/modify form fields.
    pub annotate_forms: bool,
    /// Bit 9 (`1 << 8`): Fill existing interactive form fields (including signature fields).
    pub fill_forms: bool,
    /// Bit 10 (`1 << 9`): Extract text/graphics for accessibility tools (PDF 2.0 recommends true).
    pub accessibility: bool,
    /// Bit 11 (`1 << 10`): Assemble document (insert, rotate, delete pages, bookmarks).
    pub assemble: bool,
    /// Bit 12 (`1 << 11`): Print at faithful high quality.
    pub print_high: bool,
}

impl Default for PdfPermissions {
    fn default() -> Self {
        Self::all()
    }
}

impl PdfPermissions {
    /// Full unrestricted permissions (all bits allowed).
    #[must_use]
    pub const fn all() -> Self {
        Self {
            print_low: true,
            modify_contents: true,
            copy_extract: true,
            annotate_forms: true,
            fill_forms: true,
            accessibility: true,
            assemble: true,
            print_high: true,
        }
    }

    /// Strict read-only permissions (only accessibility extraction enabled).
    #[must_use]
    pub const fn read_only() -> Self {
        Self {
            print_low: false,
            modify_contents: false,
            copy_extract: false,
            annotate_forms: false,
            fill_forms: false,
            accessibility: true,
            assemble: false,
            print_high: false,
        }
    }

    /// Encode into the signed 32-bit ISO 32000 `/P` integer (reserved bits set per Table 22).
    #[must_use]
    pub const fn to_pdf_p_i32(self) -> i32 {
        // Reserved bits: 1-2 = 0, 7-8 = 1 (0b11 << 6), 13-32 = 1 (0xFFFF_F000).
        let mut bits: u32 = 0xFFFF_F0C0;
        if self.print_low {
            bits |= 1 << 2;
        }
        if self.modify_contents {
            bits |= 1 << 3;
        }
        if self.copy_extract {
            bits |= 1 << 4;
        }
        if self.annotate_forms {
            bits |= 1 << 5;
        }
        if self.fill_forms {
            bits |= 1 << 8;
        }
        if self.accessibility {
            bits |= 1 << 9;
        }
        if self.assemble {
            bits |= 1 << 10;
        }
        if self.print_high {
            bits |= 1 << 11;
        }
        bits as i32
    }

    /// Decode a signed 32-bit ISO 32000 `/P` permission word.
    #[must_use]
    pub const fn from_pdf_p_i32(raw: i32) -> Self {
        let bits = raw as u32;
        Self {
            print_low: (bits & (1 << 2)) != 0,
            modify_contents: (bits & (1 << 3)) != 0,
            copy_extract: (bits & (1 << 4)) != 0,
            annotate_forms: (bits & (1 << 5)) != 0,
            fill_forms: (bits & (1 << 8)) != 0,
            accessibility: (bits & (1 << 9)) != 0,
            assemble: (bits & (1 << 10)) != 0,
            print_high: (bits & (1 << 11)) != 0,
        }
    }
}

/// PDF Standard Security Handler encryption cipher.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum EncryptionAlgorithm {
    /// ISO 32000-2 AES-256 (V=5, R=6) — default recommended standard.
    #[default]
    Aes256,
    /// ISO 32000-1 AES-128 (V=4, R=4) — legacy PDF 1.6/1.7 compatibility.
    Aes128,
    /// Legacy RC4 128-bit (read-only reporting; not emitted for new encryption).
    Rc4_128,
    /// Legacy RC4 40-bit (read-only reporting; not emitted for new encryption).
    Rc4_40,
    /// Unrecognized `(V, R)` encryption revision.
    Unknown(u8, u8),
}

impl EncryptionAlgorithm {
    /// Human-readable short cipher label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Aes256 => "AES-256",
            Self::Aes128 => "AES-128",
            Self::Rc4_128 => "RC4-128",
            Self::Rc4_40 => "RC4-40",
            Self::Unknown(_, _) => "Unknown",
        }
    }
}

/// Inspected security & permissions state of an opened PDF document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecurityInfo {
    /// Whether the PDF has an `/Encrypt` dictionary.
    pub encrypted: bool,
    /// Detected cipher algorithm (when `encrypted == true`).
    pub algorithm: Option<EncryptionAlgorithm>,
    /// Security handler `/V` version (0 when unencrypted).
    pub version: u8,
    /// Security handler `/R` revision (0 when unencrypted).
    pub revision: u8,
    /// Whether XMP metadata stream is encrypted.
    pub encrypt_metadata: bool,
    /// Effective permissions encoded in `/P` (all allowed when unencrypted).
    pub permissions: PdfPermissions,
    /// Whether the document was unlocked with the Owner password (or is unencrypted).
    pub unlocked_as_owner: bool,
    /// Whether a non-empty User open password is required to open the file.
    pub has_user_password: bool,
}

impl SecurityInfo {
    /// Default security snapshot for an unencrypted PDF.
    #[must_use]
    pub const fn unencrypted() -> Self {
        Self {
            encrypted: false,
            algorithm: None,
            version: 0,
            revision: 0,
            encrypt_metadata: false,
            permissions: PdfPermissions::all(),
            unlocked_as_owner: true,
            has_user_password: false,
        }
    }

    /// Returns whether the active session may print the document.
    #[must_use]
    pub const fn can_print(&self) -> bool {
        !self.encrypted
            || self.unlocked_as_owner
            || self.permissions.print_low
            || self.permissions.print_high
    }

    /// Returns whether the active session may copy/extract document text.
    #[must_use]
    pub const fn can_copy(&self) -> bool {
        !self.encrypted || self.unlocked_as_owner || self.permissions.copy_extract
    }

    /// Returns whether the active session may add/edit annotations.
    #[must_use]
    pub const fn can_annotate(&self) -> bool {
        !self.encrypted || self.unlocked_as_owner || self.permissions.annotate_forms
    }

    /// Returns whether the active session may fill existing form or signature fields.
    #[must_use]
    pub const fn can_fill_forms(&self) -> bool {
        !self.encrypted
            || self.unlocked_as_owner
            || self.permissions.fill_forms
            || self.permissions.annotate_forms
    }

    /// Returns whether the active session may assemble (rotate/reorder/delete/insert) pages.
    #[must_use]
    pub const fn can_assemble(&self) -> bool {
        !self.encrypted
            || self.unlocked_as_owner
            || self.permissions.assemble
            || self.permissions.modify_contents
    }

    /// Returns whether the active session may modify general document content (e.g. redaction).
    #[must_use]
    pub const fn can_modify(&self) -> bool {
        !self.encrypted || self.unlocked_as_owner || self.permissions.modify_contents
    }
}

/// Requested password and permission policy for encrypting a PDF.
#[derive(Clone, PartialEq, Eq)]
pub struct EncryptPolicy {
    /// Password required to open the PDF (empty string = open freely with permission restrictions).
    pub user_password: String,
    /// Master password granting full unrestricted access and permission removal.
    pub owner_password: String,
    /// Cipher algorithm (`Aes256` or `Aes128`).
    pub algorithm: EncryptionAlgorithm,
    /// Granular permissions applied when opened with `user_password`.
    pub permissions: PdfPermissions,
    /// Whether to encrypt document metadata stream (default `true`).
    pub encrypt_metadata: bool,
}

impl std::fmt::Debug for EncryptPolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EncryptPolicy")
            .field("user_password", &"<REDACTED>")
            .field("owner_password", &"<REDACTED>")
            .field("algorithm", &self.algorithm)
            .field("permissions", &self.permissions)
            .field("encrypt_metadata", &self.encrypt_metadata)
            .finish()
    }
}

impl Drop for EncryptPolicy {
    fn drop(&mut self) {
        use zeroize::Zeroize as _;
        self.user_password.zeroize();
        self.owner_password.zeroize();
    }
}

impl Default for EncryptPolicy {
    fn default() -> Self {
        Self {
            user_password: String::new(),
            owner_password: String::new(),
            algorithm: EncryptionAlgorithm::Aes256,
            permissions: PdfPermissions::all(),
            encrypt_metadata: true,
        }
    }
}

/// PDF digital signature `/SubFilter` profile.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SignatureSubFilter {
    /// Standard ISO 32000 detached CMS/PKCS#7 (`adbe.pkcs7.detached`).
    #[default]
    AdbePkcs7Detached,
    /// PAdES-B-B (`ETSI.CAdES.detached` with RFC 5035 `signingCertificateV2`).
    EtsiCadesDetached,
    /// Legacy SHA-1 PKCS#7 (`adbe.pkcs7.sha1`, verify-only).
    AdbePkcs7Sha1,
    /// Unrecognized sub-filter identifier.
    Unknown(String),
}

impl SignatureSubFilter {
    /// Canonical PDF `/SubFilter` name string.
    #[must_use]
    pub fn as_pdf_name(&self) -> &str {
        match self {
            Self::AdbePkcs7Detached => "adbe.pkcs7.detached",
            Self::EtsiCadesDetached => "ETSI.CAdES.detached",
            Self::AdbePkcs7Sha1 => "adbe.pkcs7.sha1",
            Self::Unknown(s) => s.as_str(),
        }
    }

    /// Parse a PDF `/SubFilter` name into a typed variant.
    #[must_use]
    pub fn from_pdf_name(name: &str) -> Self {
        match name {
            "adbe.pkcs7.detached" => Self::AdbePkcs7Detached,
            "ETSI.CAdES.detached" => Self::EtsiCadesDetached,
            "adbe.pkcs7.sha1" => Self::AdbePkcs7Sha1,
            other => Self::Unknown(other.to_owned()),
        }
    }
}

/// ISO 32000 DocMDP certification permission level (`/TransformParams /P`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DocMdpPermission {
    /// `/P 1`: No changes to the document are permitted.
    NoChangesAllowed = 1,
    /// `/P 2`: Filling in forms, instantiating page templates, and signing are permitted.
    FormFillAndSign = 2,
    /// `/P 3`: Form fill, signing, and annotation creation/modification/deletion are permitted.
    AnnotateFormFillAndSign = 3,
}

impl DocMdpPermission {
    /// Convert raw integer (`1`, `2`, or `3`) into a [`DocMdpPermission`].
    #[must_use]
    pub const fn from_u8(val: u8) -> Option<Self> {
        match val {
            1 => Some(Self::NoChangesAllowed),
            2 => Some(Self::FormFillAndSign),
            3 => Some(Self::AnnotateFormFillAndSign),
            _ => None,
        }
    }
}

/// Visual appearance & metadata for placing a digital signature widget.
#[derive(Debug, Clone, PartialEq)]
pub struct SignatureAppearance {
    /// Whether to draw a visible signature stamp box on `page`.
    pub visible: bool,
    /// Target 0-based page for the signature widget (defaults to Page 0).
    pub page: PageIndex,
    /// Signature widget bounding box in display page coordinates (`PageRect`).
    pub rect: PageRect,
    /// Optional signing reason (`/Reason`).
    pub reason: Option<String>,
    /// Optional signing location (`/Location`).
    pub location: Option<String>,
    /// Optional signer contact info (`/ContactInfo`).
    pub contact_info: Option<String>,
}

impl Default for SignatureAppearance {
    fn default() -> Self {
        Self {
            visible: false,
            page: PageIndex(0),
            rect: PageRect::new(360.0, 720.0, 550.0, 792.0),
            reason: None,
            location: None,
            contact_info: None,
        }
    }
}

/// Summary metadata for a single X.509 certificate in a signature chain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CertSummary {
    /// Subject Common Name (CN) or formatted DN.
    pub subject: String,
    /// Issuer Common Name (CN) or formatted DN.
    pub issuer: String,
    /// Uppercase hexadecimal serial number.
    pub serial_hex: String,
    /// Validity start timestamp (RFC 3339 / UTC string).
    pub not_before: String,
    /// Validity end timestamp (RFC 3339 / UTC string).
    pub not_after: String,
    /// SHA-256 fingerprint of DER certificate (uppercase hex).
    pub sha256_fingerprint: String,
    /// Whether `BasicConstraints` marks this certificate as a CA.
    pub is_ca: bool,
}

/// Cryptographic & byte-range integrity outcome of a PDF signature.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum IntegrityStatus {
    /// Digest and cryptographic signature both verified validly.
    Valid,
    /// Document bytes, `/ByteRange`, or signature payload were tampered with.
    Tampered(String),
    /// Cryptographic algorithm or sub-filter is unsupported.
    UnsupportedAlgorithm(String),
    /// Signature dictionary or CMS ASN.1 DER structure is malformed.
    Malformed(String),
}

/// Offline X.509 certificate chain trust evaluation outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrustStatus {
    /// Validated to a root CA anchor installed in the offline `TrustStore`.
    TrustedByStore,
    /// Valid self-signed certificate not present in the offline `TrustStore`.
    SelfSigned,
    /// Certificate chain does not anchor to any trusted CA (reason included).
    UntrustedChain(String),
    /// Leaf or chain certificate has expired.
    Expired,
    /// Leaf or chain certificate is not yet valid.
    NotYetValid,
}

/// Coverage of the signed `/ByteRange` relative to the complete PDF file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RevisionCoverage {
    /// Signature covers the entire PDF file with zero post-signature changes.
    WholeFile,
    /// Additional incremental PDF revisions were appended after this signature.
    IncrementalUpdatesAfterSignature {
        /// `true` if the signature declared DocMDP `/P 1` (no changes allowed).
        doc_mdp_violated: bool,
    },
}

/// Full verification report for one digital signature field in a PDF.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SignatureVerification {
    /// Qualified AcroForm signature field name (`/T`).
    pub field_name: String,
    /// Signer display name (from certificate Subject CN or PDF `/Name`).
    pub signer_name: String,
    /// Certificate issuer display name.
    pub issuer_name: String,
    /// Signing time (CMS `signingTime` or PDF `/M`).
    pub signing_time: Option<String>,
    /// Declared `/Reason`.
    pub reason: Option<String>,
    /// Declared `/Location`.
    pub location: Option<String>,
    /// Declared `/SubFilter`.
    pub sub_filter: SignatureSubFilter,
    /// Digest algorithm label (e.g., `"SHA-256"`, `"SHA-384"`, `"SHA-1 (weak)"`).
    pub digest_algorithm: String,
    /// Public-key signature algorithm label (e.g., `"RSA-2048"`, `"ECDSA P-256"`).
    pub signature_algorithm: String,
    /// Exact `/ByteRange [b0, b1, b2, b3]`.
    pub byte_range: [u64; 4],
    /// Whole-file vs incremental revision coverage.
    pub coverage: RevisionCoverage,
    /// Cryptographic integrity verification status.
    pub integrity: IntegrityStatus,
    /// Offline X.509 certificate chain trust status.
    pub trust: TrustStatus,
    /// Weak-algorithm or policy warnings (e.g. legacy SHA-1 digest).
    pub warnings: Vec<String>,
    /// Ordered certificate chain summaries (`[leaf, intermediate..., root]`).
    pub cert_chain: Vec<CertSummary>,
    /// Optional DocMDP certification level (`/P 1|2|3`).
    pub doc_mdp: Option<DocMdpPermission>,
    /// Optional visible widget placement `(page, rect)` for jump-to-signature.
    pub widget: Option<(PageIndex, PageRect)>,
}

impl SignatureVerification {
    /// Convenience check: cryptographic integrity verified validly.
    #[must_use]
    pub const fn is_cryptographically_valid(&self) -> bool {
        matches!(self.integrity, IntegrityStatus::Valid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdf_permissions_bitflags_roundtrip_iso32000() {
        let all_p = PdfPermissions::all().to_pdf_p_i32();
        assert_eq!(all_p, -4); // All bits except 1-2 set = 0xFFFF_FFFC = -4
        assert_eq!(PdfPermissions::from_pdf_p_i32(all_p), PdfPermissions::all());

        let custom = PdfPermissions {
            print_low: true,
            print_high: false,
            modify_contents: false,
            copy_extract: false,
            annotate_forms: true,
            fill_forms: true,
            accessibility: true,
            assemble: false,
        };
        let encoded = custom.to_pdf_p_i32();
        assert_eq!(PdfPermissions::from_pdf_p_i32(encoded), custom);
    }
}
