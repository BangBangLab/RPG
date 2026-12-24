//! Offscreen `egui::Context` UI harness tests covering navigation, zooming,
//! full-document search, all workspace modes, themes, and visual-review scenarios.

#![allow(clippy::too_many_lines)]
mod fixtures;
mod phase1_2_behavior;
mod phase1_p0;
mod phase2_reading;
mod phase3_wysiwyg;
mod phase4_2_organizer_studios;
mod phase4_annots_forms;
mod screenshot;
mod visual_authoring;
mod visual_phase1_2;
mod visual_phase2;
mod visual_phase3;
mod visual_reader;
mod visual_studios;

use crate::app::RpgApp;
use crate::commands::{Cmd, WorkspaceMode};
use eframe::egui::{self, Pos2, RawInput, Rect, Vec2};
use fixtures::build_styled_multipage_pdf;
use rpg_model::{PageIndex, ResourceLimits};
use rpg_pdf::PdfDocument;
use std::sync::Arc;
use std::time::Duration;

fn step_frame(ctx: &egui::Context, app: &mut RpgApp, t: f64) {
    let input = RawInput {
        time: Some(t),
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1360.0, 860.0))),
        max_texture_side: Some(4096),
        ..Default::default()
    };
    let mut out = ctx.run_ui(input, |ui| app.frame(ui));
    out.textures_delta.clear();
}

#[test]
fn offscreen_reader_navigation_zoom_search_and_theme_pipeline() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let limits = ResourceLimits::default();
    let doc =
        Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(12), "", &limits).unwrap());
    app.push_document("Harness.pdf".into(), None, doc);

    for frame in 0..8 {
        step_frame(&ctx, &mut app, frame as f64 * 0.05);
        std::thread::sleep(Duration::from_millis(15));
    }
    assert_eq!(app.active_page(), Some(PageIndex(0)));

    let z0 = app.active_zoom().unwrap();
    app.apply(Cmd::ZoomIn);
    step_frame(&ctx, &mut app, 0.5);
    assert!(app.active_zoom().unwrap() > z0);

    app.set_search_query_and_run("FINAL-NEEDLE-TOKEN");
    step_frame(&ctx, &mut app, 0.6);
    assert_eq!(app.active_search_hits(), 1);
    assert_eq!(app.active_page(), Some(PageIndex(11)));

    for cmd in [
        Cmd::SetWorkspaceMode(WorkspaceMode::Annotate),
        Cmd::SetWorkspaceMode(WorkspaceMode::Organize),
        Cmd::RotatePage(0, 90),
        Cmd::InsertBlankPage(1),
        Cmd::Undo,
        Cmd::Redo,
        Cmd::SetWorkspaceMode(WorkspaceMode::Forms),
        Cmd::SetWorkspaceMode(WorkspaceMode::Read),
        Cmd::ToggleFacingMode,
        Cmd::CycleRenderTheme,
        Cmd::ToggleUiTheme,
        Cmd::ToggleLocale,
        Cmd::TogglePalette,
        Cmd::TogglePalette,
        Cmd::PrevPage,
        Cmd::FitPage,
    ] {
        app.apply(cmd);
        step_frame(&ctx, &mut app, 0.9);
    }
    // In ContinuousFacing mode, page 11 sits on spread [10, 11]; PrevPage steps cleanly to spread [8, 9].
    assert_eq!(app.active_page(), Some(PageIndex(8)));
}
