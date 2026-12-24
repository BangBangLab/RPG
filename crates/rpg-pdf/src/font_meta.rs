//! PDF `/Resources /Font` dictionary metadata parser & family/weight/italic classifier
//! shared by [`crate::text_meta`].

use crate::text_meta::StreamTextOpMeta;
use hayro_syntax::object::{Array, Dict, Name, Object};
use rpg_model::TextFontFamily;
use std::collections::BTreeMap;

/// Resolved PDF font dictionary typography metadata.
#[derive(Debug, Clone, PartialEq)]
pub struct PdfFontMeta {
    /// Resource key used by `Tf` (without leading `/`, e.g. `"F1"`).
    pub resource_key: String,
    /// Whether this font came from a nested Form XObject's local `/Resources`.
    pub from_form_xobject: bool,
    /// Raw PDF `/BaseFont` name (e.g. `"ABCDEF+TimesNewRomanPS-BoldMT"`).
    pub base_font: String,
    /// Classified logical family (`Sans` / `Serif` / `Mono`).
    pub family: TextFontFamily,
    /// CSS-like numeric weight (`100..=900`; `>= 600` is bold).
    pub weight: u16,
    /// Italic / oblique posture flag.
    pub italic: bool,
    /// Typographic ascender in 1/1000 em units (default `800.0`).
    pub ascent_1000: f32,
    /// Typographic descender in 1/1000 em units (default `-200.0`).
    pub descent_1000: f32,
}

impl Default for PdfFontMeta {
    fn default() -> Self {
        Self {
            resource_key: String::new(),
            from_form_xobject: false,
            base_font: String::new(),
            family: TextFontFamily::Sans,
            weight: 400,
            italic: false,
            ascent_1000: 800.0,
            descent_1000: -200.0,
        }
    }
}

pub(crate) fn parse_font_dict_meta(
    key: &str,
    fdict: &Dict<'_>,
    from_form_xobject: bool,
) -> PdfFontMeta {
    let base_font = fdict
        .get::<Name<'_>>(b"BaseFont")
        .map(|n| n.as_str().to_owned())
        .unwrap_or_default();

    // For Type0 composite fonts, inspect DescendantFonts[0] /FontDescriptor.
    let desc = fdict.get::<Dict<'_>>(b"FontDescriptor").or_else(|| {
        let arr = fdict.get::<Array<'_>>(b"DescendantFonts")?;
        let first = arr.iter::<Dict<'_>>().next()?;
        first.get::<Dict<'_>>(b"FontDescriptor")
    });

    let flags = desc
        .as_ref()
        .and_then(|d| d.get::<i64>(b"Flags"))
        .unwrap_or(0);
    let fd_weight = desc
        .as_ref()
        .and_then(|d| d.get::<f32>(b"FontWeight"))
        .filter(|w| w.is_finite() && *w >= 100.0 && *w <= 950.0);
    let stem_v = desc
        .as_ref()
        .and_then(|d| d.get::<f32>(b"StemV"))
        .filter(|v| v.is_finite() && *v > 0.0);
    let italic_angle = desc
        .as_ref()
        .and_then(|d| d.get::<f32>(b"ItalicAngle"))
        .filter(|a| a.is_finite())
        .unwrap_or(0.0);
    let ascent_1000 = desc
        .as_ref()
        .and_then(|d| d.get::<f32>(b"Ascent"))
        .filter(|v| v.is_finite() && *v > 100.0 && *v < 1500.0)
        .unwrap_or(800.0);
    let descent_1000 = desc
        .as_ref()
        .and_then(|d| d.get::<f32>(b"Descent"))
        .filter(|v| v.is_finite() && *v > -1000.0 && *v <= 0.0)
        .unwrap_or(-200.0);

    let stripped_name = strip_subset_prefix(&base_font);
    let lower = stripped_name.to_ascii_lowercase();

    let family = classify_font_family(&lower, flags);
    let weight = classify_font_weight(&lower, fd_weight, stem_v);
    let italic = (flags & (1 << 6)) != 0
        || italic_angle.abs() >= 2.0
        || lower.contains("italic")
        || lower.contains("oblique")
        || lower.contains("slant")
        || lower.starts_with("cmti")
        || lower.starts_with("cmsl");

    PdfFontMeta {
        resource_key: key.to_owned(),
        from_form_xobject,
        base_font,
        family,
        weight,
        italic,
        ascent_1000,
        descent_1000,
    }
}

fn strip_subset_prefix(name: &str) -> &str {
    if let Some((prefix, rest)) = name.split_once('+')
        && prefix.len() == 6
        && prefix.bytes().all(|b| b.is_ascii_uppercase())
    {
        return rest;
    }
    name
}

/// Classify PDF font family (`Mono` / `Serif` / `Sans`) using both `/FontDescriptor /Flags`
/// (ISO 32000-1 Table 123: bit 0 = FixedPitch, bit 1 = Serif) and `/BaseFont` name tokens.
pub(crate) fn classify_font_family(lower_name: &str, flags: i64) -> TextFontFamily {
    let flag_mono = (flags & 1) != 0;
    let flag_serif = (flags & 2) != 0;

    if flag_mono
        || lower_name.contains("mono")
        || lower_name.contains("courier")
        || lower_name.contains("consolas")
        || lower_name.contains("menlo")
        || lower_name.contains("monaco")
        || lower_name.contains("code")
        || lower_name.contains("inconsolata")
        || lower_name.starts_with("cmtt")
    {
        return TextFontFamily::Mono;
    }
    if lower_name.contains("sans")
        || lower_name.contains("helvetica")
        || lower_name.contains("arial")
        || lower_name.contains("calibri")
        || lower_name.contains("segoe")
        || lower_name.contains("pingfang")
        || lower_name.contains("yahei")
        || lower_name.contains("heiti")
        || lower_name.contains("simhei")
        || lower_name.contains("fandolhei")
        || lower_name.contains("gothic")
        || lower_name.contains("inter")
        || lower_name.contains("roboto")
    {
        return TextFontFamily::Sans;
    }
    if flag_serif
        || lower_name.contains("serif")
        || lower_name.contains("times")
        || lower_name.contains("georgia")
        || lower_name.contains("garamond")
        || lower_name.contains("palatino")
        || lower_name.contains("cambria")
        || lower_name.contains("baskerville")
        || lower_name.contains("book")
        || lower_name.contains("song")
        || lower_name.contains("simsun")
        || lower_name.contains("ming")
        || lower_name.contains("mincho")
        || lower_name.contains("kai")
        || lower_name.contains("fangsong")
        || lower_name.starts_with("cmr")
        || lower_name.starts_with("cmbx")
        || lower_name.starts_with("cmti")
    {
        return TextFontFamily::Serif;
    }
    TextFontFamily::Sans
}

fn classify_font_weight(lower_name: &str, fd_weight: Option<f32>, stem_v: Option<f32>) -> u16 {
    if lower_name.contains("black") || lower_name.contains("heavy") {
        return 800;
    }
    if lower_name.contains("bold")
        || lower_name.contains("-bd")
        || lower_name.ends_with("bd")
        || lower_name.starts_with("cmbx")
    {
        return 700;
    }
    if lower_name.contains("semibold") || lower_name.contains("demi") {
        return 600;
    }
    if let Some(w) = fd_weight {
        return w.round().clamp(100.0, 900.0) as u16;
    }
    if let Some(sv) = stem_v
        && sv >= 108.0
    {
        return 700;
    }
    if lower_name.contains("medium") {
        return 500;
    }
    if lower_name.contains("light") || lower_name.contains("thin") {
        return 300;
    }
    400
}

/// Prevent an earlier `Tj`/`TJ` operator's estimated bounding box from overflowing into a
/// subsequent operator starting to its right on the exact same baseline (`O(N log N)`).
pub(crate) fn clamp_same_baseline_overlaps(ops: &mut [StreamTextOpMeta]) {
    if ops.len() < 2 {
        return;
    }
    let mut buckets: BTreeMap<(bool, i32), Vec<usize>> = BTreeMap::new();
    for (idx, op) in ops.iter().enumerate() {
        let band = (op.baseline_pt.y / 4.0).floor() as i32;
        buckets
            .entry((op.is_invisible_ocr, band))
            .or_default()
            .push(idx);
    }
    for list in buckets.values_mut() {
        list.sort_by(|&a, &b| ops[a].rect.x0.total_cmp(&ops[b].rect.x0));
    }

    let mut clamps: Vec<(usize, f32)> = Vec::new();
    for (i, op) in ops.iter().enumerate() {
        let tol_y = (op.font_size_pt * 0.45).max(3.0);
        let b_lo = ((op.baseline_pt.y - tol_y) / 4.0).floor() as i32;
        let b_hi = ((op.baseline_pt.y + tol_y) / 4.0).floor() as i32;
        let mut next_x0 = f32::INFINITY;
        for (_, list) in buckets.range((op.is_invisible_ocr, b_lo)..=(op.is_invisible_ocr, b_hi)) {
            let start = list.partition_point(|&j| ops[j].rect.x0 <= op.rect.x0 + 1.0);
            for &j in &list[start..] {
                if ops[j].rect.x0 >= next_x0 {
                    break;
                }
                if j != i && (ops[j].baseline_pt.y - op.baseline_pt.y).abs() <= tol_y {
                    next_x0 = ops[j].rect.x0;
                    break;
                }
            }
        }
        if next_x0.is_finite() && op.rect.x1 > next_x0 - 0.5 {
            clamps.push((i, (next_x0 - 0.5).max(op.rect.x0 + 1.0)));
        }
    }
    for (i, new_x1) in clamps {
        ops[i].rect.x1 = new_x1;
    }
}

pub(crate) fn estimate_string_em_units(bytes: &[u8]) -> f64 {
    if bytes.is_empty() {
        0.0
    } else {
        (bytes.len() as f64 * 0.58).max(0.5)
    }
}

pub(crate) fn estimate_tj_em_units(arr: &Array<'_>) -> (f64, bool) {
    let mut total = 0.0f64;
    let mut has_glyphs = false;
    for obj in arr.iter::<Object<'_>>() {
        match obj {
            Object::String(s) => {
                if !s.as_ref().is_empty() {
                    has_glyphs = true;
                    total += s.as_ref().len() as f64 * 0.58;
                }
            }
            Object::Number(n) => total -= f64::from(n.as_f32()) / 1000.0,
            _ => {}
        }
    }
    (if has_glyphs { total.max(0.5) } else { total }, has_glyphs)
}
