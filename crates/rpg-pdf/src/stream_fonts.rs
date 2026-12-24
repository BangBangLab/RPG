//! Per-font glyph width & encoding resolution plus string-run stripping shared
//! by [`crate::stream_ops`] and [`crate::redact`].

use crate::stream_geom::{
    GfxState, mat_mul, num, rect_from_corners, resolve_effective_page_resources,
};
use lopdf::{Document as LopdfDoc, Object, ObjectId};
use rpg_model::PdfRect;
use std::collections::BTreeMap;

const MAX_CID_WIDTH_ENTRIES: usize = 65_536;

/// Adobe Standard-14 font family classification for exact AFM fallback widths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Std14Kind {
    TimesRoman,
    TimesBold,
    TimesItalic,
    Helvetica,
    HelveticaBold,
    Courier,
}

/// Classify a PDF `/BaseFont` name into one of the Adobe Standard-14 AFM metric families.
pub(crate) fn classify_std14(base_name: &str) -> Option<Std14Kind> {
    let clean = base_name
        .split_once('+')
        .map_or(base_name, |(_, rest)| rest);
    let lower = clean.to_ascii_lowercase();
    if lower.contains("courier") || lower.contains("mono") {
        Some(Std14Kind::Courier)
    } else if lower.contains("times") {
        if lower.contains("bold") {
            Some(Std14Kind::TimesBold)
        } else if lower.contains("italic") || lower.contains("oblique") {
            Some(Std14Kind::TimesItalic)
        } else {
            Some(Std14Kind::TimesRoman)
        }
    } else if lower.contains("helvetica") || lower.contains("arial") {
        if lower.contains("bold") {
            Some(Std14Kind::HelveticaBold)
        } else {
            Some(Std14Kind::Helvetica)
        }
    } else {
        None
    }
}

/// Exact Adobe AFM 1/1000-em widths for printable ASCII (`0x20..=0x7E`) in Standard-14 fonts.
pub(crate) fn std14_width_1000(kind: Std14Kind, byte: u8) -> u16 {
    const TIMES_R: [u16; 95] = [
        250, 333, 408, 500, 500, 833, 778, 333, 333, 333, 500, 564, 250, 333, 250, 278, 500, 500,
        500, 500, 500, 500, 500, 500, 500, 500, 278, 278, 564, 564, 564, 444, 921, 722, 667, 667,
        722, 611, 556, 722, 722, 333, 389, 722, 611, 889, 722, 722, 556, 722, 667, 556, 611, 722,
        722, 944, 722, 722, 611, 333, 278, 333, 469, 500, 333, 444, 500, 444, 500, 444, 333, 500,
        500, 278, 278, 500, 278, 778, 500, 500, 500, 500, 333, 389, 278, 500, 500, 722, 500, 500,
        444, 480, 200, 480, 541,
    ];
    const TIMES_B: [u16; 95] = [
        250, 333, 555, 500, 500, 1000, 833, 333, 333, 333, 500, 570, 250, 333, 250, 278, 500, 500,
        500, 500, 500, 500, 500, 500, 500, 500, 333, 333, 570, 570, 570, 500, 930, 722, 667, 722,
        722, 667, 611, 778, 778, 389, 500, 778, 667, 944, 722, 778, 611, 778, 722, 556, 667, 722,
        722, 1000, 722, 722, 667, 333, 278, 333, 581, 500, 333, 500, 556, 444, 556, 444, 333, 500,
        556, 278, 333, 556, 278, 833, 556, 500, 556, 556, 444, 389, 333, 556, 500, 722, 500, 500,
        444, 394, 220, 394, 520,
    ];
    const TIMES_I: [u16; 95] = [
        250, 333, 420, 500, 500, 833, 778, 333, 333, 333, 500, 675, 250, 333, 250, 278, 500, 500,
        500, 500, 500, 500, 500, 500, 500, 500, 333, 333, 675, 675, 675, 500, 920, 611, 611, 667,
        722, 611, 611, 722, 722, 333, 444, 667, 556, 833, 667, 722, 611, 722, 611, 500, 556, 722,
        611, 833, 611, 556, 556, 389, 278, 389, 422, 500, 333, 500, 500, 444, 500, 444, 278, 500,
        500, 278, 278, 444, 278, 722, 500, 500, 500, 500, 389, 389, 278, 500, 444, 667, 444, 444,
        389, 400, 275, 400, 541,
    ];
    const HELV_R: [u16; 95] = [
        278, 278, 355, 556, 556, 889, 667, 222, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556,
        556, 556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722,
        722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611, 722,
        667, 944, 667, 667, 611, 278, 278, 278, 469, 556, 222, 556, 556, 500, 556, 556, 278, 556,
        556, 222, 222, 500, 222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500,
        500, 334, 260, 334, 584,
    ];
    const HELV_B: [u16; 95] = [
        278, 333, 474, 556, 556, 889, 722, 278, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556,
        556, 556, 556, 556, 556, 556, 556, 556, 333, 333, 584, 584, 584, 611, 975, 722, 722, 722,
        722, 667, 611, 778, 722, 278, 556, 722, 611, 833, 722, 778, 667, 778, 722, 667, 611, 722,
        667, 944, 667, 667, 611, 333, 278, 333, 584, 556, 278, 556, 611, 556, 611, 556, 333, 611,
        611, 278, 278, 556, 278, 889, 611, 611, 611, 611, 389, 556, 333, 611, 556, 778, 556, 556,
        500, 389, 280, 389, 584,
    ];
    if kind == Std14Kind::Courier {
        return 600;
    }
    if !(0x20..=0x7E).contains(&byte) {
        return 500;
    }
    let idx = (byte - 0x20) as usize;
    match kind {
        Std14Kind::TimesRoman => TIMES_R[idx],
        Std14Kind::TimesBold => TIMES_B[idx],
        Std14Kind::TimesItalic => TIMES_I[idx],
        Std14Kind::Helvetica => HELV_R[idx],
        Std14Kind::HelveticaBold => HELV_B[idx],
        Std14Kind::Courier => 600,
    }
}

/// Per-font decoding & width metrics resolved from `/Resources /Font`.
#[derive(Debug, Clone)]
pub(crate) struct FontMetricsInfo {
    is_two_byte_cid: bool,
    default_width_ratio: f64,
    std14_kind: Option<Std14Kind>,
    widths: BTreeMap<u16, f64>,
}

impl Default for FontMetricsInfo {
    fn default() -> Self {
        Self {
            is_two_byte_cid: false,
            default_width_ratio: 0.50,
            std14_kind: None,
            widths: BTreeMap::new(),
        }
    }
}

impl FontMetricsInfo {
    fn width_ratio_for_code(&self, code: u16) -> f64 {
        if let Some(&w) = self.widths.get(&code) {
            return w;
        }
        if !self.is_two_byte_cid && code <= 0xFF {
            if let Some(kind) = self.std14_kind {
                return f64::from(std14_width_1000(kind, code as u8)) / 1000.0;
            }
            return ascii_width_ratio(code as u8);
        }
        self.default_width_ratio
    }
}

/// Resolve per-font encoding byte length and glyph widths from a `/Resources` dictionary.
pub(crate) fn resolve_resources_fonts(
    ldoc: &LopdfDoc,
    res: &lopdf::Dictionary,
    out: &mut BTreeMap<Vec<u8>, FontMetricsInfo>,
) {
    let Ok(fonts_obj) = res.get(b"Font") else {
        return;
    };
    let Ok((_, obj)) = ldoc.dereference(fonts_obj) else {
        return;
    };
    let Ok(fonts_dict) = obj.as_dict() else {
        return;
    };
    for (name, val) in fonts_dict.iter() {
        if let Ok((_, fobj)) = ldoc.dereference(val)
            && let Ok(fdict) = fobj.as_dict()
        {
            out.insert(name.clone(), parse_font_metrics(ldoc, fdict));
        }
    }
}

/// Resolve per-font encoding byte length and glyph widths from effective page `/Resources /Font`.
pub(crate) fn resolve_page_fonts(
    ldoc: &LopdfDoc,
    page_id: ObjectId,
) -> BTreeMap<Vec<u8>, FontMetricsInfo> {
    let mut map = BTreeMap::new();
    if let Some(res) = resolve_effective_page_resources(ldoc, page_id) {
        resolve_resources_fonts(ldoc, &res, &mut map);
    }
    map
}

fn parse_font_metrics(ldoc: &LopdfDoc, fdict: &lopdf::Dictionary) -> FontMetricsInfo {
    let subtype = fdict.get(b"Subtype").and_then(Object::as_name).ok();
    if subtype == Some(b"Type0") {
        let mut info = FontMetricsInfo {
            is_two_byte_cid: true,
            default_width_ratio: 0.85,
            std14_kind: None,
            widths: BTreeMap::new(),
        };
        if let Ok(desc_arr) = fdict
            .get(b"DescendantFonts")
            .and_then(|o| ldoc.dereference(o))
            .and_then(|(_, o)| o.as_array())
            && let Some(first) = desc_arr.first()
            && let Ok((_, cid_obj)) = ldoc.dereference(first)
            && let Ok(cid_dict) = cid_obj.as_dict()
        {
            if let Ok(dw) = cid_dict.get(b"DW").and_then(Object::as_i64) {
                info.default_width_ratio = (dw as f64 / 1000.0).clamp(0.1, 2.0);
            }
            if let Ok(w_obj) = cid_dict.get(b"W")
                && let Ok((_, w_val)) = ldoc.dereference(w_obj)
                && let Ok(w_arr) = w_val.as_array()
            {
                parse_cid_w_array(w_arr, &mut info.widths);
            }
        }
        return info;
    }

    // Type3 fonts scale glyph space by /FontMatrix[0] (default 0.001) rather than 1/1000.
    let width_scale = if subtype == Some(b"Type3") {
        fdict
            .get(b"FontMatrix")
            .ok()
            .and_then(|o| ldoc.dereference(o).ok())
            .and_then(|(_, o)| o.as_array().ok())
            .and_then(|arr| arr.first())
            .map(|o| num(o).abs())
            .filter(|v| v.is_finite() && *v > 1e-6 && *v <= 10.0)
            .unwrap_or(0.001)
    } else {
        0.001
    };

    let base_raw = fdict
        .get(b"BaseFont")
        .and_then(Object::as_name)
        .ok()
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .unwrap_or_default();
    let std14_kind = classify_std14(&base_raw);
    let base_name = base_raw.to_ascii_lowercase();
    let default_width_ratio = if base_name.contains("courier") || base_name.contains("mono") {
        0.60
    } else if base_name.contains("times") || base_name.contains("serif") {
        0.46
    } else {
        0.50
    };

    let mut info = FontMetricsInfo {
        is_two_byte_cid: false,
        default_width_ratio,
        std14_kind,
        widths: BTreeMap::new(),
    };
    if let Ok(first_char) = fdict.get(b"FirstChar").and_then(Object::as_i64)
        && let Ok(fc) = u8::try_from(first_char)
        && let Ok(w_obj) = fdict.get(b"Widths")
        && let Ok((_, w_val)) = ldoc.dereference(w_obj)
        && let Ok(w_arr) = w_val.as_array()
    {
        for (idx, item) in w_arr.iter().take(256).enumerate() {
            let code = usize::from(fc).saturating_add(idx);
            if code > 255 {
                break;
            }
            let w = (num(item) * width_scale).clamp(0.05, 2.0);
            info.widths.insert(code as u16, w);
        }
    }
    info
}

fn parse_cid_w_array(arr: &[Object], out: &mut BTreeMap<u16, f64>) {
    let mut i = 0;
    let mut written = 0usize;
    while i + 1 < arr.len() && written < MAX_CID_WIDTH_ENTRIES {
        let start = num(&arr[i]).clamp(0.0, f64::from(u16::MAX)) as u16;
        match &arr[i + 1] {
            Object::Array(vals) => {
                for (offset, v) in vals.iter().enumerate() {
                    if written >= MAX_CID_WIDTH_ENTRIES {
                        break;
                    }
                    let cid = start.saturating_add(offset.min(u16::MAX as usize) as u16);
                    out.insert(cid, (num(v) / 1000.0).clamp(0.05, 2.0));
                    written += 1;
                }
                i += 2;
            }
            Object::Integer(_) | Object::Real(_) if i + 2 < arr.len() => {
                let end = num(&arr[i + 1]).clamp(0.0, f64::from(u16::MAX)) as u16;
                let w = (num(&arr[i + 2]) / 1000.0).clamp(0.05, 2.0);
                let span = (end.saturating_sub(start)).min(2048);
                for offset in 0..=span {
                    if written >= MAX_CID_WIDTH_ENTRIES {
                        break;
                    }
                    out.insert(start.saturating_add(offset), w);
                    written += 1;
                }
                i += 3;
            }
            _ => i += 1,
        }
    }
}

/// Strip individual glyphs intersecting `rects` out of a PDF string operand, preserving
/// positioning via `TJ` kerning displacements (including trailing gaps).
pub(crate) fn strip_string_run(
    bytes: &[u8],
    fmt: lopdf::StringFormat,
    state: &GfxState,
    finfo: Option<&FontMetricsInfo>,
    tm: [f64; 6],
    rects: &[PdfRect],
) -> (Vec<Object>, bool, f64) {
    if bytes.is_empty() || rects.is_empty() {
        return (Vec::new(), false, 0.0);
    }
    let trm = mat_mul(tm, state.ctm);
    let is_cid_2byte = finfo.map_or(
        fmt == lopdf::StringFormat::Hexadecimal && bytes.len().is_multiple_of(2),
        |f| f.is_two_byte_cid && bytes.len().is_multiple_of(2),
    );
    let step = if is_cid_2byte { 2usize } else { 1usize };
    let signed_fs = state.font_size;
    let signed_denom = (signed_fs * state.h_scale)
        .abs()
        .max(1e-6)
        .copysign(signed_fs);

    let mut result: Vec<Object> = Vec::new();
    let mut cur_run: Vec<u8> = Vec::new();
    let mut pending_gap = 0.0f64;
    let mut stripped_any = false;
    let mut cursor_x = 0.0f64;

    let mut idx = 0;
    while idx < bytes.len() {
        let end = (idx + step).min(bytes.len());
        let code = if is_cid_2byte && end - idx == 2 {
            u16::from_be_bytes([bytes[idx], bytes[idx + 1]])
        } else {
            u16::from(bytes[idx])
        };
        let width_ratio = finfo.map_or_else(
            || {
                if is_cid_2byte {
                    0.85
                } else {
                    ascii_width_ratio(bytes[idx])
                }
            },
            |f| f.width_ratio_for_code(code),
        );
        let extra_space = state.char_space
            + if !is_cid_2byte && code == 0x20 {
                state.word_space
            } else {
                0.0
            };
        let unit_adv = (signed_fs * width_ratio + extra_space) * state.h_scale;
        let y_a = state.text_rise - signed_fs * 0.2;
        let y_b = state.text_rise + signed_fs * 0.85;
        let glyph_rect = rect_from_corners(
            trm,
            cursor_x.min(cursor_x + unit_adv),
            y_a.min(y_b),
            cursor_x.max(cursor_x + unit_adv),
            y_a.max(y_b),
        );

        if rects.iter().any(|&pr| glyph_rect.intersects(pr)) {
            stripped_any = true;
            if !cur_run.is_empty() {
                result.push(Object::String(std::mem::take(&mut cur_run), fmt));
            }
            pending_gap -= (unit_adv / signed_denom) * 1000.0;
        } else {
            if pending_gap.abs() > 1.0 {
                result.push(Object::Real(pending_gap as f32));
                pending_gap = 0.0;
            }
            cur_run.extend_from_slice(&bytes[idx..end]);
        }
        cursor_x += unit_adv;
        idx = end;
    }

    if !cur_run.is_empty() {
        result.push(Object::String(cur_run, fmt));
    }
    if pending_gap.abs() > 1.0 {
        result.push(Object::Real(pending_gap as f32));
    }
    (result, stripped_any, cursor_x)
}

fn ascii_width_ratio(b: u8) -> f64 {
    match b {
        b'i' | b'l' | b'I' | b'!' | b'|' | b'.' | b',' | b':' | b';' | b'\'' => 0.26,
        b'j' | b'f' | b't' | b'r' | b'(' | b')' | b'[' | b']' | b' ' | b'-' => 0.33,
        b'm' | b'w' | b'M' | b'W' => 0.78,
        b'A'..=b'Z' => 0.64,
        b'0'..=b'9' => 0.55,
        _ => 0.52,
    }
}
