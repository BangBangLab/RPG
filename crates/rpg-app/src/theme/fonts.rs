//! Chrome (4 tracks) and Document WYSIWYG (7 additional true-weight/italic/serif tracks)
//! `FontFamily` definitions backed by zero-copy `rpg_io::fonts` with resolved Simplified
//! Chinese (SC) `.ttc` sub-face indices.

use eframe::egui::{self, FontData, FontDefinitions, FontFamily, FontId};
use rpg_io::{FontRole, font_role_is_italic, shared_font_face};
use rpg_model::TextFontFamily;
use std::collections::HashMap;
use std::sync::Arc;

/// Regular proportional UI font.
#[must_use]
pub(crate) fn font(size: f32) -> FontId {
    FontId::proportional(size)
}

/// True bold UI font track (`FontFamily::Name("Bold")`).
#[must_use]
pub(crate) fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("Bold".into()))
}

/// Monospace font track for shortcuts, page counters, and code.
#[must_use]
pub(crate) fn mono(size: f32) -> FontId {
    FontId::monospace(size)
}

/// Pure Phosphor vector icon font track (`FontFamily::Name("Icon")`).
#[must_use]
pub(crate) fn icon(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("Icon".into()))
}

/// Resolve the true Document WYSIWYG [`FontId`] matching `(family, bold, italic, size)`.
#[must_use]
pub(crate) fn wysiwyg_font(
    family: TextFontFamily,
    is_bold: bool,
    italic: bool,
    size: f32,
) -> FontId {
    let fam = match (family, is_bold, italic) {
        (TextFontFamily::Sans, false, false) => FontFamily::Proportional,
        (TextFontFamily::Sans, true, false) => FontFamily::Name("Bold".into()),
        (TextFontFamily::Sans, false, true) => FontFamily::Name("SansItalic".into()),
        (TextFontFamily::Sans, true, true) => FontFamily::Name("SansBoldItalic".into()),
        (TextFontFamily::Serif, false, false) => FontFamily::Name("Serif".into()),
        (TextFontFamily::Serif, true, false) => FontFamily::Name("SerifBold".into()),
        (TextFontFamily::Serif, false, true) => FontFamily::Name("SerifItalic".into()),
        (TextFontFamily::Serif, true, true) => FontFamily::Name("SerifBoldItalic".into()),
        (TextFontFamily::Mono, false, _) => FontFamily::Monospace,
        (TextFontFamily::Mono, true, _) => FontFamily::Name("MonoBold".into()),
    };
    FontId::new(size, fam)
}

/// Returns `true` only when no genuine italic/oblique face is installed for `(family, is_bold)`,
/// preventing `epaint` from double-slanting already-italic TrueType/OpenType outlines.
#[must_use]
pub(crate) fn wysiwyg_needs_synthetic_italic(family: TextFontFamily, is_bold: bool) -> bool {
    let role = match (family, is_bold) {
        (TextFontFamily::Mono, _) => return true,
        (TextFontFamily::Serif, true) => FontRole::SerifBoldItalic,
        (TextFontFamily::Serif, false) => FontRole::SerifItalic,
        (TextFontFamily::Sans, true) => FontRole::LatinBoldItalic,
        (TextFontFamily::Sans, false) => FontRole::LatinItalic,
    };
    !font_role_is_italic(role)
}

/// Register all Chrome & Document WYSIWYG `FontFamily` tracks using zero-copy
/// `FontData::from_blob` deduplicated by `(Arc::as_ptr, face_index)`.
pub(crate) fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let mut seen: HashMap<(usize, u32), String> = HashMap::new();
    let sans = reg_role(&mut fonts, &mut seen, "rpg_latin", FontRole::LatinRegular);
    let sans_b = reg_role(&mut fonts, &mut seen, "rpg_latin_bold", FontRole::LatinBold);
    let sans_i = reg_role(
        &mut fonts,
        &mut seen,
        "rpg_latin_italic",
        FontRole::LatinItalic,
    );
    let sans_bi = reg_role(
        &mut fonts,
        &mut seen,
        "rpg_latin_bi",
        FontRole::LatinBoldItalic,
    );
    let serif = reg_role(&mut fonts, &mut seen, "rpg_serif", FontRole::SerifRegular);
    let serif_b = reg_role(&mut fonts, &mut seen, "rpg_serif_bold", FontRole::SerifBold);
    let serif_i = reg_role(
        &mut fonts,
        &mut seen,
        "rpg_serif_italic",
        FontRole::SerifItalic,
    );
    let serif_bi = reg_role(
        &mut fonts,
        &mut seen,
        "rpg_serif_bi",
        FontRole::SerifBoldItalic,
    );
    let cjk = reg_role(&mut fonts, &mut seen, "rpg_cjk", FontRole::CjkRegular);
    let cjk_b = reg_role(&mut fonts, &mut seen, "rpg_cjk_bold", FontRole::CjkBold);
    let cjk_s = reg_role(
        &mut fonts,
        &mut seen,
        "rpg_cjk_serif",
        FontRole::CjkSerifRegular,
    );
    let cjk_sb = reg_role(
        &mut fonts,
        &mut seen,
        "rpg_cjk_serif_bold",
        FontRole::CjkSerifBold,
    );
    let mono_r = reg_role(&mut fonts, &mut seen, "rpg_mono", FontRole::Mono);
    let mono_b = reg_role(&mut fonts, &mut seen, "rpg_mono_bold", FontRole::MonoBold);

    fonts.font_data.insert(
        "Phosphor".to_owned(),
        FontData::from_static(egui_phosphor::Variant::Regular.font_bytes()).into(),
    );

    let def_prop = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let def_mono = fonts
        .families
        .get(&FontFamily::Monospace)
        .cloned()
        .unwrap_or_default();

    let normal = chain_unique([sans, cjk.clone()], &def_prop, Some("Phosphor"));
    let emphasis = chain_unique([sans_b, cjk_b.clone()], &normal, None);
    let sans_it = chain_unique([sans_i, cjk.clone()], &normal, None);
    let sans_bi = chain_unique([sans_bi, cjk_b.clone()], &emphasis, None);
    let serif_r = chain_unique([serif, cjk_s.clone(), cjk.clone()], &normal, None);
    let serif_b = chain_unique([serif_b, cjk_sb.clone(), cjk_b.clone()], &serif_r, None);
    let serif_i = chain_unique([serif_i, cjk_s, cjk], &serif_r, None);
    let serif_bi = chain_unique([serif_bi, cjk_sb, cjk_b], &serif_b, None);
    let mono_full = chain_unique([mono_r], &def_mono, None)
        .into_iter()
        .chain(normal.iter().cloned())
        .collect::<Vec<_>>();
    let mono_b = chain_unique([mono_b], &mono_full, None);

    for (family, list) in [
        (FontFamily::Proportional, normal),
        (FontFamily::Name("Bold".into()), emphasis),
        (FontFamily::Name("SansItalic".into()), sans_it),
        (FontFamily::Name("SansBoldItalic".into()), sans_bi),
        (FontFamily::Name("Serif".into()), serif_r),
        (FontFamily::Name("SerifBold".into()), serif_b),
        (FontFamily::Name("SerifItalic".into()), serif_i),
        (FontFamily::Name("SerifBoldItalic".into()), serif_bi),
        (FontFamily::Monospace, mono_full),
        (FontFamily::Name("MonoBold".into()), mono_b),
        (FontFamily::Name("Icon".into()), vec!["Phosphor".to_owned()]),
    ] {
        fonts.families.insert(family, list);
    }
    ctx.set_fonts(fonts);
}

fn reg_role(
    fonts: &mut FontDefinitions,
    seen: &mut HashMap<(usize, u32), String>,
    key: &str,
    role: FontRole,
) -> Option<String> {
    let (bytes, face_index) = shared_font_face(role)?;
    let dedup = (Arc::as_ptr(bytes) as usize, face_index);
    if let Some(existing) = seen.get(&dedup) {
        return Some(existing.clone());
    }
    let shared = Arc::clone(bytes);
    let blob: Arc<dyn AsRef<[u8]> + Send + Sync> = shared;
    fonts
        .font_data
        .insert(key.to_owned(), FontData::from_blob(blob, face_index).into());
    seen.insert(dedup, key.to_owned());
    Some(key.to_owned())
}

fn chain_unique<const N: usize>(
    primary: [Option<String>; N],
    fallback: &[String],
    tail: Option<&str>,
) -> Vec<String> {
    let mut out = Vec::new();
    for item in primary.into_iter().flatten() {
        if !out.contains(&item) {
            out.push(item);
        }
    }
    for item in fallback {
        if !out.contains(item) {
            out.push(item.clone());
        }
    }
    if let Some(t) = tail
        && !out.iter().any(|x| x == t)
    {
        out.push(t.to_owned());
    }
    out
}
