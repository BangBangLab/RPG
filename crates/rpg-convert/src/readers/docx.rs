//! Pure-Rust Word (`.docx` / `.doc`) input reader powered by `docxleaf 0.2.4`
//! with bounded untrusted-input decompression limits.

use crate::error::ConvertError;
use crate::ir::DocumentIr;
use crate::readers::markdown::parse_markdown_str;
use crate::readers::read_bounded_bytes;
use rpg_model::JobToken;
use std::path::Path;

/// Read a `.docx` or legacy `.doc` file safely into [`DocumentIr`].
pub(crate) fn read_docx_file(path: &Path, token: &JobToken) -> Result<DocumentIr, ConvertError> {
    token.check()?;
    let bytes = read_bounded_bytes(path)?;

    let mut limits = docxleaf::Limits::default();
    limits.max_entries = 4_096;
    limits.max_part_bytes = 32 * 1024 * 1024;
    limits.max_total_bytes = 64 * 1024 * 1024;
    limits.max_tree_bytes = 128 * 1024 * 1024;
    limits.max_depth = 128;

    let options = docxleaf::Options::default()
        .limits(limits)
        .embed_images(true);

    let md = docxleaf::to_markdown_with(&bytes, &options).map_err(|e| match e.kind() {
        docxleaf::ErrorKind::LimitExceeded => {
            ConvertError::InputLimit(format!("docx exceeded safety limit: {e}"))
        }
        _ => ConvertError::Format(format!("docx read failed: {e}")),
    })?;

    parse_markdown_str(&md, None, token)
}
