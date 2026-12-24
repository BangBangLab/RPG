//! `krilla 0.8.2` PDF/A document builder, safe attachment embedding, and text/image helpers.

use crate::error::ConvertError;
use crate::pdf_out::fonts::{FaceId, PdfFontBank};
use image::codecs::png::PngEncoder;
use image::{ColorType, ImageEncoder};
use krilla::Document;
use krilla::SerializeSettings;
use krilla::configure::{Archival, ConfigurationBuilder};
use krilla::embed::{AssociationKind, EmbeddedFile, MimeType};
use krilla::metadata::{DateTime, Metadata};
use rpg_model::{PdfAAssociationKind, PdfAAttachment, PdfALevel};
use std::collections::HashSet;
use std::fs::File;
use std::io::Read as _;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_ATTACHMENT_BYTES: u64 = 32 * 1024 * 1024;

/// Construct a `krilla::Document` configured for optional ISO 19005 PDF/A validation,
/// synchronized XMP metadata, UTC timestamps, and associated file attachments.
pub(crate) fn build_krilla_pdfa_document(
    level: Option<PdfALevel>,
    title: Option<&str>,
    author: Option<&str>,
    attachments: &[PdfAAttachment],
) -> Result<Document, ConvertError> {
    let mut doc = if let Some(lvl) = level {
        // ISO 19005-4 §6.9 requires PDF/A-4f (Archival::A4F) whenever arbitrary files are embedded.
        let archival = map_archival(lvl, !attachments.is_empty());
        let config = ConfigurationBuilder::new()
            .with_archival_validator(archival)
            .finish()
            .map_err(|e| ConvertError::Format(format!("PDF/A validator config error: {e:?}")))?;
        let settings = SerializeSettings {
            configuration: config,
            xmp_metadata: true,
            no_device_cs: true,
            enable_tagging: false,
            ..SerializeSettings::default()
        };
        Document::new_with(settings)
    } else {
        Document::new()
    };

    let now = current_utc_datetime();
    let mut meta = Metadata::new()
        .producer("RPG (Rust PDF Glyph)".to_owned())
        .creation_date(now)
        .language("en".to_owned());
    if let Some(t) = title.map(str::trim).filter(|s| !s.is_empty()) {
        meta = meta.title(t.to_owned());
    }
    if let Some(a) = author.map(str::trim).filter(|s| !s.is_empty()) {
        meta = meta.authors(vec![a.to_owned()]);
    }
    doc.set_metadata(meta);

    if !attachments.is_empty() {
        if let Some(lvl) = level
            && !lvl.allows_embedded_files()
        {
            return Err(ConvertError::Format(format!(
                "{} does not permit embedded file attachments (use PDF/A-3b, PDF/A-3u, or PDF/A-4)",
                lvl.label()
            )));
        }
        let mut used_names: HashSet<String> = HashSet::new();
        for att in attachments {
            embed_attachment(&mut doc, att, now, &mut used_names)?;
        }
    }

    Ok(doc)
}

/// Strip characters forbidden by ISO 19005 (NUL, BOM, PUA) or missing from `face` (`.notdef`).
pub(crate) fn sanitize_pdfa_text(text: &str, fonts: &PdfFontBank, face: FaceId) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if is_forbidden_pdfa_char(ch) {
            continue;
        }
        if ch.is_control() {
            out.push(' ');
            continue;
        }
        if fonts.has_glyph(face, ch) {
            out.push(ch);
        } else if ch.is_whitespace() && fonts.has_glyph(face, ' ') {
            out.push(' ');
        }
    }
    out
}

pub(crate) fn is_forbidden_pdfa_char(ch: char) -> bool {
    let cp = ch as u32;
    cp == 0
        || cp == 0xFEFF
        || cp == 0xFFFE
        || cp == 0xFFFF
        || (0xE000..=0xF8FF).contains(&cp)
        || (0xF0000..=0x10FFFF).contains(&cp)
}

/// Encode RGBA bytes composited over white as an opaque RGB8 PNG (zero SMask / transparency).
pub(crate) fn encode_opaque_rgb_png(
    rgba: &[u8],
    width: u32,
    height: u32,
) -> Result<Vec<u8>, ConvertError> {
    let rgb = rgba_to_opaque_rgb(rgba);
    let mut out = Vec::new();
    let encoder = PngEncoder::new(&mut out);
    encoder
        .write_image(&rgb, width, height, ColorType::Rgb8.into())
        .map_err(|e| ConvertError::Format(format!("PNG encode failed: {e}")))?;
    Ok(out)
}

/// Composite straight RGBA8 pixels over opaque white into RGB8.
pub(crate) fn rgba_to_opaque_rgb(rgba: &[u8]) -> Vec<u8> {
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

/// Detect whether raw JPEG bytes use 4-component CMYK/YCCK color space (forbidden in PDF/A without CMYK ICC).
pub(crate) fn jpeg_is_cmyk(bytes: &[u8]) -> bool {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return false;
    }
    let mut i = 2usize;
    while i + 4 < bytes.len() {
        if bytes[i] != 0xFF {
            i += 1;
            continue;
        }
        while i < bytes.len() && bytes[i] == 0xFF {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let marker = bytes[i];
        i += 1;
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        if (0xD0..=0xD8).contains(&marker) || marker == 0x01 {
            continue;
        }
        if i + 2 > bytes.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([bytes[i], bytes[i + 1]]) as usize;
        if seg_len < 2 || i + seg_len > bytes.len() {
            break;
        }
        // SOF0..SOF15 (excluding DHT=0xC4, JPG=0xC8, DAC=0xCC): component count is at offset +7.
        if (0xC0..=0xCF).contains(&marker)
            && !matches!(marker, 0xC4 | 0xC8 | 0xCC)
            && i + 7 < bytes.len()
        {
            return bytes[i + 7] == 4;
        }
        i += seg_len;
    }
    false
}

/// Rasterize an SVG tree onto an opaque white RGB8 PNG (used in PDF/A-1b where transparency is banned).
pub(crate) fn rasterize_svg_opaque_png(
    tree: &resvg::usvg::Tree,
    width_pt: f32,
    height_pt: f32,
) -> Option<Vec<u8>> {
    let scale = (200.0 / 72.0_f32).min(4096.0 / width_pt.max(height_pt).max(1.0));
    let w = (width_pt * scale).round().clamp(1.0, 4096.0) as u32;
    let h = (height_pt * scale).round().clamp(1.0, 4096.0) as u32;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h)?;
    pixmap.fill(resvg::tiny_skia::Color::WHITE);
    let sx = w as f32 / tree.size().width().max(1.0);
    let sy = h as f32 / tree.size().height().max(1.0);
    resvg::render(
        tree,
        resvg::tiny_skia::Transform::from_scale(sx, sy),
        &mut pixmap.as_mut(),
    );
    encode_opaque_rgb_png(pixmap.data(), w, h).ok()
}

/// Guess a valid IANA MIME type for embedding source documents into PDF/A-3 / PDF/A-4.
#[must_use]
pub fn guess_mime_from_path(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "md" | "markdown" => "text/markdown",
        "html" | "htm" => "text/html",
        "txt" | "log" => "text/plain",
        "csv" => "text/csv",
        "json" => "application/json",
        "xml" => "application/xml",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ods" => "application/vnd.oasis.opendocument.spreadsheet",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

fn embed_attachment(
    doc: &mut Document,
    att: &PdfAAttachment,
    now: DateTime,
    used_names: &mut HashSet<String>,
) -> Result<(), ConvertError> {
    let meta = std::fs::metadata(&att.path)?;
    if !meta.is_file() {
        return Err(ConvertError::Format(format!(
            "PDF/A attachment {} is not a regular file",
            att.path.display()
        )));
    }
    if meta.len() > MAX_ATTACHMENT_BYTES {
        return Err(ConvertError::InputLimit(format!(
            "PDF/A attachment {} exceeds 32 MiB limit",
            att.path.display()
        )));
    }
    let file = File::open(&att.path)?;
    let mut data = Vec::new();
    file.take(MAX_ATTACHMENT_BYTES + 1).read_to_end(&mut data)?;
    if data.len() as u64 > MAX_ATTACHMENT_BYTES {
        return Err(ConvertError::InputLimit(format!(
            "PDF/A attachment {} exceeds 32 MiB limit",
            att.path.display()
        )));
    }

    let base_name = att
        .path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("attachment.bin")
        .to_owned();
    let filename = disambiguate_filename(&base_name, used_names);

    let mime = MimeType::new(att.mime_type.as_str())
        .or_else(|| MimeType::new(guess_mime_from_path(&att.path)))
        .or_else(|| MimeType::new("application/octet-stream"));
    let desc = if att.description.trim().is_empty() {
        format!("Associated file {filename}")
    } else {
        att.description.trim().to_owned()
    };
    let kind = match att.relationship {
        PdfAAssociationKind::Source => AssociationKind::Source,
        PdfAAssociationKind::Data => AssociationKind::Data,
        PdfAAssociationKind::Alternative => AssociationKind::Alternative,
        PdfAAssociationKind::Supplement => AssociationKind::Supplement,
        PdfAAssociationKind::Unspecified => AssociationKind::Unspecified,
    };
    if doc
        .embed_file(EmbeddedFile {
            path: filename.clone(),
            mime_type: mime,
            description: Some(desc),
            association_kind: kind,
            data: data.into(),
            modification_date: Some(now),
            compress: None,
            location: None,
        })
        .is_none()
    {
        return Err(ConvertError::Format(format!(
            "duplicate embedded PDF/A attachment `{filename}` rejected"
        )));
    }
    Ok(())
}

fn disambiguate_filename(base: &str, used: &mut HashSet<String>) -> String {
    if used.insert(base.to_owned()) {
        return base.to_owned();
    }
    let (stem, ext) = match base.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, Some(e)),
        _ => (base, None),
    };
    for n in 2..10_000usize {
        let cand = match ext {
            Some(e) => format!("{stem}_{n}.{e}"),
            None => format!("{stem}_{n}"),
        };
        if used.insert(cand.clone()) {
            return cand;
        }
    }
    base.to_owned()
}

fn map_archival(level: PdfALevel, has_attachments: bool) -> Archival {
    match level {
        PdfALevel::A1b => Archival::A1_B,
        PdfALevel::A2b => Archival::A2_B,
        PdfALevel::A2u => Archival::A2_U,
        PdfALevel::A3b => Archival::A3_B,
        PdfALevel::A3u => Archival::A3_U,
        PdfALevel::A4 if has_attachments => Archival::A4F,
        PdfALevel::A4 => Archival::A4,
    }
}

fn current_utc_datetime() -> DateTime {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(1_700_000_000);
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = (rem / 3600) as u8;
    let minute = ((rem % 3600) / 60) as u8;
    let second = (rem % 60) as u8;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u8;
    let year = (y + i64::from(m <= 2)).clamp(1970, 9999) as u16;
    DateTime::new(year)
        .month(m)
        .day(d)
        .hour(hour)
        .minute(minute)
        .second(second)
        .utc_offset_hour(0)
}
