//! Phase 3 deterministic GUI behavioral & HCI regression tests:
//! - Entering `WysiwygSession`, typing with inherited `RunStyle`, `Ctrl+B`/`I`/`U`
//! - `EditOpKind` undo separation (undoing formatting preserves preceding typed text)
//! - OS IME `Preedit` + `Commit` + `DeleteSurrounding` + `IMEOutput` anchor emission
//! - Local PDF background color sampler on colored banner + RenderTheme adaptation
//! - Edit-mode non-blocking guard banner for encrypted / read-only / signed documents

use crate::app::RpgApp;
use crate::canvas::wysiwyg::{
    WysiwygSession, resolve_block_mask_color, sample_page_block_backdrops,
};
use crate::chrome::should_show_edit_guard_banner;
use crate::commands::{Cmd, NavCmd, PrefCmd, WorkspaceMode};
use crate::tab::SelectedEditObject;
use eframe::egui::{self, Event, ImeEvent, Key, Modifiers, Pos2, RawInput, Rect, Vec2};
use lopdf::{Document as LopdfDoc, Object, Stream, dictionary};
use rpg_model::{
    ContentEditId, EditableTextBlock, IntegrityStatus, PageIndex, PageRect, ResourceLimits,
    RevisionCoverage, SignatureSubFilter, SignatureVerification, TextBlockStyle, TextFontFamily,
    TrustStatus,
};
use rpg_pdf::PdfDocument;
use rpg_render::RenderTheme;
use std::sync::Arc;
use std::time::Duration;

fn step_events(
    ctx: &egui::Context,
    app: &mut RpgApp,
    t: f64,
    events: Vec<Event>,
) -> egui::FullOutput {
    let input = RawInput {
        time: Some(t),
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1360.0, 860.0))),
        max_texture_side: Some(4096),
        events,
        ..Default::default()
    };
    let mut out = ctx.run_ui(input, |ui| app.frame(ui));
    out.textures_delta.clear();
    out
}

pub(super) fn mock_valid_signature(signer: &str) -> SignatureVerification {
    SignatureVerification {
        field_name: "Sig1".into(),
        signer_name: signer.into(),
        issuer_name: "RPG Test CA".into(),
        signing_time: Some("2026-01-01".into()),
        reason: Some("Approval".into()),
        location: None,
        sub_filter: SignatureSubFilter::AdbePkcs7Detached,
        digest_algorithm: "SHA-256".into(),
        signature_algorithm: "RSA-2048".into(),
        byte_range: [0, 10, 20, 30],
        coverage: RevisionCoverage::WholeFile,
        integrity: IntegrityStatus::Valid,
        trust: TrustStatus::TrustedByStore,
        warnings: Vec::new(),
        cert_chain: Vec::new(),
        doc_mdp: None,
        widget: None,
    }
}

/// Build a single-page PDF with a navy header banner + white title and a mixed-run Serif paragraph.
pub(super) fn build_phase3_rich_pdf() -> Vec<u8> {
    let mut doc = LopdfDoc::with_version("1.7");
    let pages_id = doc.new_object_id();
    let f_times = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Times-Roman",
    });
    let f_times_b = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Times-Bold",
    });
    let f_times_i = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Times-Italic",
    });
    let f_helv_b = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica-Bold",
    });
    let f_mono = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Courier",
    });

    // Navy banner at top (y=720..806 in PDF space -> y=36..122 in Page space).
    let ops = "\
        q 0.094 0.204 0.424 rg 48 720 499 86 re f Q\n\
        BT 1 1 1 rg /F4 20 Tf 72 756 Td (RPG Acrobat-Grade WYSIWYG Editorial) Tj ET\n\
        BT 0 0 0 rg /F2 13 Tf 72 670 Td (Lead Note:) Tj \
           /F1 13 Tf 68 0 Td ( Direct canvas editing preserves ) Tj \
           0.776 0.133 0.169 rg /F3 13 Tf 178 0 Td (original serif style) Tj ET\n\
        BT 0 0 0 rg /F1 13 Tf 72 650 Td (and reflows multi-line prose cleanly across paragraphs.) Tj ET\n\
        BT 0.12 0.16 0.22 rg /F5 11 Tf 72 580 Td (let mode = WorkspaceMode::Edit;) Tj ET\n\
        q 0.85 0.85 0.88 RG 0.8 w 296 420 m 296 520 l S Q\n\
        BT 0.15 0.15 0.18 rg /F1 11 Tf 72 500 Td (Column A remains completely isolated) Tj ET\n\
        BT 0.15 0.15 0.18 rg /F1 11 Tf 72 484 Td (from edits in neighboring columns.) Tj ET\n\
        BT 0.15 0.15 0.18 rg /F1 11 Tf 318 500 Td (Column B holds independent notes) Tj ET\n\
        BT 0.15 0.15 0.18 rg /F1 11 Tf 318 484 Td (with crisp typographic alignment.) Tj ET\n";

    let content_id = doc.add_object(Stream::new(dictionary! {}, ops.as_bytes().to_vec()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        "Resources" => dictionary! {
            "Font" => dictionary! {
                "F1" => f_times,
                "F2" => f_times_b,
                "F3" => f_times_i,
                "F4" => f_helv_b,
                "F5" => f_mono,
            },
        },
        "Contents" => content_id,
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1_i64,
        }),
    );
    let catalog_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog_id);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

fn wait_for_edit_extraction(ctx: &egui::Context, app: &mut RpgApp, t: &mut f64) {
    for _ in 0..120 {
        *t += 0.05;
        step_events(ctx, app, *t, Vec::new());
        if app
            .active_tab_mut()
            .is_some_and(|tab| !tab.overlay.page_all_text_blocks(PageIndex(0)).is_empty())
        {
            return;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

#[test]
fn wysiwyg_inline_rich_edit_style_preservation_shortcuts_and_undo_separation() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let limits = ResourceLimits::default();
    let doc = Arc::new(PdfDocument::from_bytes(build_phase3_rich_pdf(), "", &limits).unwrap());
    app.push_document("Editorial.pdf".into(), None, doc);

    let mut t = 0.0;
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Edit));
    wait_for_edit_extraction(&ctx, &mut app, &mut t);

    let para_id = {
        let tab = app.active_tab_mut().unwrap();
        let para = tab
            .overlay
            .page_all_text_blocks(PageIndex(0))
            .into_iter()
            .find(|b| b.text.contains("Lead Note:"))
            .expect("mixed-run Serif paragraph must be extracted");
        assert_eq!(para.style.family, TextFontFamily::Serif);
        para.id
    };

    // Enter WysiwygSession at byte 4 (inside bold "Lead Note:") and focus on first frame.
    {
        let tab = app.active_tab_mut().unwrap();
        let block = tab.overlay.text_block(para_id).unwrap().clone();
        tab.selected_edit = Some(SelectedEditObject::Text(para_id));
        tab.wysiwyg = Some(WysiwygSession::enter(&block, 4, t));
    }
    t += 0.05;
    step_events(&ctx, &mut app, t, Vec::new());

    // Type "++" -> must inherit bold Serif RunStyle!
    t += 0.05;
    step_events(&ctx, &mut app, t, vec![Event::Text("++".into())]);
    {
        let tab = app.active_tab_mut().unwrap();
        let blk = tab.overlay.text_block(para_id).unwrap();
        assert!(
            blk.text.starts_with("Lead++ Note:"),
            "typed text must insert at caret: {:?}",
            blk.text
        );
        assert!(
            blk.style_at_byte(5).is_bold() && blk.style_at_byte(5).family == TextFontFamily::Serif,
            "typed text must inherit bold Serif style"
        );
    }

    // Select bytes 0..4 ("Lead") and press Ctrl+I (Italic formatting) -> distinct EditOpKind!
    {
        let tab = app.active_tab_mut().unwrap();
        let sess = tab.wysiwyg.as_mut().unwrap();
        sess.anchor = 0;
        sess.head = 4;
    }
    t += 0.05;
    step_events(
        &ctx,
        &mut app,
        t,
        vec![Event::Key {
            key: Key::I,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::CTRL,
        }],
    );
    {
        let tab = app.active_tab_mut().unwrap();
        let blk = tab.overlay.text_block(para_id).unwrap();
        assert!(
            blk.style_at_byte(1).italic,
            "selected range must turn italic"
        );
        assert!(
            !blk.style_at_byte(5).italic,
            "neighboring run outside selection must NOT become italic"
        );
    }

    // Undo once -> must undo ONLY the Italic formatting while keeping typed "++" intact!
    app.apply(Cmd::Undo);
    t += 0.05;
    step_events(&ctx, &mut app, t, Vec::new());
    {
        let tab = app.active_tab_mut().unwrap();
        let blk = tab.overlay.text_block(para_id).unwrap();
        assert!(
            !blk.style_at_byte(1).italic,
            "Undo must revert formatting step"
        );
        assert!(
            blk.text.starts_with("Lead++ Note:"),
            "Undo of formatting must NOT wipe prior typing step! Got: {:?}",
            blk.text
        );
    }
}

#[test]
fn wysiwyg_os_ime_preedit_commit_delete_surrounding_and_escape_work() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let limits = ResourceLimits::default();
    let doc = Arc::new(PdfDocument::from_bytes(build_phase3_rich_pdf(), "", &limits).unwrap());
    app.push_document("Ime.pdf".into(), None, doc);

    let mut t = 0.0;
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Edit));
    wait_for_edit_extraction(&ctx, &mut app, &mut t);

    let para_id = {
        let tab = app.active_tab_mut().unwrap();
        tab.overlay
            .page_all_text_blocks(PageIndex(0))
            .into_iter()
            .find(|b| b.text.contains("Lead Note:"))
            .unwrap()
            .id
    };
    {
        let tab = app.active_tab_mut().unwrap();
        let block = tab.overlay.text_block(para_id).unwrap().clone();
        tab.selected_edit = Some(SelectedEditObject::Text(para_id));
        tab.wysiwyg = Some(WysiwygSession::enter(&block, 0, t));
    }
    t += 0.05;
    let out_focus = step_events(&ctx, &mut app, t, Vec::new());
    assert!(
        out_focus.platform_output.ime.is_some(),
        "focused WYSIWYG editor must emit OS IMEOutput anchor"
    );

    // IME Preedit.
    t += 0.05;
    let out_pre = step_events(
        &ctx,
        &mut app,
        t,
        vec![Event::Ime(ImeEvent::Preedit {
            text: "paiban".into(),
            active_range_chars: None,
        })],
    );
    assert!(out_pre.platform_output.ime.is_some());
    assert_eq!(
        app.active_tab_mut()
            .unwrap()
            .wysiwyg
            .as_ref()
            .unwrap()
            .ime_preedit,
        "paiban"
    );

    // IME Commit CJK text.
    t += 0.05;
    step_events(
        &ctx,
        &mut app,
        t,
        vec![Event::Ime(ImeEvent::Commit("排版测试 ".into()))],
    );
    {
        let tab = app.active_tab_mut().unwrap();
        let blk = tab.overlay.text_block(para_id).unwrap();
        assert!(
            blk.text.starts_with("排版测试 Lead Note:"),
            "IME commit must insert CJK text cleanly: {:?}",
            blk.text
        );
        assert!(tab.wysiwyg.as_ref().unwrap().ime_preedit.is_empty());
    }

    // IME DeleteSurrounding (delete 1 byte before caret = the space).
    t += 0.05;
    step_events(
        &ctx,
        &mut app,
        t,
        vec![Event::Ime(ImeEvent::DeleteSurrounding {
            before_chars: 1,
            after_chars: 0,
        })],
    );
    {
        let blk = app
            .active_tab_mut()
            .unwrap()
            .overlay
            .text_block(para_id)
            .unwrap();
        assert!(
            blk.text.starts_with("排版测试Lead Note:"),
            "DeleteSurrounding must trim 1 byte before caret: {:?}",
            blk.text
        );
    }

    // Escape leaves inline editing cleanly while preserving committed text.
    t += 0.05;
    step_events(
        &ctx,
        &mut app,
        t,
        vec![Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
    );
    assert!(
        app.active_tab_mut().unwrap().wysiwyg.is_none(),
        "Escape must exit WYSIWYG inline session cleanly"
    );
}

#[test]
fn local_backdrop_sampler_matches_navy_banner_and_adapts_render_theme() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx);
    let limits = ResourceLimits::default();
    let doc = Arc::new(PdfDocument::from_bytes(build_phase3_rich_pdf(), "", &limits).unwrap());
    app.push_document("Banner.pdf".into(), None, doc);

    let tab = app.active_tab_mut().unwrap();
    // Title sits inside the navy banner (rgb(24, 52, 108)) at page y ≈ 68..96.
    let banner_text_rect = PageRect::new(72.0, 66.0, 420.0, 96.0);
    let dummy_block = EditableTextBlock::new_plain(
        ContentEditId(1),
        PageIndex(0),
        banner_text_rect,
        Some(banner_text_rect),
        "Title",
        TextBlockStyle::default(),
    );
    let sampled = sample_page_block_backdrops(&tab.doc, PageIndex(0), &[dummy_block]);
    for (id, rgb) in sampled {
        tab.edit_backdrop_cache.put(id, rgb);
    }

    let normal = resolve_block_mask_color(tab, ContentEditId(1), RenderTheme::Normal);
    assert!(
        normal.r() < 55 && normal.g() < 80 && normal.b() > 80,
        "expected sampled navy banner backdrop, got {normal:?}"
    );
    let dark = resolve_block_mask_color(tab, ContentEditId(1), RenderTheme::DarkInvert);
    assert_ne!(
        normal, dark,
        "cached backdrop must adapt to RenderTheme::DarkInvert at paint time"
    );
    let sepia = resolve_block_mask_color(tab, ContentEditId(1), RenderTheme::Sepia);
    assert_ne!(normal, sepia);
}

#[test]
fn collapsed_caret_toggle_focus_escape_seal_coalescing_and_rotated_view_safety() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let limits = ResourceLimits::default();
    let doc = Arc::new(PdfDocument::from_bytes(build_phase3_rich_pdf(), "", &limits).unwrap());
    app.push_document("HciRegress.pdf".into(), None, doc);

    let mut t = 0.0;
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Edit));
    wait_for_edit_extraction(&ctx, &mut app, &mut t);

    let para_id = {
        let tab = app.active_tab_mut().unwrap();
        tab.overlay
            .page_all_text_blocks(PageIndex(0))
            .into_iter()
            .find(|b| b.text.contains("Lead Note:"))
            .unwrap()
            .id
    };
    {
        let tab = app.active_tab_mut().unwrap();
        let block = tab.overlay.text_block(para_id).unwrap().clone();
        tab.selected_edit = Some(SelectedEditObject::Text(para_id));
        // Enter at byte 14 (inside non-bold "Direct canvas...").
        tab.wysiwyg = Some(WysiwygSession::enter(&block, 14, t));
    }
    t += 0.05;
    step_events(&ctx, &mut app, t, Vec::new());

    // 1. Collapsed-caret Ctrl+B MUST persist across subsequent frames!
    t += 0.05;
    step_events(
        &ctx,
        &mut app,
        t,
        vec![Event::Key {
            key: Key::B,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::CTRL,
        }],
    );
    t += 0.05;
    step_events(&ctx, &mut app, t, Vec::new());
    assert!(
        app.active_tab_mut()
            .unwrap()
            .wysiwyg
            .as_ref()
            .unwrap()
            .active_style
            .is_bold(),
        "collapsed-caret Ctrl+B toggle must survive subsequent frames"
    );

    // 2. Typing -> ArrowRight (seals coalescing) -> Typing must create 2 distinct Undo steps!
    t += 0.05;
    step_events(&ctx, &mut app, t, vec![Event::Text("A".into())]);
    t += 0.05;
    step_events(
        &ctx,
        &mut app,
        t,
        vec![Event::Key {
            key: Key::ArrowRight,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
    );
    t += 0.05;
    step_events(&ctx, &mut app, t, vec![Event::Text("B".into())]);
    app.apply(Cmd::Undo);
    t += 0.05;
    step_events(&ctx, &mut app, t, Vec::new());
    {
        let txt = &app
            .active_tab_mut()
            .unwrap()
            .overlay
            .text_block(para_id)
            .unwrap()
            .text;
        assert!(
            txt.contains('A') && !txt.contains("AB"),
            "seal_coalescing on arrow navigation must split Undo steps cleanly: {txt:?}"
        );
    }

    // 3. Typing under 90° rotated reading view must NOT blow out `block.rect.y1`!
    let height_before = app
        .active_tab_mut()
        .unwrap()
        .overlay
        .text_block(para_id)
        .unwrap()
        .rect
        .height();
    app.apply(Cmd::Nav(NavCmd::RotateView(90)));
    t += 0.05;
    step_events(&ctx, &mut app, t, vec![Event::Text("X".into())]);
    let height_after = app
        .active_tab_mut()
        .unwrap()
        .overlay
        .text_block(para_id)
        .unwrap()
        .rect
        .height();
    assert!(
        height_after < height_before + 80.0,
        "rotated 90° view must wrap against unrotated width and never corrupt height ({height_before} -> {height_after})"
    );
    app.apply(Cmd::Nav(NavCmd::RotateView(-90)));

    // 4. Escape while inline editing in Focus Mode (F8) must exit ONLY inline editing, NOT Focus Mode!
    app.apply(Cmd::Pref(PrefCmd::ToggleFocusMode));
    assert!(app.is_focus_mode());
    t += 0.05;
    step_events(
        &ctx,
        &mut app,
        t,
        vec![Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
    );
    assert!(
        app.active_tab_mut().unwrap().wysiwyg.is_none(),
        "Escape must exit inline editing"
    );
    assert!(
        app.is_focus_mode(),
        "Escape exiting inline editing must NOT also exit Focus Mode simultaneously"
    );
}

#[test]
fn edit_guard_banner_detects_signed_and_normal_documents() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx);
    let limits = ResourceLimits::default();
    let doc = Arc::new(PdfDocument::from_bytes(build_phase3_rich_pdf(), "", &limits).unwrap());
    app.push_document("Signed.pdf".into(), None, doc);

    let tab = app.active_tab_mut().unwrap();
    assert!(!should_show_edit_guard_banner(tab, WorkspaceMode::Read));
    assert!(!should_show_edit_guard_banner(tab, WorkspaceMode::Edit));

    tab.signatures = Some(vec![mock_valid_signature("Alice")]);
    assert!(!should_show_edit_guard_banner(tab, WorkspaceMode::Read));
    assert!(should_show_edit_guard_banner(tab, WorkspaceMode::Edit));
}

#[test]
fn edit_inspect_eviction_epoch_and_lazy_image_preview_safety() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let limits = ResourceLimits::default();
    let doc = Arc::new(PdfDocument::from_bytes(build_phase3_rich_pdf(), "", &limits).unwrap());
    app.push_document("InspectSafety.pdf".into(), None, doc);
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Edit));

    // 1. Complete inspection of page 0 and verify `edit_inspect_requested` is cleared
    //    so LRU clean-page eviction never permanently locks out page 0.
    let mut t = 1.0;
    wait_for_edit_extraction(&ctx, &mut app, &mut t);
    {
        let tab = app.active_tab_mut().unwrap();
        assert!(tab.overlay.is_edit_page_inspected(PageIndex(0)));
        assert!(
            !tab.edit_inspect_requested.contains(&PageIndex(0)),
            "completed page must be removed from in-flight edit_inspect_requested"
        );
        // Simulate 33 clean pages inspected so page 0 is evicted by the 32-page clean LRU.
        for p in 1..=33u32 {
            tab.overlay
                .seed_inspected_page(PageIndex(p), Vec::new(), Vec::new());
        }
        assert!(
            !tab.overlay.is_edit_page_inspected(PageIndex(0)),
            "page 0 should be evicted after >32 clean inspected pages"
        );
    }
    // Revisiting page 0 must re-inspect seamlessly!
    wait_for_edit_extraction(&ctx, &mut app, &mut t);
    assert!(
        app.active_tab_mut()
            .unwrap()
            .overlay
            .is_edit_page_inspected(PageIndex(0)),
        "evicted page 0 must re-inspect cleanly on revisit"
    );

    // 2. Epoch bump via `clear_transient_interactions` clears stranded in-flight requests.
    {
        let tab = app.active_tab_mut().unwrap();
        tab.edit_inspect_requested.insert(PageIndex(0));
        tab.clear_transient_interactions();
        assert!(
            tab.edit_inspect_requested.is_empty(),
            "epoch bump must clear in-flight edit_inspect_requested to prevent permanent lockout"
        );
    }

    // 3. Lazy GPU texture promotion from CPU preview & negative caching for corrupt bytes.
    let img_id = rpg_model::ContentEditId(9001);
    let corrupt: Arc<[u8]> = Arc::from(b"not-a-valid-image".as_slice());
    {
        let tab = app.active_tab_mut().unwrap();
        let cpu = Arc::new(egui::ColorImage::from_rgb([2, 2], &[255; 12]));
        tab.cache_edit_image_preview(img_id, None, Some(cpu));
        assert!(
            tab.edit_image_textures.is_empty(),
            "CPU preview caching must not eagerly upload GPU VRAM texture"
        );
        let promoted = tab.get_edit_image_texture(&ctx, img_id, None);
        assert!(
            promoted.is_some(),
            "get_edit_image_texture must lazily promote cached CPU preview to GPU texture"
        );
        // Corrupt replacement bytes must NOT decode synchronously; queues off-thread & caches None.
        assert!(
            tab.get_edit_image_texture(&ctx, img_id, Some(&corrupt))
                .is_none()
        );
        assert_eq!(tab.edit_image_decode_queue.len(), 1);
    }
    for _ in 0..100 {
        t += 0.05;
        step_events(&ctx, &mut app, t, Vec::new());
        if app
            .active_tab_mut()
            .unwrap()
            .edit_image_decode_pending
            .is_empty()
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let tab = app.active_tab_mut().unwrap();
    assert!(
        tab.edit_image_decode_pending.is_empty(),
        "off-thread corrupt image decode must finish and clear pending marker"
    );
    // Calling again must hit the cached `None` failure entry without re-queuing!
    assert!(
        tab.get_edit_image_texture(&ctx, img_id, Some(&corrupt))
            .is_none()
    );
    assert!(
        tab.edit_image_decode_queue.is_empty(),
        "cached decode failure must suppress 60 FPS retry storms"
    );
}
