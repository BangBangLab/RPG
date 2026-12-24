//! Streaming image, Multi-page TIFF, and vector SVG to PDF pipeline with optional offline OCR.
//!
//! Emits pages incrementally (avoiding multi-gigabyte RGBA frame buffering), preserves
//! native JPEG/PNG/WebP passthrough bytes for compact PDFs, unpacks 1/2/4-bit CCITT fax
//! TIFF scans accurately, and enforces strict pre-decode pixel limits.

use crate::error::ConvertError;
use crate::ir::IrAsset;
use crate::pdf_out::fonts::PdfFontBank;
use crate::pdf_out::pdfa::draw_searchable_text_underlay;
use crate::pdf_out::pdfa_doc::{build_krilla_pdfa_document, encode_opaque_rgb_png, jpeg_is_cmyk};
use crate::pdf_out::render::draw_asset;
use crate::pdf_out::{CreateOptions, CreateReport, PageSizePreset};
use crate::readers::read_bounded_bytes;
use crate::svg_util::safe_usvg_options;
use krilla::Document;
use krilla::geom::{Size, Transform};
use krilla::image::Image;
use krilla::page::PageSettings;
use rpg_io::atomic_write;
use rpg_model::{JobToken, OcrPageResult, PageIndex, ResourceLimits};
use rpg_ocr::OcrEngine;
use rpg_pdf::{PdfDocument, bake_ocr_layers};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use tiff::decoder::{Decoder, DecodingResult};

/// Maximum frames unpacked from a single multi-page TIFF input.
const MAX_TIFF_PAGES: usize = 500;
/// Maximum total pixels permitted for a single raster input image (64 MP).
const MAX_IMAGE_PIXELS: u64 = 64_000_000;

/// Convert one or more images (PNG, JPEG, WebP, BMP, Multi-page TIFF, SVG) into a PDF.
pub fn images_to_pdf(
    inputs: &[PathBuf],
    opts: &CreateOptions,
    ocr_engine: Option<&OcrEngine>,
    output: &Path,
    token: &JobToken,
) -> Result<CreateReport, ConvertError> {
    if inputs.is_empty() {
        return Err(ConvertError::Format(
            "at least one image input is required".into(),
        ));
    }
    if !opts.margin_pt.is_finite() || opts.margin_pt < 0.0 {
        return Err(ConvertError::Format(
            "margin must be a finite non-negative number".into(),
        ));
    }

    let mut doc = build_krilla_pdfa_document(
        opts.pdfa_level,
        opts.title.as_deref(),
        None,
        &opts.pdfa_attachments,
    )?;
    let fonts = if opts.pdfa_level.is_some() && opts.ocr_images && ocr_engine.is_some() {
        Some(PdfFontBank::load()?)
    } else {
        None
    };

    let mut page_count = 0usize;
    let mut inline_ocr_pages = 0usize;
    let mut ocr_results: Vec<OcrPageResult> = Vec::new();
    let mut emitter = PageEmitter {
        doc: &mut doc,
        opts,
        ocr_engine,
        fonts: fonts.as_ref(),
        page_count: &mut page_count,
        inline_ocr_pages: &mut inline_ocr_pages,
        ocr_results: &mut ocr_results,
    };

    for path in inputs {
        token.check()?;
        emit_input_path(path, &mut emitter, token)?;
    }
    if page_count == 0 {
        return Err(ConvertError::Format(
            "no decodable image frames found".into(),
        ));
    }

    let base_pdf = doc
        .finish()
        .map_err(|e| ConvertError::Format(format!("image PDF creation failed: {e:?}")))?;

    let ocr_pages_baked = inline_ocr_pages + ocr_results.len();
    let final_len = if ocr_results.is_empty() {
        atomic_write(output, None, |w| {
            w.write_all(&base_pdf)?;
            Ok(())
        })?;
        base_pdf.len() as u64
    } else {
        let mut limits = ResourceLimits::default();
        limits.max_pages = limits.max_pages.max(page_count.saturating_add(16));
        let opened = PdfDocument::from_bytes(base_pdf, "", &limits)?;
        bake_ocr_layers(&opened, &ocr_results, output, None)?;
        std::fs::metadata(output)?.len()
    };

    Ok(CreateReport {
        output_path: output.to_path_buf(),
        page_count,
        ocr_pages_baked,
        output_bytes: final_len,
    })
}

struct PageEmitter<'a> {
    doc: &'a mut Document,
    opts: &'a CreateOptions,
    ocr_engine: Option<&'a OcrEngine>,
    fonts: Option<&'a PdfFontBank>,
    page_count: &'a mut usize,
    inline_ocr_pages: &'a mut usize,
    ocr_results: &'a mut Vec<OcrPageResult>,
}

impl PageEmitter<'_> {
    fn emit_svg(&mut self, asset: &IrAsset, width: f32, height: f32) -> Result<(), ConvertError> {
        let (pw, ph, dx, dy, dw, dh) =
            compute_image_placement(width, height, self.opts.page_size, self.opts.margin_pt);
        let settings = PageSettings::from_wh(pw, ph)
            .ok_or_else(|| ConvertError::Format("invalid SVG page dimensions".into()))?;
        let mut page = self.doc.start_page_with(settings);
        let mut surface = page.surface();
        if let Some(size) = Size::from_wh(dw, dh) {
            draw_asset(&mut surface, asset, dx, dy, size, self.opts.pdfa_level);
        }
        surface.finish();
        page.finish();
        *self.page_count += 1;
        Ok(())
    }

    fn emit_raster(
        &mut self,
        krilla_img: Image,
        width: u32,
        height: u32,
        ocr_rgb: Option<Vec<u8>>,
    ) -> Result<(), ConvertError> {
        let idx = *self.page_count;
        let (pw, ph, dx, dy, dw, dh) = compute_image_placement(
            width as f32,
            height as f32,
            self.opts.page_size,
            self.opts.margin_pt,
        );
        let settings = PageSettings::from_wh(pw, ph)
            .ok_or_else(|| ConvertError::Format("invalid image page dimensions".into()))?;

        let ocr_result = if self.opts.ocr_images
            && let Some(engine) = self.ocr_engine
            && let Some(rgb) = ocr_rgb
            && let Ok(mut res) =
                engine.recognize_image_rgb(PageIndex(idx as u32), width, height, rgb, dw, dh)
        {
            if dx > 0.01 || dy > 0.01 {
                offset_ocr_layer(&mut res.layer, dx, dy);
            }
            (!res.layer.lines.is_empty()).then_some(res)
        } else {
            None
        };

        let mut page = self.doc.start_page_with(settings);
        let mut surface = page.surface();
        // In PDF/A mode, bake sanitized Unicode OCR text FIRST inside krilla (zero post-hoc edit!).
        if let (Some(fonts), Some(res)) = (self.fonts, &ocr_result) {
            draw_searchable_text_underlay(&mut surface, &res.layer, fonts);
            *self.inline_ocr_pages += 1;
        }
        if let Some(size) = Size::from_wh(dw, dh) {
            surface.push_transform(&Transform::from_translate(dx, dy));
            surface.draw_image(krilla_img, size);
            surface.pop();
        }
        surface.finish();
        page.finish();
        *self.page_count += 1;

        if self.fonts.is_none()
            && let Some(res) = ocr_result
        {
            self.ocr_results.push(res);
        }
        Ok(())
    }
}

fn emit_input_path(
    path: &Path,
    emitter: &mut PageEmitter<'_>,
    token: &JobToken,
) -> Result<(), ConvertError> {
    let bytes = read_bounded_bytes(path)?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if ext == "svg" {
        let tree = resvg::usvg::Tree::from_data(&bytes, &safe_usvg_options())
            .map_err(|e| ConvertError::Format(format!("invalid SVG {}: {e}", path.display())))?;
        let sz = tree.size();
        let asset = IrAsset {
            filename: path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("figure.svg")
                .to_owned(),
            mime: "image/svg+xml".into(),
            width: sz.width().round().max(1.0) as u32,
            height: sz.height().round().max(1.0) as u32,
            bytes,
        };
        return emitter.emit_svg(&asset, sz.width().max(1.0), sz.height().max(1.0));
    }

    if ext == "tif" || ext == "tiff" {
        return emit_tiff_frames(&bytes, emitter, token);
    }

    // Pre-validate dimensions BEFORE decoding full bitmap (blocks decompression bombs!).
    let reader = image::ImageReader::new(Cursor::new(&bytes))
        .with_guessed_format()
        .map_err(|e| {
            ConvertError::Format(format!("cannot inspect image {}: {e}", path.display()))
        })?;
    let detected_fmt = reader.format();
    let (w, h) = reader.into_dimensions().map_err(|e| {
        ConvertError::Format(format!("cannot read image size {}: {e}", path.display()))
    })?;
    if u64::from(w).saturating_mul(u64::from(h)) > MAX_IMAGE_PIXELS {
        return Err(ConvertError::InputLimit(format!(
            "image {} ({w}x{h}) exceeds 64 MP pixel limit",
            path.display()
        )));
    }

    let interpolate = emitter.opts.pdfa_level.is_none();
    let forbid_alpha = emitter
        .opts
        .pdfa_level
        .is_some_and(|l| !l.allows_transparency());
    let forbid_cmyk = emitter.opts.pdfa_level.is_some();
    let jpeg_ok = !forbid_cmyk || !jpeg_is_cmyk(&bytes);
    // Fast passthrough for native JPEG/PNG/WebP bytes avoids bloated RGBA+SMask re-encoding.
    let passthrough = if forbid_alpha {
        match detected_fmt {
            Some(image::ImageFormat::Jpeg) if jpeg_ok => {
                Image::from_jpeg(bytes.clone().into(), false).ok()
            }
            _ => None,
        }
    } else {
        match detected_fmt {
            Some(image::ImageFormat::Jpeg) if jpeg_ok => {
                Image::from_jpeg(bytes.clone().into(), interpolate).ok()
            }
            Some(image::ImageFormat::Png) => {
                Image::from_png(bytes.clone().into(), interpolate).ok()
            }
            Some(image::ImageFormat::WebP) => {
                Image::from_webp(bytes.clone().into(), interpolate).ok()
            }
            _ => None,
        }
    };

    if let Some(kimg) = passthrough {
        let ocr_rgb = if emitter.opts.ocr_images && emitter.ocr_engine.is_some() {
            decode_rgb8_bounded(&bytes)?
        } else {
            None
        };
        return emitter.emit_raster(kimg, w, h, ocr_rgb);
    }

    // Fallback for BMP/other formats (or PDF/A-1b opaque flattening): decode bounded.
    let img = decode_image_bounded(&bytes)?;
    let rgba = img.to_rgba8();
    let raw_rgba = rgba.into_raw();
    let ocr_rgb = (emitter.opts.ocr_images && emitter.ocr_engine.is_some())
        .then(|| rgba_to_rgb_white(&raw_rgba));
    let kimg = if emitter.opts.pdfa_level.is_some() {
        let png = encode_opaque_rgb_png(&raw_rgba, w, h)?;
        Image::from_png(png.into(), false)
            .map_err(|e| ConvertError::Format(format!("PDF/A PNG encode failed: {e}")))?
    } else {
        Image::from_rgba8(raw_rgba, w, h)
    };
    emitter.emit_raster(kimg, w, h, ocr_rgb)
}

fn decode_image_bounded(bytes: &[u8]) -> Result<image::DynamicImage, ConvertError> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| ConvertError::Format(format!("image format error: {e}")))?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    reader
        .decode()
        .map_err(|e| ConvertError::Format(format!("image decode failed: {e}")))
}

fn decode_rgb8_bounded(bytes: &[u8]) -> Result<Option<Vec<u8>>, ConvertError> {
    let img = decode_image_bounded(bytes)?;
    let rgba = img.to_rgba8();
    Ok(Some(rgba_to_rgb_white(rgba.as_raw())))
}

fn emit_tiff_frames(
    bytes: &[u8],
    emitter: &mut PageEmitter<'_>,
    token: &JobToken,
) -> Result<(), ConvertError> {
    let mut decoder = Decoder::new(Cursor::new(bytes))
        .map_err(|e| ConvertError::Format(format!("tiff decode error: {e}")))?;
    for _ in 0..MAX_TIFF_PAGES {
        token.check()?;
        let (w, h) = decoder
            .dimensions()
            .map_err(|e| ConvertError::Format(format!("tiff dimensions failed: {e}")))?;
        if u64::from(w).saturating_mul(u64::from(h)) > MAX_IMAGE_PIXELS {
            return Err(ConvertError::InputLimit(
                "TIFF frame exceeds 64 MP pixel limit".into(),
            ));
        }
        let colortype = decoder
            .colortype()
            .map_err(|e| ConvertError::Format(format!("tiff colortype failed: {e}")))?;
        let decoded = decoder
            .read_image()
            .map_err(|e| ConvertError::Format(format!("tiff frame read failed: {e}")))?;
        let rgba = tiff_result_to_rgba(decoded, colortype, w, h)?;
        let ocr_rgb = (emitter.opts.ocr_images && emitter.ocr_engine.is_some())
            .then(|| rgba_to_rgb_white(&rgba));
        let kimg = if emitter.opts.pdfa_level.is_some() {
            let png = encode_opaque_rgb_png(&rgba, w, h)?;
            Image::from_png(png.into(), false)
                .map_err(|e| ConvertError::Format(format!("PDF/A TIFF frame encode failed: {e}")))?
        } else {
            Image::from_rgba8(rgba, w, h)
        };
        emitter.emit_raster(kimg, w, h, ocr_rgb)?;

        if !decoder.more_images() || decoder.next_image().is_err() {
            break;
        }
    }
    Ok(())
}

fn tiff_result_to_rgba(
    res: DecodingResult,
    ct: tiff::ColorType,
    w: u32,
    h: u32,
) -> Result<Vec<u8>, ConvertError> {
    let pixels = (w as usize).saturating_mul(h as usize);
    let data: Vec<u8> = match res {
        DecodingResult::U8(v) => v,
        DecodingResult::U16(v) => v.into_iter().map(|x| (x >> 8) as u8).collect(),
        _ => {
            return Err(ConvertError::Format(
                "unsupported TIFF sample format (expected 8-bit or 16-bit)".into(),
            ));
        }
    };
    let mut rgba = Vec::with_capacity(pixels.saturating_mul(4));
    match ct {
        tiff::ColorType::RGBA(8 | 16) => {
            rgba.extend_from_slice(&data[..pixels.saturating_mul(4).min(data.len())]);
        }
        tiff::ColorType::RGB(8 | 16) => {
            for px in data.as_chunks::<3>().0.iter().take(pixels) {
                rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
        }
        tiff::ColorType::Gray(8 | 16) => {
            for &g in data.iter().take(pixels) {
                rgba.extend_from_slice(&[g, g, g, 255]);
            }
        }
        // Unpack MSB-first packed 1/2/4-bit scanlines (including CCITT G3/G4 bilevel fax scans).
        tiff::ColorType::Gray(bits @ (1 | 2 | 4)) => {
            let bits_u = usize::from(bits);
            let mask = (1u8 << bits) - 1;
            let scale = 255u8 / mask;
            let row_bytes = (w as usize).saturating_mul(bits_u).div_ceil(8);
            for row in 0..(h as usize) {
                let row_start = row.saturating_mul(row_bytes);
                for col in 0..(w as usize) {
                    let bit_offset = col * bits_u;
                    let byte = data.get(row_start + bit_offset / 8).copied().unwrap_or(255);
                    let shift = 8 - bits_u - (bit_offset % 8);
                    let sample = ((byte >> shift) & mask).saturating_mul(scale);
                    rgba.extend_from_slice(&[sample, sample, sample, 255]);
                }
            }
        }
        tiff::ColorType::GrayA(8 | 16) => {
            for px in data.as_chunks::<2>().0.iter().take(pixels) {
                rgba.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
            }
        }
        other => {
            return Err(ConvertError::Format(format!(
                "unsupported TIFF color type: {other:?}"
            )));
        }
    }
    if rgba.len() < pixels.saturating_mul(4) {
        rgba.resize(pixels.saturating_mul(4), 255);
    }
    Ok(rgba)
}

fn compute_image_placement(
    img_w: f32,
    img_h: f32,
    preset: PageSizePreset,
    margin_pt: f32,
) -> (f32, f32, f32, f32, f32, f32) {
    let w = img_w.max(1.0);
    let h = img_h.max(1.0);
    if preset == PageSizePreset::FitImage {
        let mut scale = if w > 1200.0 || h > 1200.0 {
            72.0 / 150.0
        } else {
            0.75
        };
        // Apply uniform scale so aspect ratio is NEVER distorted even for tall screenshots/panoramas.
        let max_side = (w * scale).max(h * scale);
        if max_side > 2400.0 {
            scale *= 2400.0 / max_side;
        }
        let min_side = (w * scale).min(h * scale);
        if min_side < 72.0 && max_side < 2400.0 {
            scale *= (72.0 / min_side).min(2400.0 / max_side);
        }
        let pw = (w * scale).max(16.0);
        let ph = (h * scale).max(16.0);
        return (pw, ph, 0.0, 0.0, pw, ph);
    }
    let (pw, ph) = preset.dimensions_pt();
    let m = margin_pt.clamp(0.0, 72.0);
    let box_w = (pw - m * 2.0).max(36.0);
    let box_h = (ph - m * 2.0).max(36.0);
    let ratio = (box_w / w).min(box_h / h);
    let dw = (w * ratio).max(1.0);
    let dh = (h * ratio).max(1.0);
    let dx = (pw - dw) * 0.5;
    let dy = (ph - dh) * 0.5;
    (pw, ph, dx, dy, dw, dh)
}

fn rgba_to_rgb_white(rgba: &[u8]) -> Vec<u8> {
    let mut rgb = Vec::with_capacity((rgba.len() / 4).saturating_mul(3));
    for px in rgba.as_chunks::<4>().0 {
        let a = u16::from(px[3]);
        if a == 255 {
            rgb.extend_from_slice(&px[..3]);
        } else {
            let inv = 255u16.saturating_sub(a);
            rgb.push(((u16::from(px[0]) * a + 255 * inv) / 255) as u8);
            rgb.push(((u16::from(px[1]) * a + 255 * inv) / 255) as u8);
            rgb.push(((u16::from(px[2]) * a + 255 * inv) / 255) as u8);
        }
    }
    rgb
}

fn offset_ocr_layer(layer: &mut rpg_model::PageTextLayer, dx: f32, dy: f32) {
    for line in &mut layer.lines {
        line.rect.x0 += dx;
        line.rect.x1 += dx;
        line.rect.y0 += dy;
        line.rect.y1 += dy;
        for ch in &mut line.chars {
            ch.rect.x0 += dx;
            ch.rect.x1 += dx;
            ch.rect.y0 += dy;
            ch.rect.y1 += dy;
        }
    }
}
