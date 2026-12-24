//! Pure domain models, strongly-typed PDF coordinate spaces, resource limits,
//! annotations, AcroForms, page plans, and cooperative cancellation primitives
//! for RPG (Rust PDF Glyph).
//!
//! This crate has zero GUI, IO, or PDF parser dependencies.
#![forbid(unsafe_code)]

pub mod annot;
pub mod batch;
mod batch_report;
pub mod content_edit;
pub mod coords;
pub mod diff;
pub mod error;
pub mod form;
pub mod job;
pub mod limits;
pub mod ocr;
pub mod organize;
pub mod page;
pub mod pdfa;
mod rich_text;
pub mod search;
pub mod security;
pub mod text;

pub use annot::{AnnotColor, AnnotId, Annotation, AnnotationKind, StampKind};
pub use batch::{
    BatchEvent, BatchExportFormat, BatchItemResult, BatchItemStatus, BatchRecipe, BatchStep,
    BatchSummaryReport, WatermarkSpec,
};
pub use content_edit::{
    ContentEditId, EditableImage, EditableTextBlock, PageContentEdits, RichTextRun, RunStyle,
    TextAlign, TextBlockStyle, TextFontFamily,
};
pub use coords::{
    PagePoint, PageRect, PageTransform, PdfPoint, PdfRect, PixelPoint, PixelRect, Quad, Rotation,
};
pub use diff::{
    DiffOptions, DiffReport, DiffSummary, MetadataDiffEntry, MultiDocDiffReport, PageAlignMode,
    PageDiff, PageDiffStatus, TextDiffHunk, TextDiffOp, TextDiffSpan, VisualDiffRegion,
};
pub use error::ModelError;
pub use form::{FormFieldId, FormFieldKind, FormWidget};
pub use job::{JobProgress, JobToken};
pub use limits::ResourceLimits;
pub use ocr::{OcrConfig, OcrDeviceKind, OcrPageResult, OcrPreset, OcrTier};
pub use organize::{PagePlan, PagePlanEntry, PlanSaveKind};
pub use page::{
    DocRevision, DocumentId, DocumentMetadata, LinkTarget, OutlineNode, PageIndex, PageLink,
    PageMetrics, PageNumber, PageRangeSpec,
};
pub use pdfa::{
    PdfAAssociationKind, PdfAAttachment, PdfAAuditReport, PdfACheckItem, PdfACheckSeverity,
    PdfAConversionMode, PdfALevel,
};
pub use rich_text::normalize_runs;
pub use search::{SearchHit, SearchOptions};
pub use security::{
    CertSummary, DocMdpPermission, EncryptPolicy, EncryptionAlgorithm, IntegrityStatus,
    PdfPermissions, RevisionCoverage, SecurityInfo, SignatureAppearance, SignatureSubFilter,
    SignatureVerification, TrustStatus,
};
pub use text::{CharBox, PageTextLayer, TextLine, TextSource, WritingDirection};
