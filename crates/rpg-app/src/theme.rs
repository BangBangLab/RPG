//! Application color themes, typography, and CJK + Phosphor icon font registration.

use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily, Stroke, Visuals};
use rpg_render::RenderTheme;

/// Desktop UI color scheme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum UiTheme {
    /// Clean daylight interface.
    #[default]
    Light,
    /// Low-glare dark interface.
    Dark,
}

/// Semantic UI color tokens derived from [`UiTheme`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct Palette {
    pub canvas_bg: Color32,
    pub chrome_bg: Color32,
    pub panel_bg: Color32,
    pub border: Color32,
    pub accent: Color32,
    pub accent_soft: Color32,
    pub text_muted: Color32,
    pub selection_fill: Color32,
    pub search_fill: Color32,
    pub search_active_fill: Color32,
    pub page_shadow: Color32,
    pub ocr_box_ok: Color32,
    pub ocr_box_low: Color32,
}

impl UiTheme {
    /// Toggle between light and dark UI themes.
    #[must_use]
    pub const fn toggled(self) -> Self {
        match self {
            Self::Light => Self::Dark,
            Self::Dark => Self::Light,
        }
    }

    /// Semantic color tokens for this theme.
    #[must_use]
    pub fn palette(self) -> Palette {
        match self {
            Self::Light => Palette {
                canvas_bg: Color32::from_rgb(232, 235, 241),
                chrome_bg: Color32::from_rgb(246, 247, 250),
                panel_bg: Color32::from_rgb(250, 251, 253),
                border: Color32::from_rgb(212, 217, 226),
                accent: Color32::from_rgb(38, 92, 212),
                accent_soft: Color32::from_rgb(225, 236, 255),
                text_muted: Color32::from_rgb(96, 104, 120),
                selection_fill: Color32::from_rgba_unmultiplied(47, 102, 224, 68),
                search_fill: Color32::from_rgba_unmultiplied(245, 198, 42, 92),
                search_active_fill: Color32::from_rgba_unmultiplied(238, 124, 24, 118),
                page_shadow: Color32::from_rgba_unmultiplied(15, 23, 42, 34),
                ocr_box_ok: Color32::from_rgba_unmultiplied(34, 177, 76, 115),
                ocr_box_low: Color32::from_rgba_unmultiplied(220, 76, 54, 145),
            },
            Self::Dark => Palette {
                canvas_bg: Color32::from_rgb(22, 24, 29),
                chrome_bg: Color32::from_rgb(31, 34, 41),
                panel_bg: Color32::from_rgb(27, 30, 36),
                border: Color32::from_rgb(56, 61, 72),
                accent: Color32::from_rgb(112, 164, 255),
                accent_soft: Color32::from_rgb(38, 64, 108),
                text_muted: Color32::from_rgb(154, 162, 178),
                selection_fill: Color32::from_rgba_unmultiplied(96, 149, 255, 86),
                search_fill: Color32::from_rgba_unmultiplied(240, 192, 50, 88),
                search_active_fill: Color32::from_rgba_unmultiplied(255, 140, 42, 130),
                page_shadow: Color32::from_rgba_unmultiplied(0, 0, 0, 110),
                ocr_box_ok: Color32::from_rgba_unmultiplied(52, 211, 104, 125),
                ocr_box_low: Color32::from_rgba_unmultiplied(248, 102, 82, 160),
            },
        }
    }

    /// Apply this theme to `egui::Context`.
    pub(crate) fn apply(self, ctx: &egui::Context) {
        let p = self.palette();
        let mut visuals = match self {
            Self::Light => Visuals::light(),
            Self::Dark => Visuals::dark(),
        };
        visuals.panel_fill = p.panel_bg;
        visuals.window_fill = p.panel_bg;
        visuals.extreme_bg_color = p.canvas_bg;
        visuals.selection.bg_fill = p.accent_soft;
        visuals.selection.stroke = match self {
            Self::Light => Stroke::new(1.0, Color32::from_rgb(28, 78, 196)),
            Self::Dark => Stroke::new(1.0, Color32::from_rgb(232, 242, 255)),
        };
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
        ctx.set_visuals(visuals);
    }
}

/// Register system Latin/CJK fallback fonts and Phosphor icon glyphs on startup.
pub(crate) fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);

    if let Some(latin) = rpg_render::fonts::ui_latin_font_bytes() {
        fonts.font_data.insert(
            "rpg_latin".to_owned(),
            FontData::from_owned((*latin).as_ref().to_vec()).into(),
        );
        if let Some(family) = fonts.families.get_mut(&FontFamily::Proportional) {
            family.insert(0, "rpg_latin".to_owned());
        }
    }
    if let Some(cjk) = rpg_render::fonts::ui_cjk_font_bytes() {
        fonts.font_data.insert(
            "rpg_cjk".to_owned(),
            FontData::from_owned((*cjk).as_ref().to_vec()).into(),
        );
        if let Some(family) = fonts.families.get_mut(&FontFamily::Proportional) {
            family.push("rpg_cjk".to_owned());
        }
        if let Some(family) = fonts.families.get_mut(&FontFamily::Monospace) {
            family.push("rpg_cjk".to_owned());
        }
    }
    ctx.set_fonts(fonts);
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
