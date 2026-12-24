//! WCAG 2.1 contrast verification across all 4 design-system matrices
//! plus premultiplied-alpha `SrcOver`, opaque hover, disabled controls, and UI borders.

use super::*;

fn linearize(channel: u8) -> f64 {
    let s = f64::from(channel) / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

fn rel_luminance(c: Color32) -> f64 {
    0.2126 * linearize(c.r()) + 0.7152 * linearize(c.g()) + 0.0722 * linearize(c.b())
}

fn contrast_ratio(a: Color32, b: Color32) -> f64 {
    let la = rel_luminance(a);
    let lb = rel_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Premultiplied-alpha Porter-Duff `SrcOver` matching `epaint`'s `Color32` representation.
fn src_over(fg: Color32, bg: Color32) -> Color32 {
    let inv = 1.0 - f64::from(fg.a()) / 255.0;
    let blend = |f: u8, b: u8| {
        (f64::from(f) + f64::from(b) * inv)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color32::from_rgb(
        blend(fg.r(), bg.r()),
        blend(fg.g(), bg.g()),
        blend(fg.b(), bg.b()),
    )
}

#[test]
fn src_over_respects_premultiplied_alpha() {
    let half_white = Color32::from_rgba_unmultiplied(255, 255, 255, 128);
    assert_eq!(
        src_over(half_white, Color32::BLACK),
        Color32::from_rgb(128, 128, 128)
    );
    assert_eq!(
        src_over(half_white, Color32::WHITE),
        Color32::from_rgb(255, 255, 255)
    );
}

#[test]
fn wcag_matrix_1_chrome_text_56_pairs_all_themes_and_accents() {
    for accent in AccentTheme::ALL {
        for mode in [UiTheme::Light, UiTheme::Dark] {
            let p = mode.palette_with_accent(accent);
            let fgs = [
                ("ink", p.ink),
                ("text", p.text),
                ("minor", p.minor),
                ("muted", p.muted),
                ("accent", p.accent),
                ("ok", p.ok),
                ("warn", p.warn),
                ("error", p.error),
            ];
            let bgs = [
                ("paper", p.paper),
                ("canvas", p.canvas),
                ("side", p.side),
                ("panel", p.panel),
                ("code_bg", p.code_bg),
                ("selected", p.selected),
                ("hover", p.hover),
            ];
            for (fnm, fg) in fgs {
                for (bnm, bg) in bgs {
                    let ratio = contrast_ratio(fg, bg);
                    assert!(
                        ratio >= 4.5,
                        "{accent:?}/{mode:?}: {fnm} on {bnm} contrast {ratio:.2}:1 < 4.5:1"
                    );
                }
            }
            for (name, fg, bg) in [
                ("ok/ok_bg", p.ok, p.ok_bg),
                ("warn/warn_bg", p.warn, p.warn_bg),
                ("error/error_bg", p.error, p.error_bg),
            ] {
                let ratio = contrast_ratio(fg, bg);
                assert!(
                    ratio >= 4.5,
                    "{accent:?}/{mode:?}: {name} contrast {ratio:.2}:1 < 4.5:1"
                );
            }
        }
    }
}

#[test]
fn wcag_matrix_2_primary_button_disabled_and_control_borders() {
    for accent in AccentTheme::ALL {
        for mode in [UiTheme::Light, UiTheme::Dark] {
            let p = mode.palette_with_accent(accent);
            let normal = contrast_ratio(Color32::WHITE, p.button);
            assert!(
                normal >= 4.5,
                "{accent:?}/{mode:?}: button white contrast {normal:.2}:1 < 4.5:1"
            );
            let hover_fill = darken_opaque(p.button, 0.88);
            assert_eq!(hover_fill.a(), 255, "button hover fill must stay opaque");
            for (sname, surface) in [("paper", p.paper), ("panel", p.panel), ("side", p.side)] {
                let effective = src_over(hover_fill, surface);
                let cr = contrast_ratio(Color32::WHITE, effective);
                assert!(
                    cr >= 4.5,
                    "{accent:?}/{mode:?}: button hover on {sname} contrast {cr:.2}:1 < 4.5:1"
                );
            }

            // Disabled text (`disabled_alpha = 0.75`) on standard backgrounds must meet 4.5:1.
            let disabled_fg = p.text.gamma_multiply(0.75);
            for (sname, surface) in [
                ("paper", p.paper),
                ("panel", p.panel),
                ("code_bg", p.code_bg),
            ] {
                let effective_fg = src_over(disabled_fg, surface);
                let cr = contrast_ratio(effective_fg, surface);
                assert!(
                    cr >= 4.5,
                    "{accent:?}/{mode:?}: disabled text on {sname} contrast {cr:.2}:1 < 4.5:1"
                );
            }

            // Interactive Checkbox/Input/Banner/Scrollbar control border must meet WCAG 1.4.11 (>= 3.0:1).
            for (sname, surface) in [
                ("paper", p.paper),
                ("panel", p.panel),
                ("side", p.side),
                ("canvas", p.canvas),
                ("warn_bg", p.warn_bg),
            ] {
                let cr = contrast_ratio(p.control_border, surface);
                assert!(
                    cr >= 3.0,
                    "{accent:?}/{mode:?}: control_border on {sname} contrast {cr:.2}:1 < 3.0:1"
                );
            }
            // Cross-theme overlay scrollbar idle/drag thumb contrast across all 3 paper modes & canvas.
            for (sname, surface) in [
                ("canvas", p.canvas),
                (
                    "paper_normal",
                    CanvasPalette::for_render_theme(RenderTheme::Normal).paper_bg,
                ),
                (
                    "paper_sepia",
                    CanvasPalette::for_render_theme(RenderTheme::Sepia).paper_bg,
                ),
                (
                    "paper_dark",
                    CanvasPalette::for_render_theme(RenderTheme::DarkInvert).paper_bg,
                ),
            ] {
                let idle_cr = contrast_ratio(p.control_border, surface);
                assert!(
                    idle_cr >= 3.0,
                    "{accent:?}/{mode:?}: scrollbar idle thumb on {sname} contrast {idle_cr:.2}:1 < 3.0:1"
                );
                let drag_cr = contrast_ratio(p.marker, surface);
                assert!(
                    drag_cr >= 3.0,
                    "{accent:?}/{mode:?}: scrollbar drag thumb on {sname} contrast {drag_cr:.2}:1 < 3.0:1"
                );
            }
            let swatch_cr = contrast_ratio(accent.swatch(p.dark), p.code_bg);
            assert!(
                swatch_cr >= 3.0,
                "{accent:?}/{mode:?}: swatch on code_bg contrast {swatch_cr:.2}:1 < 3.0:1"
            );
        }
    }
}

#[test]
fn wcag_matrix_3_and_4_paper_keyed_canvas_and_nontext_strokes() {
    let cases = [
        (RenderTheme::Normal, rgb(0x1C_1F_2A)),
        (RenderTheme::Sepia, rgb(0x2A_24_1A)),
        (RenderTheme::DarkInvert, rgb(0xE4_E6_EE)),
    ];
    for (theme, raster_ink) in cases {
        let c = CanvasPalette::for_render_theme(theme);
        let accent_cr = contrast_ratio(c.canvas_accent, c.paper_bg);
        assert!(
            accent_cr >= 4.5,
            "{theme:?}: canvas_accent contrast {accent_cr:.2}:1 < 4.5:1"
        );
        for (name, overlay) in [
            ("selection", c.selection),
            ("found", c.found),
            ("found_active", c.found_active),
        ] {
            let effective_bg = src_over(overlay, c.paper_bg);
            let effective_fg = src_over(overlay, raster_ink);
            let cr = contrast_ratio(effective_fg, effective_bg);
            assert!(
                cr >= 4.5,
                "{theme:?}: {name} SrcOver text contrast {cr:.2}:1 < 4.5:1"
            );
        }
        let err_cr = contrast_ratio(c.error_fg, c.error_bg);
        assert!(
            err_cr >= 4.5,
            "{theme:?}: error pill contrast {err_cr:.2}:1 < 4.5:1"
        );
        let stroke_cr = contrast_ratio(c.found_active_stroke, c.paper_bg);
        assert!(
            stroke_cr >= 3.0,
            "{theme:?}: found_active_stroke contrast {stroke_cr:.2}:1 < 3.0:1 (WCAG 1.4.11)"
        );
    }
}

#[test]
fn wcag_matrix_5_phase4_canvas_forms_and_designer_tokens() {
    for theme in [
        RenderTheme::Normal,
        RenderTheme::Sepia,
        RenderTheme::DarkInvert,
    ] {
        let c = CanvasPalette::for_render_theme(theme);
        for (name, fg, bg) in [
            (
                "sticky_note_card",
                c.sticky_note_card_ink,
                c.sticky_note_card_bg,
            ),
            ("redact_badge", Color32::WHITE, c.redact_badge_bg),
            (
                "form_sig_signed",
                c.form_sig_signed_fg,
                c.form_sig_signed_bg,
            ),
            (
                "form_sig_unsigned",
                c.form_sig_unsigned_fg,
                c.form_sig_unsigned_bg,
            ),
            (
                "form_checkbox_checked",
                c.form_checkbox_checked_fg,
                c.form_checkbox_checked_bg,
            ),
        ] {
            let cr = contrast_ratio(fg, bg);
            assert!(cr >= 4.5, "{theme:?}: {name} contrast {cr:.2}:1 < 4.5:1");
        }
        for (name, fill) in [
            ("form_fill", c.form_fill),
            ("form_fill_highlight", c.form_fill_highlight),
        ] {
            let eff_bg = src_over(fill, c.paper_bg);
            let cr = contrast_ratio(c.form_text_ink, eff_bg);
            assert!(
                cr >= 4.5,
                "{theme:?}: form_text_ink on {name} contrast {cr:.2}:1 < 4.5:1"
            );
        }
        for alpha in [145u8, 205u8] {
            for (name, fg, fill_base) in [
                ("design_text", c.canvas_accent, c.form_design_text_bg),
                (
                    "design_checkbox",
                    c.form_design_checkbox,
                    c.form_design_checkbox_bg,
                ),
                ("design_radio", c.form_design_radio, c.form_design_radio_bg),
                (
                    "design_choice",
                    c.form_design_choice,
                    c.form_design_choice_bg,
                ),
                ("design_sig", c.form_sig_unsigned_fg, c.form_sig_unsigned_bg),
            ] {
                let eff_bg = src_over(with_alpha(fill_base, alpha), c.paper_bg);
                let cr = contrast_ratio(fg, eff_bg);
                assert!(
                    cr >= 4.5,
                    "{theme:?}: {name} (a={alpha}) label contrast {cr:.2}:1 < 4.5:1"
                );
            }
        }
        for (name, stroke) in [
            ("form_border", c.form_border),
            ("form_required_border", c.form_required_border),
            ("annot_hover_stroke", c.annot_hover_stroke),
            ("sticky_note_card_border", c.sticky_note_card_border),
            ("form_design_checkbox", c.form_design_checkbox),
            ("form_design_radio", c.form_design_radio),
            ("form_design_choice", c.form_design_choice),
            ("form_design_snap_guide", c.form_design_snap_guide),
        ] {
            let cr = contrast_ratio(stroke, c.paper_bg);
            assert!(
                cr >= 3.0,
                "{theme:?}: {name} on paper_bg contrast {cr:.2}:1 < 3.0:1 (WCAG 1.4.11)"
            );
        }
    }
}
