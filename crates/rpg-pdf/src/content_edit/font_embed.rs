//! Compact subsetted Unicode/CJK Type0 (`Identity-H` + `/ToUnicode` CMap) and
//! Standard-14 WinAnsi font embedder for direct PDF content editing.
//!
//! Allocates collision-free `/Resources /Font` keys and ISO 32000-1 §9.6.4
//! distinct 6-letter subset prefixes so multi-save editing sessions never
//! overwrite or corrupt previously embedded font subsets.

use super::cmap::{
    build_cid_widths_array, build_tounicode_cmap, compute_subset_tag, unicode_to_winansi,
};
use crate::error::PdfError;
use crate::pdf_util::pdf_ascii_literal;
use crate::stream_geom::alloc_unique_resource_name;
use lopdf::{Document as LopdfDoc, Object, ObjectId, Stream, StringFormat, dictionary};
use rpg_io::{FontRole, shared_font_ref};
use rpg_model::TextFontFamily;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::sync::Arc;
use subsetter::{GlyphRemapper, subset};
use ttf_parser::{Face, RawFace, Tag};

/// Logical font slot separating family, bold weight, and Latin vs CJK script fallback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct FontSlot {
    pub family: TextFontFamily,
    pub bold: bool,
    pub cjk_fallback: bool,
}

impl FontSlot {
    /// Base resource prefix before collision disambiguation.
    pub(crate) fn resource_prefix(self) -> String {
        let fam = match self.family {
            TextFontFamily::Sans => "S",
            TextFontFamily::Serif => "R",
            TextFontFamily::Mono => "M",
        };
        let b = if self.bold { "B" } else { "R" };
        let c = if self.cjk_fallback { "C" } else { "L" };
        format!("RpgEdit{fam}{b}{c}")
    }
}

/// Embedded font ready to encode UTF-8 text into PDF `Tj` string operands.
pub(crate) enum EmbeddedFont {
    /// Compact subsetted Type0 CID font (`Identity-H` + `/ToUnicode` CMap).
    SubsetType0 {
        obj_id: ObjectId,
        res_name: String,
        char_to_gid: BTreeMap<char, u16>,
    },
    /// Fallback Standard-14 Type1 font with WinAnsiEncoding.
    Standard14 { obj_id: ObjectId, res_name: String },
}

impl EmbeddedFont {
    pub(crate) fn obj_id(&self) -> ObjectId {
        match self {
            Self::SubsetType0 { obj_id, .. } | Self::Standard14 { obj_id, .. } => *obj_id,
        }
    }

    pub(crate) fn resource_name(&self) -> &str {
        match self {
            Self::SubsetType0 { res_name, .. } | Self::Standard14 { res_name, .. } => res_name,
        }
    }

    /// Encode a run of text as a PDF string literal (`<hex>` for Type0, `(winansi)` for Type1).
    pub(crate) fn encode_text_operand(&self, text: &str) -> String {
        match self {
            Self::SubsetType0 { char_to_gid, .. } => {
                let mut hex = String::with_capacity(text.len() * 4 + 2);
                hex.push('<');
                for ch in text.chars() {
                    let gid = char_to_gid.get(&ch).copied().unwrap_or(0);
                    let _ = write!(hex, "{gid:04X}");
                }
                hex.push('>');
                hex
            }
            Self::Standard14 { .. } => {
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
    }
}

/// Cached per-slot glyph advance and coverage lookup avoiding repeated `Face::parse`.
struct CachedMetrics {
    upem: f32,
    advances: BTreeMap<char, u16>,
}

/// Collects used glyphs across all edited text runs, measures advances accurately,
/// and materializes minimal subsetted PDF font objects into a [`LopdfDoc`].
pub(crate) struct FontRegistry {
    used_chars: BTreeMap<FontSlot, BTreeSet<char>>,
    metrics_cache: BTreeMap<FontSlot, Option<CachedMetrics>>,
}

impl FontRegistry {
    pub(crate) fn new() -> Self {
        Self {
            used_chars: BTreeMap::new(),
            metrics_cache: BTreeMap::new(),
        }
    }

    /// Resolve which [`FontSlot`] should render `ch` for `(family, bold)`.
    pub(crate) fn choose_slot(&mut self, family: TextFontFamily, bold: bool, ch: char) -> FontSlot {
        let primary = FontSlot {
            family,
            bold,
            cjk_fallback: false,
        };
        if self.slot_supports_char(primary, ch) {
            return primary;
        }
        let cjk = FontSlot {
            family,
            bold,
            cjk_fallback: true,
        };
        if self.slot_supports_char(cjk, ch) {
            return cjk;
        }
        primary
    }

    /// Record all characters in `text` so their glyphs are retained in the font subset.
    pub(crate) fn register_text(&mut self, family: TextFontFamily, bold: bool, text: &str) {
        for ch in text.chars() {
            if ch == '\n' || ch == '\r' {
                continue;
            }
            let slot = self.choose_slot(family, bold, ch);
            self.used_chars.entry(slot).or_default().insert(ch);
        }
    }

    /// Measure one character's horizontal advance in PDF points at `font_size_pt`.
    pub(crate) fn char_advance_pt(
        &mut self,
        family: TextFontFamily,
        bold: bool,
        ch: char,
        font_size_pt: f32,
    ) -> f32 {
        let slot = self.choose_slot(family, bold, ch);
        if let Some(adv) = self.cached_advance(slot, ch) {
            return adv * font_size_pt;
        }
        if ch.is_ascii() {
            if family == TextFontFamily::Mono {
                font_size_pt * 0.60
            } else if ch == ' ' {
                font_size_pt * 0.28
            } else {
                font_size_pt * 0.54
            }
        } else {
            font_size_pt * 1.0
        }
    }

    /// Embed all registered slots with collision-free resource names and unique subset prefixes.
    pub(crate) fn materialize(
        &self,
        ldoc: &mut LopdfDoc,
        existing_font_keys: &mut BTreeSet<Vec<u8>>,
    ) -> Result<BTreeMap<FontSlot, EmbeddedFont>, PdfError> {
        let mut out = BTreeMap::new();
        for (&slot, chars) in &self.used_chars {
            if chars.is_empty() {
                continue;
            }
            let res_name = alloc_unique_resource_name(existing_font_keys, &slot.resource_prefix());
            let embedded = embed_slot(ldoc, slot, chars, res_name)?;
            out.insert(slot, embedded);
        }
        Ok(out)
    }

    fn slot_supports_char(&mut self, slot: FontSlot, ch: char) -> bool {
        self.cached_advance(slot, ch).is_some()
    }

    fn cached_advance(&mut self, slot: FontSlot, ch: char) -> Option<f32> {
        let entry = self.metrics_cache.entry(slot).or_insert_with(|| {
            let bytes = slot_font_bytes(slot)?;
            let face = Face::parse(bytes.as_slice(), 0).ok()?;
            Some(CachedMetrics {
                upem: f32::from(face.units_per_em().max(1)),
                advances: BTreeMap::new(),
            })
        });
        let cached = entry.as_mut()?;
        if let Some(&adv) = cached.advances.get(&ch) {
            return Some(f32::from(adv) / cached.upem);
        }
        let bytes = slot_font_bytes(slot)?;
        let face = Face::parse(bytes.as_slice(), 0).ok()?;
        let gid = face.glyph_index(ch)?;
        let adv = face
            .glyph_hor_advance(gid)
            .unwrap_or(cached.upem as u16 / 2);
        cached.advances.insert(ch, adv);
        Some(f32::from(adv) / cached.upem)
    }
}

fn slot_font_bytes(slot: FontSlot) -> Option<&'static Arc<Vec<u8>>> {
    let role = if slot.cjk_fallback {
        if slot.bold {
            FontRole::CjkBold
        } else {
            FontRole::CjkRegular
        }
    } else {
        match (slot.family, slot.bold) {
            (TextFontFamily::Mono, _) => FontRole::Mono,
            // For pure WinAnsi Serif without a dedicated serif system font, embed Standard-14 Times.
            (TextFontFamily::Serif, _) => return None,
            (TextFontFamily::Sans, true) => FontRole::LatinBold,
            (TextFontFamily::Sans, false) => FontRole::LatinRegular,
        }
    };
    shared_font_ref(role)
}

fn embed_slot(
    ldoc: &mut LopdfDoc,
    slot: FontSlot,
    chars: &BTreeSet<char>,
    res_name: String,
) -> Result<EmbeddedFont, PdfError> {
    if let Some(bytes) = slot_font_bytes(slot)
        && let Some(embedded) =
            try_embed_subset_type0(ldoc, slot, bytes.as_slice(), chars, &res_name)
    {
        return Ok(embedded);
    }
    let has_non_winansi = chars.iter().any(|&c| unicode_to_winansi(c).is_none());
    if has_non_winansi {
        // Retry with CJK/Latin fallback font before failing.
        for fallback_role in [
            FontRole::CjkRegular,
            FontRole::CjkBold,
            FontRole::LatinRegular,
        ] {
            if let Some(bytes) = shared_font_ref(fallback_role)
                && let Some(embedded) =
                    try_embed_subset_type0(ldoc, slot, bytes.as_slice(), chars, &res_name)
            {
                return Ok(embedded);
            }
        }
        return Err(PdfError::Unsupported(
            "no system/bundled Unicode font available to embed non-Latin edited text".into(),
        ));
    }
    Ok(embed_standard14(ldoc, slot, res_name))
}

fn embed_standard14(ldoc: &mut LopdfDoc, slot: FontSlot, res_name: String) -> EmbeddedFont {
    let base = match (slot.family, slot.bold) {
        (TextFontFamily::Sans, true) => "Helvetica-Bold",
        (TextFontFamily::Sans, false) => "Helvetica",
        (TextFontFamily::Serif, true) => "Times-Bold",
        (TextFontFamily::Serif, false) => "Times-Roman",
        (TextFontFamily::Mono, true) => "Courier-Bold",
        (TextFontFamily::Mono, false) => "Courier",
    };
    let obj_id = ldoc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => base,
        "Encoding" => "WinAnsiEncoding",
    });
    EmbeddedFont::Standard14 { obj_id, res_name }
}

fn try_embed_subset_type0(
    ldoc: &mut LopdfDoc,
    slot: FontSlot,
    raw_font: &[u8],
    chars: &BTreeSet<char>,
    res_name: &str,
) -> Option<EmbeddedFont> {
    let face = Face::parse(raw_font, 0).ok()?;
    let is_truetype = face.raw_face().table(Tag::from_bytes(b"glyf")).is_some();
    let is_cff = !is_truetype && face.raw_face().table(Tag::from_bytes(b"CFF ")).is_some();
    if !is_truetype && !is_cff {
        return None;
    }

    let upem = f64::from(face.units_per_em().max(1));
    let scale = 1000.0 / upem;

    let mut remapper = GlyphRemapper::new();
    let mut char_to_gid: BTreeMap<char, u16> = BTreeMap::new();
    let mut new_gid_to_char: BTreeMap<u16, char> = BTreeMap::new();
    let mut new_gid_to_width: BTreeMap<u16, i64> = BTreeMap::new();

    let notdef_w = face
        .glyph_hor_advance(ttf_parser::GlyphId(0))
        .map_or(500, |a| (f64::from(a) * scale).round() as i64);
    new_gid_to_width.insert(0, notdef_w);

    for &ch in chars {
        if let Some(orig_gid) = face.glyph_index(ch) {
            let new_gid = remapper.remap(orig_gid.0);
            char_to_gid.insert(ch, new_gid);
            new_gid_to_char.entry(new_gid).or_insert(ch);
            let adv = face
                .glyph_hor_advance(orig_gid)
                .map_or(500, |a| (f64::from(a) * scale).round() as i64);
            new_gid_to_width.insert(new_gid, adv);
        }
    }

    let subset_sfnt = subset(raw_font, 0, &remapper).ok()?;
    let (font_file_key, font_file_id, cid_subtype) = if is_truetype {
        let len1 = subset_sfnt.len() as i64;
        let mut s = Stream::new(dictionary! { "Length1" => len1 }, subset_sfnt);
        let _ = s.compress();
        ("FontFile2", ldoc.add_object(s), "CIDFontType2")
    } else {
        let sub_raw = RawFace::parse(&subset_sfnt, 0).ok()?;
        let cff_bytes = sub_raw.table(Tag::from_bytes(b"CFF "))?.to_vec();
        let mut s = Stream::new(dictionary! { "Subtype" => "CIDFontType0C" }, cff_bytes);
        let _ = s.compress();
        ("FontFile3", ldoc.add_object(s), "CIDFontType0")
    };

    let tag = compute_subset_tag(res_name, chars);
    let ps_name = format!("{tag}+{res_name}");
    let bbox = face.global_bounding_box();
    let ascent = (f64::from(face.ascender()) * scale).round() as i64;
    let descent = (f64::from(face.descender()) * scale).round() as i64;
    let cap_h = face
        .capital_height()
        .map_or(ascent, |h| (f64::from(h) * scale).round() as i64);

    let mut descriptor = dictionary! {
        "Type" => "FontDescriptor",
        "FontName" => ps_name.as_str(),
        "Flags" => 4_i64,
        "FontBBox" => vec![
            Object::Integer((f64::from(bbox.x_min) * scale).round() as i64),
            Object::Integer((f64::from(bbox.y_min) * scale).round() as i64),
            Object::Integer((f64::from(bbox.x_max) * scale).round() as i64),
            Object::Integer((f64::from(bbox.y_max) * scale).round() as i64),
        ],
        "ItalicAngle" => 0_i64,
        "Ascent" => ascent,
        "Descent" => descent,
        "CapHeight" => cap_h,
        "StemV" => if slot.bold { 120_i64 } else { 80_i64 },
    };
    descriptor.set(font_file_key, Object::Reference(font_file_id));
    let desc_id = ldoc.add_object(descriptor);

    let widths_array = build_cid_widths_array(&new_gid_to_width);
    let mut cid_font = dictionary! {
        "Type" => "Font",
        "Subtype" => cid_subtype,
        "BaseFont" => ps_name.as_str(),
        "CIDSystemInfo" => dictionary! {
            "Registry" => Object::String(b"Adobe".to_vec(), StringFormat::Literal),
            "Ordering" => Object::String(b"Identity".to_vec(), StringFormat::Literal),
            "Supplement" => 0_i64,
        },
        "FontDescriptor" => desc_id,
        "DW" => 1000_i64,
        "W" => Object::Array(widths_array),
    };
    if is_truetype {
        cid_font.set("CIDToGIDMap", Object::Name(b"Identity".to_vec()));
    }
    let cid_id = ldoc.add_object(cid_font);

    let tounicode_bytes = build_tounicode_cmap(&new_gid_to_char);
    let mut tounicode_stream = Stream::new(dictionary! {}, tounicode_bytes);
    let _ = tounicode_stream.compress();
    let tounicode_id = ldoc.add_object(tounicode_stream);

    let type0_id = ldoc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type0",
        "BaseFont" => ps_name.as_str(),
        "Encoding" => "Identity-H",
        "DescendantFonts" => vec![Object::Reference(cid_id)],
        "ToUnicode" => tounicode_id,
    });

    Some(EmbeddedFont::SubsetType0 {
        obj_id: type0_id,
        res_name: res_name.to_owned(),
        char_to_gid,
    })
}
