//! Tier-2 compact Unicode/CJK Type0 (`Identity-H` + `/ToUnicode` CMap) and
//! Standard-14 WinAnsi font embedder for direct PDF content editing.
//!
//! Tier-1 original PDF font reuse lives in [`super::orig_font`]; backend-agnostic
//! font subsetting lives in [`super::font_subset`].

use super::cmap::{build_cid_widths_array, unicode_to_winansi};
use super::font_subset::{PreparedFontSubset, SubsetBuildSpec, build_font_subset};
use super::orig_font::OriginalFontEncoder;
use crate::error::PdfError;
use crate::stream_geom::alloc_unique_resource_name;
use lopdf::{Document as LopdfDoc, Object, ObjectId, Stream, StringFormat, dictionary};
use rpg_io::{FontRole, shared_font_face};
use rpg_model::TextFontFamily;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::sync::Arc;
use ttf_parser::Face;

/// Logical font slot separating family, bold, italic, and Latin vs CJK fallback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct FontSlot {
    pub family: TextFontFamily,
    pub bold: bool,
    pub italic: bool,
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
        let w = match (self.bold, self.italic) {
            (true, true) => "BI",
            (true, false) => "B",
            (false, true) => "I",
            (false, false) => "R",
        };
        let c = if self.cjk_fallback { "C" } else { "L" };
        format!("RpgEdit{fam}{w}{c}")
    }
}

/// Embedded Tier-2 font ready to encode UTF-8 text into PDF `Tj` string operands.
pub(crate) enum EmbeddedFont {
    /// Compact subsetted Type0 CID font (`Identity-H` + `/ToUnicode` CMap).
    SubsetType0 {
        obj_id: ObjectId,
        res_name: String,
        char_to_gid: BTreeMap<char, u16>,
        face_is_italic: bool,
    },
    /// Fallback Standard-14 Type1 font with WinAnsiEncoding.
    Standard14 {
        obj_id: ObjectId,
        res_name: String,
        face_is_italic: bool,
    },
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

    pub(crate) fn face_is_italic(&self) -> bool {
        match self {
            Self::SubsetType0 { face_is_italic, .. } | Self::Standard14 { face_is_italic, .. } => {
                *face_is_italic
            }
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
            Self::Standard14 { .. } => OriginalFontEncoder::encode_text_operand(text),
        }
    }
}

struct CachedMetrics {
    face: Face<'static>,
    upem: f32,
    advances: HashMap<char, Option<u16>>,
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

    /// Resolve which [`FontSlot`] should render `ch` for `(family, bold, italic)`.
    pub(crate) fn choose_slot(
        &mut self,
        family: TextFontFamily,
        bold: bool,
        italic: bool,
        ch: char,
    ) -> FontSlot {
        let primary = FontSlot {
            family,
            bold,
            italic,
            cjk_fallback: false,
        };
        if self.slot_supports_char(primary, ch) {
            return primary;
        }
        let cjk = FontSlot {
            family,
            bold,
            italic,
            cjk_fallback: true,
        };
        if self.slot_supports_char(cjk, ch) {
            return cjk;
        }
        primary
    }

    /// Record all characters in `text` so their glyphs are retained in the font subset.
    pub(crate) fn register_text(
        &mut self,
        family: TextFontFamily,
        bold: bool,
        italic: bool,
        text: &str,
    ) {
        for ch in text.chars() {
            if ch == '\n' || ch == '\r' {
                continue;
            }
            let slot = self.choose_slot(family, bold, italic, ch);
            self.used_chars.entry(slot).or_default().insert(ch);
        }
    }

    /// Measure one character's horizontal advance in PDF points at `font_size_pt` using `slot`.
    pub(crate) fn slot_char_advance_pt(
        &mut self,
        slot: FontSlot,
        ch: char,
        font_size_pt: f32,
    ) -> f32 {
        if let Some(adv) = self.cached_advance(slot, ch) {
            return adv * font_size_pt;
        }
        if ch.is_ascii() {
            if slot.family == TextFontFamily::Mono {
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

    /// Measure one character's horizontal advance in PDF points at `font_size_pt`.
    pub(crate) fn char_advance_pt(
        &mut self,
        family: TextFontFamily,
        bold: bool,
        italic: bool,
        ch: char,
        font_size_pt: f32,
    ) -> f32 {
        let slot = self.choose_slot(family, bold, italic, ch);
        self.slot_char_advance_pt(slot, ch, font_size_pt)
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
            let (bytes, idx) = slot_font_face(slot)?;
            let face = Face::parse(bytes.as_slice(), idx).ok()?;
            let upem = f32::from(face.units_per_em().max(1));
            Some(CachedMetrics {
                face,
                upem,
                advances: HashMap::new(),
            })
        });
        let cached = entry.as_mut()?;
        let adv_opt = *cached.advances.entry(ch).or_insert_with(|| {
            let gid = cached.face.glyph_index(ch)?;
            Some(
                cached
                    .face
                    .glyph_hor_advance(gid)
                    .unwrap_or(cached.upem as u16 / 2),
            )
        });
        adv_opt.map(|adv| f32::from(adv) / cached.upem)
    }
}

fn slot_font_role(slot: FontSlot) -> FontRole {
    if slot.cjk_fallback {
        match (slot.family, slot.bold) {
            (TextFontFamily::Serif, true) => FontRole::CjkSerifBold,
            (TextFontFamily::Serif, false) => FontRole::CjkSerifRegular,
            (_, true) => FontRole::CjkBold,
            (_, false) => FontRole::CjkRegular,
        }
    } else {
        match (slot.family, slot.bold, slot.italic) {
            (TextFontFamily::Mono, true, _) => FontRole::MonoBold,
            (TextFontFamily::Mono, false, _) => FontRole::Mono,
            (TextFontFamily::Serif, true, true) => FontRole::SerifBoldItalic,
            (TextFontFamily::Serif, true, false) => FontRole::SerifBold,
            (TextFontFamily::Serif, false, true) => FontRole::SerifItalic,
            (TextFontFamily::Serif, false, false) => FontRole::SerifRegular,
            (TextFontFamily::Sans, true, true) => FontRole::LatinBoldItalic,
            (TextFontFamily::Sans, true, false) => FontRole::LatinBold,
            (TextFontFamily::Sans, false, true) => FontRole::LatinItalic,
            (TextFontFamily::Sans, false, false) => FontRole::LatinRegular,
        }
    }
}

fn slot_font_face(slot: FontSlot) -> Option<(&'static Arc<Vec<u8>>, u32)> {
    shared_font_face(slot_font_role(slot))
}

fn embed_slot(
    ldoc: &mut LopdfDoc,
    slot: FontSlot,
    chars: &BTreeSet<char>,
    res_name: String,
) -> Result<EmbeddedFont, PdfError> {
    if let Some((bytes, face_index)) = slot_font_face(slot)
        && let Some(prep) = build_font_subset(&SubsetBuildSpec {
            raw_font: bytes.as_slice(),
            face_index,
            res_name: &res_name,
            family: slot.family,
            bold: slot.bold,
            italic: slot.italic,
            cjk: slot.cjk_fallback,
            chars,
        })
    {
        return Ok(emit_subset_to_lopdf(ldoc, prep, res_name));
    }
    if chars.iter().any(|&c| unicode_to_winansi(c).is_none()) {
        for fallback_role in [
            FontRole::CjkSerifRegular,
            FontRole::CjkRegular,
            FontRole::CjkBold,
            FontRole::LatinRegular,
        ] {
            if let Some((bytes, face_index)) = shared_font_face(fallback_role)
                && let Some(prep) = build_font_subset(&SubsetBuildSpec {
                    raw_font: bytes.as_slice(),
                    face_index,
                    res_name: &res_name,
                    family: slot.family,
                    bold: slot.bold,
                    italic: slot.italic,
                    cjk: true,
                    chars,
                })
            {
                return Ok(emit_subset_to_lopdf(ldoc, prep, res_name));
            }
        }
        return Err(PdfError::Unsupported(
            "no system/bundled Unicode font available to embed non-Latin edited text".into(),
        ));
    }
    Ok(embed_standard14(ldoc, slot, res_name))
}

fn embed_standard14(ldoc: &mut LopdfDoc, slot: FontSlot, res_name: String) -> EmbeddedFont {
    let base = match (slot.family, slot.bold, slot.italic) {
        (TextFontFamily::Sans, true, true) => "Helvetica-BoldOblique",
        (TextFontFamily::Sans, true, false) => "Helvetica-Bold",
        (TextFontFamily::Sans, false, true) => "Helvetica-Oblique",
        (TextFontFamily::Sans, false, false) => "Helvetica",
        (TextFontFamily::Serif, true, true) => "Times-BoldItalic",
        (TextFontFamily::Serif, true, false) => "Times-Bold",
        (TextFontFamily::Serif, false, true) => "Times-Italic",
        (TextFontFamily::Serif, false, false) => "Times-Roman",
        (TextFontFamily::Mono, true, true) => "Courier-BoldOblique",
        (TextFontFamily::Mono, true, false) => "Courier-Bold",
        (TextFontFamily::Mono, false, true) => "Courier-Oblique",
        (TextFontFamily::Mono, false, false) => "Courier",
    };
    let obj_id = ldoc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => base,
        "Encoding" => "WinAnsiEncoding",
    });
    EmbeddedFont::Standard14 {
        obj_id,
        res_name,
        face_is_italic: slot.italic,
    }
}

fn emit_subset_to_lopdf(
    ldoc: &mut LopdfDoc,
    prep: PreparedFontSubset,
    res_name: String,
) -> EmbeddedFont {
    let (font_file_key, font_file_id, cid_subtype) = if prep.is_truetype {
        let len1 = prep.font_stream_bytes.len() as i64;
        let mut s = Stream::new(dictionary! { "Length1" => len1 }, prep.font_stream_bytes);
        let _ = s.compress();
        ("FontFile2", ldoc.add_object(s), "CIDFontType2")
    } else {
        let mut s = Stream::new(
            dictionary! { "Subtype" => "CIDFontType0C" },
            prep.font_stream_bytes,
        );
        let _ = s.compress();
        ("FontFile3", ldoc.add_object(s), "CIDFontType0")
    };

    let mut descriptor = dictionary! {
        "Type" => "FontDescriptor",
        "FontName" => prep.ps_name.as_str(),
        "Flags" => prep.flags,
        "FontBBox" => vec![
            Object::Integer(prep.bbox[0]),
            Object::Integer(prep.bbox[1]),
            Object::Integer(prep.bbox[2]),
            Object::Integer(prep.bbox[3]),
        ],
        "ItalicAngle" => prep.italic_angle,
        "FontWeight" => prep.font_weight,
        "Ascent" => prep.ascent,
        "Descent" => prep.descent,
        "CapHeight" => prep.cap_height,
        "StemV" => prep.stem_v,
    };
    descriptor.set(font_file_key, Object::Reference(font_file_id));
    let desc_id = ldoc.add_object(descriptor);

    let widths_array = build_cid_widths_array(&prep.gid_widths);
    let mut cid_font = dictionary! {
        "Type" => "Font",
        "Subtype" => cid_subtype,
        "BaseFont" => prep.ps_name.as_str(),
        "CIDSystemInfo" => dictionary! {
            "Registry" => Object::String(b"Adobe".to_vec(), StringFormat::Literal),
            "Ordering" => Object::String(b"Identity".to_vec(), StringFormat::Literal),
            "Supplement" => 0_i64,
        },
        "FontDescriptor" => desc_id,
        "DW" => 1000_i64,
        "W" => Object::Array(widths_array),
    };
    if prep.is_truetype {
        cid_font.set("CIDToGIDMap", Object::Name(b"Identity".to_vec()));
    }
    let cid_id = ldoc.add_object(cid_font);

    let mut tounicode_stream = Stream::new(dictionary! {}, prep.tounicode_cmap);
    let _ = tounicode_stream.compress();
    let tounicode_id = ldoc.add_object(tounicode_stream);

    let type0_id = ldoc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type0",
        "BaseFont" => prep.ps_name.as_str(),
        "Encoding" => "Identity-H",
        "DescendantFonts" => vec![Object::Reference(cid_id)],
        "ToUnicode" => tounicode_id,
    });

    EmbeddedFont::SubsetType0 {
        obj_id: type0_id,
        res_name,
        char_to_gid: prep.char_to_gid,
        face_is_italic: prep.face_is_italic,
    }
}
