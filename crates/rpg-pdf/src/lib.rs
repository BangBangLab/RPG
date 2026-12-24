//! Lazy zero-copy PDF document facade, metadata/outline/link/annotation/form
//! readers, ISO 32000-1 O(1) incremental update writer, page organizer, and
//! true irreversible content-stream & raster redaction engine.
#![forbid(unsafe_code)]

mod annot_ap;
mod annot_read;
mod annot_write;
mod ap_font;
mod ap_font_emit;
pub mod bundle;
pub mod content_edit;
pub mod document;
pub mod error;
mod font_meta;
mod form_ap;
mod form_design;
mod form_design_catalog;
mod form_parse;
mod forms;
pub mod incremental;
mod links;
pub mod merge;
pub mod ocr_layer;
pub mod organize;
mod outline;
mod pdf_import;
mod pdf_util;
pub mod pdfa_audit;
mod pdfa_prohibited;
mod pdfa_xmp;
pub mod redact;
mod redact_ops;
mod security_crypto;
pub mod security_pdf;
pub mod sig_io;
mod sig_stamp;
mod sig_write;
mod stream_fonts;
mod stream_form;
pub mod stream_geom;
mod stream_ops;
pub mod text_meta;
mod trailer;
pub mod watermark;

pub use bundle::{IncrementalBundle, bake_ocr_layers, build_ocr_incremental_tail};
pub use content_edit::{
    ContentEditReport, apply_content_edits, apply_content_edits_bytes,
    apply_content_edits_with_skips_bytes,
};
pub use document::PdfDocument;
pub use error::PdfError;
pub use incremental::{IncrementalWriter, PdfObj, PreparedSignatureTail};
pub use merge::merge_pdfs;
pub use organize::{
    apply_page_plan_rewrite, rewrite_page_plan_bytes, sanitize_split_prefix, split_page_plan,
    split_pdf,
};
pub use pdf_util::decode_image_bounded;
pub use pdfa_audit::{audit_pdfa, detect_declared_pdfa};
pub use redact::{RedactionReport, RedactionSpec, apply_redactions};
pub use security_pdf::{decrypt_pdf, encrypt_pdf};
pub use sig_io::{
    DEFAULT_SIG_PLACEHOLDER_BYTES, RawPdfSignature, SignatureEmitSpec,
    build_signature_incremental_tail, extract_raw_signatures,
};
pub use stream_geom::{PageImagePlacement, list_page_image_placements};
pub use text_meta::{PdfFontMeta, StreamTextOpMeta, extract_page_text_op_meta};
pub use watermark::{apply_watermark_incremental, build_watermark_incremental_tail};
