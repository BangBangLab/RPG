//! Per-font glyph width & encoding resolution plus string-run stripping shared
//! by [`crate::stream_ops`] and [`crate::redact`].

use crate::stream_geom::{GfxState, mat_mul, num, rect_from_corners};
use lopdf::{Document as LopdfDoc, Object, ObjectId};
use rpg_model::PdfRect;
use std::collections::BTreeMap;

/// Per-font decoding & width metrics resolved from `/Resources /Font`.
#[derive(Debug, Clone)]
pub(crate) struct FontMetricsInfo {
    is_two_byte_cid: bool,
    default_width_ratio: f64,
    widths: BTreeMap<u16, f64>,
}

impl Default for FontMetricsInfo {
    fn default() -> Self {
        Self {
            is_two_byte_cid: false,
            default_width_ratio: 0.52,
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
            return ascii_width_ratio(code as u8);
        }
        self.default_width_ratio
    }
}

/// Resolve per-font encoding byte length and glyph widths from page `/Resources /Font`.
pub(crate) fn resolve_page_fonts(
    ldoc: &LopdfDoc,
    page_id: ObjectId,
) -> BTreeMap<Vec<u8>, FontMetricsInfo> {
    let mut map = BTreeMap::new();
    let Ok((inline_res, res_ids)) = ldoc.get_page_resources(page_id) else {
        return map;
    };
    let mut collect_from = |res: &lopdf::Dictionary| {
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
                map.insert(name.clone(), parse_font_metrics(ldoc, fdict));
            }
        }
    };
    if let Some(res) = inline_res {
        collect_from(res);
    }
    for rid in res_ids {
        if let Ok(res) = ldoc.get_dictionary(rid) {
            collect_from(res);
        }
    }
    map
}

fn parse_font_metrics(ldoc: &LopdfDoc, fdict: &lopdf::Dictionary) -> FontMetricsInfo {
    let subtype = fdict.get(b"Subtype").and_then(Object::as_name).ok();
    if subtype == Some(b"Type0") {
        let mut info = FontMetricsInfo {
            is_two_byte_cid: true,
            default_width_ratio: 0.85,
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

    let mut info = FontMetricsInfo::default();
    if let Ok(first_char) = fdict.get(b"FirstChar").and_then(Object::as_i64)
        && let Ok(w_obj) = fdict.get(b"Widths")
        && let Ok((_, w_val)) = ldoc.dereference(w_obj)
        && let Ok(w_arr) = w_val.as_array()
    {
        for (idx, item) in w_arr.iter().enumerate() {
            let code = (first_char as usize + idx).min(u16::MAX as usize) as u16;
            let w = (num(item) / 1000.0).clamp(0.05, 2.0);
            info.widths.insert(code, w);
        }
    }
    info
}

fn parse_cid_w_array(arr: &[Object], out: &mut BTreeMap<u16, f64>) {
    let mut i = 0;
    while i + 1 < arr.len() {
        let start = num(&arr[i]) as u16;
        match &arr[i + 1] {
            Object::Array(vals) => {
                for (offset, v) in vals.iter().enumerate() {
                    let cid = start.saturating_add(offset as u16);
                    out.insert(cid, (num(v) / 1000.0).clamp(0.05, 2.0));
                }
                i += 2;
            }
            Object::Integer(_) | Object::Real(_) if i + 2 < arr.len() => {
                let end = num(&arr[i + 1]) as u16;
                let w = (num(&arr[i + 2]) / 1000.0).clamp(0.05, 2.0);
                let span = (end.saturating_sub(start)).min(2048);
                for offset in 0..=span {
                    out.insert(start.saturating_add(offset), w);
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
    let char_h = state.font_size;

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
        let unit_adv = (state.font_size * width_ratio + extra_space) * state.h_scale;
        let glyph_rect = rect_from_corners(
            trm,
            cursor_x,
            state.text_rise - char_h * 0.2,
            cursor_x + unit_adv,
            state.text_rise + char_h * 0.85,
        );

        if rects.iter().any(|&pr| glyph_rect.intersects(pr)) {
            stripped_any = true;
            if !cur_run.is_empty() {
                result.push(Object::String(std::mem::take(&mut cur_run), fmt));
            }
            pending_gap -= (unit_adv / (state.font_size * state.h_scale).max(1e-6)) * 1000.0;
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
