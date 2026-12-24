//! Semantic Acrobat Crimson color palettes (Light/Dark + optional accents),
//! Paper-Keyed Canvas Tokens, and 4-matrix WCAG 2.1 contrast verification.

use super::fonts::{bold, font};
use eframe::egui::{self, Color32, Stroke, TextStyle, Vec2, Visuals};
use rpg_model::AnnotColor;
use rpg_render::RenderTheme;
use serde::{Deserialize, Serialize};

/// Desktop UI color scheme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub(crate) enum UiTheme {
    /// Clean daylight interface.
    #[default]
    Light,
    /// Low-glare dark interface.
    Dark,
}

/// Selectable brand accent palette (defaults to minimalist Acrobat Crimson).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub(crate) enum AccentTheme {
    /// Acrobat Crimson (`#C6222B` light / `#FF7A82` dark).
    #[default]
    Crimson,
    /// Classic Blue.
    ClassicBlue,
    /// Forest Emerald.
    Forest,
    /// Minimal Graphite.
    Graphite,
}

impl AccentTheme {
    /// All built-in accent schemes in display order.
    pub const ALL: [Self; 4] = [
        Self::Crimson,
        Self::ClassicBlue,
        Self::Forest,
        Self::Graphite,
    ];

    /// Localized display name.
    #[must_use]
    pub const fn label(self, is_zh: bool) -> &'static str {
        match (self, is_zh) {
            (Self::Crimson, true) => "Acrobat 绯红",
            (Self::Crimson, false) => "Acrobat Crimson",
            (Self::ClassicBlue, true) => "经典蓝",
            (Self::ClassicBlue, false) => "Classic Blue",
            (Self::Forest, true) => "墨绿",
            (Self::Forest, false) => "Forest",
            (Self::Graphite, true) => "石墨灰",
            (Self::Graphite, false) => "Graphite",
        }
    }

    /// Swatch preview color for the settings picker (adapts to light/dark surfaces).
    #[must_use]
    pub const fn swatch(self, dark: bool) -> Color32 {
        accent_tokens(self, dark).0
    }
}

/// Convert a 24-bit RGB hex literal into a `Color32`.
#[must_use]
pub(crate) const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// Six high-legibility preset PDF ink swatches shared across floating bar & properties popover.
pub(crate) const PDF_INK_SWATCHES: [AnnotColor; 6] = [
    AnnotColor::BLACK,
    AnnotColor::rgba(55, 65, 81, 255),
    AnnotColor::rgba(198, 34, 43, 255),
    AnnotColor::rgba(30, 64, 175, 255),
    AnnotColor::rgba(21, 128, 61, 255),
    AnnotColor::rgba(180, 83, 9, 255),
];

/// Convert a model [`AnnotColor`] into an egui `Color32` (keeps `Color32::from_rgb` centralized).
#[must_use]
pub(crate) const fn annot_to_color32(c: AnnotColor) -> Color32 {
    Color32::from_rgb(c.r, c.g, c.b)
}

/// Apply the exact [`RenderTheme`] paper transform (`rpg-render/src/raster.rs`) to an sRGB color
/// so WYSIWYG canvas text and sampled local backdrops match rendered tiles byte-for-byte.
#[must_use]
pub(crate) const fn apply_render_theme_srgb(r: u8, g: u8, b: u8, theme: RenderTheme) -> Color32 {
    match theme {
        RenderTheme::Normal => Color32::from_rgb(r, g, b),
        RenderTheme::Sepia => Color32::from_rgb(
            ((r as u16 * 248) / 255) as u8,
            ((g as u16 * 240) / 255) as u8,
            ((b as u16 * 220) / 255) as u8,
        ),
        RenderTheme::DarkInvert => Color32::from_rgb(
            30u8.saturating_add((((255 - r) as u16 * 205) / 255) as u8),
            32u8.saturating_add((((255 - g) as u16 * 205) / 255) as u8),
            38u8.saturating_add((((255 - b) as u16 * 200) / 255) as u8),
        ),
    }
}

/// Convert a PDF text [`AnnotColor`] for display on top of a PDF page under `theme`.
#[must_use]
pub(crate) const fn annot_for_render_theme(c: AnnotColor, theme: RenderTheme) -> Color32 {
    apply_render_theme_srgb(c.r, c.g, c.b, theme)
}

/// Paper-aware annotation ink/stroke color used consistently by BOTH live draw previews
/// and committed annotations: lifts dark strokes on `DarkInvert` paper while keeping bright
/// annotation hues (Yellow, Pink, Green, Red, etc.) vivid and legible without turning neon-dark.
#[must_use]
pub(crate) fn annot_canvas_color(c: AnnotColor, theme: RenderTheme) -> Color32 {
    match theme {
        RenderTheme::Normal => annot_to_color32(c),
        RenderTheme::Sepia => apply_render_theme_srgb(c.r, c.g, c.b, RenderTheme::Sepia),
        RenderTheme::DarkInvert => {
            let luma = 0.2126 * f32::from(c.r) + 0.7152 * f32::from(c.g) + 0.0722 * f32::from(c.b);
            if luma < 115.0 {
                // Dark or deep-saturated hues (Black, Blue, Red, Dark Green): lift cleanly.
                if c.r.abs_diff(c.g) < 20 && c.g.abs_diff(c.b) < 20 {
                    // Neutral dark ink -> crisp warm white.
                    Color32::from_rgb(236, 238, 245)
                } else {
                    // Chromatic dark hues (e.g. crimson red / royal blue): preserve hue, lift luminance.
                    let boost = |v: u8| {
                        let fv = f32::from(v);
                        (fv + (255.0 - fv) * 0.48).round().clamp(0.0, 255.0) as u8
                    };
                    Color32::from_rgb(boost(c.r), boost(c.g), boost(c.b))
                }
            } else {
                // Already bright hues (Yellow, Mint Green, Pink): stay bright & legible on #1E2026!
                annot_to_color32(c)
            }
        }
    }
}

/// Return `c` with an overridden straight alpha byte without double-premultiplication.
#[must_use]
pub(crate) fn with_alpha(c: Color32, alpha: u8) -> Color32 {
    let [r, g, b, _] = c.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(r, g, b, alpha)
}

/// Darken an opaque sRGB `Color32` by scaling RGB channels only (`a = 255`),
/// avoiding `gamma_multiply`'s alpha attenuation over white surfaces.
#[must_use]
pub(crate) fn darken_opaque(c: Color32, factor: f32) -> Color32 {
    let [r, g, b, _] = c.to_srgba_unmultiplied();
    let f = factor.clamp(0.0, 1.0);
    let scale = |ch: u8| (f32::from(ch) * f).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgb(scale(r), scale(g), scale(b))
}

/// Semantic UI chrome tokens (`docs/DESIGN_SYSTEM.md` §2.1).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Palette {
    pub dark: bool,
    pub paper: Color32,
    pub canvas: Color32,
    pub side: Color32,
    pub panel: Color32,
    pub code_bg: Color32,
    pub border: Color32,
    pub control_border: Color32,
    pub ink: Color32,
    pub text: Color32,
    pub minor: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub button: Color32,
    pub selected: Color32,
    pub hover: Color32,
    pub marker: Color32,
    pub ok: Color32,
    pub warn: Color32,
    pub error: Color32,
    pub ok_bg: Color32,
    pub ok_border: Color32,
    pub warn_bg: Color32,
    pub warn_border: Color32,
    pub error_bg: Color32,
    pub error_border: Color32,
    pub page_shadow: Color32,
    pub ocr_box_ok: Color32,
    pub ocr_box_low: Color32,
    pub backdrop: Color32,
}

#[cfg(test)]
use super::canvas_palette::CanvasPalette;

impl UiTheme {
    /// Toggle between light and dark UI themes.
    #[must_use]
    pub const fn toggled(self) -> Self {
        match self {
            Self::Light => Self::Dark,
            Self::Dark => Self::Light,
        }
    }

    /// Semantic color tokens for `(self, accent)`.
    #[must_use]
    pub fn palette_with_accent(self, accent_theme: AccentTheme) -> Palette {
        let dark = matches!(self, Self::Dark);
        let (accent, button, selected, marker) = accent_tokens(accent_theme, dark);
        if dark {
            Palette {
                dark: true,
                paper: rgb(0x1B1C22),
                canvas: rgb(0x14151A),
                side: rgb(0x17181E),
                panel: rgb(0x23252E),
                code_bg: rgb(0x252732),
                border: rgb(0x33_36_42),
                control_border: rgb(0x79_7F_94),
                ink: rgb(0xF2_F3_F8),
                text: rgb(0xD7_DA_E6),
                minor: rgb(0xA6_AC_BE),
                muted: rgb(0x94_9A_B0),
                accent,
                button,
                selected,
                hover: rgb(0x2B_2D_38),
                marker,
                ok: rgb(0x5F_D1_A8),
                warn: rgb(0xF2_B5_5A),
                error: rgb(0xFF_80_88),
                ok_bg: rgb(0x1B_33_2A),
                ok_border: rgb(0x3E_8F_72),
                warn_bg: rgb(0x36_2A_19),
                warn_border: rgb(0xB8_87_3E),
                error_bg: rgb(0x3A_22_27),
                error_border: rgb(0xC9_5B_63),
                page_shadow: Color32::from_rgba_unmultiplied(0, 0, 0, 128),
                ocr_box_ok: Color32::from_rgba_unmultiplied(52, 211, 104, 125),
                ocr_box_low: Color32::from_rgba_unmultiplied(248, 102, 82, 160),
                backdrop: Color32::from_rgba_unmultiplied(0, 0, 0, 120),
            }
        } else {
            Palette {
                dark: false,
                paper: rgb(0xFF_FF_FF),
                canvas: rgb(0xF1_F2_F6),
                side: rgb(0xF7_F8_FA),
                panel: rgb(0xFF_FF_FF),
                code_bg: rgb(0xF2_F3_F7),
                border: rgb(0xE4_E6_EE),
                control_border: rgb(0x7E_85_96),
                ink: rgb(0x1C_1F_2A),
                text: rgb(0x32_36_46),
                minor: rgb(0x59_60_73),
                muted: rgb(0x5E_64_76),
                accent,
                button,
                selected,
                hover: rgb(0xEF_EF_F4),
                marker,
                ok: rgb(0x1F_7A_5A),
                warn: rgb(0x9A_54_00),
                error: rgb(0xB9_1C_1C),
                ok_bg: rgb(0xEA_F7_F1),
                ok_border: rgb(0x55_A8_88),
                warn_bg: rgb(0xFE_F4_E6),
                warn_border: rgb(0xD9_9B_4E),
                error_bg: rgb(0xFD_EC_EE),
                error_border: rgb(0xDF_6A_72),
                page_shadow: Color32::from_rgba_unmultiplied(15, 23, 42, 32),
                ocr_box_ok: Color32::from_rgba_unmultiplied(34, 177, 76, 115),
                ocr_box_low: Color32::from_rgba_unmultiplied(220, 76, 54, 145),
                backdrop: Color32::from_rgba_unmultiplied(15, 23, 42, 88),
            }
        }
    }

    /// Apply this theme and accent to `egui::Context`.
    pub(crate) fn apply_with_accent(self, accent: AccentTheme, ctx: &egui::Context) {
        let p = self.palette_with_accent(accent);
        let mut visuals = if p.dark {
            Visuals::dark()
        } else {
            Visuals::light()
        };
        visuals.panel_fill = p.paper;
        visuals.window_fill = p.panel;
        visuals.extreme_bg_color = p.code_bg;
        visuals.window_stroke = Stroke::new(1.0, p.border);
        visuals.weak_text_color = Some(p.muted);
        visuals.disabled_alpha = 0.75;
        visuals.widgets.noninteractive.bg_fill = p.paper;
        visuals.widgets.noninteractive.weak_bg_fill = p.code_bg;
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
        visuals.widgets.noninteractive.fg_stroke.color = p.text;
        visuals.widgets.inactive.bg_fill = p.code_bg;
        visuals.widgets.inactive.weak_bg_fill = p.panel;
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, p.control_border);
        visuals.widgets.inactive.fg_stroke.color = p.text;
        visuals.widgets.hovered.bg_fill = p.hover;
        visuals.widgets.hovered.weak_bg_fill = p.hover;
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, p.marker);
        visuals.widgets.hovered.fg_stroke.color = p.ink;
        visuals.widgets.active.bg_fill = p.selected;
        visuals.widgets.active.weak_bg_fill = p.selected;
        visuals.widgets.active.bg_stroke = Stroke::new(1.0, p.accent);
        // `Visuals::strong_text_color()` reads `widgets.active.fg_stroke.color`; keep it neutral `ink`
        // so `ui.strong()` stays monochrome while `selection.stroke` keeps active pills crimson.
        visuals.widgets.active.fg_stroke.color = p.ink;
        visuals.selection.bg_fill = p.selected;
        visuals.selection.stroke = Stroke::new(1.5, p.accent);
        visuals.hyperlink_color = p.accent;
        ctx.set_visuals(visuals);
        ctx.global_style_mut(|style| {
            style.text_styles.insert(TextStyle::Body, font(13.5));
            style.text_styles.insert(TextStyle::Button, font(13.5));
            style.text_styles.insert(TextStyle::Heading, bold(19.0));
            style.spacing.item_spacing = Vec2::new(8.0, 6.0);
        });
    }
}

const fn accent_tokens(accent: AccentTheme, dark: bool) -> (Color32, Color32, Color32, Color32) {
    match (accent, dark) {
        (AccentTheme::Crimson, false) => (
            rgb(0xC6_22_2B),
            rgb(0xC8_23_2C),
            rgb(0xFD_EC_EE),
            rgb(0xD5_5A_63),
        ),
        (AccentTheme::Crimson, true) => {
            (rgb(0xFF7A82), rgb(0xC82832), rgb(0x3A2227), rgb(0xC95B63))
        }
        (AccentTheme::ClassicBlue, false) => (
            rgb(0x1D_5B_D6),
            rgb(0x22_5F_D9),
            rgb(0xEA_F1_FE),
            rgb(0x50_7F_D9),
        ),
        (AccentTheme::ClassicBlue, true) => (
            rgb(0x7F_B2_FF),
            rgb(0x2B_67_D9),
            rgb(0x20_2E_48),
            rgb(0x52_82_D8),
        ),
        (AccentTheme::Forest, false) => (
            rgb(0x1B_6E_52),
            rgb(0x1E_74_57),
            rgb(0xE9_F6_F0),
            rgb(0x3B_8E_70),
        ),
        (AccentTheme::Forest, true) => (
            rgb(0x63_D6_AD),
            rgb(0x1D_75_57),
            rgb(0x1B_35_2D),
            rgb(0x38_8D_6D),
        ),
        (AccentTheme::Graphite, false) => (
            rgb(0x3C_43_57),
            rgb(0x3F_46_5C),
            rgb(0xEC_EE_F3),
            rgb(0x75_7D_95),
        ),
        (AccentTheme::Graphite, true) => (
            rgb(0xC0_C7_DC),
            rgb(0x53_5A_72),
            rgb(0x2D_31_3E),
            rgb(0x7A_82_9B),
        ),
    }
}

/// Cycle through PDF paper rendering modes (Normal -> Sepia -> DarkInvert -> Normal).
#[must_use]
pub(crate) const fn next_render_theme(current: RenderTheme) -> RenderTheme {
    match current {
        RenderTheme::Normal => RenderTheme::Sepia,
        RenderTheme::Sepia => RenderTheme::DarkInvert,
        RenderTheme::DarkInvert => RenderTheme::Normal,
    }
}

#[cfg(test)]
#[path = "wcag_tests.rs"]
mod wcag_tests;
