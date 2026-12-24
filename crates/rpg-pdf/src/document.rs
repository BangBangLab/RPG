//! Lazy zero-copy PDF document wrapper over `hayro_syntax::Pdf` and `rpg_io::PdfBacking`.

use crate::error::PdfError;
use crate::links;
use crate::outline;
use crate::pdf_util::{decode_pdf_text_string, hayro_rect_to_pdf};
use hayro_syntax::object::{Dict, ObjectIdentifier};
use hayro_syntax::page::Rotation as HayroRotation;
use hayro_syntax::{LoadPdfError, Pdf, PdfData, PdfVersion};
use rpg_io::{BackingMode, FileStamp, OpenPolicy, PdfBacking};
use rpg_model::{
    DocumentMetadata, OutlineNode, PageIndex, PageLink, PageMetrics, PdfALevel, ResourceLimits,
    Rotation, SecurityInfo,
};
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use zeroize::Zeroizing;

static NEXT_DOC_ID: AtomicU64 = AtomicU64::new(1);

/// Thread-safe, lazily parsed PDF document handle.
///
/// Opening a multi-gigabyte PDF parses only the trailer, XRef table/stream,
/// and compact per-page geometry (`PageMetrics`). Page content streams, fonts,
/// and images remain untouched until explicitly requested.
pub struct PdfDocument {
    doc_id: u64,
    backing: PdfBacking,
    pdf: Arc<Pdf>,
    metadata: DocumentMetadata,
    metrics: Vec<PageMetrics>,
    page_object_map: OnceLock<HashMap<ObjectIdentifier, PageIndex>>,
    named_dests: OnceLock<outline::NamedDestMap>,
    outline: OnceLock<Vec<OutlineNode>>,
    security_info: OnceLock<SecurityInfo>,
    pdfa_level: OnceLock<Option<PdfALevel>>,
    open_password: Zeroizing<String>,
    encrypted: bool,
}

impl PdfDocument {
    /// Open a PDF file from disk using the specified IO policy and resource limits.
    pub fn open(
        path: &Path,
        password: &str,
        policy: OpenPolicy,
        limits: &ResourceLimits,
    ) -> Result<Self, PdfError> {
        let backing = PdfBacking::open(path, policy, limits)?;
        Self::from_backing(backing, password, limits)
    }

    /// Re-open a saved or externally modified PDF on disk using the same credentials
    /// that unlocked this document, keeping passwords strictly inside `rpg-pdf`.
    pub fn reopen_saved(
        &self,
        path: &Path,
        policy: OpenPolicy,
        limits: &ResourceLimits,
    ) -> Result<Self, PdfError> {
        Self::open(path, self.open_password.as_str(), policy, limits)
    }

    /// Open a PDF directly from an in-memory byte vector.
    pub fn from_bytes(
        bytes: Vec<u8>,
        password: &str,
        limits: &ResourceLimits,
    ) -> Result<Self, PdfError> {
        let backing = PdfBacking::from_bytes(bytes);
        Self::from_backing(backing, password, limits)
    }

    /// Construct a [`PdfDocument`] from an already-opened [`PdfBacking`].
    pub fn from_backing(
        backing: PdfBacking,
        password: &str,
        limits: &ResourceLimits,
    ) -> Result<Self, PdfError> {
        let shared = backing.to_shared_bytes()?;
        let data = PdfData::from(shared.into_arc());
        let parsed = catch_unwind(AssertUnwindSafe(|| Pdf::new_with_password(data, password)))
            .map_err(|_| {
                PdfError::Invalid("PDF parser panicked while reading header/xref".into())
            })?;

        let pdf = match parsed {
            Ok(pdf) => Arc::new(pdf),
            Err(LoadPdfError::Decryption(_)) => return Err(PdfError::PasswordRequired),
            Err(LoadPdfError::Invalid) => {
                return Err(PdfError::Invalid(
                    "failed to parse PDF trailer, xref, or page tree".into(),
                ));
            }
        };

        let pages = pdf.pages();
        if pages.is_empty() {
            return Err(PdfError::Invalid("PDF contains zero pages".into()));
        }
        if pages.len() > limits.max_pages {
            return Err(PdfError::Invalid(format!(
                "PDF page count {} exceeds configured limit {}",
                pages.len(),
                limits.max_pages
            )));
        }

        let mut metrics = Vec::with_capacity(pages.len());
        for (i, page) in pages.iter().enumerate() {
            let media_box = hayro_rect_to_pdf(page.media_box());
            let crop_box = hayro_rect_to_pdf(page.intersected_crop_box());
            let rotation = convert_rotation(page.rotation());
            let (width_pt, height_pt) = page.render_dimensions();
            metrics.push(PageMetrics {
                index: PageIndex(i as u32),
                media_box,
                crop_box,
                rotation,
                width_pt: if width_pt.is_finite() && width_pt > 0.0 {
                    width_pt
                } else {
                    595.0
                },
                height_pt: if height_pt.is_finite() && height_pt > 0.0 {
                    height_pt
                } else {
                    842.0
                },
            });
        }

        let encrypted = detect_encrypted(&backing);
        let raw_meta = pdf.metadata();
        let metadata = DocumentMetadata {
            title: raw_meta.title.as_deref().map(decode_pdf_text_string),
            author: raw_meta.author.as_deref().map(decode_pdf_text_string),
            subject: raw_meta.subject.as_deref().map(decode_pdf_text_string),
            keywords: raw_meta.keywords.as_deref().map(decode_pdf_text_string),
            creator: raw_meta.creator.as_deref().map(decode_pdf_text_string),
            producer: raw_meta.producer.as_deref().map(decode_pdf_text_string),
            pdf_version: format_version(pdf.version()),
            page_count: metrics.len(),
            file_size_bytes: backing.len(),
            encrypted,
        };

        Ok(Self {
            doc_id: NEXT_DOC_ID.fetch_add(1, Ordering::Relaxed),
            backing,
            pdf,
            metadata,
            metrics,
            page_object_map: OnceLock::new(),
            named_dests: OnceLock::new(),
            outline: OnceLock::new(),
            security_info: OnceLock::new(),
            pdfa_level: OnceLock::new(),
            open_password: Zeroizing::new(if encrypted {
                password.to_owned()
            } else {
                String::new()
            }),
            encrypted,
        })
    }

    /// Process-unique monotonic identifier for isolating render tile caches across documents.
    #[must_use]
    pub const fn doc_id(&self) -> u64 {
        self.doc_id
    }

    /// Underlying `hayro_syntax::Pdf` handle for zero-copy rendering and text extraction.
    #[must_use]
    pub fn syntax(&self) -> &Pdf {
        &self.pdf
    }

    /// Cloneable `Arc<hayro_syntax::Pdf>` for background workers.
    #[must_use]
    pub fn syntax_arc(&self) -> Arc<Pdf> {
        Arc::clone(&self.pdf)
    }

    /// Underlying file/memory backing.
    #[must_use]
    pub fn backing(&self) -> &PdfBacking {
        &self.backing
    }

    /// Active IO backing mode (`Memory`, `Mmap`, or `SafePaged`).
    #[must_use]
    pub fn backing_mode(&self) -> BackingMode {
        self.backing.mode()
    }

    /// Source path on disk, if opened from a file.
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        self.backing.path()
    }

    /// Recorded file stamp at open time, if opened from disk.
    #[must_use]
    pub fn stamp(&self) -> Option<FileStamp> {
        self.backing.stamp()
    }

    /// Whether the file had an `/Encrypt` dictionary.
    #[must_use]
    pub const fn is_encrypted(&self) -> bool {
        self.encrypted
    }

    /// Password used to open this encrypted PDF (empty for unencrypted PDFs).
    pub(crate) fn open_password(&self) -> &str {
        self.open_password.as_str()
    }

    /// Lazily inspected encryption algorithm, revision, `/P` permissions, and owner unlock state.
    #[must_use]
    pub fn security_info(&self) -> &SecurityInfo {
        self.security_info
            .get_or_init(|| crate::security_pdf::inspect_security_info(self))
    }

    /// Lazily inspected PDF/A conformance level declared in Catalog `/Metadata` XMP (`O(1)`).
    #[must_use]
    pub fn declared_pdfa_level(&self) -> Option<PdfALevel> {
        *self
            .pdfa_level
            .get_or_init(|| crate::pdfa_audit::detect_declared_pdfa(self))
    }

    /// O(1) Catalog `/AcroForm` check indicating whether this PDF may contain digital signatures.
    #[must_use]
    pub fn has_signatures(&self) -> bool {
        let xref = self.pdf.xref();
        let Some(catalog) = xref.get::<Dict<'_>>(xref.root_id()) else {
            return false;
        };
        let Some(acroform) = catalog.get::<Dict<'_>>(b"AcroForm") else {
            return false;
        };
        if acroform
            .get::<i64>(b"SigFlags")
            .is_some_and(|f| (f & 1) != 0)
        {
            return true;
        }
        crate::sig_io::has_any_sig_field(&self.pdf, &acroform)
    }

    /// Top-level document metadata.
    #[must_use]
    pub fn metadata(&self) -> &DocumentMetadata {
        &self.metadata
    }

    /// Number of pages in the document.
    #[must_use]
    pub fn page_count(&self) -> usize {
        self.metrics.len()
    }

    /// Compact geometry slice for all pages (used for O(log N) virtualized canvas layout).
    #[must_use]
    pub fn all_page_metrics(&self) -> &[PageMetrics] {
        &self.metrics
    }

    /// Geometry metadata for a specific page.
    pub fn page_metrics(&self, page: PageIndex) -> Result<PageMetrics, PdfError> {
        self.metrics
            .get(page.as_usize())
            .copied()
            .ok_or(PdfError::PageOutOfRange {
                page,
                total: self.metrics.len(),
            })
    }

    fn page_object_map(&self) -> &HashMap<ObjectIdentifier, PageIndex> {
        self.page_object_map
            .get_or_init(|| outline::build_page_object_map(&self.pdf))
    }

    fn named_dests(&self) -> &outline::NamedDestMap {
        self.named_dests.get_or_init(|| {
            outline::extract_named_dests(&self.pdf, self.page_object_map(), &self.metrics)
        })
    }

    /// Lazily parsed document outline (bookmarks tree), including Named Destinations.
    #[must_use]
    pub fn outline(&self) -> &[OutlineNode] {
        self.outline.get_or_init(|| {
            outline::extract_outline(
                &self.pdf,
                self.page_object_map(),
                self.named_dests(),
                &self.metrics,
            )
        })
    }

    /// Extract interactive link annotations on a single page lazily (avoids parsing
    /// page-object maps or Name Trees unless an internal/named destination link is present).
    pub fn page_links(&self, page: PageIndex) -> Result<Vec<PageLink>, PdfError> {
        let _ = self.page_metrics(page)?;
        Ok(links::extract_page_links(
            &self.pdf,
            page,
            || self.page_object_map(),
            || self.named_dests(),
            &self.metrics,
        ))
    }

    /// Extract existing non-link, non-widget annotations on a single page lazily.
    pub fn page_annotations(
        &self,
        page: PageIndex,
    ) -> Result<Vec<rpg_model::Annotation>, PdfError> {
        let metrics = self.page_metrics(page)?;
        Ok(crate::annot_read::extract_page_annotations(
            &self.pdf, page, &metrics,
        ))
    }

    /// Extract all interactive AcroForm widgets across the document lazily.
    #[must_use]
    pub fn form_widgets(&self) -> Vec<rpg_model::FormWidget> {
        crate::forms::extract_form_widgets(&self.pdf, &self.metrics)
    }
}

fn convert_rotation(rot: HayroRotation) -> Rotation {
    match rot {
        HayroRotation::None => Rotation::Deg0,
        HayroRotation::Horizontal => Rotation::Deg90,
        HayroRotation::Flipped => Rotation::Deg180,
        HayroRotation::FlippedHorizontal => Rotation::Deg270,
    }
}

fn format_version(ver: PdfVersion) -> String {
    match ver {
        PdfVersion::Pdf10 => "1.0",
        PdfVersion::Pdf11 => "1.1",
        PdfVersion::Pdf12 => "1.2",
        PdfVersion::Pdf13 => "1.3",
        PdfVersion::Pdf14 => "1.4",
        PdfVersion::Pdf15 => "1.5",
        PdfVersion::Pdf16 => "1.6",
        PdfVersion::Pdf17 => "1.7",
        PdfVersion::Pdf20 => "2.0",
    }
    .to_owned()
}

/// Detect whether the PDF trailer references an `/Encrypt` dictionary in O(1) via `startxref`.
fn detect_encrypted(backing: &PdfBacking) -> bool {
    crate::trailer::inspect_trailer(backing).has_encrypt
}
