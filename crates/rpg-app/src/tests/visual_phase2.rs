//! Phase 2 visual screenshot verification suite (`RPG_SCREENSHOT_DIR`).

use super::fixtures::build_styled_multipage_pdf;
use super::screenshot::{SoftwareCanvas, capture_scenario};
use crate::app::RpgApp;
use crate::canvas::layout::ViewMode;
use crate::commands::{Cmd, ContextMenuTarget, MenuKind, NavCmd, OpenMenu};
use crate::i18n::Locale;
use crate::theme::{AccentTheme, UiTheme};
use eframe::egui::{self, Pos2};
use rpg_model::{PageIndex, ResourceLimits};
use rpg_pdf::PdfDocument;
use std::path::PathBuf;
use std::sync::Arc;

const SIZE: [usize; 2] = [1360, 860];

#[test]
fn visual_phase2_reading_experience_screenshots() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    app.set_locale(Locale::ZhCn);
    app.set_ui_theme(UiTheme::Light);
    app.set_accent_theme(AccentTheme::Crimson);

    let limits = ResourceLimits::default();
    let doc =
        Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(8), "", &limits).unwrap());
    app.push_document(
        "现代排版与核心阅读体验.pdf".into(),
        Some(PathBuf::from("/docs/现代排版与核心阅读体验.pdf")),
        doc,
    );
    let mut canvas = SoftwareCanvas::default();

    // 1. Zoomed 200% showing both vertical & horizontal floating overlay scrollbars.
    app.apply(Cmd::SetZoom(2.0));
    capture_scenario(
        &ctx,
        &mut app,
        &mut canvas,
        SIZE,
        "p2_01_floating_scrollbars_zoomed",
    );

    // 2. Non-destructive 90-deg view rotation + active search hit highlight.
    app.apply(Cmd::FitPage);
    app.apply(Cmd::Nav(NavCmd::RotateView(90)));
    app.set_search_query_and_run("FINAL-NEEDLE-TOKEN");
    capture_scenario(&ctx, &mut app, &mut canvas, SIZE, "p2_02_view_rotated_90");

    // 3. Book Cover Facing Spread (unrotated, page 2-3 spread).
    app.apply(Cmd::Nav(NavCmd::RotateView(-90)));
    app.apply(Cmd::Nav(NavCmd::SetViewMode(
        ViewMode::ContinuousFacingCover,
    )));
    app.apply(Cmd::GoToPage(PageIndex(1), None));
    if let Some(tab) = app.active_tab_mut() {
        tab.search.visible = false;
        tab.search.hits.clear();
    }
    capture_scenario(
        &ctx,
        &mut app,
        &mut canvas,
        SIZE,
        "p2_03_facing_cover_spread",
    );

    // 4. Right-click Canvas Context Menu (self-drawn rounded popup).
    app.apply(Cmd::Nav(NavCmd::SetViewMode(ViewMode::ContinuousSingle)));
    app.apply(Cmd::FitWidth);
    app.apply(Cmd::GoToPage(PageIndex(0), None));
    app.open_menu_for_test(OpenMenu {
        kind: MenuKind::Context(ContextMenuTarget::CanvasBlank),
        anchor: Pos2::new(620.0, 260.0),
        align_right: false,
    });
    capture_scenario(
        &ctx,
        &mut app,
        &mut canvas,
        SIZE,
        "p2_04_context_menu_canvas",
    );
    app.apply(Cmd::EscapeContext);

    // 5. External Disk-Change Warning Banner + Find Bar.
    if let Some(tab) = app.active_tab_mut() {
        tab.external_changed = true;
        tab.external_change_dismissed = false;
        tab.search.visible = true;
        tab.search.query = "Section".into();
        tab.run_search();
    }
    capture_scenario(
        &ctx,
        &mut app,
        &mut canvas,
        SIZE,
        "p2_05_external_change_banner",
    );

    // 6. Upgraded Fuzzy Command Palette (Dark Theme with dimmed backdrop scrim).
    if let Some(tab) = app.active_tab_mut() {
        tab.external_changed = false;
        tab.search.visible = false;
    }
    app.set_ui_theme(UiTheme::Dark);
    app.apply(Cmd::TogglePalette);
    capture_scenario(
        &ctx,
        &mut app,
        &mut canvas,
        SIZE,
        "p2_06_fuzzy_command_palette",
    );

    // 7. Dark UI + White PDF zoomed 200% + Dark External Banner & Find Bar (cross-theme verification).
    app.apply(Cmd::TogglePalette);
    app.apply(Cmd::SetZoom(2.0));
    if let Some(tab) = app.active_tab_mut() {
        tab.external_changed = true;
        tab.external_change_dismissed = false;
        tab.search.visible = true;
        tab.search.query = "Section".into();
        tab.run_search();
    }
    capture_scenario(
        &ctx,
        &mut app,
        &mut canvas,
        SIZE,
        "p2_07_dark_banner_and_scrollbars",
    );
}
