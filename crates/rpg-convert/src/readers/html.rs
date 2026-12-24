//! HTML5 input reader (`encoding_rs` + `htmd 0.8`) into [`DocumentIr`].

use crate::error::ConvertError;
use crate::ir::DocumentIr;
use crate::readers::markdown::parse_markdown_str;
use crate::readers::{decode_text_bytes, read_bounded_bytes};
use rpg_model::JobToken;
use std::path::Path;

/// Read an HTML file into [`DocumentIr`], stripping active script/style/iframe tags safely.
pub(crate) fn read_html_file(path: &Path, token: &JobToken) -> Result<DocumentIr, ConvertError> {
    token.check()?;
    let bytes = read_bounded_bytes(path)?;
    let html = decode_text_bytes(&bytes);
    let title = extract_html_title(&html);

    let converter = htmd::HtmlToMarkdown::builder()
        .skip_tags(vec![
            "script", "style", "noscript", "iframe", "object", "embed", "canvas",
        ])
        .build();
    let md = converter
        .convert(&html)
        .map_err(|e| ConvertError::Format(format!("html conversion failed: {e}")))?;

    let mut ir = parse_markdown_str(&md, path.parent(), token)?;
    if ir.meta.title.is_none() {
        ir.meta.title = title;
    }
    Ok(ir)
}

fn extract_html_title(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let start = lower.find("<title")?;
    let after_open = html[start..].find('>')? + start + 1;
    let end = lower[after_open..].find("</title>")? + after_open;
    let raw = html[after_open..end].trim();
    if raw.is_empty() {
        return None;
    }
    let decoded = raw
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'");
    Some(decoded)
}
