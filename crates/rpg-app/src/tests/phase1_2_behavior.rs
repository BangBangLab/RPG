//! Phase 1.2 deterministic behavioral & regression tests covering:
//! - Shell geometry & narrow-window auto-collapse
//! - Welcome-screen disabled authoring guards & dead recent-file pruning
//! - Popup menu backdrop dismissal & Esc dismissal
//! - Unified modal z-order (`UnsavedClose` above `Settings` / `CommandPalette`)
//! - Find bar `Esc` isolation behind open modals
//! - Focus Mode `Esc` recovery
//! - Idle repaint convergence (`repaint_delay == Duration::MAX`)

use super::fixtures::build_styled_multipage_pdf;
use crate::app::RpgApp;
use crate::chrome::shell::{
    CONTEXT_BAR_HEIGHT, HEADER_HEIGHT, SIDEBAR_MIN_WINDOW_WIDTH, STATUS_HEIGHT, compute_shell_rects,
};
use crate::commands::{Cmd, MenuKind, OpenMenu, PrefCmd, WorkspaceMode};
use eframe::egui::{self, Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2};
use rpg_model::ResourceLimits;
use rpg_pdf::PdfDocument;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

fn step_with_events(
    ctx: &egui::Context,
    app: &mut RpgApp,
    t: f64,
    size: Vec2,
    events: Vec<Event>,
) -> egui::FullOutput {
    let input = RawInput {
        time: Some(t),
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
        max_texture_side: Some(4096),
        events,
        ..Default::default()
    };
    let mut out = ctx.run_ui(input, |ui| app.frame(ui));
    out.textures_delta.clear();
    out
}

fn key_press(key: Key) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

#[test]
fn shell_rects_handle_narrow_collapse_context_bar_and_focus_mode() {
    let wide = Rect::from_min_size(Pos2::ZERO, Vec2::new(1360.0, 860.0));
    let r_read = compute_shell_rects(wide, true, 248.0, false, false);
    assert!(r_read.sidebar.is_some());
    assert!(r_read.context_bar.is_none());
    assert_eq!(r_read.header.unwrap().height(), HEADER_HEIGHT);
    assert_eq!(r_read.status.unwrap().height(), STATUS_HEIGHT);
    assert_eq!(
        r_read.workspace.height(),
        860.0 - HEADER_HEIGHT - STATUS_HEIGHT
    );

    let r_edit = compute_shell_rects(wide, true, 248.0, false, true);
    assert_eq!(r_edit.context_bar.unwrap().height(), CONTEXT_BAR_HEIGHT);
    assert_eq!(
        r_edit.workspace.height(),
        860.0 - HEADER_HEIGHT - CONTEXT_BAR_HEIGHT - STATUS_HEIGHT
    );

    // Narrow window (< SIDEBAR_MIN_WINDOW_WIDTH) auto-collapses sidebar.
    let narrow = Rect::from_min_size(
        Pos2::ZERO,
        Vec2::new(SIDEBAR_MIN_WINDOW_WIDTH - 40.0, 720.0),
    );
    let r_narrow = compute_shell_rects(narrow, true, 248.0, false, false);
    assert!(r_narrow.sidebar.is_none());
    assert_eq!(r_narrow.workspace.width(), narrow.width());

    // Focus mode hides all chrome and gives 100% area to workspace.
    let r_focus = compute_shell_rects(wide, true, 248.0, true, true);
    assert!(r_focus.sidebar.is_none());
    assert!(r_focus.header.is_none());
    assert!(r_focus.context_bar.is_none());
    assert!(r_focus.status.is_none());
    assert_eq!(r_focus.workspace, wide);
}

#[test]
fn welcome_guards_authoring_modes_focus_and_prunes_missing_recent_files() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    app.push_recent_for_test(PathBuf::from("/nonexistent/rpg_missing_doc.pdf"));
    assert_eq!(app.recent_count(), 1);

    // Authoring modes & focus mode are blocked when no document is open.
    for blocked in [
        WorkspaceMode::Edit,
        WorkspaceMode::Annotate,
        WorkspaceMode::Organize,
        WorkspaceMode::Forms,
    ] {
        app.apply(Cmd::SetWorkspaceMode(blocked));
        assert_eq!(app.workspace_mode(), WorkspaceMode::Read);
    }
    app.apply(Cmd::Pref(PrefCmd::ToggleFocusMode));
    assert!(!app.is_focus_mode());

    // Toolbox studios remain accessible from Welcome.
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Convert));
    assert_eq!(app.workspace_mode(), WorkspaceMode::Convert);
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Read));
    assert_eq!(app.workspace_mode(), WorkspaceMode::Read);

    // Clicking a deleted recent file prunes it cleanly.
    app.apply(Cmd::OpenRecent(PathBuf::from(
        "/nonexistent/rpg_missing_doc.pdf",
    )));
    assert_eq!(app.recent_count(), 0);

    // Sidebar toggle works cleanly.
    assert!(app.is_sidebar_open());
    app.apply(Cmd::ToggleSidebar);
    assert!(!app.is_sidebar_open());
}

#[test]
fn popup_menu_dismisses_on_esc_and_backdrop_without_bleeding_clicks() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let limits = ResourceLimits::default();
    let doc =
        Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(2), "", &limits).unwrap());
    app.push_document("MenuTest.pdf".into(), None, doc);

    let size = Vec2::new(1360.0, 860.0);
    app.apply(Cmd::OpenMenu(OpenMenu {
        kind: MenuKind::Toolbox,
        anchor: Pos2::new(1300.0, 54.0),
        align_right: true,
    }));
    step_with_events(&ctx, &mut app, 0.1, size, vec![]);
    assert_eq!(app.open_menu_kind(), Some(MenuKind::Toolbox));

    // Esc closes the menu without affecting document mode.
    step_with_events(&ctx, &mut app, 0.2, size, vec![key_press(Key::Escape)]);
    assert_eq!(app.open_menu_kind(), None);
    assert_eq!(app.workspace_mode(), WorkspaceMode::Read);

    // Open menu again, then click outside over the sidebar toggle area:
    // backdrop must dismiss menu AND prevent sidebar toggle underneath from firing.
    app.apply(Cmd::OpenMenu(OpenMenu {
        kind: MenuKind::Toolbox,
        anchor: Pos2::new(1300.0, 54.0),
        align_right: true,
    }));
    step_with_events(&ctx, &mut app, 0.3, size, vec![]);
    assert_eq!(app.open_menu_kind(), Some(MenuKind::Toolbox));
    assert!(app.is_sidebar_open());

    let outside_pos = Pos2::new(220.0, 26.0);
    step_with_events(
        &ctx,
        &mut app,
        0.4,
        size,
        vec![
            Event::PointerMoved(outside_pos),
            Event::PointerButton {
                pos: outside_pos,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
    );
    step_with_events(
        &ctx,
        &mut app,
        0.45,
        size,
        vec![Event::PointerButton {
            pos: outside_pos,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
    );
    assert_eq!(
        app.open_menu_kind(),
        None,
        "outside backdrop click must close menu"
    );
    assert!(
        app.is_sidebar_open(),
        "backdrop click must NOT bleed through to sidebar toggle button underneath"
    );
}

#[test]
fn unified_modal_z_order_esc_isolation_and_focus_mode_esc_exit() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let limits = ResourceLimits::default();
    let doc =
        Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(2), "", &limits).unwrap());
    app.push_document("ModalOrder.pdf".into(), None, doc);
    app.apply(Cmd::RotatePage(0, 90)); // make document dirty
    let size = Vec2::new(1360.0, 860.0);

    // 1. Find Bar focused + Settings opened -> Esc must close Settings ONLY, keeping Find Bar open.
    app.apply(Cmd::ToggleFind);
    step_with_events(&ctx, &mut app, 0.1, size, vec![]);
    assert!(app.active_find_visible());

    app.apply(Cmd::Pref(PrefCmd::ToggleSettings));
    step_with_events(&ctx, &mut app, 0.2, size, vec![]);
    assert!(app.show_settings_open());

    step_with_events(&ctx, &mut app, 0.3, size, vec![key_press(Key::Escape)]);
    assert!(
        !app.show_settings_open(),
        "Esc must close topmost Settings modal"
    );
    assert!(
        app.active_find_visible(),
        "Find Bar behind Settings must NOT steal Esc"
    );

    // Next Esc (no modals open) closes Find Bar.
    step_with_events(&ctx, &mut app, 0.4, size, vec![key_press(Key::Escape)]);
    assert!(!app.active_find_visible());

    // 2. Settings + CommandPalette open, then OS window Close on dirty doc ->
    // UnsavedClose must be topmost; Enter must NOT fire palette command;
    // single Esc dismisses UnsavedClose while keeping Settings open.
    app.apply(Cmd::TogglePalette);
    app.apply(Cmd::Pref(PrefCmd::ToggleSettings));
    step_with_events(&ctx, &mut app, 0.5, size, vec![]);
    assert!(app.palette_open());
    assert!(app.show_settings_open());

    let mut close_input = RawInput {
        time: Some(0.6),
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
        max_texture_side: Some(4096),
        events: vec![key_press(Key::Enter)],
        ..Default::default()
    };
    close_input
        .viewports
        .entry(egui::ViewportId::ROOT)
        .or_default()
        .events
        .push(egui::ViewportEvent::Close);
    let mut out = ctx.run_ui(close_input, |ui| app.frame(ui));
    out.textures_delta.clear();
    assert!(
        app.has_pending_close(),
        "OS close on dirty tab opens UnsavedClose"
    );
    assert!(
        app.palette_open(),
        "CommandPalette must NOT execute or close on Enter behind UnsavedClose"
    );

    // Single Esc dismisses ONLY UnsavedClose; Settings & Palette stay open underneath.
    step_with_events(&ctx, &mut app, 0.7, size, vec![key_press(Key::Escape)]);
    assert!(!app.has_pending_close());
    assert!(app.show_settings_open());
    // Next Esc dismisses Settings; next dismisses Palette.
    step_with_events(&ctx, &mut app, 0.8, size, vec![key_press(Key::Escape)]);
    assert!(!app.show_settings_open());
    assert!(app.palette_open());
    step_with_events(&ctx, &mut app, 0.9, size, vec![key_press(Key::Escape)]);
    assert!(!app.palette_open());

    // 3. Focus Mode exits cleanly on Esc.
    app.apply(Cmd::Pref(PrefCmd::ToggleFocusMode));
    step_with_events(&ctx, &mut app, 1.0, size, vec![]);
    assert!(app.is_focus_mode());
    step_with_events(&ctx, &mut app, 1.1, size, vec![key_press(Key::Escape)]);
    assert!(!app.is_focus_mode(), "Esc must exit Focus Mode");
}

#[test]
fn idle_repaint_converges_prefs_debounce_wakes_and_narrow_770px_header_keeps_mode_switcher() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let size = Vec2::new(1360.0, 860.0);

    // 1. Welcome idle frame settles to Duration::MAX (zero idle repaint storm).
    step_with_events(&ctx, &mut app, 0.1, size, vec![]);
    step_with_events(&ctx, &mut app, 0.4, size, vec![]);
    let out = step_with_events(&ctx, &mut app, 0.8, size, vec![]);
    let delay = out
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .map_or(Duration::ZERO, |v| v.repaint_delay);
    assert_eq!(
        delay,
        Duration::MAX,
        "idle welcome frame must not request continuous repaints (got {delay:?})"
    );

    // 2. Preference mutation during a frame schedules the 800ms debounce wakeup on that same frame.
    let dir = tempfile::tempdir().unwrap();
    app.attach_temp_prefs_for_test(dir.path().join("prefs.json"));
    app.apply(Cmd::ToggleUiTheme);
    let out_dirty = step_with_events(&ctx, &mut app, 1.0, size, vec![]);
    let dirty_delay = out_dirty
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .map_or(Duration::MAX, |v| v.repaint_delay);
    assert!(
        dirty_delay <= Duration::from_millis(850),
        "dirty preference must schedule debounce repaint wakeup <= 850ms (got {dirty_delay:?})"
    );

    // 3. Narrow 770x720 window (collapsed sidebar + compact header) keeps 5-mode switcher clickable.
    let limits = ResourceLimits::default();
    let doc =
        Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(2), "", &limits).unwrap());
    app.push_document("Narrow770.pdf".into(), None, doc);
    let narrow = Vec2::new(770.0, 720.0);
    step_with_events(&ctx, &mut app, 1.2, narrow, vec![]);
    // Mode switcher is centered around x=385, y=26; 2nd segment (Edit) sits around x=340, y=26.
    let edit_seg = Pos2::new(340.0, 26.0);
    step_with_events(
        &ctx,
        &mut app,
        1.3,
        narrow,
        vec![
            Event::PointerMoved(edit_seg),
            Event::PointerButton {
                pos: edit_seg,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
    );
    step_with_events(
        &ctx,
        &mut app,
        1.35,
        narrow,
        vec![Event::PointerButton {
            pos: edit_seg,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
    );
    assert_eq!(
        app.workspace_mode(),
        WorkspaceMode::Edit,
        "5-mode switcher must stay visible and clickable at 770px width"
    );
}
