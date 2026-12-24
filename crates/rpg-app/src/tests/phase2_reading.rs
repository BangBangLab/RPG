//! Phase 2 deterministic behavioral & regression tests covering:
//! - Unified `view_rotation` coordinate roundtrips & all 4 `ViewMode` layouts
//! - Viewport anchor stability across sidebar/context-bar/window resizes
//! - Pointer-anchored zoom keeping document point under cursor stationary
//! - Two-phase floating scrollbar interaction without canvas selection bleed
//! - Navigation history (`Alt+Left` / `Alt+Right`), `Ctrl+A` select-all, URI allowlist
//! - 150ms debounced async search convergence
//! - All 9 right-click context menu targets rendering & dismissing cleanly
//! - Post-save `saved_rev` reload safety & external disk-change conflict banner
//! - Fuzzy Command Palette ranking & CJK IME `Enter` composition guard

use super::fixtures::build_styled_multipage_pdf;
use crate::app::RpgApp;
use crate::app::jobs::{JobOutcome, ReloadedDocOutcome};
use crate::canvas::layout::{ViewMode, VirtualLayout, page_pt_to_screen_rot, screen_to_page_rot};
use crate::canvas::selection_ops::is_safe_external_uri;
use crate::chrome::palette::fuzzy_score;
use crate::commands::{Cmd, ContextMenuTarget, MenuKind, NavCmd, OpenMenu, WorkspaceMode};
use crate::tab::SelectedEditObject;
use eframe::egui::{
    self, Event, ImeEvent, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2,
};
use rpg_edit::AddAnnotationCmd;
use rpg_model::{
    AnnotColor, AnnotId, Annotation, AnnotationKind, ContentEditId, LinkTarget, PageIndex,
    PageMetrics, PagePoint, PageRect, PdfRect, ResourceLimits, Rotation,
};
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

#[test]
fn rotation_screen_transforms_are_exact_inverses() {
    let pw = 595.0;
    let ph = 842.0;
    let pt = PagePoint::new(123.5, 456.25);
    for rot in [
        Rotation::Deg0,
        Rotation::Deg90,
        Rotation::Deg180,
        Rotation::Deg270,
    ] {
        let (rw, rh) = match rot {
            Rotation::Deg0 | Rotation::Deg180 => (pw, ph),
            Rotation::Deg90 | Rotation::Deg270 => (ph, pw),
        };
        let screen = Rect::from_min_size(Pos2::new(40.0, 60.0), Vec2::new(rw * 1.5, rh * 1.5));
        let s = page_pt_to_screen_rot(pt, pw, ph, screen, 1.5, rot);
        let back = screen_to_page_rot(s, pw, ph, screen, 1.5, rot);
        assert!(
            (back.x - pt.x).abs() < 1e-3 && (back.y - pt.y).abs() < 1e-3,
            "roundtrip failed for {rot:?}: {back:?} != {pt:?}"
        );
    }
}

#[test]
fn facing_and_cover_step_page_advance_cleanly_without_sticking() {
    let mut lay = VirtualLayout::new();
    let metrics: Vec<PageMetrics> = (0..6)
        .map(|i| PageMetrics {
            index: PageIndex(i),
            media_box: PdfRect::new(0.0, 0.0, 600.0, 800.0),
            crop_box: PdfRect::new(0.0, 0.0, 600.0, 800.0),
            rotation: Rotation::Deg0,
            width_pt: 600.0,
            height_pt: 800.0,
        })
        .collect();

    lay.view_mode = ViewMode::ContinuousFacing;
    lay.ensure_layout(&metrics, Vec2::new(1200.0, 800.0));
    assert_eq!(lay.step_page(PageIndex(0), 1, 6), PageIndex(2));
    assert_eq!(lay.step_page(PageIndex(2), 1, 6), PageIndex(4));
    assert_eq!(lay.step_page(PageIndex(4), -1, 6), PageIndex(2));

    lay.view_mode = ViewMode::ContinuousFacingCover;
    lay.invalidate();
    lay.ensure_layout(&metrics, Vec2::new(1200.0, 800.0));
    assert_eq!(lay.step_page(PageIndex(0), 1, 6), PageIndex(1));
    assert_eq!(lay.step_page(PageIndex(1), 1, 6), PageIndex(3));
    assert_eq!(lay.step_page(PageIndex(3), 1, 6), PageIndex(5));
    assert_eq!(lay.step_page(PageIndex(1), -1, 6), PageIndex(0));

    lay.view_mode = ViewMode::SinglePage;
    lay.invalidate();
    lay.ensure_layout(&metrics, Vec2::new(1200.0, 800.0));
    let vis = lay.visible_pages(0.0, 800.0, PageIndex(3));
    assert_eq!(vis.len(), 1);
    assert_eq!(vis[0].page, PageIndex(3));
}

#[test]
fn viewport_anchor_and_pointer_zoom_stay_stable() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let limits = ResourceLimits::default();
    let doc =
        Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(10), "", &limits).unwrap());
    app.push_document("Anchor.pdf".into(), None, doc);

    let big = Vec2::new(1360.0, 860.0);
    step_with_events(&ctx, &mut app, 0.1, big, vec![]);
    app.apply(Cmd::GoToPage(PageIndex(5), Some(200.0)));
    step_with_events(&ctx, &mut app, 0.2, big, vec![]);
    assert_eq!(app.active_page(), Some(PageIndex(5)));

    // Toggling sidebar, opening context bar, and resizing window must keep reading page 5.
    app.apply(Cmd::ToggleSidebar);
    step_with_events(&ctx, &mut app, 0.3, Vec2::new(1020.0, 740.0), vec![]);
    assert_eq!(app.active_page(), Some(PageIndex(5)));

    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Annotate));
    step_with_events(&ctx, &mut app, 0.4, Vec2::new(980.0, 700.0), vec![]);
    assert_eq!(app.active_page(), Some(PageIndex(5)));

    // Pointer-anchored zoom keeps the document point under anchor stationary within < 2px.
    let area = Rect::from_min_size(Pos2::ZERO, Vec2::new(960.0, 620.0));
    let anchor = Pos2::new(620.0, 340.0);
    let tab = app.active_tab_mut().unwrap();
    tab.set_zoom(1.0);
    let r_before = tab.layout.page_rect(PageIndex(5)).unwrap();
    let rel_x_before = (tab.scroll.x + anchor.x - r_before.min.x) / r_before.width();
    let rel_y_before = (tab.scroll.y + anchor.y - r_before.min.y) / r_before.height();

    tab.zoom_at_screen_pos(2.2, area, anchor);
    let r_after = tab.layout.page_rect(PageIndex(5)).unwrap();
    let screen_x_after = r_after.min.x + rel_x_before * r_after.width() - tab.scroll.x;
    let screen_y_after = r_after.min.y + rel_y_before * r_after.height() - tab.scroll.y;
    assert!(
        (screen_x_after - anchor.x).abs() < 2.0 && (screen_y_after - anchor.y).abs() < 2.0,
        "anchored zoom drifted: ({screen_x_after}, {screen_y_after}) vs {anchor:?}"
    );
}

#[test]
fn floating_scrollbar_click_scrolls_without_bleeding_selection() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let limits = ResourceLimits::default();
    let doc =
        Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(12), "", &limits).unwrap());
    app.push_document("Scroll.pdf".into(), None, doc);

    let size = Vec2::new(1360.0, 860.0);
    step_with_events(&ctx, &mut app, 0.1, size, vec![]);
    let initial_y = app.tab_at(0).unwrap().scroll.y;

    // Click near the middle of the vertical overlay scrollbar track at the right edge of canvas.
    let sb_pos = Pos2::new(size.x - 8.0, 520.0);
    step_with_events(
        &ctx,
        &mut app,
        0.2,
        size,
        vec![
            Event::PointerMoved(sb_pos),
            Event::PointerButton {
                pos: sb_pos,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
    );
    step_with_events(
        &ctx,
        &mut app,
        0.25,
        size,
        vec![Event::PointerButton {
            pos: sb_pos,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
    );

    let after_y = app.tab_at(0).unwrap().scroll.y;
    assert!(
        after_y > initial_y + 100.0,
        "clicking floating scrollbar track must jump scroll.y ({initial_y} -> {after_y})"
    );
    assert!(
        app.active_selection_text().is_none(),
        "scrollbar click must not bleed through into canvas text selection"
    );
}

#[test]
fn nav_history_rotation_select_all_and_uri_allowlist() {
    assert!(is_safe_external_uri("https://example.com/doc"));
    assert!(is_safe_external_uri("http://example.com"));
    assert!(is_safe_external_uri("mailto:hello@example.com"));
    assert!(!is_safe_external_uri("javascript:alert(1)"));
    assert!(!is_safe_external_uri("file:///etc/passwd"));
    assert!(!is_safe_external_uri("cmd://calc"));
    assert!(!is_safe_external_uri("vbscript:msgbox(1)"));
    assert!(!is_safe_external_uri("data:text/html,<script>"));
    assert!(!is_safe_external_uri("https://"));
    assert!(!is_safe_external_uri("http:///foo"));
    assert!(!is_safe_external_uri("mailto:"));
    assert!(!is_safe_external_uri("https://example.com/a\nb"));
    assert!(!is_safe_external_uri("https://example.com/a b"));
    assert!(!is_safe_external_uri("https://example.com/\0"));

    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let limits = ResourceLimits::default();
    let doc =
        Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(8), "", &limits).unwrap());
    app.push_document("Nav.pdf".into(), None, doc);
    let size = Vec2::new(1360.0, 860.0);
    step_with_events(&ctx, &mut app, 0.1, size, vec![]);

    // Navigation history stack: 0 -> 4 -> 7 -> Back(4) -> Back(0) -> Forward(4).
    app.apply(Cmd::GoToPage(PageIndex(4), None));
    app.apply(Cmd::Nav(NavCmd::LastPage));
    assert_eq!(app.active_page(), Some(PageIndex(7)));
    app.apply(Cmd::Nav(NavCmd::NavBack));
    assert_eq!(app.active_page(), Some(PageIndex(4)));
    app.apply(Cmd::Nav(NavCmd::NavBack));
    assert_eq!(app.active_page(), Some(PageIndex(0)));
    app.apply(Cmd::Nav(NavCmd::NavForward));
    assert_eq!(app.active_page(), Some(PageIndex(4)));

    // Non-destructive view rotation + ViewMode switching.
    app.apply(Cmd::Nav(NavCmd::RotateView(90)));
    assert_eq!(app.active_view_rotation(), Some(Rotation::Deg90));
    app.apply(Cmd::Nav(NavCmd::SetViewMode(
        ViewMode::ContinuousFacingCover,
    )));
    assert_eq!(
        app.active_view_mode(),
        Some(ViewMode::ContinuousFacingCover)
    );
    step_with_events(&ctx, &mut app, 0.3, size, vec![]);

    // Ctrl+A select all current page text.
    app.apply(Cmd::Nav(NavCmd::SelectAllText));
    let sel = app.active_selection_text().unwrap_or_default();
    assert!(
        !sel.is_empty(),
        "SelectAllText must populate page selection"
    );

    // Blocked URI produces clear warning toast.
    app.apply(Cmd::BlockedUri("javascript:alert(1)".to_owned()));
    assert!(
        app.last_toast_text()
            .is_some_and(|t| t.contains("Blocked") || t.contains("阻止"))
    );
}

#[test]
fn async_debounced_search_converges_without_blocking() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let limits = ResourceLimits::default();
    let doc =
        Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(6), "", &limits).unwrap());
    app.push_document("SearchAsync.pdf".into(), None, doc);
    let size = Vec2::new(1360.0, 860.0);
    step_with_events(&ctx, &mut app, 0.1, size, vec![]);

    {
        let tab = app.active_tab_mut().unwrap();
        tab.search.visible = true;
        tab.search.query = "FINAL-NEEDLE-TOKEN".to_owned();
        tab.search.schedule_debounced();
    }
    // Wait past the 150ms debounce + worker execution and poll frames.
    let mut found = false;
    for i in 0..100 {
        step_with_events(&ctx, &mut app, 0.2 + i as f64 * 0.03, size, vec![]);
        if app.active_search_hits() == 1 {
            found = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(found, "debounced async search must converge to hit");
    assert_eq!(app.active_page(), Some(PageIndex(5)));
}

#[test]
fn all_nine_context_menus_render_and_dismiss_cleanly() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let limits = ResourceLimits::default();
    let doc =
        Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(3), "", &limits).unwrap());
    app.push_document(
        "Menus.pdf".into(),
        Some(PathBuf::from("/tmp/Menus.pdf")),
        doc,
    );
    let size = Vec2::new(1360.0, 860.0);
    step_with_events(&ctx, &mut app, 0.1, size, vec![]);

    let targets = [
        ContextMenuTarget::CanvasBlank,
        ContextMenuTarget::Selection,
        ContextMenuTarget::Link(LinkTarget::Uri("https://example.com".into())),
        ContextMenuTarget::Annotation(AnnotId(1)),
        ContextMenuTarget::EditObject(SelectedEditObject::Text(ContentEditId(1))),
        ContextMenuTarget::FormField(1),
        ContextMenuTarget::SidebarDoc(0),
        ContextMenuTarget::PageThumb(0),
        ContextMenuTarget::OutlineNode {
            page: Some(PageIndex(1)),
            top_y: Some(20.0),
        },
    ];
    for (idx, target) in targets.into_iter().enumerate() {
        app.open_menu_for_test(OpenMenu {
            kind: MenuKind::Context(target.clone()),
            anchor: Pos2::new(500.0, 320.0),
            align_right: false,
        });
        step_with_events(&ctx, &mut app, 0.2 + idx as f64 * 0.05, size, vec![]);
        assert_eq!(app.open_menu_kind(), Some(MenuKind::Context(target)));

        // Esc dismisses cleanly.
        step_with_events(
            &ctx,
            &mut app,
            0.22 + idx as f64 * 0.05,
            size,
            vec![Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
        );
        assert_eq!(app.open_menu_kind(), None);
    }
}

#[test]
fn stale_save_reload_preserves_newer_edits_and_conflict_triggers_banner() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let limits = ResourceLimits::default();
    let doc1 =
        Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(4), "", &limits).unwrap());
    let doc_weak = Arc::downgrade(&doc1);
    app.push_document(
        "ReloadGuard.pdf".into(),
        Some(PathBuf::from("/tmp/r.pdf")),
        doc1,
    );
    let size = Vec2::new(1360.0, 860.0);
    step_with_events(&ctx, &mut app, 0.1, size, vec![]);
    app.apply(Cmd::GoToPage(PageIndex(2), None));

    // Record revision BEFORE user makes a newer edit while save is in flight.
    let stale_rev = app.tab_at(0).unwrap().overlay.revision();
    {
        let tab = app.active_tab_mut().unwrap();
        let id = tab.overlay.alloc_annot_id();
        let annot = Annotation {
            id,
            pdf_obj_num: None,
            page: PageIndex(2),
            rect: PageRect::new(20.0, 20.0, 120.0, 60.0),
            kind: AnnotationKind::StickyNote,
            color: AnnotColor::HIGHLIGHT_YELLOW,
            author: "RPG".into(),
            contents: "newer edit".into(),
            modified: String::new(),
        };
        tab.history
            .execute(Box::new(AddAnnotationCmd::new(annot)), &mut tab.overlay);
    }
    assert!(app.tab_at(0).unwrap().overlay.is_dirty());

    // Delivering a reload matching `stale_rev` must NOT wipe the newer edit!
    let fresh_doc =
        Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(4), "", &limits).unwrap());
    let fresh_id = fresh_doc.doc_id();
    app.apply_job_outcome_for_test(JobOutcome {
        message: "Saved".into(),
        is_save_job: true,
        clear_dirty: Some((doc_weak.clone(), stale_rev)),
        reloaded_doc: Some(ReloadedDocOutcome {
            doc_weak: doc_weak.clone(),
            saved_rev: stale_rev,
            path: PathBuf::from("/tmp/r.pdf"),
            new_doc: Arc::clone(&fresh_doc),
            preloaded_forms: Vec::new(),
            saved_stamp: None,
            force_reload: false,
        }),
        ..JobOutcome::default()
    });
    assert!(
        app.tab_at(0).unwrap().overlay.is_dirty(),
        "stale save reload must never discard newer in-flight edits"
    );
    assert_ne!(app.tab_at(0).unwrap().doc.doc_id(), fresh_id);

    // Matching revision reloads cleanly while preserving current page 2.
    let cur_rev = app.tab_at(0).unwrap().overlay.revision();
    app.apply_job_outcome_for_test(JobOutcome {
        message: "Saved".into(),
        is_save_job: true,
        clear_dirty: Some((doc_weak.clone(), cur_rev)),
        reloaded_doc: Some(ReloadedDocOutcome {
            doc_weak: doc_weak.clone(),
            saved_rev: cur_rev,
            path: PathBuf::from("/tmp/r2.pdf"),
            new_doc: Arc::clone(&fresh_doc),
            preloaded_forms: Vec::new(),
            saved_stamp: None,
            force_reload: false,
        }),
        ..JobOutcome::default()
    });
    assert_eq!(app.tab_at(0).unwrap().doc.doc_id(), fresh_id);
    assert_eq!(app.active_page(), Some(PageIndex(2)));
    assert!(!app.tab_at(0).unwrap().overlay.is_dirty());

    // External conflict sets banner flag.
    let new_weak = Arc::downgrade(&fresh_doc);
    app.apply_job_outcome_for_test(JobOutcome {
        message: "External conflict".into(),
        is_save_job: true,
        external_conflict: Some(new_weak),
        ..JobOutcome::default()
    });
    assert!(app.tab_at(0).unwrap().external_changed);
}

#[test]
fn command_palette_fuzzy_ranking_and_ime_enter_guard() {
    // Subsequence acronyms & Chinese queries rank accurately.
    let s_exact = fuzzy_score("Fit Page", "fp").expect("acronym fp should match Fit Page");
    let s_far = fuzzy_score("File Export PDF/A", "fp").unwrap_or(-999);
    assert!(s_exact > s_far);
    assert!(fuzzy_score("保存文档（原地保存）", "保存").is_some());
    assert!(fuzzy_score("Rotate View 90° Clockwise", "rvcw").is_some());

    // While IME preedit is active, Enter must NOT close/execute the Command Palette.
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let size = Vec2::new(1360.0, 860.0);
    app.apply(Cmd::TogglePalette);
    assert!(app.palette_open());
    step_with_events(&ctx, &mut app, 0.1, size, vec![]);

    step_with_events(
        &ctx,
        &mut app,
        0.2,
        size,
        vec![
            Event::Ime(ImeEvent::Preedit {
                text: "baocun".into(),
                active_range_chars: None,
            }),
            Event::Key {
                key: Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            },
        ],
    );
    assert!(
        app.palette_open(),
        "Enter during active IME composition must not execute/close Command Palette"
    );

    // Escape during active IME composition must also NOT close Command Palette.
    step_with_events(
        &ctx,
        &mut app,
        0.25,
        size,
        vec![Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
    );
    assert!(
        app.palette_open(),
        "Escape during active IME preedit must not close Command Palette"
    );

    // Same-frame ImeEvent::Commit + Key::Enter must NOT execute stale command.
    step_with_events(
        &ctx,
        &mut app,
        0.3,
        size,
        vec![
            Event::Ime(ImeEvent::Commit("保存".into())),
            Event::Key {
                key: Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            },
        ],
    );
    assert!(
        app.palette_open(),
        "Enter on same frame as ImeEvent::Commit must not execute/close Command Palette"
    );
}

#[test]
fn single_page_clamps_scroll_redaction_never_leaks_secret_and_tab_shortcuts_work() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let limits = ResourceLimits::default();
    let doc_a =
        Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(6), "", &limits).unwrap());
    let doc_b =
        Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(4), "", &limits).unwrap());
    app.push_document("Alpha.pdf".into(), None, doc_a);
    app.push_document("Beta.pdf".into(), None, doc_b);
    let size = Vec2::new(1360.0, 860.0);
    step_with_events(&ctx, &mut app, 0.1, size, vec![]);

    // Ctrl+Tab / Ctrl+Shift+Tab cycle tabs cleanly.
    assert_eq!(app.active_tab_title(), Some("Beta.pdf"));
    app.apply(Cmd::Nav(NavCmd::NextTab));
    assert_eq!(app.active_tab_title(), Some("Alpha.pdf"));
    app.apply(Cmd::Nav(NavCmd::PrevTab));
    assert_eq!(app.active_tab_title(), Some("Beta.pdf"));
    app.apply(Cmd::Nav(NavCmd::CloseActiveTab));
    assert_eq!(app.tab_count(), 1);
    assert_eq!(app.active_tab_title(), Some("Alpha.pdf"));

    // SinglePage FitPage clamps scroll strictly to the active page (never drifts into empty void).
    app.apply(Cmd::FitPage);
    app.apply(Cmd::Nav(NavCmd::SetViewMode(ViewMode::SinglePage)));
    app.apply(Cmd::GoToPage(PageIndex(2), None));
    step_with_events(&ctx, &mut app, 0.2, size, vec![]);
    let pinned_y = app.tab_at(0).unwrap().scroll.y;
    app.apply(Cmd::Nav(NavCmd::ScrollBy(0.0, 5000.0)));
    step_with_events(&ctx, &mut app, 0.25, size, vec![]);
    assert!(
        (app.tab_at(0).unwrap().scroll.y - pinned_y).abs() < 1.0,
        "SinglePage FitPage must stay clamped to active page"
    );

    // Marking selected text for Redaction must NEVER leak selected text into `/Contents`!
    app.apply(Cmd::Nav(NavCmd::SelectAllText));
    assert!(app.active_selection_text().is_some());
    app.apply(Cmd::MarkupSelection(crate::commands::PointerTool::Redact));
    let tab = app.tab_at(0).unwrap();
    let redact_annots: Vec<_> = tab
        .overlay
        .annotations()
        .filter(|a| a.is_redaction())
        .collect();
    assert_eq!(redact_annots.len(), 1);
    assert_eq!(redact_annots[0].contents, "Marked for Redaction");
}
