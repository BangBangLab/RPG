//! Font fallback resolution for non-embedded PDF fonts (Standard 14 + CJK)
//! backed by the shared [`rpg_io::fonts`] discovery bank.

use hayro_interpret::font::{FontData, FontQuery};
use hayro_interpret::{InterpreterSettings, RenderContent};
use rpg_io::{FontRole, shared_font_bytes};
use std::sync::Arc;

fn to_font_data(role: FontRole) -> Option<FontData> {
    shared_font_bytes(role).map(|bytes| bytes as FontData)
}

/// Build shared `InterpreterSettings` using embedded Standard 14 fonts,
/// embedded Adobe CJK CMaps, and OS/bundled CJK fallback fonts.
#[must_use]
pub fn interpreter_settings(include_annotations: bool) -> InterpreterSettings {
    InterpreterSettings {
        render_content: if include_annotations {
            RenderContent::all()
        } else {
            RenderContent::PAGE
        },
        cmap_resolver: Arc::new(hayro_cmap::load_embedded),
        font_resolver: Arc::new(|query| match query {
            FontQuery::Standard(std_font) => Some(std_font.get_font_data()),
            FontQuery::Fallback(fb) => {
                if fb.character_collection.is_some() {
                    let role = if fb.is_bold {
                        FontRole::CjkBold
                    } else {
                        FontRole::CjkRegular
                    };
                    if let Some(data) = to_font_data(role) {
                        return Some((data, 0));
                    }
                }
                if fb.is_fixed_pitch
                    && let Some(data) = to_font_data(FontRole::Mono)
                {
                    return Some((data, 0));
                }
                if fb.is_bold
                    && let Some(data) = to_font_data(FontRole::LatinBold)
                {
                    return Some((data, 0));
                }
                Some(fb.pick_standard_font().get_font_data())
            }
        }),
        ..InterpreterSettings::default()
    }
}

/// Load CJK-capable system/bundled UI font bytes if present on this machine.
#[must_use]
pub fn ui_cjk_font_bytes() -> Option<FontData> {
    to_font_data(FontRole::CjkRegular)
}

/// Load Latin system UI font bytes if present on this machine.
#[must_use]
pub fn ui_latin_font_bytes() -> Option<FontData> {
    to_font_data(FontRole::LatinRegular)
}
