//! CMap, CID `/W` width-array, WinAnsi mapping, and ISO 32000-1 §9.6.4 subset tag
//! generators for [`crate::content_edit::font_embed`].

use lopdf::Object;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// Deterministic ISO 32000-1 §9.6.4 6-uppercase-letter subset tag derived from `(res_name, chars)`.
pub(crate) fn compute_subset_tag(res_name: &str, chars: &BTreeSet<char>) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in res_name.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    for &ch in chars {
        h ^= u64::from(ch as u32);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    let mut tag = String::with_capacity(6);
    for _ in 0..6 {
        let idx = (h % 26) as u8;
        tag.push(char::from(b'A' + idx));
        h /= 26;
    }
    tag
}

/// Map a Unicode scalar to its single-byte WinAnsiEncoding code point if representable.
pub(crate) fn unicode_to_winansi(ch: char) -> Option<u8> {
    let u = ch as u32;
    if (0x20..=0x7E).contains(&u) || (0xA0..=0xFF).contains(&u) {
        return Some(u as u8);
    }
    match ch {
        '€' => Some(0x80),
        '–' => Some(0x96),
        '—' => Some(0x97),
        '‘' => Some(0x91),
        '’' => Some(0x92),
        '“' => Some(0x93),
        '”' => Some(0x94),
        '•' => Some(0x95),
        '™' => Some(0x99),
        _ => None,
    }
}

/// Encode sorted `(gid -> width_1000)` pairs into a compact PDF CIDFont `/W` array.
pub(crate) fn build_cid_widths_array(widths: &BTreeMap<u16, i64>) -> Vec<Object> {
    let mut out = Vec::new();
    let mut run_start: Option<u16> = None;
    let mut run_vals: Vec<Object> = Vec::new();
    let mut prev_gid: u16 = 0;

    for (&gid, &w) in widths {
        if let Some(start) = run_start {
            if gid == prev_gid.saturating_add(1) {
                run_vals.push(Object::Integer(w));
                prev_gid = gid;
                continue;
            }
            out.push(Object::Integer(i64::from(start)));
            out.push(Object::Array(std::mem::take(&mut run_vals)));
        }
        run_start = Some(gid);
        prev_gid = gid;
        run_vals.push(Object::Integer(w));
    }
    if let Some(start) = run_start {
        out.push(Object::Integer(i64::from(start)));
        out.push(Object::Array(run_vals));
    }
    out
}

/// Emit a PDF `/ToUnicode` CMap mapping subset GIDs back to UTF-16BE Unicode scalars.
pub(crate) fn build_tounicode_cmap(gid_to_char: &BTreeMap<u16, char>) -> Vec<u8> {
    let mut s = String::from(
        "/CIDInit /ProcSet findresource begin\n\
         12 dict begin\n\
         begincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
         /CMapName /Adobe-Identity-UCS def\n\
         /CMapType 2 def\n\
         1 begincodespacerange\n\
         <0000> <FFFF>\n\
         endcodespacerange\n",
    );

    let pairs: Vec<(u16, char)> = gid_to_char.iter().map(|(&g, &c)| (g, c)).collect();
    for chunk in pairs.chunks(100) {
        let _ = writeln!(s, "{} beginbfchar", chunk.len());
        for &(gid, ch) in chunk {
            let mut u16buf = [0u16; 2];
            let encoded = ch.encode_utf16(&mut u16buf);
            let _ = write!(s, "<{gid:04X}> <");
            for &unit in encoded.iter() {
                let _ = write!(s, "{unit:04X}");
            }
            s.push_str(">\n");
        }
        s.push_str("endbfchar\n");
    }

    s.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    s.into_bytes()
}
