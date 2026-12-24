//! Comprehensive behavioral regression tests for Phase 1.1 P0 stabilization invariants:
//! - Tile cache revision decoupled from `overlay.revision()`.
//! - Multi-tab monotonic `RenderScheduler` generation prevents blank new/switched tabs.
//! - Auto-OCR session isolation, cross-tab `OcrEvent` routing, explicit OCR & read-only guard.
//! - `PendingClose::Tab(doc_id)` immunity to tab index shifts, save-then-close & multi-dirty exit.
//! - Single-layer modal `Esc` rollback & `show_properties` shortcut isolation.
//! - Form Designer draft commit/revert (`Esc`), duplicate-radio rejection & 1-step atomic Radio Undo.
//! - `ExternalInsertModal` session-gen stale-load immunity & cancel reset.
//! - `TexturePool` exact closest-scale selection, non-pinning LRU, and eviction/doc cleanup.
//! - Visual offscreen verification PNGs for Unsaved Close modal (Light/Dark), Properties & Error pill.

use super::fixtures::build_styled_multipage_pdf;
use super::screenshot::{SoftwareCanvas, capture_scenario};
use super::step_frame;
use crate::app::RpgApp;
use crate::app::jobs::JobOutcome;
use crate::canvas::form_atomic::{
    add_form_widget_atomic, delete_form_widget_atomic, radio_option_conflicts,
    update_form_widget_atomic,
};
use crate::canvas::render::{RenderEnv, paint_page_error_placeholder};
use crate::canvas::tiles::TexturePool;
use crate::chrome::ExternalInsertModal;
use crate::commands::Cmd;
use crate::i18n::Locale;
use crate::theme::UiTheme;
use eframe::egui::{self, Pos2, RawInput, Rect, Vec2};
use rpg_edit::AddAnnotationCmd;
use rpg_model::{
    AnnotColor, Annotation, AnnotationKind, DocRevision, EncryptPolicy, EncryptionAlgorithm,
    FormFieldId, FormFieldKind, FormWidget, OcrPageResult, PageIndex, PageRect, PageTextLayer,
    PdfPermissions, ResourceLimits, TextLine, TextSource, WritingDirection,
};
use rpg_ocr::OcrEvent;
use rpg_pdf::PdfDocument;
use rpg_render::{RenderScheduler, RenderTheme, TileBitmap, TileKey};
use rpg_security::encrypt_pdf;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

fn make_doc(pages: usize) -> Arc<PdfDocument> {
    let limits = ResourceLimits::default();
    Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(pages), "", &limits).unwrap())
}

fn make_ocr_result(page: u32, text: &str) -> OcrPageResult {
    OcrPageResult {
        page: PageIndex(page),
        layer: PageTextLayer {
            page: PageIndex(page),
            source: TextSource::Ocr,
            lines: vec![TextLine {
                text: text.into(),
                rect: PageRect::new(20.0, 20.0, 180.0, 40.0),
                chars: Vec::new(),
                font_size_pt: 12.0,
                direction: WritingDirection::Horizontal,
                rotation_deg: 0,
                confidence: Some(0.95),
            }],
            has_images: true,
            image_coverage: 0.9,
        },
        elapsed_ms: 12,
        mean_confidence: 0.95,
    }
}

#[test]
fn tile_revision_stays_decoupled_from_overlay_edits() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx);
    app.push_document("Doc.pdf".into(), None, make_doc(2));
    let tab = app.active_tab_mut().unwrap();
    let initial_tile_rev = tab.revision();
    let initial_overlay_rev = tab.overlay.revision();

    let id = tab.overlay.alloc_annot_id();
    let annot = Annotation {
        id,
        pdf_obj_num: None,
        page: PageIndex(0),
        rect: PageRect::new(10.0, 10.0, 100.0, 30.0),
        kind: AnnotationKind::Highlight {
            quads: vec![PageRect::new(10.0, 10.0, 100.0, 30.0)],
        },
        color: AnnotColor::RED,
        author: "Test".into(),
        contents: String::new(),
        modified: String::new(),
    };
    tab.history
        .execute(Box::new(AddAnnotationCmd::new(annot)), &mut tab.overlay);

    assert_ne!(tab.overlay.revision(), initial_overlay_rev);
    assert_eq!(tab.revision(), initial_tile_rev);
}

#[test]
fn multi_tab_new_tab_renders_tiles_after_prior_tab_scrolled() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    app.push_document("TabA.pdf".into(), None, make_doc(5));
    for _ in 0..8 {
        app.apply(Cmd::NextPage);
        step_frame(&ctx, &mut app, 0.1);
    }
    // Open Tab B after Tab A advanced scheduler generation many times.
    app.push_document("TabB.pdf".into(), None, make_doc(2));
    for i in 0..120 {
        step_frame(&ctx, &mut app, 0.5 + i as f64 * 0.05);
        std::thread::sleep(Duration::from_millis(15));
        if app.is_render_idle() {
            break;
        }
    }
    assert!(
        app.is_render_idle(),
        "newly opened Tab B must render tiles instead of being dropped by stale generation"
    );
}

#[test]
fn cross_tab_ocr_routing_auto_vs_explicit_and_readonly_guard() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx);
    let doc_a = make_doc(2);
    let doc_b = make_doc(2);
    let id_a = doc_a.doc_id();
    let id_b = doc_b.doc_id();
    app.push_document("A.pdf".into(), None, doc_a);
    app.push_document("B.pdf".into(), None, doc_b);
    assert_eq!(app.active_tab_title(), Some("B.pdf"));

    // Event for inactive Tab A must route to Tab A, never active Tab B.
    app.inject_ocr_event_for_test(OcrEvent::Completed {
        doc_id: id_a,
        result: make_ocr_result(0, "TOKEN-FOR-A"),
    });
    assert!(app.tab_at(0).unwrap().has_unpromoted_ocr());
    assert!(!app.tab_at(0).unwrap().overlay.is_dirty());
    assert!(!app.tab_at(1).unwrap().has_unpromoted_ocr());

    // Failure event for inactive Tab A must route to Tab A's ocr_failed, never active Tab B.
    app.inject_ocr_event_for_test(OcrEvent::Failed {
        doc_id: id_a,
        page: PageIndex(1),
        error: "simulated OCR failure".into(),
    });
    assert!(
        app.tab_at(0)
            .unwrap()
            .ocr_failed
            .contains_key(&PageIndex(1))
    );
    assert!(app.tab_at(1).unwrap().ocr_failed.is_empty());

    // Event for closed/unknown doc_id must be silently ignored.
    app.inject_ocr_event_for_test(OcrEvent::Completed {
        doc_id: 999_999,
        result: make_ocr_result(0, "ORPHAN"),
    });
    assert!(!app.tab_at(1).unwrap().has_unpromoted_ocr());

    // Explicit OCR branch attaches directly to overlay.
    app.tab_at_mut(1)
        .unwrap()
        .ocr_explicit_pages
        .insert(PageIndex(0));
    app.inject_ocr_event_for_test(OcrEvent::Completed {
        doc_id: id_b,
        result: make_ocr_result(0, "EXPLICIT-B"),
    });
    assert!(app.tab_at(1).unwrap().overlay.is_dirty());
    assert!(!app.tab_at(1).unwrap().has_unpromoted_ocr());
    // Duplicate completion after already embedded must not corrupt session_ocr_pages.
    app.inject_ocr_event_for_test(OcrEvent::Completed {
        doc_id: id_b,
        result: make_ocr_result(0, "DUP-B"),
    });
    assert!(!app.tab_at(1).unwrap().has_unpromoted_ocr());

    // Promoting multiple Auto-OCR pages on Tab A is ONE atomic Undo step.
    app.inject_ocr_event_for_test(OcrEvent::Completed {
        doc_id: id_a,
        result: make_ocr_result(1, "TOKEN-A-P2"),
    });
    app.set_active_tab_index(0);
    app.apply(Cmd::PromoteOcrLayer);
    let tab_a = app.tab_at_mut(0).unwrap();
    assert!(!tab_a.has_unpromoted_ocr());
    assert!(tab_a.overlay.is_dirty());
    assert!(tab_a.history.undo(&mut tab_a.overlay).is_some());
    assert!(
        !tab_a.overlay.is_dirty(),
        "promoting multiple Auto-OCR pages must undo in 1 atomic step"
    );

    // Read-only permission-restricted PDF must NOT be dirtied by PromoteOcrLayer.
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("src.pdf");
    let enc = tmp.path().join("ro.pdf");
    std::fs::write(&src, build_styled_multipage_pdf(1)).unwrap();
    let limits = ResourceLimits::default();
    let base_doc = PdfDocument::open(&src, "", rpg_io::OpenPolicy::Auto, &limits).unwrap();
    let mut ro_perms = PdfPermissions::read_only();
    ro_perms.print_low = true;
    encrypt_pdf(
        &base_doc,
        &EncryptPolicy {
            algorithm: EncryptionAlgorithm::Aes256,
            user_password: String::new(),
            owner_password: "master-secret".into(),
            permissions: ro_perms,
            encrypt_metadata: true,
        },
        None,
        &enc,
        None,
    )
    .unwrap();
    let ro_doc = Arc::new(PdfDocument::open(&enc, "", rpg_io::OpenPolicy::Auto, &limits).unwrap());
    let ro_sec = ro_doc.security_info().clone();
    assert!(
        ro_sec.encrypted
            && !ro_sec.unlocked_as_owner
            && !ro_sec.can_annotate()
            && !ro_sec.can_modify(),
        "unexpected security_info: {ro_sec:?}"
    );
    let ro_id = ro_doc.doc_id();
    app.push_document("ReadOnly.pdf".into(), Some(enc), ro_doc);
    app.inject_ocr_event_for_test(OcrEvent::Completed {
        doc_id: ro_id,
        result: make_ocr_result(0, "RO-OCR"),
    });
    app.apply(Cmd::PromoteOcrLayer);
    assert!(
        !app.active_tab_mut().unwrap().overlay.is_dirty(),
        "PromoteOcrLayer must not dirty a read-only PDF"
    );
}

#[test]
fn pending_close_by_doc_id_resists_tab_shifts_and_handles_save_completion() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx);
    let doc_a = make_doc(1);
    let doc_b = make_doc(1);
    let doc_c = make_doc(1);
    let id_b = doc_b.doc_id();
    app.push_document("A.pdf".into(), None, doc_a);
    app.push_document("B.pdf".into(), None, doc_b);
    app.push_document("C.pdf".into(), None, doc_c);

    // Dirty B (index 1) and C (index 2).
    app.set_active_tab_index(1);
    app.apply(Cmd::RotatePage(0, 90));
    let rev_b = app.tab_at(1).unwrap().overlay.revision();
    let weak_b = Arc::downgrade(&app.tab_at(1).unwrap().doc);

    // Request close on B -> sets PendingClose::Tab(id_b).
    app.apply(Cmd::CloseTab(1));
    assert!(app.has_pending_close());

    // Close clean A (index 0) while B's prompt is open -> B shifts to index 0, C shifts to index 1!
    app.apply(Cmd::CloseTab(0));
    assert_eq!(app.tab_count(), 2);
    assert_eq!(app.tab_at(0).unwrap().title, "B.pdf");
    assert_eq!(app.tab_at(1).unwrap().title, "C.pdf");

    // Simulate async save completion for B: must close B (now index 0), NEVER C (index 1)!
    app.simulate_pending_close_after_save(
        Some(id_b),
        JobOutcome {
            message: "Saved B".into(),
            is_save_job: true,
            clear_dirty: Some((weak_b, rev_b)),
            ..JobOutcome::default()
        },
    );
    assert_eq!(app.tab_count(), 1);
    assert_eq!(app.tab_at(0).unwrap().title, "C.pdf");

    // Simulate concurrent edit during save (stale revision): must NOT close C!
    app.set_active_tab_index(0);
    app.apply(Cmd::RotatePage(0, 90));
    let stale_rev = app.tab_at(0).unwrap().overlay.revision();
    let weak_c = Arc::downgrade(&app.tab_at(0).unwrap().doc);
    let id_c = app.tab_at(0).unwrap().doc.doc_id();
    app.apply(Cmd::RotatePage(0, 90)); // concurrent edit bumps revision
    app.simulate_pending_close_after_save(
        Some(id_c),
        JobOutcome {
            message: "Saved stale C".into(),
            is_save_job: true,
            clear_dirty: Some((weak_c.clone(), stale_rev)),
            ..JobOutcome::default()
        },
    );
    assert_eq!(
        app.tab_count(),
        1,
        "stale save must not close newly edited tab"
    );
    assert!(app.tab_at(0).unwrap().overlay.is_dirty());

    // Simulate a FAILED close-save (`clear_dirty: None`): must disarm `pending_close_after_save`
    // so a subsequent routine `Ctrl+S` save leaves the tab open and does NOT quit the app!
    app.simulate_pending_close_after_save(
        Some(id_c),
        JobOutcome {
            message: "Save failed: disk full".into(),
            is_save_job: true,
            clear_dirty: None,
            ..JobOutcome::default()
        },
    );
    let cur_rev = app.tab_at(0).unwrap().overlay.revision();
    app.apply_job_outcome_for_test(JobOutcome {
        message: "Routine Ctrl+S save".into(),
        is_save_job: true,
        clear_dirty: Some((weak_c.clone(), cur_rev)),
        ..JobOutcome::default()
    });
    assert_eq!(
        app.tab_count(),
        1,
        "failed close-save must NOT leak pending_close_after_save to a later routine Ctrl+S"
    );
    assert!(!app.is_allow_app_close());

    // Simulate AppExit finishing last dirty tab cleanly -> sets allow_app_close!
    app.apply(Cmd::RotatePage(0, 90));
    let final_rev = app.tab_at(0).unwrap().overlay.revision();
    app.simulate_pending_close_after_save(
        None,
        JobOutcome {
            message: "Saved C".into(),
            is_save_job: true,
            clear_dirty: Some((weak_c, final_rev)),
            ..JobOutcome::default()
        },
    );
    assert!(app.is_allow_app_close());
}

#[test]
fn viewport_close_request_and_single_layer_modal_esc() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    app.push_document("Dirty.pdf".into(), None, make_doc(1));
    app.apply(Cmd::RotatePage(0, 90));
    app.apply(Cmd::ShowProperties);
    step_frame(&ctx, &mut app, 0.1);
    assert!(app.show_properties_open());

    let mut close_in = RawInput {
        time: Some(0.2),
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1360.0, 860.0))),
        max_texture_side: Some(4096),
        ..Default::default()
    };
    close_in
        .viewports
        .entry(egui::ViewportId::ROOT)
        .or_default()
        .events
        .push(egui::ViewportEvent::Close);
    let mut out = ctx.run_ui(close_in, |ui| app.frame(ui));
    out.textures_delta.clear();
    assert!(app.has_pending_close());
    assert!(
        out.viewport_output
            .get(&egui::ViewportId::ROOT)
            .is_some_and(|v| v.commands.contains(&egui::ViewportCommand::CancelClose))
    );

    // One Escape must dismiss ONLY topmost modal (`pending_close`), keeping `show_properties` open!
    let esc_in = RawInput {
        time: Some(0.3),
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1360.0, 860.0))),
        max_texture_side: Some(4096),
        events: vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
        ..Default::default()
    };
    let mut out2 = ctx.run_ui(esc_in, |ui| app.frame(ui));
    out2.textures_delta.clear();
    assert!(!app.has_pending_close());
    assert!(
        app.show_properties_open(),
        "single Escape must NOT cascade across stacked modals"
    );
}

fn assert_radio_state(
    tab: &crate::tab::DocumentTab,
    key: u64,
    expected_opt: &str,
    expected_all: &[&str],
) {
    let w = tab.overlay.form_widget(key).unwrap();
    let FormFieldKind::Radio {
        option_value,
        options,
        ..
    } = &w.kind
    else {
        panic!("expected radio widget");
    };
    assert_eq!(option_value, expected_opt);
    let expected_vec: Vec<String> = expected_all.iter().map(|s| (*s).to_owned()).collect();
    assert_eq!(options, &expected_vec);
}

#[test]
fn form_designer_atomic_radio_undo_draft_flush_and_duplicate_rejection() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx);
    app.push_document("Form.pdf".into(), None, make_doc(1));
    let tab = app.active_tab_mut().unwrap();

    let make_radio = |draft_id: u64, opt: &str| FormWidget {
        field_id: FormFieldId("plan".into()),
        label: "Plan".into(),
        page: PageIndex(0),
        rect: PageRect::new(20.0, 20.0, 36.0, 36.0),
        kind: FormFieldKind::Radio {
            option_value: opt.into(),
            selected: None,
            options: vec![opt.into()],
        },
        read_only: false,
        required: false,
        widget_obj_num: 0,
        parent_obj_num: None,
        draft_id: Some(draft_id),
    };
    let (w1, w2) = (make_radio(1, "Basic"), make_radio(2, "Pro"));
    let (k1, k2) = (w1.session_key(), w2.session_key());

    add_form_widget_atomic(tab, w1);
    add_form_widget_atomic(tab, w2);
    assert!(radio_option_conflicts(tab, k2, "plan", "Basic"));
    assert!(!radio_option_conflicts(tab, k2, "plan", "Enterprise"));

    // Draft flush commits valid edit and is 1 atomic Undo step for both siblings!
    tab.form_export_draft = Some((k2, "  Enterprise  ".into()));
    tab.flush_form_drafts();
    assert_radio_state(tab, k2, "Enterprise", &["Basic", "Enterprise"]);
    assert_radio_state(tab, k1, "Basic", &["Basic", "Enterprise"]);

    assert!(tab.history.undo(&mut tab.overlay).is_some());
    assert_radio_state(tab, k2, "Pro", &["Basic", "Pro"]);
    assert_radio_state(tab, k1, "Basic", &["Basic", "Pro"]);

    // Duplicate radio option or "Off" must be rejected on flush.
    for invalid in ["Basic", "off", "   "] {
        tab.form_export_draft = Some((k2, invalid.into()));
        tab.flush_form_drafts();
        assert_radio_state(tab, k2, "Pro", &["Basic", "Pro"]);
    }

    // Atomic radio rename & delete + single Undo restore BOTH old and new group options cleanly!
    let mut renamed = tab.overlay.form_widget(k2).unwrap().clone();
    renamed.field_id = FormFieldId("plan_b".into());
    update_form_widget_atomic(tab, renamed, "plan");
    assert_radio_state(tab, k1, "Basic", &["Basic"]);
    assert_radio_state(tab, k2, "Pro", &["Pro"]);

    // Renaming a radio widget into a group that already contains the same option_value must be rejected!
    let w3 = make_radio(3, "Pro");
    add_form_widget_atomic(tab, w3);
    tab.form_name_draft = Some((k2, "plan".into()));
    tab.flush_form_drafts();
    assert_eq!(
        tab.overlay.form_widget(k2).unwrap().field_id.0,
        "plan_b",
        "renaming into a group with colliding radio option_value must be rejected"
    );
    assert!(tab.history.undo(&mut tab.overlay).is_some()); // undo add w3
    assert!(tab.history.undo(&mut tab.overlay).is_some()); // undo rename k2
    assert_radio_state(tab, k1, "Basic", &["Basic", "Pro"]);
    assert_radio_state(tab, k2, "Pro", &["Basic", "Pro"]);

    delete_form_widget_atomic(tab, k2);
    assert!(tab.overlay.form_widget(k2).is_none());
    assert_radio_state(tab, k1, "Basic", &["Basic"]);
    assert!(tab.history.undo(&mut tab.overlay).is_some());
    assert_radio_state(tab, k2, "Pro", &["Basic", "Pro"]);
    assert_radio_state(tab, k1, "Basic", &["Basic", "Pro"]);
}

#[test]
fn form_inspector_esc_reverts_draft_and_window_close_flushes_draft() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    app.push_document("FormEsc.pdf".into(), None, make_doc(1));
    app.apply(Cmd::SetWorkspaceMode(crate::commands::WorkspaceMode::Forms));
    app.apply(Cmd::SetFormMode(crate::commands::FormMode::Design));

    let w = FormWidget {
        field_id: FormFieldId("customer_name".into()),
        label: "Customer".into(),
        page: PageIndex(0),
        rect: PageRect::new(20.0, 20.0, 140.0, 42.0),
        kind: FormFieldKind::Text {
            value: String::new(),
            multiline: false,
            max_len: None,
        },
        read_only: false,
        required: false,
        widget_obj_num: 0,
        parent_obj_num: None,
        draft_id: Some(77),
    };
    let key = w.session_key();
    {
        let tab = app.active_tab_mut().unwrap();
        add_form_widget_atomic(tab, w);
        let rev = tab.overlay.revision();
        tab.overlay.mark_clean_at(rev);
        tab.selected_form_key = Some(key);
    }
    step_frame(&ctx, &mut app, 0.1);

    // Deterministically focus the Field Name TextEdit via its explicit ID and type a typo.
    let name_id = egui::Id::NULL.with(("rpg_fi_name", key));
    ctx.memory_mut(|m| m.request_focus(name_id));
    step_frame(&ctx, &mut app, 0.15);
    assert!(
        ctx.memory(|m| m.has_focus(name_id)),
        "Field Name TextEdit must hold real egui focus before Escape test"
    );

    let tab_rev_before = app.tab_at(0).unwrap().overlay.revision();
    app.active_tab_mut().unwrap().form_name_draft = Some((key, "BAD_TYPO".into()));
    let esc_in = RawInput {
        time: Some(0.20),
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1360.0, 860.0))),
        max_texture_side: Some(4096),
        events: vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
        ..Default::default()
    };
    let mut out_esc = ctx.run_ui(esc_in, |ui| app.frame(ui));
    out_esc.textures_delta.clear();
    assert_eq!(
        app.tab_at(0).unwrap().overlay.revision(),
        tab_rev_before,
        "Escape inside Form Inspector draft must NOT commit typo"
    );
    assert_eq!(
        app.tab_at(0)
            .unwrap()
            .overlay
            .form_widget(key)
            .unwrap()
            .field_id
            .0,
        "customer_name"
    );
    assert_eq!(
        app.tab_at(0)
            .unwrap()
            .form_name_draft
            .as_ref()
            .map(|(_, s)| s.as_str()),
        Some("customer_name")
    );
    assert_eq!(
        app.tab_at(0).unwrap().selected_form_key,
        Some(key),
        "first Escape must only revert draft, not cascade to deselecting the field"
    );

    // Now test OS Window Close `X` while a valid unblurred draft sits in form_name_draft on a clean tab:
    // must flush the draft FIRST, dirtying the tab and raising PendingClose::AppExit + CancelClose!
    assert!(!app.tab_at(0).unwrap().overlay.is_dirty());
    app.active_tab_mut().unwrap().form_name_draft = Some((key, "renamed_customer".into()));
    let mut close_in = RawInput {
        time: Some(0.30),
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1360.0, 860.0))),
        max_texture_side: Some(4096),
        ..Default::default()
    };
    close_in
        .viewports
        .entry(egui::ViewportId::ROOT)
        .or_default()
        .events
        .push(egui::ViewportEvent::Close);
    let mut out_close = ctx.run_ui(close_in, |ui| app.frame(ui));
    out_close.textures_delta.clear();
    assert!(app.tab_at(0).unwrap().overlay.is_dirty());
    assert_eq!(
        app.tab_at(0)
            .unwrap()
            .overlay
            .form_widget(key)
            .unwrap()
            .field_id
            .0,
        "renamed_customer"
    );
    assert!(app.has_pending_close());
    assert!(
        out_close
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .is_some_and(|v| v.commands.contains(&egui::ViewportCommand::CancelClose))
    );
}

#[test]
fn external_insert_modal_cancel_and_stale_session_rejection() {
    let mut modal = ExternalInsertModal::default();
    modal.open_with(false);
    let gen1 = modal.session_gen;
    assert!(modal.set_loaded_source_for_session(gen1, PathBuf::from("a.pdf"), make_doc(3)));
    assert_eq!(modal.source_page_count, 3);

    modal.cancel();
    assert!(!modal.open);
    assert!(modal.source_doc.is_none());
    assert!(modal.source_path.is_none());
    assert_eq!(modal.source_page_count, 0);
    assert!(modal.range_expr.is_empty());

    // Stale async completion from gen1 after cancel or reopen must be rejected.
    assert!(!modal.set_loaded_source_for_session(gen1, PathBuf::from("ghost.pdf"), make_doc(2)));
    modal.open_with(true);
    assert!(!modal.set_loaded_source_for_session(gen1, PathBuf::from("ghost.pdf"), make_doc(2)));
    assert!(modal.source_path.is_none());
}

#[test]
fn texture_pool_selects_closest_scale_does_not_pin_lru_and_cleans_up_evictions() {
    let ctx = egui::Context::default();
    let mut pool = TexturePool::default();
    pool.begin_frame(); // frame 1
    let key_500 = TileKey {
        doc_id: 7,
        revision: DocRevision(0),
        page: PageIndex(0),
        scale_milli: 500,
        tile_x: 0,
        tile_y: 0,
        tile_size: 0,
        theme: RenderTheme::Normal,
        include_annotations: true,
    };
    let key_1200 = TileKey {
        scale_milli: 1200,
        ..key_500
    };
    let key_tiled = TileKey {
        scale_milli: 1100,
        tile_size: 512,
        ..key_500
    };
    for key in [key_500, key_1200, key_tiled] {
        pool.upload(
            &ctx,
            &TileBitmap {
                key,
                width: 4,
                height: 4,
                rgba: Arc::from(vec![255u8; 64]),
            },
        );
    }
    let id_1200 = pool.get(&key_1200).unwrap().id();
    pool.begin_frame(); // frame 2
    let before_frame = pool.last_frame_of(&key_1200);
    // Must pick 1200 (distance 100) over 500 (distance 600), ignoring tiled 1100 (tile_size=512).
    let chosen = pool
        .best_page_fallback(
            7,
            DocRevision(0),
            PageIndex(0),
            RenderTheme::Normal,
            true,
            1100,
        )
        .unwrap()
        .id();
    assert_eq!(chosen, id_1200);
    assert_eq!(
        pool.last_frame_of(&key_1200),
        before_frame,
        "fallback peek must not touch LRU recency or pin stale textures"
    );

    // Upload >96 MiB across frames to force LRU eviction of old whole-page fallbacks.
    for page_i in 1..30u32 {
        pool.begin_frame();
        let k = TileKey {
            doc_id: 8,
            revision: DocRevision(0),
            page: PageIndex(page_i),
            scale_milli: 1000,
            tile_x: 0,
            tile_y: 0,
            tile_size: 0,
            theme: RenderTheme::Normal,
            include_annotations: true,
        };
        pool.upload(
            &ctx,
            &TileBitmap {
                key: k,
                width: 1024,
                height: 1024,
                rgba: Arc::from(vec![0u8; 4 * 1024 * 1024]),
            },
        );
    }
    assert!(
        pool.best_page_fallback(
            7,
            DocRevision(0),
            PageIndex(0),
            RenderTheme::Normal,
            true,
            1100
        )
        .is_none(),
        "evicted whole-page fallback must be cleaned from page_fallbacks"
    );
    pool.evict_doc(8);
    assert_eq!(pool.bytes_used(), 0);
    assert_eq!(pool.fallback_slot_count(), 0);
}

#[test]
fn capture_phase1_1_visual_verification_surfaces() {
    let size = [1360, 860];
    // 1. Unsaved Close Modal (Light & Dark)
    for (theme, name) in [
        (UiTheme::Light, "17_phase1_1_unsaved_close_light"),
        (UiTheme::Dark, "18_phase1_1_unsaved_close_dark"),
    ] {
        let ctx = egui::Context::default();
        let mut app = RpgApp::new_headless(ctx.clone());
        let mut canvas = SoftwareCanvas::default();
        app.set_locale(Locale::ZhCn);
        app.set_ui_theme(theme);
        app.push_document("研究笔记.pdf".into(), None, make_doc(2));
        app.apply(Cmd::RotatePage(0, 90));
        app.apply(Cmd::CloseTab(0));
        capture_scenario(&ctx, &mut app, &mut canvas, size, name);
    }

    // 2. Localized Document Properties modal (Light)
    {
        let ctx = egui::Context::default();
        let mut app = RpgApp::new_headless(ctx.clone());
        let mut canvas = SoftwareCanvas::default();
        app.set_locale(Locale::ZhCn);
        app.set_ui_theme(UiTheme::Light);
        app.push_document("研究笔记.pdf".into(), None, make_doc(2));
        app.apply(Cmd::ShowProperties);
        capture_scenario(
            &ctx,
            &mut app,
            &mut canvas,
            size,
            "19_phase1_1_properties_zh_light",
        );
    }

    // 3. Direct render of failed-tile alert pills on DarkInvert + Light paper + narrow 95px thumbnail
    if let Some(dir) = std::env::var_os("RPG_SCREENSHOT_DIR") {
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let scheduler = RenderScheduler::new(ResourceLimits::default(), 1, None);
        let mut textures = TexturePool::default();
        let mut canvas = SoftwareCanvas::default();
        let input = RawInput {
            time: Some(0.1),
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 420.0))),
            max_texture_side: Some(4096),
            ..Default::default()
        };
        let out = ctx.run_ui(input, |ui| {
            let p = ui.painter();
            p.rect_filled(ui.max_rect(), 0u8, egui::Color32::from_rgb(24, 25, 30));
            // Light page + narrow white thumbnail + DarkInvert page + DarkInvert narrow white thumbnail
            let specs = [
                (
                    Rect::from_min_size(Pos2::new(20.0, 20.0), Vec2::new(340.0, 170.0)),
                    egui::Color32::WHITE,
                    RenderTheme::Normal,
                ),
                (
                    Rect::from_min_size(Pos2::new(380.0, 20.0), Vec2::new(95.0, 130.0)),
                    egui::Color32::WHITE,
                    RenderTheme::Normal,
                ),
                (
                    Rect::from_min_size(Pos2::new(20.0, 210.0), Vec2::new(340.0, 170.0)),
                    egui::Color32::from_rgb(30, 32, 38),
                    RenderTheme::DarkInvert,
                ),
                (
                    Rect::from_min_size(Pos2::new(380.0, 210.0), Vec2::new(95.0, 130.0)),
                    egui::Color32::WHITE,
                    RenderTheme::DarkInvert,
                ),
            ];
            for (rect, fill, rt) in specs {
                p.rect_filled(rect, 2u8, fill);
                let env = RenderEnv {
                    locale: Locale::ZhCn,
                    palette: UiTheme::Dark.palette_with_accent(crate::theme::AccentTheme::Crimson),
                    render_theme: rt,
                    scheduler: &scheduler,
                    textures: &mut textures,
                };
                paint_page_error_placeholder(p, rect, &env);
            }
        });
        canvas.update(&out);
        let img = canvas.raster(&ctx, out, [800, 420]);
        let out_dir = std::path::Path::new(&dir);
        std::fs::create_dir_all(out_dir).unwrap();
        img.save(out_dir.join("20_phase1_1_error_pills_light_dark_thumb.png"))
            .unwrap();
    }
}
