//! PDF-to-image export writers supporting PNG, JPEG, WebP, and streaming Multi-page TIFF.

use crate::error::ConvertError;
use crate::writers::{ExportFormat, ExportOptions, ExportReport};
use image::{ColorType, ImageEncoder};
use rpg_io::atomic_write;
use rpg_model::{JobToken, PageRangeSpec};
use rpg_pdf::PdfDocument;
use rpg_render::rasterize_page;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::NamedTempFile;
use tiff::encoder::{Compression, DeflateLevel, TiffEncoder, colortype};

/// Rasterize selected PDF pages to PNG, JPEG, WebP, or a single Multi-page TIFF file.
#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
pub(crate) fn export_pdf_images(
    doc: &PdfDocument,
    opts: &ExportOptions,
    output: &Path,
    token: &JobToken,
) -> Result<ExportReport, ConvertError> {
    let selected = PageRangeSpec::parse(&opts.pages, doc.page_count())?;
    let dpi = if opts.dpi.is_finite() && opts.dpi > 0.0 {
        opts.dpi.clamp(36.0, 600.0)
    } else {
        return Err(ConvertError::Format(
            "DPI must be a finite positive number".into(),
        ));
    };
    let scale = dpi / 72.0;

    if opts.format == ExportFormat::Tiff {
        return export_multipage_tiff(doc, selected.pages(), scale, opts, output, token);
    }

    let has_img_ext = output
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| {
            e.eq_ignore_ascii_case(opts.format.extension())
                || (opts.format == ExportFormat::Jpeg && e.eq_ignore_ascii_case("jpeg"))
        });
    let single_file = selected.pages().len() == 1 && has_img_ext;
    let stem_prefix_in_parent = !single_file && has_img_ext;

    let (target_dir, file_prefix) = if single_file {
        (
            output
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."))
                .to_path_buf(),
            String::new(),
        )
    } else if stem_prefix_in_parent {
        let parent = output
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        let stem = output
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("page")
            .to_owned();
        fs::create_dir_all(&parent)?;
        (parent, stem)
    } else {
        if output.is_file() {
            return Err(ConvertError::Format(format!(
                "output path `{}` is an existing file; pass a directory or image filename for multi-page export",
                output.display()
            )));
        }
        fs::create_dir_all(output)?;
        (output.to_path_buf(), "page".to_owned())
    };

    let mut files_written: Vec<PathBuf> = Vec::with_capacity(selected.pages().len());
    let mut total_bytes = 0u64;

    for &page in selected.pages() {
        token.check()?;
        let bmp = rasterize_page(doc, page, scale, opts.theme, true, &opts.limits)?;
        let encoded = encode_single_bitmap(&bmp, opts.format, opts.jpeg_quality)?;
        let dest = if single_file {
            output.to_path_buf()
        } else {
            target_dir.join(format!(
                "{file_prefix}-{:04}.{}",
                page.to_number().get(),
                opts.format.extension()
            ))
        };
        atomic_write(&dest, None, |w| {
            w.write_all(&encoded)?;
            Ok(())
        })?;
        total_bytes = total_bytes.saturating_add(encoded.len() as u64);
        files_written.push(dest);
    }

    let primary_output = if stem_prefix_in_parent {
        files_written
            .first()
            .cloned()
            .unwrap_or_else(|| target_dir.clone())
    } else {
        output.to_path_buf()
    };

    Ok(ExportReport {
        format: opts.format,
        primary_output,
        files_written,
        pages_processed: selected.pages().len(),
        tables_exported: 0,
        total_bytes,
    })
}

/// Stream multi-page TIFF directly to a same-directory temp file and persist atomically (O(1) page RAM).
fn export_multipage_tiff(
    doc: &PdfDocument,
    pages: &[rpg_model::PageIndex],
    scale: f32,
    opts: &ExportOptions,
    output: &Path,
    token: &JobToken,
) -> Result<ExportReport, ConvertError> {
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let mut tmp = NamedTempFile::new_in(parent)?;
    {
        let mut encoder = TiffEncoder::new(tmp.as_file_mut())
            .map_err(|e| ConvertError::Format(format!("tiff encoder init failed: {e}")))?
            .with_compression(Compression::Deflate(DeflateLevel::Balanced));
        for &page in pages {
            token.check()?;
            let bmp = rasterize_page(doc, page, scale, opts.theme, true, &opts.limits)?;
            let rgb = bmp.to_rgb8();
            encoder
                .write_image::<colortype::RGB8>(bmp.width, bmp.height, &rgb)
                .map_err(|e| {
                    ConvertError::Format(format!(
                        "tiff write failed on page {}: {e}",
                        page.to_number()
                    ))
                })?;
        }
    }
    tmp.as_file().sync_all()?;
    tmp.persist(output)
        .map_err(|e| ConvertError::StdIo(e.error))?;
    let total_bytes = fs::metadata(output)?.len();

    Ok(ExportReport {
        format: ExportFormat::Tiff,
        primary_output: output.to_path_buf(),
        files_written: vec![output.to_path_buf()],
        pages_processed: pages.len(),
        tables_exported: 0,
        total_bytes,
    })
}

fn encode_single_bitmap(
    bmp: &rpg_render::TileBitmap,
    format: ExportFormat,
    jpeg_quality: u8,
) -> Result<Vec<u8>, ConvertError> {
    let mut out = Vec::new();
    match format {
        ExportFormat::Png => {
            let rgba = bmp.to_straight_rgba8();
            image::codecs::png::PngEncoder::new(&mut out)
                .write_image(&rgba, bmp.width, bmp.height, ColorType::Rgba8.into())
                .map_err(|e| ConvertError::Format(format!("png encode failed: {e}")))?;
        }
        ExportFormat::Jpeg => {
            let rgb = bmp.to_rgb8();
            image::codecs::jpeg::JpegEncoder::new_with_quality(
                &mut out,
                jpeg_quality.clamp(30, 100),
            )
            .write_image(&rgb, bmp.width, bmp.height, ColorType::Rgb8.into())
            .map_err(|e| ConvertError::Format(format!("jpeg encode failed: {e}")))?;
        }
        ExportFormat::Webp => {
            let rgba = bmp.to_straight_rgba8();
            image::codecs::webp::WebPEncoder::new_lossless(&mut out)
                .write_image(&rgba, bmp.width, bmp.height, ColorType::Rgba8.into())
                .map_err(|e| ConvertError::Format(format!("webp encode failed: {e}")))?;
        }
        _ => {
            return Err(ConvertError::UnsupportedFormat(format!(
                "not a single-bitmap image format: {format:?}"
            )));
        }
    }
    Ok(out)
}
