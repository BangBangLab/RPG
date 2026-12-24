//! Shared bundled and OS system font discovery for rendering, UI, WYSIWYG editing,
//! and PDF font subsetting.
//!
//! Reads font files lazily on first use, resolves Simplified Chinese (SC), weight, and
//! italic sub-face indices inside `.ttc` font collections via `ttf-parser`, and caches
//! them in a process-wide [`OnceLock`] bank so every crate shares one zero-copy source.

use crate::ResourceLocator;
use crate::font_paths::{
    cjk_sans_bold_candidates, cjk_sans_regular_candidates, cjk_serif_bold_candidates,
    cjk_serif_regular_candidates, latin_sans_candidates, latin_serif_candidates, mono_candidates,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use ttf_parser::{Face, Style, Width, name_id};

/// Semantic font role shared across PDF rendering fallback, UI chrome, WYSIWYG editing, and PDF save.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontRole {
    /// Proportional Latin regular sans-serif.
    LatinRegular,
    /// Proportional Latin bold sans-serif.
    LatinBold,
    /// Proportional Latin italic/oblique sans-serif.
    LatinItalic,
    /// Proportional Latin bold-italic sans-serif.
    LatinBoldItalic,
    /// Proportional Latin regular serif.
    SerifRegular,
    /// Proportional Latin bold serif.
    SerifBold,
    /// Proportional Latin italic serif.
    SerifItalic,
    /// Proportional Latin bold-italic serif.
    SerifBoldItalic,
    /// CJK-capable regular sans-serif (SC sub-face resolved inside `.ttc`).
    CjkRegular,
    /// CJK-capable bold sans-serif (falls back to `CjkRegular` if unavailable).
    CjkBold,
    /// CJK-capable regular serif (Songti / Noto Serif CJK SC).
    CjkSerifRegular,
    /// CJK-capable bold serif (falls back to `CjkSerifRegular` / `CjkBold`).
    CjkSerifBold,
    /// Regular monospace font for code blocks and fixed-pitch PDF fallback.
    Mono,
    /// Bold monospace font (falls back to `Mono`).
    MonoBold,
}

#[derive(Clone)]
struct CachedFace {
    bytes: Arc<Vec<u8>>,
    face_index: u32,
    is_italic: bool,
}

#[derive(Default)]
struct SharedFontBank {
    latin_regular: Option<CachedFace>,
    latin_bold: Option<CachedFace>,
    latin_italic: Option<CachedFace>,
    latin_bold_italic: Option<CachedFace>,
    serif_regular: Option<CachedFace>,
    serif_bold: Option<CachedFace>,
    serif_italic: Option<CachedFace>,
    serif_bold_italic: Option<CachedFace>,
    cjk_regular: Option<CachedFace>,
    cjk_bold: Option<CachedFace>,
    cjk_serif_regular: Option<CachedFace>,
    cjk_serif_bold: Option<CachedFace>,
    mono: Option<CachedFace>,
    mono_bold: Option<CachedFace>,
}

/// Resolve the optimal sub-face index inside a `.ttc` font collection.
///
/// For CJK `.ttc` bundles (e.g. `NotoSansCJK-Regular.ttc`, `NotoSerifCJK-Regular.ttc`,
/// `PingFang.ttc`, `msyh.ttc`), face `0` is often Japanese (JP) on Linux. This inspects
/// `name` records to select the Simplified Chinese (SC) face matching the requested weight.
#[must_use]
pub fn resolve_ttc_face_index(bytes: &[u8], prefer_cjk_sc: bool, prefer_bold: bool) -> u32 {
    select_valid_face_index(bytes, prefer_cjk_sc, prefer_bold, false).unwrap_or(0)
}

fn select_valid_face_index(
    bytes: &[u8],
    prefer_cjk_sc: bool,
    prefer_bold: bool,
    prefer_italic: bool,
) -> Option<u32> {
    if bytes.len() < 12 {
        return None;
    }
    let raw_count = ttf_parser::fonts_in_collection(bytes).unwrap_or(1);
    if raw_count <= 1 {
        return Face::parse(bytes, 0).ok().map(|_| 0);
    }
    // Cap by physically possible TTC offset-table entries so corrupt `numFonts = u32::MAX`
    // headers can never spin for billions of iterations.
    let max_possible = (bytes.len().saturating_sub(12) / 4).min(256) as u32;
    let count = raw_count.min(max_possible);
    let mut best_idx: Option<u32> = None;
    let mut best_score = i32::MIN;
    for idx in 0..count {
        let Ok(face) = Face::parse(bytes, idx) else {
            continue;
        };
        let score = score_collection_face(&face, prefer_cjk_sc, prefer_bold, prefer_italic);
        if best_idx.is_none() || score > best_score {
            best_score = score;
            best_idx = Some(idx);
        }
    }
    best_idx
}

fn score_collection_face(
    face: &Face<'_>,
    prefer_cjk_sc: bool,
    prefer_bold: bool,
    prefer_italic: bool,
) -> i32 {
    let mut score = 0i32;
    let is_italic = matches!(face.style(), Style::Italic | Style::Oblique);
    if is_italic == prefer_italic {
        score += 25;
    } else {
        score -= 25;
    }
    if face.width() == Width::Normal {
        score += 10;
    }
    // Continuous weight proximity handles multi-weight TTCs like PingFang.ttc where
    // Semibold (600) does not set the legacy OS/2 BOLD flag.
    let target_weight: i32 = if prefer_bold { 700 } else { 400 };
    let diff = (i32::from(face.weight().to_number()) - target_weight).abs();
    score += (60 - diff / 10).max(0);
    if face.is_bold() == prefer_bold {
        score += 15;
    }
    if !prefer_cjk_sc {
        return score;
    }
    score + score_cjk_sc_names(face)
}

fn score_cjk_sc_names(face: &Face<'_>) -> i32 {
    let mut score = 0i32;
    let mut names_joined = String::new();
    let mut has_zh_cn_lang = false;
    for rec in face.names() {
        if rec.language_id == 0x0804 {
            has_zh_cn_lang = true;
        }
        if matches!(
            rec.name_id,
            name_id::FAMILY
                | name_id::FULL_NAME
                | name_id::POST_SCRIPT_NAME
                | name_id::TYPOGRAPHIC_FAMILY
        ) && let Some(s) = rec.to_string()
        {
            names_joined.push(' ');
            names_joined.push_str(&s);
        }
    }
    if has_zh_cn_lang {
        score += 30;
    }
    let upper = names_joined.to_ascii_uppercase();
    if upper.contains(" SC")
        || upper.contains("CJKSC")
        || upper.contains("CJK SC")
        || upper.contains("HANS")
        || upper.contains("SIMPLIFIED")
        || upper.contains("YAHEI")
        || upper.contains("SIMSUN")
        || upper.contains("SONGTI")
        || upper.contains("PINGFANG SC")
    {
        score += 100;
    }
    if upper.contains(" JP")
        || upper.contains("CJKJP")
        || upper.contains("CJK JP")
        || upper.contains(" KR")
        || upper.contains("CJKKR")
        || upper.contains("CJK KR")
        || upper.contains(" TC")
        || upper.contains("CJKTC")
        || upper.contains("CJK TC")
        || upper.contains(" HK")
        || upper.contains("CJKHK")
        || upper.contains("CJK HK")
    {
        score -= 60;
    }
    if upper.contains("MONO") {
        score -= 40;
    }
    score
}

fn load_first(
    paths: &[PathBuf],
    prefer_cjk_sc: bool,
    prefer_bold: bool,
    prefer_italic: bool,
    file_cache: &mut HashMap<PathBuf, Arc<Vec<u8>>>,
) -> Option<CachedFace> {
    for path in paths {
        if !path.is_file() {
            continue;
        }
        let bytes = if let Some(cached) = file_cache.get(path) {
            Arc::clone(cached)
        } else if let Ok(raw) = std::fs::read(path)
            && !raw.is_empty()
        {
            let shared = Arc::new(raw);
            file_cache.insert(path.clone(), Arc::clone(&shared));
            shared
        } else {
            continue;
        };
        if let Some(face_index) =
            select_valid_face_index(&bytes, prefer_cjk_sc, prefer_bold, prefer_italic)
        {
            let is_italic = Face::parse(&bytes, face_index)
                .ok()
                .is_some_and(|f| matches!(f.style(), Style::Italic | Style::Oblique));
            return Some(CachedFace {
                bytes,
                face_index,
                is_italic,
            });
        }
    }
    None
}

fn init_font_bank() -> SharedFontBank {
    let locator = ResourceLocator::new();
    let bundled = locator.fonts_root();
    let win_fonts = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:/Windows"))
        .join("Fonts");

    let mut fc: HashMap<PathBuf, Arc<Vec<u8>>> = HashMap::new();
    let cjk_reg = load_first(
        &cjk_sans_regular_candidates(bundled.as_deref(), &win_fonts),
        true,
        false,
        false,
        &mut fc,
    );
    let cjk_bld = load_first(
        &cjk_sans_bold_candidates(bundled.as_deref(), &win_fonts),
        true,
        true,
        false,
        &mut fc,
    )
    .or_else(|| cjk_reg.clone());
    let cjk_s_reg = load_first(
        &cjk_serif_regular_candidates(bundled.as_deref(), &win_fonts),
        true,
        false,
        false,
        &mut fc,
    )
    .or_else(|| cjk_reg.clone());
    let cjk_s_bld = load_first(
        &cjk_serif_bold_candidates(bundled.as_deref(), &win_fonts),
        true,
        true,
        false,
        &mut fc,
    )
    .or_else(|| cjk_s_reg.clone())
    .or_else(|| cjk_bld.clone());

    let (ls_r, ls_b, ls_i, ls_bi) = latin_sans_candidates(&win_fonts);
    let lat_reg = load_first(&ls_r, false, false, false, &mut fc);
    let lat_bld = load_first(&ls_b, false, true, false, &mut fc).or_else(|| lat_reg.clone());
    let lat_it = load_first(&ls_i, false, false, true, &mut fc).or_else(|| lat_reg.clone());
    let lat_bi = load_first(&ls_bi, false, true, true, &mut fc)
        .or_else(|| lat_bld.clone())
        .or_else(|| lat_it.clone());

    let (sr_r, sr_b, sr_i, sr_bi) = latin_serif_candidates(&win_fonts);
    let ser_reg = load_first(&sr_r, false, false, false, &mut fc).or_else(|| lat_reg.clone());
    let ser_bld = load_first(&sr_b, false, true, false, &mut fc).or_else(|| ser_reg.clone());
    let ser_it = load_first(&sr_i, false, false, true, &mut fc).or_else(|| ser_reg.clone());
    let ser_bi = load_first(&sr_bi, false, true, true, &mut fc)
        .or_else(|| ser_bld.clone())
        .or_else(|| ser_it.clone());

    let (mo_r, mo_b) = mono_candidates(&win_fonts);
    let mono = load_first(&mo_r, false, false, false, &mut fc);
    let mono_bold = load_first(&mo_b, false, true, false, &mut fc).or_else(|| mono.clone());

    SharedFontBank {
        latin_regular: lat_reg,
        latin_bold: lat_bld,
        latin_italic: lat_it,
        latin_bold_italic: lat_bi,
        serif_regular: ser_reg,
        serif_bold: ser_bld,
        serif_italic: ser_it,
        serif_bold_italic: ser_bi,
        cjk_regular: cjk_reg,
        cjk_bold: cjk_bld,
        cjk_serif_regular: cjk_s_reg,
        cjk_serif_bold: cjk_s_bld,
        mono,
        mono_bold,
    }
}

fn bank() -> &'static SharedFontBank {
    static BANK: OnceLock<SharedFontBank> = OnceLock::new();
    BANK.get_or_init(init_font_bank)
}

fn lookup_cached(role: FontRole) -> Option<&'static CachedFace> {
    let b = bank();
    match role {
        FontRole::LatinRegular => b.latin_regular.as_ref(),
        FontRole::LatinBold => b.latin_bold.as_ref(),
        FontRole::LatinItalic => b.latin_italic.as_ref(),
        FontRole::LatinBoldItalic => b.latin_bold_italic.as_ref(),
        FontRole::SerifRegular => b.serif_regular.as_ref(),
        FontRole::SerifBold => b.serif_bold.as_ref(),
        FontRole::SerifItalic => b.serif_italic.as_ref(),
        FontRole::SerifBoldItalic => b.serif_bold_italic.as_ref(),
        FontRole::CjkRegular => b.cjk_regular.as_ref(),
        FontRole::CjkBold => b.cjk_bold.as_ref(),
        FontRole::CjkSerifRegular => b.cjk_serif_regular.as_ref(),
        FontRole::CjkSerifBold => b.cjk_serif_bold.as_ref(),
        FontRole::Mono => b.mono.as_ref(),
        FontRole::MonoBold => b.mono_bold.as_ref(),
    }
}

/// Return a `'static` reference to cached raw font bytes and resolved `.ttc` sub-face index.
#[must_use]
pub fn shared_font_face(role: FontRole) -> Option<(&'static Arc<Vec<u8>>, u32)> {
    lookup_cached(role).map(|c| (&c.bytes, c.face_index))
}

/// Return a `'static` reference to cached raw TTF/OTF/TTC font bytes for `role`.
#[must_use]
pub fn shared_font_ref(role: FontRole) -> Option<&'static Arc<Vec<u8>>> {
    lookup_cached(role).map(|c| &c.bytes)
}

/// Return cached raw TTF/OTF/TTC bytes for the requested [`FontRole`], if available.
#[must_use]
pub fn shared_font_bytes(role: FontRole) -> Option<Arc<Vec<u8>>> {
    shared_font_ref(role).cloned()
}

/// Check whether the resolved face for `role` is genuinely italic/oblique (precomputed at load).
#[must_use]
pub fn font_role_is_italic(role: FontRole) -> bool {
    lookup_cached(role).is_some_and(|c| c.is_italic)
}

/// Shared fallback font selection policy for PDF rendering and text extraction (`rpg-render` + `rpg-text`).
#[must_use]
pub fn fallback_font_face(
    is_cjk: bool,
    is_serif: bool,
    is_fixed_pitch: bool,
    is_bold: bool,
    is_italic: bool,
) -> Option<(&'static Arc<Vec<u8>>, u32)> {
    let primary = if is_cjk {
        match (is_serif, is_bold) {
            (true, true) => FontRole::CjkSerifBold,
            (true, false) => FontRole::CjkSerifRegular,
            (false, true) => FontRole::CjkBold,
            (false, false) => FontRole::CjkRegular,
        }
    } else if is_fixed_pitch {
        if is_bold {
            FontRole::MonoBold
        } else {
            FontRole::Mono
        }
    } else if is_serif {
        match (is_bold, is_italic) {
            (true, true) => FontRole::SerifBoldItalic,
            (true, false) => FontRole::SerifBold,
            (false, true) => FontRole::SerifItalic,
            (false, false) => FontRole::SerifRegular,
        }
    } else {
        match (is_bold, is_italic) {
            (true, true) => FontRole::LatinBoldItalic,
            (true, false) => FontRole::LatinBold,
            (false, true) => FontRole::LatinItalic,
            (false, false) => FontRole::LatinRegular,
        }
    };
    shared_font_face(primary)
        .or_else(|| shared_font_face(FontRole::CjkRegular))
        .or_else(|| shared_font_face(FontRole::LatinRegular))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrupt_and_malicious_ttc_headers_fail_fast_without_hang() {
        assert_eq!(select_valid_face_index(&[], true, false, false), None);
        assert_eq!(
            select_valid_face_index(b"not a font!", true, false, false),
            None
        );
        assert_eq!(resolve_ttc_face_index(b"not a font!", true, false), 0);

        let malicious_ttc = b"ttcf\0\x01\0\0\xff\xff\xff\xff";
        assert_eq!(
            select_valid_face_index(malicious_ttc, true, false, false),
            None
        );
        assert_eq!(resolve_ttc_face_index(malicious_ttc, true, true), 0);
    }

    #[test]
    fn shared_font_apis_share_arc_identity_and_resolve_sc_subface() {
        if let (Some((f_bytes, idx)), Some(r_bytes), Some(b_bytes)) = (
            shared_font_face(FontRole::LatinRegular),
            shared_font_ref(FontRole::LatinRegular),
            shared_font_bytes(FontRole::LatinRegular),
        ) {
            assert!(Arc::ptr_eq(f_bytes, r_bytes));
            assert!(Arc::ptr_eq(f_bytes, &b_bytes));
            assert!(Face::parse(f_bytes.as_slice(), idx).is_ok());
        }

        for role in [FontRole::CjkRegular, FontRole::CjkSerifRegular] {
            let Some((bytes, idx)) = shared_font_face(role) else {
                continue;
            };
            let face = Face::parse(bytes.as_slice(), idx);
            assert!(face.is_ok(), "resolved face index {idx} must parse cleanly");
            if ttf_parser::fonts_in_collection(bytes.as_slice()).unwrap_or(1) > 1 {
                let is_sc_face = |f: &Face<'_>| {
                    f.names().into_iter().any(|n| {
                        n.language_id == 0x0804
                            || n.to_string().is_some_and(|s| {
                                let u = s.to_ascii_uppercase();
                                u.contains("SC")
                                    || u.contains("HANS")
                                    || u.contains("HEI")
                                    || u.contains("SONG")
                                    || u.contains("SIMSUN")
                                    || u.contains("PINGFANG")
                                    || u.contains("YAHEI")
                            })
                    })
                };
                let parsed = face.ok();
                assert!(
                    parsed
                        .as_ref()
                        .is_some_and(|f| f.glyph_index('中').is_some()),
                    "multi-face CJK TTC ({role:?}) face {idx} must support CJK glyphs"
                );
                let count = ttf_parser::fonts_in_collection(bytes.as_slice()).unwrap_or(1);
                let collection_has_sc = (0..count.min(64))
                    .filter_map(|i| Face::parse(bytes.as_slice(), i).ok())
                    .any(|f| is_sc_face(&f));
                if collection_has_sc {
                    assert!(
                        parsed.as_ref().is_some_and(is_sc_face),
                        "multi-face CJK TTC ({role:?}) must select SC face (picked index {idx})"
                    );
                }
            }
        }
    }
}
