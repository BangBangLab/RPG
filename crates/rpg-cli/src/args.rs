//! Shared CLI argument parsing and document-opening utilities.

use anyhow::{Context, Result, bail};
use rpg_io::OpenPolicy;
use rpg_model::{PageRect, ResourceLimits};
use rpg_pdf::PdfDocument;
use std::path::Path;

/// Advance `i` and return the flag argument value following `flag`.
pub(crate) fn next_arg(args: &[String], i: &mut usize, flag: &str) -> Result<String> {
    *i += 1;
    args.get(*i)
        .cloned()
        .with_context(|| format!("missing value after {flag}"))
}

/// Parse a finite positive-area `x0,y0,x1,y1` display-space rectangle in PDF points.
pub(crate) fn parse_rect(s: &str) -> Result<PageRect> {
    let nums: Vec<f32> = s
        .split(',')
        .map(|p| p.trim().parse::<f32>())
        .collect::<std::result::Result<_, _>>()
        .with_context(|| format!("expected x0,y0,x1,y1, got `{s}`"))?;
    if nums.len() != 4 {
        bail!("rect must have exactly 4 comma-separated coordinates");
    }
    if !nums.iter().all(|v| v.is_finite()) {
        bail!("rect coordinates must be finite numbers, got `{s}`");
    }
    let rect = PageRect::new(nums[0], nums[1], nums[2], nums[3]);
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        bail!("rect must have positive width and height, got `{s}`");
    }
    Ok(rect)
}

/// Open a PDF file with uniform `--password` and `--safe-io` policy support.
pub(crate) fn open_pdf(
    path: &Path,
    password: &str,
    safe_io: bool,
    limits: &ResourceLimits,
) -> Result<PdfDocument> {
    let policy = if safe_io {
        OpenPolicy::SafePaged
    } else {
        OpenPolicy::Auto
    };
    Ok(PdfDocument::open(path, password, policy, limits)?)
}
