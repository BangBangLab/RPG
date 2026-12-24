//! Phase 1.2 Minimalist Acrobat Crimson UI Shell behavioral & visual verification suite.

use super::fixtures::build_styled_multipage_pdf;
use super::screenshot::{SoftwareCanvas, capture_scenario};
use super::step_frame;
use crate::app::RpgApp;
use crate::commands::{Cmd, MenuKind, OpenMenu, PrefCmd, SidebarTab, WorkspaceMode};
use crate::i18n::Locale;
use crate::theme::{AccentTheme, UiTheme};
use eframe::egui::{self, Pos2};
use rpg_model::ResourceLimits;
use rpg_pdf::PdfDocument;
use std::path::PathBuf;
use std::sync::Arc;

const SIZE: [usize; 2] = [1360, 860];

#[test]
fn phase1_2_shell_navigation_menus_settings_and_focus_mode() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    app.set_locale(Locale::ZhCn);
    app.push_recent_for_test(PathBuf::from("/docs/季度产品规划.pdf"));
    app.push_recent_for_test(PathBuf::from("/docs/城市里的自然观察.pdf"));

    // Welcome state renders cleanly without panic.
    step_frame(&ctx, &mut app, 0.1);
    assert_eq!(app.tab_count(), 0);

    // Push two documents and switch via left sidebar `Cmd::SwitchTab`.
    let limits = ResourceLimits::default();
    let doc_a =
        Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(3), "", &limits).unwrap());
    let doc_b =
        Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(2), "", &limits).unwrap());
    app.push_document("研究笔记.pdf".into(), None, doc_a);
    app.push_document("架构白皮书.pdf".into(), None, doc_b);
    assert_eq!(app.active_tab_title(), Some("架构白皮书.pdf"));

    app.apply(Cmd::SwitchTab(0));
    step_frame(&ctx, &mut app, 0.2);
    assert_eq!(app.active_tab_title(), Some("研究笔记.pdf"));

    // Zoom preset, accent switch, Settings modal, Help modal, Focus mode all round-trip cleanly.
    app.apply(Cmd::SetZoom(1.5));
    step_frame(&ctx, &mut app, 0.3);
    assert!((app.active_zoom().unwrap() - 1.5).abs() < 0.01);

    app.apply(Cmd::Pref(PrefCmd::SetAccentTheme(AccentTheme::ClassicBlue)));
    app.apply(Cmd::Pref(PrefCmd::SetAccentTheme(AccentTheme::Crimson)));
    app.apply(Cmd::Pref(PrefCmd::ToggleSettings));
    assert!(app.show_settings_open());
    step_frame(&ctx, &mut app, 0.4);
    app.apply(Cmd::Pref(PrefCmd::ToggleSettings));
    assert!(!app.show_settings_open());
    app.apply(Cmd::Pref(PrefCmd::ToggleHelp));
    assert!(app.show_help_open());
    step_frame(&ctx, &mut app, 0.5);
    app.apply(Cmd::Pref(PrefCmd::ToggleHelp));
    assert!(!app.show_help_open());
    app.apply(Cmd::Pref(PrefCmd::ToggleFocusMode));
    assert!(app.is_focus_mode());
    step_frame(&ctx, &mut app, 0.6);
    app.apply(Cmd::Pref(PrefCmd::ToggleFocusMode));
    assert!(!app.is_focus_mode());
    step_frame(&ctx, &mut app, 0.7);
}

#[test]
fn capture_phase1_2_minimalist_crimson_visual_scenarios() {
    let limits = ResourceLimits::default();

    // 1. Welcome Light & Dark (centered card + left sidebar + recent files).
    for (name, theme) in [
        ("21_phase1_2_welcome_light", UiTheme::Light),
        ("22_phase1_2_welcome_dark", UiTheme::Dark),
    ] {
        let ctx = egui::Context::default();
        let mut app = RpgApp::new_headless(ctx.clone());
        app.set_locale(Locale::ZhCn);
        app.set_ui_theme(theme);
        app.push_recent_for_test(PathBuf::from("/docs/研究笔记.pdf"));
        app.push_recent_for_test(PathBuf::from("/docs/城市里的自然观察.pdf"));
        app.push_recent_for_test(PathBuf::from("/docs/2026_财务年报.pdf"));
        let mut canvas = SoftwareCanvas::default();
        capture_scenario(&ctx, &mut app, &mut canvas, SIZE, name);
    }

    // 2. Acrobat Crimson Reader Light & Dark with multi-document left sidebar + dirty dot.
    for (name, theme) in [
        ("23_phase1_2_reader_crimson_light", UiTheme::Light),
        ("24_phase1_2_reader_crimson_dark", UiTheme::Dark),
    ] {
        let ctx = egui::Context::default();
        let mut app = RpgApp::new_headless(ctx.clone());
        app.set_locale(Locale::ZhCn);
        app.set_ui_theme(theme);
        app.set_accent_theme(AccentTheme::Crimson);
        let d1 =
            Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(4), "", &limits).unwrap());
        let d2 =
            Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(2), "", &limits).unwrap());
        let d3 =
            Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(2), "", &limits).unwrap());
        app.push_document("研究笔记.pdf".into(), None, d1);
        app.push_document("城市里的自然观察.pdf".into(), None, d2);
        app.push_document("产品方案_总装版.pdf".into(), None, d3);
        app.apply(Cmd::SwitchTab(0));
        app.apply(Cmd::RotatePage(0, 90)); // shows crimson dirty indicator in sidebar & header
        let mut canvas = SoftwareCanvas::default();
        capture_scenario(&ctx, &mut app, &mut canvas, SIZE, name);
    }

    // 3. Left sidebar Outline + anchored Toolbox ▾ dropdown menu open.
    {
        let ctx = egui::Context::default();
        let mut app = RpgApp::new_headless(ctx.clone());
        app.set_locale(Locale::ZhCn);
        let doc =
            Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(3), "", &limits).unwrap());
        app.push_document("技术架构规范.pdf".into(), None, doc);
        app.apply(Cmd::SetSidebarTab(SidebarTab::Outline));
        app.apply(Cmd::OpenMenu(OpenMenu {
            kind: MenuKind::Toolbox,
            anchor: Pos2::new(1308.0, 54.0),
            align_right: true,
        }));
        let mut canvas = SoftwareCanvas::default();
        capture_scenario(
            &ctx,
            &mut app,
            &mut canvas,
            SIZE,
            "25_phase1_2_outline_and_toolbox_menu",
        );
    }

    // 4. Unified dimmed-backdrop Preferences Settings Modal (Light & Dark).
    for (name, theme) in [
        ("26_phase1_2_settings_modal_light", UiTheme::Light),
        ("27_phase1_2_settings_modal_dark", UiTheme::Dark),
    ] {
        let ctx = egui::Context::default();
        let mut app = RpgApp::new_headless(ctx.clone());
        app.set_locale(Locale::ZhCn);
        app.set_ui_theme(theme);
        let doc =
            Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(2), "", &limits).unwrap());
        app.push_document("研究笔记.pdf".into(), None, doc);
        app.apply(Cmd::Pref(PrefCmd::ToggleSettings));
        let mut canvas = SoftwareCanvas::default();
        capture_scenario(&ctx, &mut app, &mut canvas, SIZE, name);
    }

    // 5. Edit mode showing 40px contextual bar + right inspector + always-visible 32px bottom bar.
    {
        let ctx = egui::Context::default();
        let mut app = RpgApp::new_headless(ctx.clone());
        app.set_locale(Locale::ZhCn);
        let doc =
            Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(2), "", &limits).unwrap());
        app.push_document("研究笔记.pdf".into(), None, doc);
        app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Edit));
        let mut canvas = SoftwareCanvas::default();
        capture_scenario(
            &ctx,
            &mut app,
            &mut canvas,
            SIZE,
            "28_phase1_2_edit_mode_context_bar",
        );
    }
}
