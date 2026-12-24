//! Minimalist Acrobat Crimson design system: semantic palettes, Paper-keyed
//! canvas tokens, 4 Chrome `FontFamily` tracks with SC `.ttc` face indices,
//! and self-drawn UI primitives.

mod canvas_palette;
mod fonts;
mod palette;
mod widgets;

pub(crate) use canvas_palette::CanvasPalette;
pub(crate) use fonts::{
    bold, font, install_fonts, mono, wysiwyg_font, wysiwyg_needs_synthetic_italic,
};
pub(crate) use palette::{
    AccentTheme, PDF_INK_SWATCHES, Palette, UiTheme, annot_canvas_color, annot_for_render_theme,
    annot_to_color32, apply_render_theme_srgb, darken_opaque, next_render_theme, with_alpha,
};
pub(crate) use widgets::{
    ActionButton, bounds, caption, dialog_button, disabled_icon_button, divider_h, divider_v,
    glyph, hover, icon_button, item_button, label, paint_brand_mark, short, stroke, styled_modal,
    text_width,
};
