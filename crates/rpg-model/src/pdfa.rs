//! Pure domain models for ISO 19005 (PDF/A-1/2/3/4) archival compliance,
//! preflight audit reports, conversion options, and PDF/A-3 associated files.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// ISO 19005 PDF/A conformance level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum PdfALevel {
    /// ISO 19005-1 Level B (PDF 1.4, basic visual reproducibility, no transparency).
    A1b,
    /// ISO 19005-2 Level B (PDF 1.7, JPEG2000/transparency allowed, embedded fonts).
    A2b,
    /// ISO 19005-2 Level U (PDF 1.7, guaranteed Unicode text searchability — recommended default).
    #[default]
    A2u,
    /// ISO 19005-3 Level B (PDF 1.7 + arbitrary embedded associated files `/AF`).
    A3b,
    /// ISO 19005-3 Level U (PDF 1.7 + Unicode searchability + embedded associated files `/AF`).
    A3u,
    /// ISO 19005-4 (PDF 2.0, unified archival standard with Unicode and optional `/AF`).
    A4,
}

impl PdfALevel {
    /// All supported PDF/A archival levels in UI display order.
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[
            Self::A2u,
            Self::A2b,
            Self::A3u,
            Self::A3b,
            Self::A4,
            Self::A1b,
        ]
    }

    /// Parse a level code such as `"1b"`, `"2b"`, `"2u"`, `"3b"`, `"3u"`, `"4"`, or `"PDF/A-2u"`.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        let normalized = raw.trim().to_ascii_lowercase().replace([' ', '_', '-'], "");
        let code = normalized
            .strip_prefix("pdf/a")
            .or_else(|| normalized.strip_prefix("pdfa"))
            .unwrap_or(&normalized);
        match code {
            "1b" | "a1b" => Some(Self::A1b),
            "2b" | "a2b" => Some(Self::A2b),
            "2u" | "a2u" => Some(Self::A2u),
            "3b" | "a3b" => Some(Self::A3b),
            "3u" | "a3u" => Some(Self::A3u),
            "4" | "a4" | "4f" | "4e" => Some(Self::A4),
            _ => None,
        }
    }

    /// Construct from XMP `pdfaid:part` and optional `pdfaid:conformance`.
    #[must_use]
    pub fn from_pdfaid(part: u8, conformance: Option<&str>) -> Option<Self> {
        let conf = conformance.map(|s| s.trim().to_ascii_uppercase());
        match (part, conf.as_deref()) {
            (1, Some("B" | "A")) => Some(Self::A1b),
            (2, Some("B")) => Some(Self::A2b),
            (2, Some("U" | "A")) => Some(Self::A2u),
            (3, Some("B")) => Some(Self::A3b),
            (3, Some("U" | "A")) => Some(Self::A3u),
            (4, None | Some("") | Some("F") | Some("E")) => Some(Self::A4),
            _ => None,
        }
    }

    /// Canonical display label (e.g. `"PDF/A-2u"`).
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::A1b => "PDF/A-1b",
            Self::A2b => "PDF/A-2b",
            Self::A2u => "PDF/A-2u",
            Self::A3b => "PDF/A-3b",
            Self::A3u => "PDF/A-3u",
            Self::A4 => "PDF/A-4",
        }
    }

    /// Compact CLI code (e.g. `"2u"`).
    #[must_use]
    pub const fn short_code(self) -> &'static str {
        match self {
            Self::A1b => "1b",
            Self::A2b => "2b",
            Self::A2u => "2u",
            Self::A3b => "3b",
            Self::A3u => "3u",
            Self::A4 => "4",
        }
    }

    /// ISO 19005 part number (`1`, `2`, `3`, or `4`).
    #[must_use]
    pub const fn part(self) -> u8 {
        match self {
            Self::A1b => 1,
            Self::A2b | Self::A2u => 2,
            Self::A3b | Self::A3u => 3,
            Self::A4 => 4,
        }
    }

    /// ISO 19005 conformance letter (`Some("B")`, `Some("U")`, or `None` for PDF/A-4).
    #[must_use]
    pub const fn conformance(self) -> Option<&'static str> {
        match self {
            Self::A1b | Self::A2b | Self::A3b => Some("B"),
            Self::A2u | Self::A3u => Some("U"),
            Self::A4 => None,
        }
    }

    /// Whether arbitrary associated file attachments (`/AF`) are allowed by this level.
    #[must_use]
    pub const fn allows_embedded_files(self) -> bool {
        matches!(self, Self::A3b | Self::A3u | Self::A4)
    }

    /// Whether `/ToUnicode` mappings are required for every font.
    #[must_use]
    pub const fn requires_unicode(self) -> bool {
        matches!(self, Self::A2u | Self::A3u | Self::A4)
    }

    /// Whether PDF transparency / soft masks are allowed (prohibited in PDF/A-1).
    #[must_use]
    pub const fn allows_transparency(self) -> bool {
        !matches!(self, Self::A1b)
    }
}

/// Strategy used when converting an existing arbitrary PDF into a PDF/A archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PdfAConversionMode {
    /// Draw embedded Unicode text first + opaque lossless sRGB page raster on top.
    /// Zero transparency, 100% pixel-exact visual fidelity, 100% searchable Unicode text.
    #[default]
    ArchivalRasterText,
    /// Extract structured document IR and re-typeset pure-vector PDF/A pages.
    VectorRebuild,
}

/// ISO 19005-3 / PDF 2.0 `/AFRelationship` association kind for embedded files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PdfAAssociationKind {
    /// Original source document from which the PDF/A was created (e.g. `.md`, `.docx`).
    Source,
    /// Structured data associated with the PDF/A (e.g. `.xml`, `.csv`, `.json`).
    Data,
    /// Alternative representation of the content.
    Alternative,
    /// Supplemental material accompanying the document.
    #[default]
    Supplement,
    /// Unspecified relationship.
    Unspecified,
}

/// Associated file attachment embedded inside a PDF/A-3 or PDF/A-4 archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PdfAAttachment {
    /// Source file path on disk.
    pub path: PathBuf,
    /// IANA MIME media type (e.g. `"text/markdown"`, `"application/json"`).
    pub mime_type: String,
    /// Human-readable description required by ISO 19005-3.
    pub description: String,
    /// `/AFRelationship` semantic link.
    pub relationship: PdfAAssociationKind,
}

/// Outcome severity of a single ISO 19005 preflight check rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PdfACheckSeverity {
    /// Rule verified compliant.
    Pass,
    /// Advisory warning that does not invalidate basic compliance.
    Warning,
    /// Mandatory ISO 19005 requirement violated.
    Fail,
}

/// Single ISO 19005 compliance check item produced by the preflight auditor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PdfACheckItem {
    /// Standard clause or rule code (e.g. `"ISO 19005 §6.1.3"`).
    pub rule_id: String,
    /// Logical audit category (e.g. `"Metadata"`, `"Color"`, `"Fonts"`, `"Security"`).
    pub category: String,
    /// Result severity (`Pass`, `Warning`, or `Fail`).
    pub severity: PdfACheckSeverity,
    /// Human-readable diagnostic summary.
    pub message: String,
    /// Optional page or PDF object reference where the issue occurred.
    pub location: Option<String>,
}

/// Complete ISO 19005 PDF/A preflight audit report for a PDF document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PdfAAuditReport {
    /// PDF/A level declared in the document's XMP `pdfaid` packet, if any.
    pub declared_level: Option<PdfALevel>,
    /// Target PDF/A standard audited against.
    pub target_level: PdfALevel,
    /// True iff zero `Fail` checks occurred.
    pub compliant: bool,
    /// Number of `Pass` checks.
    pub pass_count: usize,
    /// Number of `Warning` checks.
    pub warning_count: usize,
    /// Number of `Fail` checks.
    pub fail_count: usize,
    /// Ordered rule-by-rule check details.
    pub checks: Vec<PdfACheckItem>,
}

impl PdfAAuditReport {
    /// Aggregate rule checks into a structured audit report.
    #[must_use]
    pub fn from_checks(
        declared_level: Option<PdfALevel>,
        target_level: PdfALevel,
        checks: Vec<PdfACheckItem>,
    ) -> Self {
        let mut pass_count = 0usize;
        let mut warning_count = 0usize;
        let mut fail_count = 0usize;
        for c in &checks {
            match c.severity {
                PdfACheckSeverity::Pass => pass_count += 1,
                PdfACheckSeverity::Warning => warning_count += 1,
                PdfACheckSeverity::Fail => fail_count += 1,
            }
        }
        Self {
            declared_level,
            target_level,
            compliant: fail_count == 0,
            pass_count,
            warning_count,
            fail_count,
            checks,
        }
    }
}
