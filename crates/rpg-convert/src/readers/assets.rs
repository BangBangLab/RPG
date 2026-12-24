//! Safe bounded image asset loader for Markdown/HTML/DOCX inputs (data URIs + canonical relative paths).

use crate::ir::IrAsset;
use crate::svg_util::safe_usvg_options;
use base64::Engine as _;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

/// Maximum individual embedded image asset size allowed from structured inputs (16 MiB).
const MAX_ASSET_BYTES: u64 = 16 * 1024 * 1024;
/// Maximum cumulative raw bytes across all loaded assets in one document (64 MiB).
const MAX_TOTAL_ASSET_BYTES: usize = 64 * 1024 * 1024;
/// Maximum total image assets parsed from a single document.
const MAX_ASSETS: usize = 128;
/// Maximum pixel area for a single embedded raster asset (64 MP).
const MAX_ASSET_PIXELS: u64 = 64_000_000;

/// Resolve a data-URI or safe relative file path under canonical `base_dir` into `assets`.
pub(crate) fn load_image_asset(
    assets: &mut Vec<IrAsset>,
    base_dir: Option<&Path>,
    dest: &str,
) -> Option<usize> {
    if assets.len() >= MAX_ASSETS {
        return None;
    }
    let used_bytes: usize = assets.iter().map(|a| a.bytes.len()).sum();
    if used_bytes >= MAX_TOTAL_ASSET_BYTES {
        return None;
    }
    let trimmed = dest.trim();

    if let Some(rest) = trimmed.strip_prefix("data:") {
        let (meta, payload) = rest.split_once(',')?;
        if !meta.contains(";base64") {
            return None;
        }
        // Bound encoded base64 input length BEFORE allocating decoded bytes.
        let max_b64_len = (MAX_ASSET_BYTES as usize / 3 + 4) * 4;
        if payload.len() > max_b64_len.saturating_mul(2) {
            return None;
        }
        let cleaned: String = payload.chars().filter(|c| !c.is_whitespace()).collect();
        if cleaned.len() > max_b64_len {
            return None;
        }
        let mime = meta.split(';').next().unwrap_or("image/png").to_owned();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(cleaned)
            .ok()?;
        if bytes.len() as u64 > MAX_ASSET_BYTES
            || used_bytes.saturating_add(bytes.len()) > MAX_TOTAL_ASSET_BYTES
        {
            return None;
        }
        return register_asset_bytes(assets, bytes, mime, None);
    }

    // Never fetch remote URLs (100% offline-first guarantee).
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("//") {
        return None;
    }

    // Reject absolute paths and require canonical absolute `base_dir` (blocks path traversal!).
    let rel_path = Path::new(trimmed);
    if rel_path.is_absolute() {
        return None;
    }
    let base = base_dir?;
    if !base.is_absolute() {
        return None;
    }
    let canonical = fs::canonicalize(base.join(rel_path)).ok()?;
    if !canonical.starts_with(base) {
        return None;
    }
    let file = File::open(&canonical).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_ASSET_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_ASSET_BYTES
        || used_bytes.saturating_add(bytes.len()) > MAX_TOTAL_ASSET_BYTES
    {
        return None;
    }

    let ext = canonical
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let mime = match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        _ => "image/png",
    };
    let fname = canonical
        .file_name()
        .and_then(|s| s.to_str())
        .map(ToOwned::to_owned);
    register_asset_bytes(assets, bytes, mime.to_owned(), fname)
}

fn register_asset_bytes(
    assets: &mut Vec<IrAsset>,
    bytes: Vec<u8>,
    mime: String,
    filename: Option<String>,
) -> Option<usize> {
    let (width, height) = if mime == "image/svg+xml" {
        let tree = resvg::usvg::Tree::from_data(&bytes, &safe_usvg_options()).ok()?;
        let sz = tree.size();
        (
            sz.width().round().max(1.0) as u32,
            sz.height().round().max(1.0) as u32,
        )
    } else {
        let (w, h) = image::ImageReader::new(std::io::Cursor::new(&bytes))
            .with_guessed_format()
            .ok()?
            .into_dimensions()
            .ok()?;
        if u64::from(w).saturating_mul(u64::from(h)) > MAX_ASSET_PIXELS {
            return None;
        }
        (w, h)
    };
    let idx = assets.len();
    let ext = match mime.as_str() {
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/svg+xml" => "svg",
        _ => "png",
    };
    assets.push(IrAsset {
        filename: filename.unwrap_or_else(|| format!("asset-{:03}.{ext}", idx + 1)),
        mime,
        width,
        height,
        bytes,
    });
    Some(idx)
}
