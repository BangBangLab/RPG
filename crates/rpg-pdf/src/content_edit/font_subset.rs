//! Backend-agnostic TrueType/CFF font subsetting builder shared by both
//! `lopdf::Document` (`content_edit`) and `IncrementalWriter` (Phase 4 `/AP`
//! CJK annotation & AcroForm streams).

use super::cmap::{build_tounicode_cmap, compute_subset_tag};
use rpg_model::TextFontFamily;
use std::collections::{BTreeMap, BTreeSet};
use subsetter::{GlyphRemapper, subset};
use ttf_parser::{Face, RawFace, Style, Tag};

/// Input descriptor for building a backend-agnostic PDF Type0 font subset.
pub struct SubsetBuildSpec<'a> {
    /// Raw TrueType/OpenType/TTC font file bytes.
    pub raw_font: &'a [u8],
    /// Sub-face index inside `.ttc` collections (`0` for single-face fonts).
    pub face_index: u32,
    /// Resource name salt (used to generate deterministic 6-letter subset prefix).
    pub res_name: &'a str,
    /// Logical typeface family (controls PDF `/Flags` Serif/FixedPitch bits and `/BaseFont`).
    pub family: TextFontFamily,
    /// Bold weight flag (controls `/StemV`, `/FontWeight`, and `/BaseFont`).
    pub bold: bool,
    /// Italic posture flag (controls `/Flags` Italic bit, `/ItalicAngle`, and `/BaseFont`).
    pub italic: bool,
    /// Whether this subset represents a CJK fallback slot.
    pub cjk: bool,
    /// Exact Unicode characters whose glyphs must be retained in the subset.
    pub chars: &'a BTreeSet<char>,
}

/// Self-contained subsetted Type0 (`Identity-H` + `/ToUnicode`) font payload ready
/// to be emitted into either `lopdf::Document` or `IncrementalWriter`.
pub struct PreparedFontSubset {
    /// Subsetted SFNT (TrueType) or raw CFF bytes ready for `/FontFile2` or `/FontFile3`.
    pub font_stream_bytes: Vec<u8>,
    /// `true` for TrueType (`/FontFile2` + `CIDFontType2`), `false` for CFF (`/FontFile3` + `CIDFontType0`).
    pub is_truetype: bool,
    /// ISO 32000-1 §9.6.4 PostScript subset name (`ABCDEF+RpgSerif-BoldItalic`).
    pub ps_name: String,
    /// ISO 32000-1 Table 123 `/Flags` bitmask (FixedPitch, Serif, Symbolic, Italic).
    pub flags: i64,
    /// `/ItalicAngle` (`-12` for italic faces, `0` otherwise).
    pub italic_angle: i64,
    /// `/FontWeight` (`700` bold / `400` regular).
    pub font_weight: i64,
    /// `/Ascent` in 1/1000 em units.
    pub ascent: i64,
    /// `/Descent` in 1/1000 em units.
    pub descent: i64,
    /// `/CapHeight` in 1/1000 em units.
    pub cap_height: i64,
    /// `/StemV` in 1/1000 em units.
    pub stem_v: i64,
    /// `/FontBBox` `[x_min, y_min, x_max, y_max]` in 1/1000 em units.
    pub bbox: [i64; 4],
    /// Mapping from Unicode scalar to remapped subset GlyphID (`CID` under `Identity-H`).
    pub char_to_gid: BTreeMap<char, u16>,
    /// Mapping from remapped GlyphID to 1/1000-em advance width for `/W`.
    pub gid_widths: BTreeMap<u16, i64>,
    /// Uncompressed `/ToUnicode` CMap stream bytes.
    pub tounicode_cmap: Vec<u8>,
    /// `true` when the underlying font face itself is genuinely italic/oblique.
    pub face_is_italic: bool,
}

impl PreparedFontSubset {
    /// Group sorted `(gid -> width_1000)` entries into contiguous `(start_gid, widths)` runs
    /// suitable for emitting compact ISO 32000 CIDFont `/W` arrays across any PDF backend.
    #[must_use]
    pub fn contiguous_width_runs(&self) -> Vec<(u16, Vec<i64>)> {
        contiguous_cid_width_runs(&self.gid_widths)
    }
}

/// Group sorted `(gid -> width_1000)` entries into contiguous `(start_gid, widths)` runs.
#[must_use]
pub(crate) fn contiguous_cid_width_runs(widths: &BTreeMap<u16, i64>) -> Vec<(u16, Vec<i64>)> {
    let mut runs = Vec::new();
    let mut run_start: Option<u16> = None;
    let mut run_vals: Vec<i64> = Vec::new();
    let mut prev_gid: u16 = 0;

    for (&gid, &w) in widths {
        if let Some(start) = run_start {
            if gid == prev_gid.saturating_add(1) {
                run_vals.push(w);
                prev_gid = gid;
                continue;
            }
            runs.push((start, std::mem::take(&mut run_vals)));
        }
        run_start = Some(gid);
        prev_gid = gid;
        run_vals.push(w);
    }
    if let Some(start) = run_start {
        runs.push((start, run_vals));
    }
    runs
}

/// Build a compact, ISO 32000-compliant font subset payload decoupled from any PDF writer backend.
#[must_use]
pub fn build_font_subset(spec: &SubsetBuildSpec<'_>) -> Option<PreparedFontSubset> {
    let face = Face::parse(spec.raw_font, spec.face_index).ok()?;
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
    let mut gid_widths: BTreeMap<u16, i64> = BTreeMap::new();

    // Hard safety cap well below subsetter's u16::MAX GlyphRemapper limit so
    // adversarial multi-plane Unicode input can never panic inside subsetter.
    const MAX_SUBSET_CHARS: usize = 16_384;

    let notdef_w = face
        .glyph_hor_advance(ttf_parser::GlyphId(0))
        .map_or(500, |a| (f64::from(a) * scale).round() as i64);
    gid_widths.insert(0, notdef_w);

    for &ch in spec.chars.iter().take(MAX_SUBSET_CHARS) {
        if let Some(orig_gid) = face.glyph_index(ch)
            && orig_gid.0 != 0
        {
            let new_gid = remapper.remap(orig_gid.0);
            char_to_gid.insert(ch, new_gid);
            new_gid_to_char.entry(new_gid).or_insert(ch);
            let adv = face
                .glyph_hor_advance(orig_gid)
                .map_or(500, |a| (f64::from(a) * scale).round() as i64);
            gid_widths.insert(new_gid, adv);
        }
    }

    let subset_sfnt = subset(spec.raw_font, spec.face_index, &remapper).ok()?;
    let font_stream_bytes = if is_truetype {
        subset_sfnt
    } else {
        let sub_raw = RawFace::parse(&subset_sfnt, 0).ok()?;
        sub_raw.table(Tag::from_bytes(b"CFF "))?.to_vec()
    };

    let face_is_italic = matches!(face.style(), Style::Italic | Style::Oblique);
    let ps_name = format_subset_ps_name(spec);
    let flags = compute_descriptor_flags(spec);

    let bbox = face.global_bounding_box();
    let ascent = (f64::from(face.ascender()) * scale).round() as i64;
    let descent = (f64::from(face.descender()) * scale).round() as i64;
    let cap_height = face
        .capital_height()
        .map_or(ascent, |h| (f64::from(h) * scale).round() as i64);

    Some(PreparedFontSubset {
        font_stream_bytes,
        is_truetype,
        ps_name,
        flags,
        italic_angle: if spec.italic { -12 } else { 0 },
        font_weight: if spec.bold { 700 } else { 400 },
        ascent,
        descent,
        cap_height,
        stem_v: if spec.bold { 120 } else { 80 },
        bbox: [
            (f64::from(bbox.x_min) * scale).round() as i64,
            (f64::from(bbox.y_min) * scale).round() as i64,
            (f64::from(bbox.x_max) * scale).round() as i64,
            (f64::from(bbox.y_max) * scale).round() as i64,
        ],
        char_to_gid,
        gid_widths,
        tounicode_cmap: build_tounicode_cmap(&new_gid_to_char),
        face_is_italic,
    })
}

fn format_subset_ps_name(spec: &SubsetBuildSpec<'_>) -> String {
    let tag = compute_subset_tag(spec.res_name, spec.chars);
    let fam_tag = match (spec.family, spec.cjk) {
        (TextFontFamily::Serif, true) => "RpgCjkSerif",
        (TextFontFamily::Serif, false) => "RpgSerif",
        (TextFontFamily::Mono, _) => "RpgMono",
        (TextFontFamily::Sans, true) => "RpgCjkSans",
        (TextFontFamily::Sans, false) => "RpgSans",
    };
    let style_tag = match (spec.bold, spec.italic) {
        (true, true) => "BoldItalic",
        (true, false) => "Bold",
        (false, true) => "Italic",
        (false, false) => "Regular",
    };
    format!("{tag}+{fam_tag}-{style_tag}")
}

fn compute_descriptor_flags(spec: &SubsetBuildSpec<'_>) -> i64 {
    // ISO 32000-1 Table 123 FontDescriptor /Flags:
    // bit 0 (1) = FixedPitch, bit 1 (2) = Serif, bit 2 (4) = Symbolic, bit 6 (64) = Italic.
    let mut flags: i64 = 4;
    if spec.family == TextFontFamily::Mono {
        flags |= 1;
    }
    if spec.family == TextFontFamily::Serif {
        flags |= 2;
    }
    if spec.italic {
        flags |= 64;
    }
    flags
}
