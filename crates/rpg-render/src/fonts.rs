//! Font fallback resolution for non-embedded PDF fonts (Standard 14 + CJK)
//! backed by the shared [`rpg_io::fallback_font_face`] policy with resolved `.ttc` SC indices.

use hayro_interpret::font::{FontData, FontQuery};
use hayro_interpret::{InterpreterSettings, RenderContent};
use rpg_io::fallback_font_face;
use std::sync::Arc;

/// Build shared `InterpreterSettings` using embedded Standard 14 fonts,
/// embedded Adobe CJK CMaps, and OS/bundled Serif/Sans/Mono/CJK fallback fonts.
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
                let is_cjk = fb.character_collection.is_some();
                if (is_cjk || fb.is_fixed_pitch || fb.is_bold || fb.is_serif || fb.is_italic)
                    && let Some((bytes, idx)) = fallback_font_face(
                        is_cjk,
                        fb.is_serif,
                        fb.is_fixed_pitch,
                        fb.is_bold,
                        fb.is_italic,
                    )
                {
                    return Some((Arc::clone(bytes) as FontData, idx));
                }
                Some(fb.pick_standard_font().get_font_data())
            }
        }),
        ..InterpreterSettings::default()
    }
}
