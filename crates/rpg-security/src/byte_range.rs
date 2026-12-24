//! Streaming O(1)-RAM PDF `/ByteRange` hashing, strict ByteRange-gap shadow-attack
//! validation (bound to the enclosing `/Type /Sig` object), and ASN.1 DER padding checks.

use crate::cert_util::DigestKind;
use rpg_io::PdfBacking;
use rpg_pdf::RawPdfSignature;
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha384, Sha512};

/// Maximum allowed `/Contents` ByteRange gap size (2 MiB) to guard against DoS.
const MAX_CONTENTS_GAP_BYTES: u64 = 2 * 1024 * 1024;
const STREAM_CHUNK_BYTES: usize = 64 * 1024;
const ENCLOSING_WINDOW_BYTES: u64 = 16 * 1024;

/// Strictly validate the `/ByteRange` gap `[gap_start .. gap_end]`, bind it to the exact
/// `/Type /Sig` indirect object, and decode the raw `/Contents` payload.
pub(crate) fn extract_and_validate_gap_contents(
    backing: &PdfBacking,
    is_encrypted: bool,
    raw: &RawPdfSignature,
    br: [u64; 4],
) -> Result<Vec<u8>, String> {
    if !raw.has_contents {
        return Err("Signature dictionary is missing /Contents entry.".into());
    }
    let gap_start = br[0] + br[1];
    let gap_end = br[2];
    let gap_len = gap_end.saturating_sub(gap_start);
    if !(4..=MAX_CONTENTS_GAP_BYTES).contains(&gap_len) {
        return Err(format!(
            "Invalid /ByteRange gap size ({gap_len} bytes); possible shadow/DoS attack."
        ));
    }

    // 1. Read bounded pre-gap and post-gap windows (O(1) RAM) to verify enclosing `/Type /Sig` object.
    let pre_start = gap_start.saturating_sub(ENCLOSING_WINDOW_BYTES);
    let pre_len = (gap_start - pre_start) as usize;
    let mut pre_buf = vec![0u8; pre_len];
    backing
        .read_exact_at(pre_start, &mut pre_buf)
        .map_err(|e| format!("Failed reading bytes before /ByteRange gap: {e}"))?;

    let trimmed_prefix = trim_trailing_pdf_ws(&pre_buf);
    if !ends_with_contents_key(trimmed_prefix) {
        return Err(
            "ByteRange gap is not immediately preceded by a valid `/Contents` key (possible shadow attack)."
                .into(),
        );
    }

    let post_len = backing
        .len()
        .saturating_sub(gap_end)
        .min(ENCLOSING_WINDOW_BYTES) as usize;
    let mut post_buf = vec![0u8; post_len];
    if post_len > 0 {
        backing
            .read_exact_at(gap_end, &mut post_buf)
            .map_err(|e| format!("Failed reading bytes after /ByteRange gap: {e}"))?;
    }

    if let Some((expected_num, expected_gen)) = raw.sig_obj_id {
        verify_enclosing_sig_object(&pre_buf, &post_buf, expected_num, expected_gen, br)?;
    }

    // 2. Read and strictly decode ONLY the single `/Contents` string inside `[gap_start .. gap_end]`.
    let mut gap = vec![0u8; gap_len as usize];
    backing
        .read_exact_at(gap_start, &mut gap)
        .map_err(|e| format!("Failed reading /ByteRange gap bytes: {e}"))?;

    let decoded = if gap.first() == Some(&b'<') && gap.last() == Some(&b'>') {
        decode_strict_pdf_hex(&gap[1..gap.len() - 1])?
    } else if !is_encrypted && gap.first() == Some(&b'(') && gap.last() == Some(&b')') {
        decode_strict_pdf_literal(&gap)?
    } else {
        return Err(
            "ByteRange gap does not strictly wrap a single `/Contents` `<HEX>` string (possible shadow attack)."
                .into(),
        );
    };

    // 3. On unencrypted PDFs, ALWAYS require non-empty exact agreement with parsed `/Contents`.
    if !is_encrypted {
        if raw.contents_raw.is_empty() {
            return Err(
                "PDF `/Contents` string is empty or non-string; refusing ByteRange fallback."
                    .into(),
            );
        }
        if decoded != raw.contents_raw {
            return Err(
                "Decoded /ByteRange gap bytes disagree with PDF `/Contents` object (possible shadow attack)."
                    .into(),
            );
        }
    }

    Ok(decoded)
}

/// Verify the ByteRange gap sits strictly inside `<expected_num> <expected_gen> obj ... endobj`
/// (with no intervening `endobj`/`stream`) and that the same object contains the exact `/ByteRange`.
fn verify_enclosing_sig_object(
    pre_buf: &[u8],
    post_buf: &[u8],
    expected_num: u32,
    expected_gen: u16,
    br: [u64; 4],
) -> Result<(), String> {
    let header_needle = format!("{expected_num} {expected_gen} obj");
    let header_pos = pre_buf
        .windows(header_needle.len())
        .rposition(|w| w == header_needle.as_bytes())
        .filter(|&pos| {
            let before_ok = pos == 0 || matches!(pre_buf[pos - 1], b'\n' | b'\r' | b' ' | b'\t');
            let after_idx = pos + header_needle.len();
            let after_ok = pre_buf
                .get(after_idx)
                .is_none_or(|&b| is_pdf_delim_or_ws(b));
            before_ok && after_ok
        })
        .ok_or_else(|| {
            format!(
                "ByteRange gap does not reside inside `/Type /Sig` object {expected_num} {expected_gen} (possible pointer-redirection attack)."
            )
        })?;

    let pre_obj = &pre_buf[header_pos + header_needle.len()..];
    if contains_token(pre_obj, b"endobj") || contains_token(pre_obj, b"stream") {
        return Err(
            "ByteRange gap is separated from `/Type /Sig` object by `endobj` or `stream` (possible shadow attack)."
                .into(),
        );
    }

    let post_end = find_token(post_buf, b"endobj").unwrap_or(post_buf.len());
    let post_obj = &post_buf[..post_end];
    if !contains_byte_range_nums(pre_obj, br) && !contains_byte_range_nums(post_obj, br) {
        return Err(
            "Enclosing `/Type /Sig` object does not contain matching `/ByteRange` values (possible shadow attack)."
                .into(),
        );
    }
    Ok(())
}

fn ends_with_contents_key(trimmed: &[u8]) -> bool {
    const KEY: &[u8] = b"/Contents";
    if !trimmed.ends_with(KEY) {
        return false;
    }
    let key_start = trimmed.len() - KEY.len();
    if key_start > 0 {
        let prev = trimmed[key_start - 1];
        // Must be preceded by whitespace or PDF delimiter (never `/My/Contents` or `foo/Contents`).
        if !is_pdf_delim_or_ws(prev) || prev == b'/' {
            return false;
        }
    }
    // Reject if `/Contents` sits on a `%` comment line.
    let line_start = trimmed[..key_start]
        .iter()
        .rposition(|&b| b == b'\n' || b == b'\r')
        .map_or(0, |p| p + 1);
    !trimmed[line_start..key_start].contains(&b'%')
}

fn contains_byte_range_nums(slice: &[u8], br: [u64; 4]) -> bool {
    let Some(pos) = slice
        .windows(b"/ByteRange".len())
        .position(|w| w == b"/ByteRange")
    else {
        return false;
    };
    let rest = &slice[pos + b"/ByteRange".len()..];
    let Some(open) = rest.iter().position(|&b| b == b'[') else {
        return false;
    };
    let after_open = &rest[open + 1..];
    let Some(close) = after_open.iter().position(|&b| b == b']') else {
        return false;
    };
    let Ok(inner) = std::str::from_utf8(&after_open[..close]) else {
        return false;
    };
    let parsed: Vec<u64> = inner
        .split_whitespace()
        .filter_map(|t| t.parse::<u64>().ok())
        .collect();
    parsed.as_slice() == br
}

fn contains_token(haystack: &[u8], token: &[u8]) -> bool {
    find_token(haystack, token).is_some()
}

fn find_token(haystack: &[u8], token: &[u8]) -> Option<usize> {
    haystack
        .windows(token.len())
        .enumerate()
        .find_map(|(i, w)| {
            if w != token {
                return None;
            }
            let before_ok = i == 0 || is_pdf_delim_or_ws(haystack[i - 1]);
            let after_ok = haystack
                .get(i + token.len())
                .is_none_or(|&b| is_pdf_delim_or_ws(b));
            (before_ok && after_ok).then_some(i)
        })
}

/// Strictly validate outer ASN.1 DER SEQUENCE length and verify all trailing bytes are `0x00`.
pub(crate) fn validate_der_bounds_and_padding(raw: &[u8]) -> Result<&[u8], String> {
    if raw.len() < 2 || raw[0] != 0x30 {
        return Err("Signature /Contents does not begin with a valid ASN.1 DER SEQUENCE.".into());
    }
    let len_byte = raw[1];
    let (header_len, content_len) = if len_byte < 0x80 {
        (2usize, usize::from(len_byte))
    } else {
        let num_octets = usize::from(len_byte & 0x7F);
        if num_octets == 0 || num_octets > 4 || raw.len() < 2 + num_octets {
            return Err("Invalid or indefinite ASN.1 DER length encoding in /Contents.".into());
        }
        if raw[2] == 0 {
            return Err("Non-canonical leading zero in ASN.1 DER length.".into());
        }
        let mut len = 0usize;
        for &b in &raw[2..2 + num_octets] {
            len = (len << 8) | usize::from(b);
        }
        if len < 0x80 {
            return Err("Non-minimal ASN.1 DER length encoding.".into());
        }
        (2 + num_octets, len)
    };

    let total_len = header_len
        .checked_add(content_len)
        .ok_or_else(|| "ASN.1 DER length overflow.".to_owned())?;
    if total_len > raw.len() {
        return Err("Truncated CMS DER payload inside /Contents.".into());
    }
    if raw[total_len..].iter().any(|&b| b != 0) {
        return Err(
            "Non-zero trailing garbage detected after CMS DER payload inside /Contents.".into(),
        );
    }
    Ok(&raw[..total_len])
}

/// Stream-hash the two signed PDF byte ranges `[b0..b0+b1]` and `[b2..b2+b3]` in O(1) RAM.
pub(crate) fn stream_hash_byte_range(
    backing: &PdfBacking,
    br: [u64; 4],
    kind: DigestKind,
) -> Result<Vec<u8>, String> {
    let mut buf = vec![0u8; STREAM_CHUNK_BYTES];
    match kind {
        DigestKind::Sha256 => {
            let mut h = Sha256::new();
            feed_range(backing, br[0], br[1], &mut buf, |c| h.update(c))?;
            feed_range(backing, br[2], br[3], &mut buf, |c| h.update(c))?;
            Ok(h.finalize().to_vec())
        }
        DigestKind::Sha384 => {
            let mut h = Sha384::new();
            feed_range(backing, br[0], br[1], &mut buf, |c| h.update(c))?;
            feed_range(backing, br[2], br[3], &mut buf, |c| h.update(c))?;
            Ok(h.finalize().to_vec())
        }
        DigestKind::Sha512 => {
            let mut h = Sha512::new();
            feed_range(backing, br[0], br[1], &mut buf, |c| h.update(c))?;
            feed_range(backing, br[2], br[3], &mut buf, |c| h.update(c))?;
            Ok(h.finalize().to_vec())
        }
        DigestKind::Sha1 => {
            let mut h = Sha1::new();
            feed_range(backing, br[0], br[1], &mut buf, |c| h.update(c))?;
            feed_range(backing, br[2], br[3], &mut buf, |c| h.update(c))?;
            Ok(h.finalize().to_vec())
        }
    }
}

fn feed_range(
    backing: &PdfBacking,
    start: u64,
    len: u64,
    buf: &mut [u8],
    mut on_chunk: impl FnMut(&[u8]),
) -> Result<(), String> {
    let mut off = start;
    let mut rem = len;
    while rem > 0 {
        let take = rem.min(buf.len() as u64) as usize;
        backing
            .read_exact_at(off, &mut buf[..take])
            .map_err(|e| format!("Failed reading PDF ByteRange at offset {off}: {e}"))?;
        on_chunk(&buf[..take]);
        off += take as u64;
        rem -= take as u64;
    }
    Ok(())
}

fn decode_strict_pdf_hex(inner: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(inner.len() / 2);
    let mut hi: Option<u8> = None;
    for &b in inner {
        if is_pdf_ws(b) {
            continue;
        }
        let nib = match b {
            b'0'..=b'9' => b - b'0',
            b'a'..=b'f' => b - b'a' + 10,
            b'A'..=b'F' => b - b'A' + 10,
            _ => {
                return Err(
                    "Unexpected non-hex syntax inside `/ByteRange` gap (possible shadow attack)."
                        .into(),
                );
            }
        };
        if let Some(h) = hi.take() {
            out.push((h << 4) | nib);
        } else {
            hi = Some(nib);
        }
    }
    if hi.is_some() {
        return Err("Odd-length hexadecimal string inside signature `/Contents`.".into());
    }
    Ok(out)
}

/// Strictly decode a single PDF literal string `(...)` from the ByteRange gap per ISO 32000-1 §7.3.4.2.
fn decode_strict_pdf_literal(gap: &[u8]) -> Result<Vec<u8>, String> {
    if gap.len() < 2 || gap[0] != b'(' || gap[gap.len() - 1] != b')' {
        return Err("Malformed literal string in ByteRange gap.".into());
    }
    let mut out = Vec::with_capacity(gap.len());
    let mut depth = 1i32;
    let mut i = 1usize;
    while i < gap.len() {
        let b = gap[i];
        i += 1;
        match b {
            b'\\' => {
                let Some(&esc) = gap.get(i) else {
                    return Err("Trailing backslash in `/Contents` literal string.".into());
                };
                i += 1;
                match esc {
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'b' => out.push(0x08),
                    b'f' => out.push(0x0C),
                    b'(' | b')' | b'\\' => out.push(esc),
                    b'\r' => {
                        if gap.get(i) == Some(&b'\n') {
                            i += 1;
                        }
                    }
                    b'\n' => {}
                    b'0'..=b'7' => {
                        let mut val = u32::from(esc - b'0');
                        for _ in 0..2 {
                            if let Some(&d) = gap.get(i)
                                && (b'0'..=b'7').contains(&d)
                            {
                                val = (val << 3) | u32::from(d - b'0');
                                i += 1;
                            } else {
                                break;
                            }
                        }
                        out.push((val & 0xFF) as u8);
                    }
                    other => out.push(other),
                }
            }
            b'(' => {
                depth += 1;
                out.push(b'(');
            }
            b')' => {
                depth -= 1;
                if depth == 0 {
                    if i != gap.len() {
                        return Err(
                            "Extra trailing syntax after `/Contents` literal string in ByteRange gap."
                                .into(),
                        );
                    }
                    return Ok(out);
                }
                out.push(b')');
            }
            b'\r' => {
                if gap.get(i) == Some(&b'\n') {
                    i += 1;
                }
                out.push(b'\n');
            }
            other => out.push(other),
        }
    }
    Err("Unbalanced literal string in ByteRange gap.".into())
}

fn trim_trailing_pdf_ws(bytes: &[u8]) -> &[u8] {
    let mut end = bytes.len();
    while end > 0 && is_pdf_ws(bytes[end - 1]) {
        end -= 1;
    }
    &bytes[..end]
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
