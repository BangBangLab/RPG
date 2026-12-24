//! O(1) PDF trailer & XRef-stream header inspector (never scans full files).
//!
//! Resolves `startxref`, distinguishes classic `xref` vs PDF 1.5+ XRef streams, and parses
//! top-level trailer dictionary entries (`/Encrypt`, `/Size`, `/Info`, `/Prev`) accurately
//! even on multi-megabyte XRef streams where `/Encrypt` is > 4 KiB before EOF.

use rpg_io::PdfBacking;

/// Summary extracted in O(1) from the latest PDF trailer chain (walking `/Prev` up to 8 hops).
#[derive(Debug, Clone, Default)]
pub(crate) struct TrailerSummary {
    pub prev_xref_offset: Option<u64>,
    pub use_xref_stream: bool,
    pub has_encrypt: bool,
    pub encrypt_ref: Option<(u32, u16)>,
    pub has_id: bool,
    pub size: Option<u32>,
    pub info_ref: Option<(u32, u16)>,
}

/// Inspect the latest PDF trailer (and `/Prev` chain if needed) using bounded O(1) reads.
pub(crate) fn inspect_trailer(backing: &PdfBacking) -> TrailerSummary {
    let mut summary = TrailerSummary::default();
    let file_len = backing.len();
    if file_len < 16 {
        return summary;
    }

    let Ok((_, tail)) = backing.read_tail(8192) else {
        return summary;
    };
    let Some(mut xref_off) = find_last_startxref(&tail) else {
        return summary;
    };
    if xref_off >= file_len {
        return summary;
    }
    summary.prev_xref_offset = Some(xref_off);

    for hop in 0..8usize {
        if xref_off >= file_len {
            break;
        }
        let Some((is_stream, dict_bytes)) = read_trailer_dict_at(backing, xref_off) else {
            break;
        };
        if hop == 0 {
            summary.use_xref_stream = is_stream;
        }
        let entries = parse_top_level_dict(&dict_bytes);
        if let Some((_, v)) = entries.iter().find(|(k, _)| k == b"Encrypt") {
            summary.has_encrypt = true;
            if summary.encrypt_ref.is_none() {
                summary.encrypt_ref = parse_indirect_ref(v);
            }
        }
        if !summary.has_id && entries.iter().any(|(k, _)| k == b"ID") {
            summary.has_id = true;
        }
        if summary.size.is_none()
            && let Some((_, v)) = entries.iter().find(|(k, _)| k == b"Size")
            && let Some(n) = parse_u32_token(v)
        {
            summary.size = Some(n);
        }
        if summary.info_ref.is_none()
            && let Some((_, v)) = entries.iter().find(|(k, _)| k == b"Info")
            && let Some(r) = parse_indirect_ref(v)
        {
            summary.info_ref = Some(r);
        }

        if let Some((_, v)) = entries.iter().find(|(k, _)| k == b"Prev")
            && let Some(prev) = parse_u64_token(v)
            && prev < file_len
            && prev != xref_off
        {
            xref_off = prev;
        } else {
            break;
        }
    }

    summary
}

fn read_trailer_dict_at(backing: &PdfBacking, xref_off: u64) -> Option<(bool, Vec<u8>)> {
    let file_len = backing.len();
    let probe_len = (file_len - xref_off).min(64) as usize;
    let mut probe = vec![0u8; probe_len];
    backing.read_exact_at(xref_off, &mut probe).ok()?;
    let trimmed = trim_leading_ws(&probe);

    if trimmed.starts_with(b"xref") {
        // Classic XRef table: `trailer << ... >>` follows the xref sections; scan from tail first
        // only when `xref_off` actually lies inside the 64 KiB tail window, otherwise scan forward.
        if let Ok((tail_start, tail)) = backing.read_tail(65_536)
            && tail_start <= xref_off
            && let Some(dict) =
                extract_trailer_dict_after_keyword(&tail, (xref_off - tail_start) as usize)
        {
            return Some((false, dict));
        }
        let scan_len = (file_len - xref_off).min(512 * 1024) as usize;
        let mut buf = vec![0u8; scan_len];
        backing.read_exact_at(xref_off, &mut buf).ok()?;
        let dict = extract_trailer_dict_after_keyword(&buf, 0)?;
        Some((false, dict))
    } else {
        // PDF 1.5+ XRef stream: `<num> <gen> obj << ... >> stream`
        let head_len = (file_len - xref_off).min(32_768) as usize;
        let mut buf = vec![0u8; head_len];
        backing.read_exact_at(xref_off, &mut buf).ok()?;
        let dict = extract_first_dict_body(&buf)?;
        Some((true, dict))
    }
}

fn extract_trailer_dict_after_keyword(buf: &[u8], min_pos: usize) -> Option<Vec<u8>> {
    let slice = buf.get(min_pos.min(buf.len())..)?;
    let kw = b"trailer";
    for pos in slice.windows(kw.len()).enumerate().filter_map(
        |(i, w)| {
            if w == kw { Some(i) } else { None }
        },
    ) {
        let prev_ok = pos == 0 || is_pdf_delim_or_ws(slice[pos - 1]);
        let after = &slice[pos + kw.len()..];
        let next_ok = after.first().is_some_and(|&b| is_pdf_delim_or_ws(b));
        if prev_ok
            && next_ok
            && let Some(dict) = extract_first_dict_body(after)
        {
            return Some(dict);
        }
    }
    None
}

/// Extract the interior bytes of the first balanced `<< ... >>` dictionary, skipping strings & comments.
fn extract_first_dict_body(buf: &[u8]) -> Option<Vec<u8>> {
    let mut i = 0usize;
    while i + 1 < buf.len() {
        if buf[i] == b'%' {
            i = skip_comment(buf, i);
            continue;
        }
        if buf[i] == b'<' && buf[i + 1] == b'<' {
            let start = i + 2;
            i += 2;
            let mut depth = 1usize;
            while i < buf.len() && depth > 0 {
                match buf[i] {
                    b'%' => i = skip_comment(buf, i),
                    b'(' => i = skip_literal_string(buf, i),
                    b'<' if i + 1 < buf.len() && buf[i + 1] == b'<' => {
                        depth += 1;
                        i += 2;
                    }
                    b'>' if i + 1 < buf.len() && buf[i + 1] == b'>' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(buf[start..i].to_vec());
                        }
                        i += 2;
                    }
                    _ => i += 1,
                }
            }
            return None;
        }
        i += 1;
    }
    None
}

/// Parse top-level `/Key <raw value>` entries from a PDF dictionary interior.
fn parse_top_level_dict(body: &[u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < body.len() {
        i = skip_ws_and_comments(body, i);
        if i >= body.len() || body[i] != b'/' {
            i += 1;
            continue;
        }
        i += 1;
        let k_start = i;
        while i < body.len() && !is_pdf_delim_or_ws(body[i]) {
            i += 1;
        }
        let key = body[k_start..i].to_vec();
        i = skip_ws_and_comments(body, i);
        let v_start = i;
        let mut dict_depth = 0usize;
        let mut arr_depth = 0usize;
        while i < body.len() {
            match body[i] {
                b'%' => i = skip_comment(body, i),
                b'(' => i = skip_literal_string(body, i),
                b'<' if i + 1 < body.len() && body[i + 1] == b'<' => {
                    dict_depth += 1;
                    i += 2;
                }
                b'>' if i + 1 < body.len() && body[i + 1] == b'>' && dict_depth > 0 => {
                    dict_depth -= 1;
                    i += 2;
                }
                b'[' => {
                    arr_depth += 1;
                    i += 1;
                }
                b']' if arr_depth > 0 => {
                    arr_depth -= 1;
                    i += 1;
                }
                b'/' if dict_depth == 0 && arr_depth == 0 && i > v_start => break,
                _ => i += 1,
            }
        }
        out.push((key, body[v_start..i].to_vec()));
    }
    out
}

fn parse_u32_token(raw: &[u8]) -> Option<u32> {
    let s = std::str::from_utf8(raw).ok()?;
    s.split_whitespace().next()?.parse::<u32>().ok()
}

fn parse_u64_token(raw: &[u8]) -> Option<u64> {
    let s = std::str::from_utf8(raw).ok()?;
    s.split_whitespace().next()?.parse::<u64>().ok()
}

fn parse_indirect_ref(raw: &[u8]) -> Option<(u32, u16)> {
    let s = std::str::from_utf8(raw).ok()?;
    let mut parts = s.split_whitespace();
    let num: u32 = parts.next()?.parse().ok()?;
    let gen_num: u16 = parts.next()?.parse().ok()?;
    if parts.next()? == "R" {
        Some((num, gen_num))
    } else {
        None
    }
}

pub(crate) fn find_last_startxref(tail: &[u8]) -> Option<u64> {
    let needle = b"startxref";
    let pos = tail
        .windows(needle.len())
        .rposition(|window| window == needle)?;
    let after = &tail[pos + needle.len()..];
    let trimmed = trim_leading_ws(after);
    let digits_len = trimmed.iter().take_while(|b| b.is_ascii_digit()).count();
    if digits_len == 0 {
        return None;
    }
    std::str::from_utf8(&trimmed[..digits_len])
        .ok()?
        .parse::<u64>()
        .ok()
}

pub(crate) fn trim_leading_ws(bytes: &[u8]) -> &[u8] {
    let skip = bytes.iter().take_while(|&&b| is_pdf_ws(b)).count();
    &bytes[skip..]
}

fn skip_ws_and_comments(buf: &[u8], mut i: usize) -> usize {
    while i < buf.len() {
        if is_pdf_ws(buf[i]) {
            i += 1;
        } else if buf[i] == b'%' {
            i = skip_comment(buf, i);
        } else {
            break;
        }
    }
    i
}

fn skip_comment(buf: &[u8], mut i: usize) -> usize {
    while i < buf.len() && buf[i] != b'\n' && buf[i] != b'\r' {
        i += 1;
    }
    i
}

fn skip_literal_string(buf: &[u8], mut i: usize) -> usize {
    let mut depth = 0i32;
    let mut escaped = false;
    while i < buf.len() {
        let b = buf[i];
        i += 1;
        if escaped {
            escaped = false;
            continue;
        }
        if b == b'\\' {
            escaped = true;
            continue;
        }
        if b == b'(' {
            depth += 1;
        } else if b == b')' {
            depth -= 1;
            if depth <= 0 {
                break;
            }
        }
    }
    i
}

fn is_pdf_ws(b: u8) -> bool {
    matches!(b, 0x00 | 0x09 | 0x0A | 0x0C | 0x0D | 0x20)
}

fn is_pdf_delim_or_ws(b: u8) -> bool {
    is_pdf_ws(b)
        || matches!(
            b,
            b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
        )
}
