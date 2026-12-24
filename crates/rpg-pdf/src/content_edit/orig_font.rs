//! Tier-1 original PDF `/Resources /Font` verification and WinAnsi/StandardEncoding
//! pool enabling zero-substitution pixel-identical reuse when provably safe.

use super::cmap::unicode_to_winansi;
use crate::pdf_util::{pdf_ascii_literal, pdf_name_escaped};
use crate::stream_fonts::{Std14Kind, classify_std14, std14_width_1000};
use crate::stream_geom::resolve_effective_page_resources;
use lopdf::{Document as LopdfDoc, Object, ObjectId};
use rpg_model::{RunStyle, TextFontFamily};
use std::collections::BTreeMap;
use std::fmt::Write as _;

/// Verified Tier-1 original page font encoder eligible for zero-loss reuse.
#[derive(Debug, Clone)]
pub(crate) struct OriginalFontEncoder {
    /// Raw resource name bytes (as stored in `/Resources /Font`).
    pub resource_key_raw: Vec<u8>,
    /// Escaped PDF name ready for `/<escaped> <size> Tf` stream emission.
    pub resource_key_escaped: String,
    pub family: TextFontFamily,
    pub is_bold: bool,
    pub is_italic: bool,
    /// `true` only when `/Encoding /WinAnsiEncoding` is explicitly declared; when `false`
    /// (omitted `/Encoding` on Standard-14 -> Adobe `StandardEncoding`), restrict to the
    /// safe ASCII subset where `StandardEncoding` and `WinAnsiEncoding` agree identically.
    has_explicit_winansi: bool,
    first_char: u8,
    last_char: u8,
    widths_1000: BTreeMap<u8, f32>,
    is_standard14: bool,
    std14_kind: Option<Std14Kind>,
}

impl OriginalFontEncoder {
    /// Returns `true` only when every non-newline character in `text` maps cleanly into
    /// this original PDF font's verified encoding and non-zero glyph width coverage.
    pub(crate) fn can_encode_text(&self, text: &str) -> bool {
        for ch in text.chars() {
            if ch == '\n' || ch == '\r' {
                continue;
            }
            if !self.has_explicit_winansi {
                // Adobe StandardEncoding diverges from WinAnsi on 0x27 ('), 0x60 (`), and >=0x80.
                let cp = ch as u32;
                if !(0x20..=0x7E).contains(&cp) || cp == 0x27 || cp == 0x60 {
                    return false;
                }
            }
            let Some(code) = unicode_to_winansi(ch) else {
                return false;
            };
            if !self.is_standard14
                && (code < self.first_char
                    || code > self.last_char
                    || !self.widths_1000.contains_key(&code))
            {
                return false;
            }
        }
        true
    }

    pub(crate) fn char_advance_pt(&self, ch: char, fs: f32) -> f32 {
        if let Some(code) = unicode_to_winansi(ch) {
            if let Some(&w) = self.widths_1000.get(&code) {
                return (w / 1000.0) * fs;
            }
            if let Some(kind) = self.std14_kind {
                return (f32::from(std14_width_1000(kind, code)) / 1000.0) * fs;
            }
        }
        if self.family == TextFontFamily::Mono {
            fs * 0.60
        } else if ch == ' ' {
            fs * 0.27
        } else {
            fs * 0.48
        }
    }

    pub(crate) fn encode_text_operand(text: &str) -> String {
        if text.is_ascii() {
            return format!("({})", pdf_ascii_literal(text));
        }
        let mut hex = String::with_capacity(text.len() * 2 + 2);
        hex.push('<');
        for ch in text.chars() {
            let b = unicode_to_winansi(ch).unwrap_or(b' ');
            let _ = write!(hex, "{b:02X}");
        }
        hex.push('>');
        hex
    }
}

/// Per-page catalog of Tier-1 reusable original PDF fonts.
#[derive(Debug, Default)]
pub(crate) struct OriginalFontPool {
    encoders: BTreeMap<String, OriginalFontEncoder>,
}

impl OriginalFontPool {
    /// Inspect `page_id`'s effective `/Resources /Font` in `ldoc` and collect Tier-1 fonts.
    pub(crate) fn from_page(ldoc: &LopdfDoc, page_id: ObjectId) -> Self {
        let mut encoders = BTreeMap::new();
        let Some(res) = resolve_effective_page_resources(ldoc, page_id) else {
            return Self { encoders };
        };
        let Ok(fonts_obj) = res.get(b"Font") else {
            return Self { encoders };
        };
        let Ok((_, obj)) = ldoc.dereference(fonts_obj) else {
            return Self { encoders };
        };
        let Ok(fonts_dict) = obj.as_dict() else {
            return Self { encoders };
        };
        for (name, val) in fonts_dict.iter() {
            if let Ok((_, fobj)) = ldoc.dereference(val)
                && let Ok(fdict) = fobj.as_dict()
                && let Some(enc) = try_build_original_encoder(ldoc, name, fdict)
            {
                let lookup_key = String::from_utf8_lossy(&enc.resource_key_raw).into_owned();
                encoders.insert(lookup_key, enc);
            }
        }
        Self { encoders }
    }

    /// Return a Tier-1 encoder if `style.source_font_key` matches a reusable page font
    /// whose family/weight/posture match `style` and that can losslessly encode every char.
    pub(crate) fn match_run(&self, style: &RunStyle, text: &str) -> Option<&OriginalFontEncoder> {
        let key = style.source_font_key.as_deref()?;
        let enc = self.encoders.get(key)?;
        let style_matches = enc.family == style.family
            && enc.is_bold == style.is_bold()
            && enc.is_italic == style.italic;
        (style_matches && enc.can_encode_text(text)).then_some(enc)
    }
}

fn try_build_original_encoder(
    ldoc: &LopdfDoc,
    name: &[u8],
    fdict: &lopdf::Dictionary,
) -> Option<OriginalFontEncoder> {
    let subtype = fdict.get(b"Subtype").and_then(Object::as_name).ok()?;
    if !matches!(subtype, b"Type1" | b"TrueType" | b"MMType1") {
        return None;
    }
    // Decline fonts carrying custom /ToUnicode (may remap code semantics away from WinAnsi).
    if fdict.get(b"ToUnicode").is_ok() {
        return None;
    }
    let base = fdict
        .get(b"BaseFont")
        .and_then(Object::as_name)
        .ok()
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .unwrap_or_default();
    let lower = base.to_ascii_lowercase();
    if lower.contains("symbol")
        || lower.contains("dingbat")
        || lower.contains("wingding")
        || lower.contains("webding")
    {
        return None;
    }
    let is_standard14 = is_standard14_name(&base);
    if !is_standard14 && base.contains('+') {
        return None;
    }

    // Inspect /FontDescriptor: reject Symbolic fonts (Flags bit 3 = 4) and embedded
    // font streams (which may be untagged subsets missing glyphs for newly typed text).
    if let Ok(fd_obj) = fdict.get(b"FontDescriptor")
        && let Ok((_, fd_val)) = ldoc.dereference(fd_obj)
        && let Ok(fd) = fd_val.as_dict()
    {
        if fd
            .get(b"Flags")
            .and_then(Object::as_i64)
            .is_ok_and(|fl| (fl & 4) != 0)
        {
            return None;
        }
        if fd.get(b"FontFile").is_ok()
            || fd.get(b"FontFile2").is_ok()
            || fd.get(b"FontFile3").is_ok()
        {
            return None;
        }
    }

    let has_explicit_winansi = resolve_tier1_encoding(ldoc, fdict, is_standard14)?;
    let (first_char, last_char, widths_1000) = parse_tier1_widths(ldoc, fdict, is_standard14)?;

    let family = if lower.contains("courier") || lower.contains("mono") {
        TextFontFamily::Mono
    } else if lower.contains("times") || lower.contains("serif") {
        TextFontFamily::Serif
    } else {
        TextFontFamily::Sans
    };
    Some(OriginalFontEncoder {
        resource_key_raw: name.to_vec(),
        resource_key_escaped: pdf_name_escaped(name),
        family,
        is_bold: lower.contains("bold") || lower.contains("black") || lower.contains("heavy"),
        is_italic: lower.contains("italic") || lower.contains("oblique"),
        has_explicit_winansi,
        first_char,
        last_char,
        widths_1000,
        is_standard14,
        std14_kind: classify_std14(&base),
    })
}

fn resolve_tier1_encoding(
    ldoc: &LopdfDoc,
    fdict: &lopdf::Dictionary,
    is_standard14: bool,
) -> Option<bool> {
    if let Ok(enc_obj) = fdict.get(b"Encoding") {
        let (_, enc_val) = ldoc.dereference(enc_obj).ok()?;
        match enc_val {
            Object::Name(n) if n.as_slice() == b"WinAnsiEncoding" => Some(true),
            _ => None,
        }
    } else if is_standard14 {
        Some(false)
    } else {
        None
    }
}

fn parse_tier1_widths(
    ldoc: &LopdfDoc,
    fdict: &lopdf::Dictionary,
    is_standard14: bool,
) -> Option<(u8, u8, BTreeMap<u8, f32>)> {
    let mut widths_1000 = BTreeMap::new();
    let mut first_char = 32u8;
    let mut last_char = 126u8;
    if let Ok(fc_raw) = fdict.get(b"FirstChar").and_then(Object::as_i64)
        && let Ok(fc) = u8::try_from(fc_raw)
        && let Ok(w_obj) = fdict.get(b"Widths")
        && let Ok((_, w_val)) = ldoc.dereference(w_obj)
        && let Ok(w_arr) = w_val.as_array()
    {
        first_char = fc;
        for (idx, item) in w_arr.iter().take(256).enumerate() {
            let code_usize = usize::from(fc).saturating_add(idx);
            if code_usize > 255 {
                break;
            }
            let w = match item {
                Object::Integer(i) => *i as f32,
                Object::Real(f) => *f,
                _ => 0.0,
            };
            // Only record non-zero positive widths; 0 denotes missing glyph in sparse tables.
            if w.is_finite() && w > 0.0 {
                let code = code_usize as u8;
                widths_1000.insert(code, w.clamp(50.0, 2000.0));
                last_char = code;
            }
        }
        Some((first_char, last_char, widths_1000))
    } else if is_standard14 {
        Some((first_char, last_char, widths_1000))
    } else {
        None
    }
}

fn is_standard14_name(base: &str) -> bool {
    matches!(
        base,
        "Helvetica"
            | "Helvetica-Bold"
            | "Helvetica-Oblique"
            | "Helvetica-BoldOblique"
            | "Times-Roman"
            | "Times-Bold"
            | "Times-Italic"
            | "Times-BoldItalic"
            | "Courier"
            | "Courier-Bold"
            | "Courier-Oblique"
            | "Courier-BoldOblique"
    )
}
