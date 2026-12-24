//! Pure domain models for composable headless batch document workflows,
//! multi-step pipelines, watermarks, streaming progress events, and summary reports.
//!
//! Secret password fields in [`BatchStep`] and [`BatchRecipe`] are redacted in
//! `Debug` output and automatically zeroized on `Drop`.

use crate::ocr::OcrPreset;
use crate::pdfa::{PdfAConversionMode, PdfALevel};
use crate::security::{EncryptionAlgorithm, PdfPermissions, SignatureSubFilter};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::PathBuf;
use zeroize::Zeroize;

/// Supported target formats for the [`BatchStep::Export`] batch action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BatchExportFormat {
    /// GitHub-flavored Markdown (`.md`).
    #[default]
    Markdown,
    /// Self-contained semantic HTML5 (`.html`).
    Html,
    /// Plain UTF-8 text (`.txt`).
    Text,
    /// Microsoft Word OpenXML (`.docx`).
    Docx,
    /// Extracted tables as RFC 4180 CSV (`.csv`).
    Csv,
    /// Extracted tables as OOXML Excel workbook (`.xlsx`).
    Xlsx,
    /// Per-page PNG images.
    Png,
    /// Per-page JPEG images.
    Jpeg,
    /// Per-page WebP images.
    Webp,
    /// Multi-page TIFF archive (`.tif`).
    Tiff,
}

impl BatchExportFormat {
    /// Parse a CLI format identifier.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "md" | "markdown" => Some(Self::Markdown),
            "html" | "htm" => Some(Self::Html),
            "txt" | "text" => Some(Self::Text),
            "docx" => Some(Self::Docx),
            "csv" => Some(Self::Csv),
            "xlsx" | "excel" => Some(Self::Xlsx),
            "png" => Some(Self::Png),
            "jpg" | "jpeg" => Some(Self::Jpeg),
            "webp" => Some(Self::Webp),
            "tif" | "tiff" => Some(Self::Tiff),
            _ => None,
        }
    }

    /// Canonical lowercase extension.
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Markdown => "md",
            Self::Html => "html",
            Self::Text => "txt",
            Self::Docx => "docx",
            Self::Csv => "csv",
            Self::Xlsx => "xlsx",
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
            Self::Tiff => "tif",
        }
    }
}

/// Vector watermark/stamp specification applied incrementally to PDF pages.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WatermarkSpec {
    /// Watermark text (ASCII text rendered via crisp vector overlay).
    pub text: String,
    /// Font size in PDF points (`8.0..=144.0`, default `42.0`).
    pub font_size_pt: f32,
    /// Opacity percentage (`5..=100`, default `22`).
    pub opacity_percent: u8,
    /// Counter-clockwise rotation angle in degrees (`-180.0..=180.0`, default `45.0`).
    pub angle_deg: f32,
    /// Hex RGB fill color (`"#64748B"` default).
    pub color_hex: String,
    /// Optional subset of pages as a 1-based range expression (e.g. `"1,3-5"`); `None` applies to all pages.
    #[serde(default)]
    pub pages: Option<String>,
}

impl Default for WatermarkSpec {
    fn default() -> Self {
        Self {
            text: "CONFIDENTIAL".to_owned(),
            font_size_pt: 42.0,
            opacity_percent: 22,
            angle_deg: 45.0,
            color_hex: "#475569".to_owned(),
            pages: None,
        }
    }
}

/// Single composable processing step inside a [`BatchRecipe`].
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BatchStep {
    /// Run offline streaming OCR and bake invisible searchable `3 Tr` text layers.
    Ocr {
        /// Re-OCR pages that already contain native text.
        #[serde(default)]
        force: bool,
        /// OCR accuracy/speed preset.
        #[serde(default)]
        preset: OcrPreset,
        /// Rasterization DPI for OCR inference (`150.0..=300.0`).
        #[serde(default = "default_ocr_dpi")]
        dpi: f32,
    },
    /// Convert input PDF into a verified ISO 19005 PDF/A archive.
    ConvertToPdfA {
        /// Target archival standard (`A2u` default).
        #[serde(default)]
        level: PdfALevel,
        /// Conversion strategy (`ArchivalRasterText` or `VectorRebuild`).
        #[serde(default)]
        mode: PdfAConversionMode,
        /// Archival rasterization DPI (`150.0..=300.0`).
        #[serde(default = "default_ocr_dpi")]
        dpi: f32,
        /// Automatically run offline OCR on scanned pages when Level U / A-4 is chosen.
        #[serde(default = "default_true")]
        auto_ocr: bool,
    },
    /// Audit input PDF against ISO 19005 PDF/A rules without modifying the document.
    AuditPdfA {
        /// Target PDF/A level to validate against.
        #[serde(default)]
        target_level: PdfALevel,
        /// Mark the batch item as failed when non-compliant.
        #[serde(default = "default_true")]
        fail_non_compliant: bool,
    },
    /// Export PDF to Markdown, HTML, TXT, DOCX, CSV, or page images.
    Export {
        /// Target output format.
        format: BatchExportFormat,
        /// Image rasterization DPI (for `Png`/`Jpeg`/`Webp`).
        #[serde(default = "default_export_dpi")]
        dpi: f32,
    },
    /// Create a PDF (or PDF/A) from Markdown, HTML, DOCX, XLSX, CSV, TXT, SVG, or Images.
    CreatePdf {
        /// Optional PDF/A archival conformance target.
        #[serde(default)]
        pdfa_level: Option<PdfALevel>,
        /// When targeting PDF/A-3 or PDF/A-4, embed the original source file as `/AF`.
        #[serde(default)]
        embed_source: bool,
    },
    /// Encrypt PDF with AES-256 or AES-128 and ISO 32000 permissions.
    Encrypt {
        /// Optional user (open) password (never serialized to saved JSON recipes).
        #[serde(default, skip_serializing)]
        user_password: String,
        /// Required owner (permission) password (never serialized to saved JSON recipes).
        #[serde(default, skip_serializing)]
        owner_password: String,
        /// Cipher standard (`Aes256` default).
        #[serde(default)]
        algorithm: EncryptionAlgorithm,
        /// Granular ISO 32000 Table 22 permissions.
        #[serde(default)]
        permissions: PdfPermissions,
    },
    /// Permanently remove encryption using the Owner password.
    Unlock {
        /// Owner password authorizing decryption (never serialized to saved JSON recipes).
        #[serde(default, skip_serializing)]
        password: String,
    },
    /// Digitally sign PDF using a PKCS#12 (`.p12`/`.pfx`) signing identity.
    Sign {
        /// Path to `.p12`/`.pfx` identity bundle on disk.
        p12_path: PathBuf,
        /// Password protecting the `.p12` private key (never serialized to saved JSON recipes).
        #[serde(default, skip_serializing)]
        p12_password: String,
        /// CMS signature subfilter (`PAdES` or `PKCS#7`).
        #[serde(default)]
        subfilter: SignatureSubFilter,
        /// Optional signing reason.
        #[serde(default)]
        reason: Option<String>,
        /// Optional signing location.
        #[serde(default)]
        location: Option<String>,
        /// Place a visible signature stamp on the first page.
        #[serde(default = "default_true")]
        visible_stamp: bool,
    },
    /// Verify all embedded PDF digital signatures offline against an optional trust directory.
    VerifySignatures {
        /// Optional directory of trusted PEM/DER root CA certificates.
        #[serde(default)]
        trust_dir: Option<PathBuf>,
        /// Fail batch item if any signature is invalid or untrusted.
        #[serde(default = "default_true")]
        require_trusted: bool,
    },
    /// Irreversibly redact matching terms from content streams and visuals.
    RedactText {
        /// List of sensitive keywords or phrases to scrub.
        terms: Vec<String>,
        /// Case-sensitive search matching.
        #[serde(default)]
        case_sensitive: bool,
        /// Match whole words only.
        #[serde(default)]
        whole_word: bool,
    },
    /// Aggregate all discovered PDF inputs into a single merged PDF output.
    MergeAll {
        /// Output filename inside `out_dir` (e.g. `"merged.pdf"`).
        output_name: String,
    },
    /// Split each input PDF into multiple PDFs by 1-based page range expressions (e.g. `["1-2", "3-"]`).
    Split {
        /// Page range expressions to extract into separate PDF files.
        ranges: Vec<String>,
    },
    /// Apply an O(1) incremental vector watermark overlay.
    Watermark {
        /// Watermark appearance and page selection parameters.
        spec: WatermarkSpec,
    },
}

fn default_ocr_dpi() -> f32 {
    200.0
}

fn default_export_dpi() -> f32 {
    150.0
}

const fn default_true() -> bool {
    true
}

impl BatchStep {
    /// Concise human-readable label for progress logs and UI pipeline cards.
    #[must_use]
    pub fn display_name(&self) -> String {
        match self {
            Self::Ocr { .. } => "OCR 识别".to_owned(),
            Self::ConvertToPdfA { level, .. } => format!("导出 {}", level.label()),
            Self::AuditPdfA { target_level, .. } => format!("预检 {}", target_level.label()),
            Self::Export { format, .. } => format!("导出 {}", format.extension().to_uppercase()),
            Self::CreatePdf { pdfa_level, .. } => match pdfa_level {
                Some(lvl) => format!("生成 {}", lvl.label()),
                None => "生成 PDF".to_owned(),
            },
            Self::Encrypt { algorithm, .. } => format!("{} 加密", algorithm.label()),
            Self::Unlock { .. } => "解除加密".to_owned(),
            Self::Sign { subfilter, .. } => format!("数字签名 ({})", subfilter.as_pdf_name()),
            Self::VerifySignatures { .. } => "验证签名".to_owned(),
            Self::RedactText { terms, .. } => format!("脱敏 ({} 词)", terms.len()),
            Self::MergeAll { .. } => "合并 PDF".to_owned(),
            Self::Split { ranges } => format!("拆分 ({} 段)", ranges.len()),
            Self::Watermark { spec } => format!("水印 ({})", spec.text),
        }
    }
}

impl fmt::Debug for BatchStep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ocr { force, preset, dpi } => {
                write!(f, "Ocr(force={force}, preset={preset:?}, dpi={dpi})")
            }
            Self::ConvertToPdfA {
                level,
                mode,
                dpi,
                auto_ocr,
            } => write!(
                f,
                "ConvertToPdfA(level={level:?}, mode={mode:?}, dpi={dpi}, auto_ocr={auto_ocr})"
            ),
            Self::AuditPdfA {
                target_level,
                fail_non_compliant,
            } => write!(
                f,
                "AuditPdfA(target={target_level:?}, fail={fail_non_compliant})"
            ),
            Self::Export { format, dpi } => write!(f, "Export(format={format:?}, dpi={dpi})"),
            Self::CreatePdf {
                pdfa_level,
                embed_source,
            } => write!(
                f,
                "CreatePdf(pdfa={pdfa_level:?}, embed_source={embed_source})"
            ),
            Self::Encrypt {
                algorithm,
                permissions,
                ..
            } => write!(
                f,
                "Encrypt(user=<redacted>, owner=<redacted>, alg={algorithm:?}, perms={permissions:?})"
            ),
            Self::Unlock { .. } => write!(f, "Unlock(password=<redacted>)"),
            Self::Sign {
                p12_path,
                subfilter,
                reason,
                location,
                visible_stamp,
                ..
            } => write!(
                f,
                "Sign(p12={p12_path:?}, pw=<redacted>, subfilter={subfilter:?}, reason={reason:?}, loc={location:?}, visible={visible_stamp})"
            ),
            Self::VerifySignatures {
                trust_dir,
                require_trusted,
            } => write!(
                f,
                "VerifySignatures(trust_dir={trust_dir:?}, require_trusted={require_trusted})"
            ),
            Self::RedactText {
                terms,
                case_sensitive,
                whole_word,
            } => write!(
                f,
                "RedactText(terms={terms:?}, case={case_sensitive}, whole={whole_word})"
            ),
            Self::MergeAll { output_name } => write!(f, "MergeAll(output={output_name:?})"),
            Self::Split { ranges } => write!(f, "Split(ranges={ranges:?})"),
            Self::Watermark { spec } => write!(f, "Watermark(spec={spec:?})"),
        }
    }
}

impl Drop for BatchStep {
    fn drop(&mut self) {
        match self {
            Self::Encrypt {
                user_password,
                owner_password,
                ..
            } => {
                user_password.zeroize();
                owner_password.zeroize();
            }
            Self::Unlock { password } => password.zeroize(),
            Self::Sign { p12_password, .. } => p12_password.zeroize(),
            _ => {}
        }
    }
}

/// Complete JSON-serializable batch processing pipeline recipe.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchRecipe {
    /// Descriptive recipe name.
    pub name: String,
    /// Ordered sequence of steps applied to each input document.
    pub steps: Vec<BatchStep>,
    /// Output filename template supporting `{stem}`, `{index}`, and `{ext}`.
    #[serde(default = "default_naming_template")]
    pub naming_template: String,
    /// Mirror input subdirectory layout underneath the output directory.
    #[serde(default)]
    pub mirror_subdirs: bool,
    /// Keep processing remaining documents when one input fails.
    #[serde(default = "default_true")]
    pub continue_on_error: bool,
    /// Worker thread count (`0` = auto `min(cpus / 2, 4)`).
    #[serde(default)]
    pub concurrency: usize,
    /// Preview planned input/output mapping without writing any output files.
    #[serde(default)]
    pub dry_run: bool,
    /// Optional password used to open encrypted input PDFs (never serialized to saved JSON recipes).
    #[serde(default, skip_serializing)]
    pub input_password: String,
}

fn default_naming_template() -> String {
    "{stem}.{ext}".to_owned()
}

impl BatchRecipe {
    /// Construct a new batch recipe with sensible defaults.
    #[must_use]
    pub fn new(name: impl Into<String>, steps: Vec<BatchStep>) -> Self {
        Self {
            name: name.into(),
            steps,
            naming_template: default_naming_template(),
            mirror_subdirs: false,
            continue_on_error: true,
            concurrency: 0,
            dry_run: false,
            input_password: String::new(),
        }
    }
}

impl Default for BatchRecipe {
    fn default() -> Self {
        Self::new("Batch Pipeline", Vec::new())
    }
}

impl fmt::Debug for BatchRecipe {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BatchRecipe")
            .field("name", &self.name)
            .field("steps", &self.steps)
            .field("naming_template", &self.naming_template)
            .field("mirror_subdirs", &self.mirror_subdirs)
            .field("continue_on_error", &self.continue_on_error)
            .field("concurrency", &self.concurrency)
            .field("dry_run", &self.dry_run)
            .field(
                "input_password",
                if self.input_password.is_empty() {
                    &""
                } else {
                    &"<redacted>"
                },
            )
            .finish()
    }
}

impl Drop for BatchRecipe {
    fn drop(&mut self) {
        self.input_password.zeroize();
    }
}

pub use crate::batch_report::{BatchEvent, BatchItemResult, BatchItemStatus, BatchSummaryReport};
