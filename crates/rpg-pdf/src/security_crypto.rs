//! ISO 32000-1 §7.6.3.4 Algorithm 7 user-password recovery & minimal RC4 helper
//! for R2–R4 encrypted PDFs when unlocked via owner password.

use crate::error::PdfError;
use lopdf::Object;
use md5::{Digest as _, Md5};
use zeroize::Zeroizing;

/// ISO 32000-1 §7.6.3.3 standard 32-byte password padding string.
const PDF_PAD_BYTES: [u8; 32] = [
    0x28, 0xBF, 0x4E, 0x5E, 0x4E, 0x75, 0x8A, 0x41, 0x64, 0x00, 0x4E, 0x56, 0xFF, 0xFA, 0x01, 0x08,
    0x2E, 0x2E, 0x00, 0xB6, 0xD0, 0x68, 0x3E, 0x80, 0x2F, 0x0C, 0xA9, 0xFE, 0x64, 0x53, 0x69, 0x7A,
];

/// Strip ISO 32000-1 `PDF_PAD_BYTES` suffix from a 32-byte Algorithm-7 recovered user password.
pub(crate) fn unpad_pdf_user_password(padded: &[u8]) -> Zeroizing<String> {
    let mut len = padded.len().min(32);
    for candidate_len in 0..=len {
        let pad_len = len - candidate_len;
        if padded[candidate_len..len] == PDF_PAD_BYTES[..pad_len] {
            len = candidate_len;
            break;
        }
    }
    let slice = &padded[..len];
    let s = match std::str::from_utf8(slice) {
        Ok(valid) => valid.to_owned(),
        Err(_) => slice.iter().map(|&b| char::from(b)).collect(),
    };
    Zeroizing::new(s)
}

/// ISO 32000-1 §7.6.3.4 Algorithm 7: recover 32-byte padded user password from `/O` using owner pw.
pub(crate) fn recover_r2_r4_user_password_alg7(
    enc_dict: &lopdf::Dictionary,
    revision: i64,
    owner_pw: &[u8],
) -> Result<Zeroizing<Vec<u8>>, PdfError> {
    let o_bytes = enc_dict
        .get(b"O")
        .and_then(Object::as_str)
        .map_err(|_| PdfError::Invalid("missing /O entry in /Encrypt dictionary".into()))?;
    if o_bytes.len() < 32 {
        return Err(PdfError::Invalid("/O entry shorter than 32 bytes".into()));
    }

    let mut padded = Zeroizing::new([0u8; 32]);
    let take = owner_pw.len().min(32);
    padded[..take].copy_from_slice(&owner_pw[..take]);
    if take < 32 {
        padded[take..].copy_from_slice(&PDF_PAD_BYTES[..32 - take]);
    }

    let mut hash = Md5::digest(padded.as_slice());
    if revision >= 3 {
        for _ in 0..50 {
            hash = Md5::digest(hash);
        }
    }

    let version = enc_dict.get(b"V").and_then(Object::as_i64).unwrap_or(2);
    let default_bits = if version <= 1 { 40 } else { 128 };
    let key_len = if revision <= 2 {
        5usize
    } else {
        let bits = enc_dict
            .get(b"Length")
            .and_then(Object::as_i64)
            .unwrap_or(default_bits);
        ((bits / 8) as usize).clamp(5, 16)
    };
    let base_key = &hash[..key_len];

    let mut recovered = Zeroizing::new(o_bytes[..32].to_vec());
    if revision <= 2 {
        rc4_apply(base_key, recovered.as_mut_slice());
    } else {
        let mut iter_key = Zeroizing::new(vec![0u8; key_len]);
        for i in (0u8..=19).rev() {
            for (dst, &src) in iter_key.iter_mut().zip(base_key.iter()) {
                *dst = src ^ i;
            }
            rc4_apply(iter_key.as_slice(), recovered.as_mut_slice());
        }
    }
    Ok(recovered)
}

/// Minimal pure-Rust RC4 stream cipher (used solely for ISO 32000-1 Algorithm 7 `/O` decryption).
fn rc4_apply(key: &[u8], data: &mut [u8]) {
    if key.is_empty() {
        return;
    }
    let mut s = [0u8; 256];
    for (i, slot) in s.iter_mut().enumerate() {
        *slot = i as u8;
    }
    let mut j = 0u8;
    for i in 0..256 {
        j = j.wrapping_add(s[i]).wrapping_add(key[i % key.len()]);
        s.swap(i, usize::from(j));
    }
    let (mut i, mut j) = (0u8, 0u8);
    for byte in data.iter_mut() {
        i = i.wrapping_add(1);
        j = j.wrapping_add(s[usize::from(i)]);
        s.swap(usize::from(i), usize::from(j));
        let k = s[usize::from(s[usize::from(i)].wrapping_add(s[usize::from(j)]))];
        *byte ^= k;
    }
}
