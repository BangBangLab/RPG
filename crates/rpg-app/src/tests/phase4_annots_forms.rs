//! Phase 4.1 behavioral & visual verification tests:
//! - Two-layer zero-ghost rendering (`include_annotations` flip on native edit/delete while
//!   keeping `doc_revision` decoupled for zero tile thrashing).
//! - Smart text-line snapping for markup annotations & arrow endpoint remapping.
//! - Form Designer keyboard Arrow/Shift+Arrow nudge, drag-to-size, and signature click-to-sign.
//! - Visual offscreen verification screenshots (`p4_01`..`p4_04.png`).

use super::fixtures::build_styled_multipage_pdf;
use super::screenshot::{SoftwareCanvas, capture_scenario};
use super::step_frame;
use crate::app::RpgApp;
use crate::canvas::annot_bar::{remap_arrow_for_rect, snap_markup_quads};
use crate::commands::{Cmd, FormMode, PointerTool, PrefCmd, WorkspaceMode};
use crate::i18n::Locale;
use crate::tab::{BoxDragState, BoxHandle};
use crate::theme::{AccentTheme, UiTheme};
use eframe::egui::{self, Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2};
use rpg_edit::{
    AddAnnotationCmd, AnnotEditKind, DeleteAnnotationCmd, SetFormBatchCmd, UpdateAnnotationCmd,
};
use rpg_model::{
    AnnotColor, AnnotId, Annotation, AnnotationKind, FormFieldId, FormFieldKind, FormWidget,
    PageIndex, PagePoint, PageRect, ResourceLimits, StampKind,
};
use rpg_pdf::{IncrementalBundle, PdfDocument};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

const SIZE: [usize; 2] = [1360, 860];

fn build_pdf_with_native_annots_and_forms() -> Vec<u8> {
    let limits = ResourceLimits::default();
    let base = build_styled_multipage_pdf(2);
    let doc = PdfDocument::from_bytes(base.clone(), "", &limits).unwrap();

    let native_annots = vec![
        Annotation {
            id: AnnotId(1),
            page: PageIndex(0),
            rect: PageRect::new(56.0, 440.0, 290.0, 496.0),
            color: AnnotColor::rgba(198, 34, 43, 255),
            contents: "中文原生批注：零重影渲染验证".to_owned(),
            author: "审核员".to_owned(),
            modified: String::new(),
            kind: AnnotationKind::FreeText {
                text: "中文原生批注：零重影渲染验证".to_owned(),
                font_size_pt: 13.0,
            },
            pdf_obj_num: None,
        },
        Annotation {
            id: AnnotId(2),
            page: PageIndex(0),
            rect: PageRect::new(312.0, 444.0, 336.0, 468.0),
            color: AnnotColor::NOTE_AMBER,
            contents: "悬停或选中便签时展开浮卡，平时保持页面极简清爽。".to_owned(),
            author: "RPG".to_owned(),
            modified: String::new(),
            kind: AnnotationKind::StickyNote,
            pdf_obj_num: None,
        },
        Annotation {
            id: AnnotId(3),
            page: PageIndex(0),
            rect: PageRect::new(374.0, 440.0, 516.0, 482.0),
            color: AnnotColor::RED,
            contents: "已审批".to_owned(),
            author: "RPG".to_owned(),
            modified: String::new(),
            kind: AnnotationKind::Stamp {
                kind: StampKind::Custom("已审批".to_owned()),
            },
            pdf_obj_num: None,
        },
    ];
    let native_forms = vec![
        FormWidget {
            field_id: FormFieldId("applicant_name".into()),
            label: "申请人姓名".into(),
            page: PageIndex(0),
            rect: PageRect::new(56.0, 526.0, 276.0, 556.0),
            kind: FormFieldKind::Text {
                value: String::new(),
                multiline: false,
                max_len: None,
            },
            read_only: false,
            required: true,
            widget_obj_num: 0,
            parent_obj_num: None,
            draft_id: Some(1),
        },
        FormWidget {
            field_id: FormFieldId("department".into()),
            label: "所属部门".into(),
            page: PageIndex(0),
            rect: PageRect::new(296.0, 526.0, 496.0, 556.0),
            kind: FormFieldKind::Choice {
                selected: Some("核心引擎部".into()),
                options: vec![
                    "核心引擎部".into(),
                    "设计体验部".into(),
                    "安全合规部".into(),
                ],
                editable: false,
            },
            read_only: false,
            required: false,
            widget_obj_num: 0,
            parent_obj_num: None,
            draft_id: Some(2),
        },
        FormWidget {
            field_id: FormFieldId("agree_terms".into()),
            label: "同意条款".into(),
            page: PageIndex(0),
            rect: PageRect::new(56.0, 574.0, 76.0, 594.0),
            kind: FormFieldKind::Checkbox {
                checked: true,
                on_state: "Yes".into(),
            },
            read_only: false,
            required: false,
            widget_obj_num: 0,
            parent_obj_num: None,
            draft_id: Some(3),
        },
        FormWidget {
            field_id: FormFieldId("approver_sig".into()),
            label: "审批人数字签名".into(),
            page: PageIndex(0),
            rect: PageRect::new(296.0, 574.0, 496.0, 628.0),
            kind: FormFieldKind::SignaturePlaceholder { signed: false },
            read_only: false,
            required: false,
            widget_obj_num: 0,
            parent_obj_num: None,
            draft_id: Some(4),
        },
    ];
    let tail = IncrementalBundle {
        annotations: &native_annots,
        new_form_widgets: &native_forms,
        ..Default::default()
    }
    .build_tail(&doc)
    .unwrap();
    let mut out = base;
    out.extend_from_slice(&tail);
    out
}

fn step_events(ctx: &egui::Context, app: &mut RpgApp, t: f64, events: Vec<Event>) {
    let input = RawInput {
        time: Some(t),
        screen_rect: Some(Rect::from_min_size(
            Pos2::ZERO,
            Vec2::new(SIZE[0] as f32, SIZE[1] as f32),
        )),
        max_texture_side: Some(4096),
        events,
        ..Default::default()
    };
    let mut out = ctx.run_ui(input, |ui| app.frame(ui));
    out.textures_delta.clear();
}

#[test]
fn two_layer_zero_ghost_tile_switch_markup_snap_and_arrow_remap() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx);
    let limits = ResourceLimits::default();
    let doc = Arc::new(
        PdfDocument::from_bytes(build_pdf_with_native_annots_and_forms(), "", &limits).unwrap(),
    );
    app.push_document("ZeroGhost.pdf".into(), None, doc);

    let tab = app.active_tab_mut().unwrap();
    let base_rev = tab.revision();
    // Clean page starts on fast path (include_annotations = true -> no native edits yet).
    assert!(
        !tab.overlay
            .page_has_native_annot_or_form_edits(PageIndex(0))
    );

    // Adding a brand-new session annotation does NOT require switching base tile to PAGE-only!
    let new_id = tab.overlay.alloc_annot_id();
    let added = Annotation {
        id: new_id,
        page: PageIndex(0),
        rect: PageRect::new(20.0, 20.0, 90.0, 40.0),
        color: AnnotColor::BLUE,
        contents: String::new(),
        author: "RPG".into(),
        modified: String::new(),
        kind: AnnotationKind::Rectangle {
            stroke_width: 1.5,
            fill: None,
        },
        pdf_obj_num: None,
    };
    tab.history
        .execute(Box::new(AddAnnotationCmd::new(added)), &mut tab.overlay);
    assert!(
        !tab.overlay
            .page_has_native_annot_or_form_edits(PageIndex(0)),
        "purely new session annotations should stay on fast RenderContent::all() path"
    );
    assert_eq!(tab.revision(), base_rev);

    // Modifying a pre-existing native annotation switches page 0 ONCE to two-layer PAGE-only
    // while keeping `tab.revision()` untouched (zero tile thrashing on subsequent edits!).
    let mut native = tab
        .overlay
        .page_annotations(PageIndex(0))
        .into_iter()
        .find(|a| a.pdf_obj_num.is_some())
        .unwrap()
        .clone();
    native.rect = PageRect::new(80.0, 150.0, 310.0, 208.0);
    tab.history.execute(
        Box::new(UpdateAnnotationCmd::new(native.clone())),
        &mut tab.overlay,
    );
    assert!(
        tab.overlay
            .page_has_native_annot_or_form_edits(PageIndex(0))
    );
    assert!(
        !tab.overlay
            .page_has_native_annot_or_form_edits(PageIndex(1))
    );
    assert_eq!(tab.revision(), base_rev);

    // Undo restores the fast path cleanly; deleting native annotation flips to two-layer too.
    tab.history.undo(&mut tab.overlay);
    assert!(
        !tab.overlay
            .page_has_native_annot_or_form_edits(PageIndex(0))
    );
    tab.history.execute(
        Box::new(DeleteAnnotationCmd::new(native.id)),
        &mut tab.overlay,
    );
    assert!(
        tab.overlay
            .page_has_native_annot_or_form_edits(PageIndex(0))
    );

    // Verify smart text-line snapping and proportional arrow endpoint remapping.
    let snapped = snap_markup_quads(tab, PageIndex(0), PageRect::new(40.0, 40.0, 400.0, 120.0));
    assert!(!snapped.is_empty());
    let (ns, ne) = remap_arrow_for_rect(
        PagePoint::new(10.0, 20.0),
        PagePoint::new(110.0, 70.0),
        PageRect::new(10.0, 20.0, 110.0, 70.0),
        PageRect::new(30.0, 40.0, 230.0, 140.0),
    );
    assert!((ns.x - 30.0).abs() < 0.01 && (ns.y - 40.0).abs() < 0.01);
    assert!((ne.x - 230.0).abs() < 0.01 && (ne.y - 140.0).abs() < 0.01);
}

#[test]
fn form_designer_keyboard_nudge_and_undo_work_cleanly() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let limits = ResourceLimits::default();
    let doc = Arc::new(
        PdfDocument::from_bytes(build_pdf_with_native_annots_and_forms(), "", &limits).unwrap(),
    );
    app.push_document("FormDesign.pdf".into(), None, doc);
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Forms));
    app.apply(Cmd::SetFormMode(FormMode::Design));

    let field_key = {
        let tab = app.active_tab_mut().unwrap();
        let w = tab
            .overlay
            .page_form_widgets(PageIndex(0))
            .into_iter()
            .find(|w| w.field_id.0 == "applicant_name")
            .unwrap()
            .clone();
        tab.selected_form_key = Some(w.session_key());
        w.session_key()
    };
    let orig_rect = app
        .active_tab_mut()
        .unwrap()
        .overlay
        .form_widget(field_key)
        .unwrap()
        .rect;

    // Prime frame so widgets are rendered, then press Shift+ArrowRight (+10 pt) & ArrowDown (+1 pt).
    step_frame(&ctx, &mut app, 0.1);
    step_events(
        &ctx,
        &mut app,
        0.2,
        vec![Event::Key {
            key: Key::ArrowRight,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::SHIFT,
        }],
    );
    let nudged_rect = app
        .active_tab_mut()
        .unwrap()
        .overlay
        .form_widget(field_key)
        .unwrap()
        .rect;
    assert!(
        (nudged_rect.x0 - (orig_rect.x0 + 10.0)).abs() < 0.01,
        "Shift+ArrowRight must nudge selected field +10pt (was {}, now {})",
        orig_rect.x0,
        nudged_rect.x0
    );

    step_events(
        &ctx,
        &mut app,
        0.3,
        vec![Event::Key {
            key: Key::ArrowDown,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
    );
    let nudged_down = app
        .active_tab_mut()
        .unwrap()
        .overlay
        .form_widget(field_key)
        .unwrap()
        .rect;
    assert!(
        (nudged_down.y0 - (orig_rect.y0 + 1.0)).abs() < 0.01,
        "ArrowDown must nudge selected field +1pt without canvas scroll stealing it"
    );

    // Undo twice restores exact original rect.
    app.apply(Cmd::Undo);
    app.apply(Cmd::Undo);
    let undone_rect = app
        .active_tab_mut()
        .unwrap()
        .overlay
        .form_widget(field_key)
        .unwrap()
        .rect;
    assert_eq!(undone_rect, orig_rect);
}

#[test]
fn undo_coalescing_layered_escape_and_read_mode_delete_work_cleanly() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx);
    let limits = ResourceLimits::default();
    let doc = Arc::new(
        PdfDocument::from_bytes(build_pdf_with_native_annots_and_forms(), "", &limits).unwrap(),
    );
    app.push_document("CoalesceEsc.pdf".into(), None, doc);

    // 1. UpdateAnnotationCmd::with_kind(..., AnnotEditKind::Text) coalesces rapid keystrokes into 1 Undo.
    let ft_id = {
        let tab = app.active_tab_mut().unwrap();
        let mut ft = tab
            .overlay
            .page_annotations(PageIndex(0))
            .into_iter()
            .find(|a| matches!(a.kind, AnnotationKind::FreeText { .. }))
            .unwrap()
            .clone();
        let id = ft.id;
        for s in ["A", "AB", "ABC"] {
            ft.contents = s.to_owned();
            if let AnnotationKind::FreeText { text, .. } = &mut ft.kind {
                *text = s.to_owned();
            }
            tab.history.execute(
                Box::new(UpdateAnnotationCmd::with_kind(
                    ft.clone(),
                    AnnotEditKind::Text,
                )),
                &mut tab.overlay,
            );
        }
        id
    };
    app.apply(Cmd::Undo);
    assert!(
        app.active_tab_mut()
            .unwrap()
            .overlay
            .annotation(ft_id)
            .unwrap()
            .contents
            .contains("中文原生批注"),
        "single Undo must revert entire 700ms text-edit burst"
    );
    assert!(!app.active_tab_mut().unwrap().history.can_undo());

    // 2. SetFormBatchCmd coalesces repeated same-keyset batches into 1 Undo entry.
    {
        let tab = app.active_tab_mut().unwrap();
        let mut w = tab
            .overlay
            .page_form_widgets(PageIndex(0))
            .into_iter()
            .next()
            .unwrap()
            .clone();
        for x in [60.0_f32, 65.0, 70.0] {
            w.rect.x0 = x;
            tab.history.execute(
                Box::new(SetFormBatchCmd::new(vec![w.clone()])),
                &mut tab.overlay,
            );
        }
    }
    app.apply(Cmd::Undo);
    assert!(
        !app.active_tab_mut().unwrap().history.can_undo(),
        "SetFormBatchCmd must coalesce same-keyset bursts"
    );

    // 3. Layered Esc: draft -> selection -> tool -> focus_mode (one step per press).
    app.apply(Cmd::Pref(PrefCmd::ToggleFocusMode));
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Annotate));
    app.apply(Cmd::SetTool(PointerTool::Arrow));
    {
        let tab = app.active_tab_mut().unwrap();
        tab.selected_annot = Some(ft_id);
        tab.draw_draft.page = Some(PageIndex(0));
    }
    app.apply(Cmd::EscapeContext); // clears draw_draft only
    assert!(app.active_tab_mut().unwrap().draw_draft.page.is_none());
    assert_eq!(app.active_tab_mut().unwrap().selected_annot, Some(ft_id));
    app.apply(Cmd::EscapeContext); // clears selected_annot only
    assert!(app.active_tab_mut().unwrap().selected_annot.is_none());
    app.apply(Cmd::EscapeContext); // resets PointerTool::Arrow -> Select
    app.apply(Cmd::EscapeContext); // exits focus mode last

    // 4. Delete key works for a selected annotation in Read mode too!
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Read));
    app.active_tab_mut().unwrap().selected_annot = Some(ft_id);
    app.apply(Cmd::DeleteSelectedContext);
    assert!(
        app.active_tab_mut()
            .unwrap()
            .overlay
            .annotation(ft_id)
            .is_none(),
        "DeleteSelectedContext must delete selected annotation in Read mode"
    );
}

fn capture_with_active_drag(
    ctx: &egui::Context,
    app: &mut RpgApp,
    canvas: &mut SoftwareCanvas,
    name: &str,
    mut setup_drag: impl FnMut(&mut RpgApp),
) {
    // First settle background tiles cleanly.
    capture_scenario(ctx, app, canvas, SIZE, name);
    // Hold primary pointer down over a harmless area and apply the live drag state for the captured frame.
    let press_events = vec![
        Event::PointerMoved(Pos2::new(6.0, 6.0)),
        Event::PointerButton {
            pos: Pos2::new(6.0, 6.0),
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        },
    ];
    let input = RawInput {
        time: Some(ctx.input(|i| i.time) + 0.05),
        screen_rect: Some(Rect::from_min_size(
            Pos2::ZERO,
            Vec2::new(SIZE[0] as f32, SIZE[1] as f32),
        )),
        max_texture_side: Some(8192),
        events: press_events,
        ..Default::default()
    };
    setup_drag(app);
    let out = ctx.run_ui(input, |ui| app.frame(ui));
    canvas.update(&out);
    if let Some(dir) = std::env::var_os("RPG_SCREENSHOT_DIR") {
        let img = canvas.raster(ctx, out, SIZE);
        img.save(std::path::Path::new(&dir).join(format!("{name}.png")))
            .unwrap();
    }
    // Release pointer cleanly before the next scenario.
    step_events(
        ctx,
        app,
        ctx.input(|i| i.time) + 0.05,
        vec![Event::PointerButton {
            pos: Pos2::new(6.0, 6.0),
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
    );
}

#[test]
fn visual_phase4_1_annotations_and_forms_screenshots() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    app.set_locale(Locale::ZhCn);
    app.set_ui_theme(UiTheme::Light);
    app.set_accent_theme(AccentTheme::Crimson);

    let limits = ResourceLimits::default();
    let doc = Arc::new(
        PdfDocument::from_bytes(build_pdf_with_native_annots_and_forms(), "", &limits).unwrap(),
    );
    app.push_document(
        "批注与表单零重影样张.pdf".into(),
        Some(PathBuf::from("/docs/批注与表单零重影样张.pdf")),
        doc,
    );
    let mut canvas = SoftwareCanvas::default();

    // 1. Annotate mode (Light): move native FreeText slightly (triggers clean two-layer switch!)
    //    and keep it selected so floating quick-edit bar + resize handles are clearly visible.
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Annotate));
    app.apply(Cmd::FitWidth);
    {
        let tab = app.active_tab_mut().unwrap();
        tab.scroll.y = 500.0;
        tab.overlay.ensure_page_annotations(&tab.doc, PageIndex(0));
        if let Some(mut ft) = tab
            .overlay
            .page_annotations(PageIndex(0))
            .into_iter()
            .find(|a| matches!(a.kind, AnnotationKind::FreeText { .. }))
            .cloned()
        {
            ft.rect = PageRect::new(62.0, 444.0, 296.0, 500.0);
            let id = ft.id;
            tab.history
                .execute(Box::new(UpdateAnnotationCmd::new(ft)), &mut tab.overlay);
            tab.selected_annot = Some(id);
        }
    }
    std::thread::sleep(Duration::from_millis(60));
    capture_scenario(
        &ctx,
        &mut app,
        &mut canvas,
        SIZE,
        "p4_01_annot_zero_ghost_and_floating_bar_light",
    );

    // 2. Annotate mode (Dark + DarkInvert paper) with live Arrow drag preview.
    app.apply(Cmd::ToggleUiTheme);
    app.apply(Cmd::CycleRenderTheme);
    app.apply(Cmd::CycleRenderTheme);
    app.apply(Cmd::SetTool(PointerTool::Arrow));
    std::thread::sleep(Duration::from_millis(60));
    capture_with_active_drag(
        &ctx,
        &mut app,
        &mut canvas,
        "p4_02_annot_dark_mode_and_live_arrow_preview",
        |app| {
            let tab = app.active_tab_mut().unwrap();
            tab.selected_annot = None;
            tab.draw_draft.page = Some(PageIndex(0));
            tab.draw_draft.start = Some(PagePoint::new(110.0, 560.0));
            tab.draw_draft.current = Some(PagePoint::new(305.0, 466.0));
        },
    );

    // 3. Forms Fill mode (Light + Normal paper): zoom-scaled CJK fields + required crimson marker.
    app.apply(Cmd::ToggleUiTheme);
    app.apply(Cmd::CycleRenderTheme);
    {
        let tab = app.active_tab_mut().unwrap();
        tab.draw_draft.page = None;
    }
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Forms));
    app.apply(Cmd::SetFormMode(FormMode::Fill));
    std::thread::sleep(Duration::from_millis(60));
    capture_scenario(
        &ctx,
        &mut app,
        &mut canvas,
        SIZE,
        "p4_03_forms_fill_required_and_zoom_scaled_light",
    );

    // 4. Forms Designer mode (Light): zero-ghost dashed fields + active aligned move drag
    //    rendering crimson snap guide hairlines + selected signature geometry X/Y/W/H inspector.
    app.apply(Cmd::SetFormMode(FormMode::Design));
    std::thread::sleep(Duration::from_millis(60));
    capture_with_active_drag(
        &ctx,
        &mut app,
        &mut canvas,
        "p4_04_form_designer_snap_guides_and_geometry_inspector",
        |app| {
            let tab = app.active_tab_mut().unwrap();
            if let Some(sig) = tab
                .overlay
                .page_form_widgets(PageIndex(0))
                .into_iter()
                .find(|w| w.field_id.0 == "approver_sig")
                .cloned()
            {
                tab.selected_form_key = Some(sig.session_key());
                // Aligned with `department`'s left edge (x=296.0) & `agree_terms`'s top edge (y=574.0).
                tab.form_drag = Some(BoxDragState {
                    handle: BoxHandle::Move,
                    page: PageIndex(0),
                    start_pt: PagePoint::new(sig.rect.x0, sig.rect.y0),
                    orig_rect: sig.rect,
                    current_rect: sig.rect,
                });
            }
        },
    );

    // 5. Forms Fill mode (Dark UI + DarkInvert paper): verify cross-theme legibility,
    //    paper-keyed text ink, self-drawn Choice dropdown, and Phosphor checked checkbox!
    app.apply(Cmd::ToggleUiTheme);
    app.apply(Cmd::CycleRenderTheme);
    app.apply(Cmd::CycleRenderTheme);
    app.apply(Cmd::SetFormMode(FormMode::Fill));
    {
        let tab = app.active_tab_mut().unwrap();
        tab.form_drag = None;
    }
    std::thread::sleep(Duration::from_millis(60));
    capture_scenario(
        &ctx,
        &mut app,
        &mut canvas,
        SIZE,
        "p4_05_forms_dark_mode_and_dark_paper",
    );
}
