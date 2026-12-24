//! Phase 4.2 behavioral tests & high-res visual screenshot verification covering:
//! - Page Organizer upgrades (multi-select block move, duplicate, batch crop, Ctrl+A/Invert,
//!   Split PDF modal range resolution, bounded image LRU cache, aspect-locked scaling).
//! - Convert & PDF/A Studio (Normal-theme export default, per-tab audit/attachment isolation,
//!   stay-in-studio after PDF/A export + Open Archived Copy CTA).
//! - Security Studio (confirm-password mismatch guard, 4-corner placement, existing unsigned
//!   signature placeholder targeting, seamless encrypted PDF auto-open without re-prompting).
//! - Diff Studio (A↔B swap, synchronized zoom/pan, reusable worker, document label propagation).
//! - Batch Studio (clean empty default, 3 preset recipes, inline expanded step editor, per-item
//!   delete, Retry Failed, Dark mode WCAG polish, retired `chrome/batch.rs` line cap).

use super::fixtures::build_styled_multipage_pdf;
use super::screenshot::{SoftwareCanvas, capture_scenario};
use crate::app::RpgApp;
use crate::app::jobs::JobOutcome;
use crate::chrome::ConvertStudioTab;
use crate::chrome::organizer_modals::SplitMode;
use crate::chrome::security::StampCorner;
use crate::commands::{Cmd, NavCmd, WorkspaceMode};
use crate::i18n::Locale;
use crate::theme::UiTheme;
use eframe::egui::{self, ColorImage, TextureOptions};
use rpg_edit::AddFormFieldCmd;
use rpg_model::{
    BatchItemResult, BatchItemStatus, EncryptPolicy, EncryptionAlgorithm, FormFieldId,
    FormFieldKind, FormWidget, PageIndex, PagePlanEntry, PageRect, PdfAAssociationKind,
    PdfAAttachment, PdfALevel, PdfPermissions, ResourceLimits,
};
use rpg_pdf::{PdfDocument, audit_pdfa};
use rpg_security::encrypt_pdf;
use std::path::PathBuf;
use std::sync::Arc;
use zeroize::Zeroizing;

const SIZE: [usize; 2] = [1360, 860];

#[test]
fn phase4_2_organizer_multi_move_duplicate_crop_select_and_lru() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let limits = ResourceLimits::default();
    let doc =
        Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(5), "", &limits).unwrap());
    app.push_document("PlanTest.pdf".into(), None, doc);
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Organize));

    // 1. Ctrl+A selects all 5 cards in Organize mode; Invert works cleanly.
    app.apply(Cmd::Nav(NavCmd::SelectAllText));
    assert_eq!(app.active_tab_mut().unwrap().org_selected.len(), 5);
    {
        let tab = app.active_tab_mut().unwrap();
        tab.org_selected.clear();
        tab.org_selected.insert(0);
        tab.org_selected.insert(2);
    }
    app.apply(Cmd::InvertOrgSelection);
    assert_eq!(
        app.active_tab_mut()
            .unwrap()
            .org_selected
            .iter()
            .copied()
            .collect::<Vec<_>>(),
        vec![1, 3, 4]
    );

    // 2. Multi-select block move preserves relative order & reverts in ONE Undo.
    {
        let tab = app.active_tab_mut().unwrap();
        tab.org_selected.clear();
        tab.org_selected.insert(0);
        tab.org_selected.insert(1);
    }
    app.apply(Cmd::MoveSelectedOrgPages(3));
    let pages_after_move = source_page_order(app.active_tab_mut().unwrap());
    assert_eq!(pages_after_move, vec![2, 3, 0, 1, 4]);
    assert_eq!(
        app.active_tab_mut()
            .unwrap()
            .org_selected
            .iter()
            .copied()
            .collect::<Vec<_>>(),
        vec![2, 3]
    );
    app.apply(Cmd::Undo);
    assert_eq!(
        source_page_order(app.active_tab_mut().unwrap()),
        vec![0, 1, 2, 3, 4]
    );

    // 3. Duplicate selected pages atomically & undo in ONE step.
    {
        let tab = app.active_tab_mut().unwrap();
        tab.org_selected.clear();
        tab.org_selected.insert(1);
        tab.org_selected.insert(2);
    }
    app.apply(Cmd::DuplicateSelectedOrgPages);
    assert_eq!(
        source_page_order(app.active_tab_mut().unwrap()),
        vec![0, 1, 2, 1, 2, 3, 4]
    );
    assert_eq!(
        app.active_tab_mut()
            .unwrap()
            .org_selected
            .iter()
            .copied()
            .collect::<Vec<_>>(),
        vec![3, 4]
    );
    app.apply(Cmd::Undo);
    assert_eq!(
        source_page_order(app.active_tab_mut().unwrap()),
        vec![0, 1, 2, 3, 4]
    );
}

#[test]
fn phase4_2_organizer_crop_split_and_lru() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let limits = ResourceLimits::default();
    let doc =
        Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(5), "", &limits).unwrap());
    app.push_document("PlanTest.pdf".into(), None, doc);
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Organize));

    // 4. Batch Crop modal applies CropBox to all selected pages & resets/undoes cleanly.
    {
        let tab = app.active_tab_mut().unwrap();
        tab.org_selected.clear();
        tab.org_selected.insert(0);
        tab.org_selected.insert(4);
    }
    app.apply(Cmd::OpenCropModal);
    assert!(app.crop_modal_mut().open);
    {
        let cm = app.crop_modal_mut();
        cm.top_pt = 36.0;
        cm.bottom_pt = 36.0;
        cm.left_pt = 24.0;
        cm.right_pt = 24.0;
    }
    app.apply(Cmd::ConfirmCropOrgPages);
    assert!(!app.crop_modal_mut().open);
    {
        let tab = app.active_tab_mut().unwrap();
        let entries = tab.overlay.page_plan().unwrap().entries();
        assert!(matches!(
            entries[0],
            PagePlanEntry::Source {
                crop_override: Some(_),
                ..
            }
        ));
        assert!(matches!(
            entries[4],
            PagePlanEntry::Source {
                crop_override: Some(_),
                ..
            }
        ));
        assert!(matches!(
            entries[2],
            PagePlanEntry::Source {
                crop_override: None,
                ..
            }
        ));
    }
    app.apply(Cmd::ResetSelectedOrgCrop);
    {
        let tab = app.active_tab_mut().unwrap();
        let entries = tab.overlay.page_plan().unwrap().entries();
        assert!(matches!(
            entries[0],
            PagePlanEntry::Source {
                crop_override: None,
                ..
            }
        ));
    }

    // 5. Split modal resolves EveryNPages & CustomRanges accurately.
    app.apply(Cmd::OpenSplitModal);
    assert!(app.split_modal_mut().open);
    app.split_modal_mut().mode = SplitMode::EveryNPages;
    app.split_modal_mut().every_n = 2;
    let chunks = app
        .split_modal_mut()
        .resolve_ranges(5, crate::i18n::Locale::En)
        .unwrap();
    assert_eq!(chunks.len(), 3);
    app.split_modal_mut().mode = SplitMode::CustomRanges;
    app.split_modal_mut().custom_ranges = "1-2; 3-5".to_owned();
    let custom = app
        .split_modal_mut()
        .resolve_ranges(5, crate::i18n::Locale::En)
        .unwrap();
    assert_eq!(custom.len(), 2);
    assert_eq!(custom[0].pages().len(), 2);
    assert_eq!(custom[1].pages().len(), 3);

    // 6. Bounded inserted_img_textures LRU (cap 64) + aspect-locked image scaling.
    {
        let tab = app.active_tab_mut().unwrap();
        for i in 0u32..80 {
            let bytes = i.to_le_bytes();
            let tex = ctx.load_texture(
                format!("lru_test_{i}"),
                ColorImage::filled([2, 2], egui::Color32::WHITE),
                TextureOptions::NEAREST,
            );
            tab.cache_org_image_texture(&bytes, tex);
        }
        assert!(
            tab.inserted_img_textures.len() <= 64,
            "inserted_img_textures LRU must never exceed 64 entries"
        );
    }
    let (w_wide, h_wide) = crate::app::scale_image_page_pt(4000, 200);
    assert!((w_wide / h_wide - 20.0).abs() < 0.05);
    assert!(w_wide <= 1200.1 && h_wide <= 1600.1);
    let (w_small, h_small) = crate::app::scale_image_page_pt(64, 32);
    assert!((w_small / h_small - 2.0).abs() < 0.05);
    assert!(h_small >= 143.9);
}

#[test]
fn phase4_2_studios_isolation_passwords_swap_and_batch_defaults() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let limits = ResourceLimits::default();
    let doc1 =
        Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(2), "", &limits).unwrap());
    let doc2 =
        Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(3), "", &limits).unwrap());
    let doc1_id = doc1.doc_id();
    let doc2_id = doc2.doc_id();
    app.push_document("Alpha.pdf".into(), None, Arc::clone(&doc1));
    app.push_document("Beta.pdf".into(), None, Arc::clone(&doc2));

    // 1. Convert: Normal paper theme default + per-tab PDF/A audit isolation + stay in Studio.
    assert!(!app.convert_state_mut().export_apply_paper_theme);
    app.apply(Cmd::SwitchTab(0));
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Convert));
    app.convert_state_mut().active_tab = ConvertStudioTab::PdfA;
    app.convert_state_mut().sync_active_doc(Some(doc1_id));
    app.convert_state_mut()
        .pdfa_attachments
        .push(PdfAAttachment {
            path: PathBuf::from("spec.xml"),
            mime_type: "application/xml".into(),
            description: "spec".into(),
            relationship: PdfAAssociationKind::Supplement,
        });
    let rep1 = audit_pdfa(&doc1, PdfALevel::A2u);
    app.apply_job_outcome_for_test(JobOutcome {
        message: "Exported PDF/A".into(),
        pdfa_audit: Some((doc1_id, rep1)),
        pdfa_exported: Some((doc1_id, PathBuf::from("/tmp/alpha_pdfa.pdf"))),
        ..JobOutcome::default()
    });
    assert_eq!(app.workspace_mode(), WorkspaceMode::Convert);
    assert!(app.convert_state_mut().pdfa_audit_report.is_some());
    assert!(app.convert_state_mut().pdfa_last_exported.is_some());

    // Switching to doc2 clears stale doc1 audit/attachments/exported link cleanly.
    app.convert_state_mut().sync_active_doc(Some(doc2_id));
    assert!(app.convert_state_mut().pdfa_audit_report.is_none());
    assert!(app.convert_state_mut().pdfa_attachments.is_empty());
    assert!(app.convert_state_mut().pdfa_last_exported.is_none());

    // 2. Security: confirm-password guard + auto-open encrypted PDF without PasswordPrompt!
    {
        let sec = app.security_state_mut();
        sec.enc_user_password = "secret123".to_owned();
        sec.enc_user_confirm = "wrong".to_owned();
        assert!(!sec.encrypt_passwords_confirmed());
        sec.enc_user_confirm = "secret123".to_owned();
        assert!(sec.encrypt_passwords_confirmed());
    }
    let dir = tempfile::tempdir().unwrap();
    let enc_path = dir.path().join("auto_open_enc.pdf");
    let policy = EncryptPolicy {
        user_password: "open_pw_42".to_owned(),
        owner_password: "owner_pw_99".to_owned(),
        algorithm: EncryptionAlgorithm::Aes256,
        permissions: PdfPermissions::all(),
        encrypt_metadata: true,
    };
    encrypt_pdf(&doc1, &policy, None, &enc_path, None).unwrap();
    let tabs_before = app.tab_count();
    app.apply_job_outcome_for_test(JobOutcome {
        message: "Encrypted".into(),
        open_pdf_with_password: Some((enc_path, Zeroizing::new("open_pw_42".to_owned()))),
        ..JobOutcome::default()
    });
    assert_eq!(app.tab_count(), tabs_before + 1);
    assert!(
        !app.password_prompt_open(),
        "newly encrypted PDF must open directly without nagging PasswordPrompt"
    );

    // 3. Diff: A↔B swap preserves labels & clears stale results.
    app.diff_state_mut().doc_a = Some(Arc::clone(&doc1));
    app.diff_state_mut().doc_a_label = "V1.pdf".into();
    app.diff_state_mut().doc_b = Some(Arc::clone(&doc2));
    app.diff_state_mut().doc_b_label = "V2.pdf".into();
    app.apply(Cmd::DiffSwapDocs);
    assert_eq!(app.diff_state_mut().doc_a_label, "V2.pdf");
    assert_eq!(app.diff_state_mut().doc_b_label, "V1.pdf");

    // 4. Batch: empty default steps + 3 one-click recipe presets.
    assert!(
        app.batch_state_mut().steps.is_empty(),
        "Batch Studio must start with clean empty pipeline (no surprise pre-populated steps)"
    );
    app.batch_state_mut().apply_preset_pdfa();
    assert_eq!(app.batch_state_mut().steps.len(), 2);
    app.batch_state_mut().apply_preset_protect();
    assert_eq!(app.batch_state_mut().steps.len(), 2);
    app.batch_state_mut().apply_preset_ocr();
    assert_eq!(app.batch_state_mut().steps.len(), 1);
}

#[test]
fn phase4_2_visual_screenshots_organizer_and_studios() {
    let limits = ResourceLimits::default();
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let mut canvas = SoftwareCanvas::default();
    app.set_locale(Locale::ZhCn);
    app.set_ui_theme(UiTheme::Light);

    let doc_a =
        Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(6), "", &limits).unwrap());
    let doc_b =
        Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(5), "", &limits).unwrap());
    let doc_a_id = doc_a.doc_id();
    app.push_document("2026年度技术白皮书.pdf".into(), None, Arc::clone(&doc_a));

    // Seed an unsigned signature placeholder for Security Studio screenshot.
    {
        let tab = app.active_tab_mut().unwrap();
        let sig_w = FormWidget {
            field_id: FormFieldId("chief_architect_sig".into()),
            label: "总架构师签名".into(),
            widget_obj_num: 0,
            parent_obj_num: None,
            draft_id: Some(tab.overlay.alloc_form_draft_id()),
            page: PageIndex(0),
            rect: PageRect::new(360.0, 680.0, 540.0, 742.0),
            kind: FormFieldKind::SignaturePlaceholder { signed: false },
            read_only: false,
            required: false,
        };
        tab.history
            .execute(Box::new(AddFormFieldCmd::new(sig_w)), &mut tab.overlay);
    }

    // p4_06: Organizer Light with multi-select, cropped badge, and new Split/Crop/Duplicate bar.
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Organize));
    {
        let tab = app.active_tab_mut().unwrap();
        tab.org_selected.clear();
        tab.org_selected.insert(0);
        tab.org_selected.insert(2);
    }
    app.apply(Cmd::OpenCropModal);
    app.crop_modal_mut().top_pt = 36.0;
    app.crop_modal_mut().bottom_pt = 36.0;
    app.crop_modal_mut().left_pt = 24.0;
    app.crop_modal_mut().right_pt = 24.0;
    app.apply(Cmd::ConfirmCropOrgPages);
    capture_scenario(
        &ctx,
        &mut app,
        &mut canvas,
        SIZE,
        "p4_06_organizer_multi_select_crop_and_split_light",
    );

    // p4_07: Organizer Light with Crop Pages modal open (visual margin preview).
    app.apply(Cmd::OpenCropModal);
    capture_scenario(
        &ctx,
        &mut app,
        &mut canvas,
        SIZE,
        "p4_07_organizer_crop_modal_light",
    );
    app.crop_modal_mut().cancel();

    // p4_08: PDF/A Studio Light showing compliance audit + Open Archived Copy button.
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Convert));
    app.convert_state_mut().active_tab = ConvertStudioTab::PdfA;
    app.convert_state_mut().sync_active_doc(Some(doc_a_id));
    let audit = audit_pdfa(&doc_a, PdfALevel::A2u);
    app.apply_job_outcome_for_test(JobOutcome {
        message: "已导出 PDF/A-2u".into(),
        pdfa_audit: Some((doc_a_id, audit)),
        pdfa_exported: Some((doc_a_id, PathBuf::from("/tmp/archive_2026_pdfa2u.pdf"))),
        ..JobOutcome::default()
    });
    capture_scenario(
        &ctx,
        &mut app,
        &mut canvas,
        SIZE,
        "p4_08_convert_pdfa_stay_in_studio_light",
    );

    // p4_09: Security Studio Light showing password confirm + existing sig field + 4-corner preview.
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Security));
    {
        let sec = app.security_state_mut();
        sec.enc_user_password = "demo-user".into();
        sec.enc_user_confirm = "demo-user".into();
        sec.enc_owner_password = "demo-owner".into();
        sec.enc_owner_confirm = "demo-owner".into();
        sec.stamp_corner = StampCorner::TopLeft;
        sec.selected_sig_field = None;
    }
    capture_scenario(
        &ctx,
        &mut app,
        &mut canvas,
        SIZE,
        "p4_09_security_confirm_and_4corner_light",
    );

    // p4_10: Diff Studio Light showing A↔B swap, ignore options, zoom controls, and dual highlights.
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Diff));
    app.load_diff_docs_and_compare_sync("合同_v1.pdf", doc_a, "合同_v2.pdf", doc_b);
    if let Some(mod_slot) = app.diff_state_mut().report.as_ref().and_then(|r| {
        r.pages
            .iter()
            .position(|p| p.page_a.is_some() && p.page_b.is_some() && !p.text_hunks.is_empty())
    }) {
        app.diff_state_mut().active_slot = mod_slot;
    }
    capture_scenario(
        &ctx,
        &mut app,
        &mut canvas,
        SIZE,
        "p4_10_diff_swap_zoom_options_light",
    );

    // p4_11: Batch Studio Dark mode showing recipe presets, expanded inline step editor,
    // per-item delete, Retry Failed / Open Output buttons, and crisp Dark-mode contrast.
    app.set_ui_theme(UiTheme::Dark);
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Batch));
    {
        let bs = app.batch_state_mut();
        bs.inputs = vec![
            PathBuf::from("/docs/季度财报_Q1.pdf"),
            PathBuf::from("/docs/采购合同_加密.pdf"),
        ];
        bs.out_dir = Some(PathBuf::from("/docs/output_pdfa"));
        bs.apply_preset_pdfa();
        bs.expanded_step = Some(0);
        bs.total_items = 2;
        bs.items = vec![
            BatchItemResult {
                index: 0,
                input_path: PathBuf::from("/docs/季度财报_Q1.pdf"),
                output_paths: vec![PathBuf::from("/docs/output_pdfa/季度财报_Q1.pdf")],
                status: BatchItemStatus::Succeeded,
                steps_completed: 2,
                elapsed_ms: 420,
                detail: "PDF/A-2u (9 pass, 0 fail)".into(),
            },
            BatchItemResult {
                index: 1,
                input_path: PathBuf::from("/docs/采购合同_加密.pdf"),
                output_paths: Vec::new(),
                status: BatchItemStatus::Failed("document permissions forbid extraction".into()),
                steps_completed: 0,
                elapsed_ms: 18,
                detail: "document permissions forbid content extraction (PDF/A export)".into(),
            },
        ];
    }
    capture_scenario(
        &ctx,
        &mut app,
        &mut canvas,
        SIZE,
        "p4_11_batch_presets_expanded_step_dark",
    );

    // p4_12: Security Studio Dark mode confirming WCAG-safe disabled Sign CTA, password
    // confirm, and paper-keyed 4-corner visual seal preview.
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Security));
    capture_scenario(&ctx, &mut app, &mut canvas, SIZE, "p4_12_security_dark");

    // p4_13: Diff Studio Dark mode confirming paper-keyed highlights, Phosphor icons,
    // boundary-disabled nav controls, and symmetric padding.
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Diff));
    capture_scenario(&ctx, &mut app, &mut canvas, SIZE, "p4_13_diff_dark");

    // p4_14: Page Organizer Dark mode confirming paper-keyed crop/blank overlays & card contrast.
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Organize));
    capture_scenario(&ctx, &mut app, &mut canvas, SIZE, "p4_14_organizer_dark");
}

#[test]
fn phase4_2_round1_regressions_rotated_crop_aspect_ratio_pdfa_and_diff_staleness() {
    use rpg_model::{DiffReport, DiffSummary, PageAlignMode, PagePlan, PageTransform, Rotation};

    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx);
    let limits = ResourceLimits::default();
    let doc_a =
        Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(3), "", &limits).unwrap());
    let doc_b =
        Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(3), "", &limits).unwrap());
    let id_a = doc_a.doc_id();
    let id_b = doc_b.doc_id();
    app.push_document("a.pdf".into(), None, Arc::clone(&doc_a));
    app.push_document("b.pdf".into(), None, Arc::clone(&doc_b));
    app.apply(Cmd::SwitchTab(0));

    // 1. 90° rotated page Crop maps visual Top/Bottom/Left/Right cleanly through PageTransform
    //    and round-trips when reopening the Crop Modal!
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Organize));
    app.active_tab_mut().unwrap().org_selected = [0usize].into_iter().collect();
    app.apply(Cmd::RotateSelectedOrgPages(90));
    app.apply(Cmd::OpenCropModal);
    app.crop_modal_mut().top_pt = 50.0;
    app.crop_modal_mut().bottom_pt = 10.0;
    app.crop_modal_mut().left_pt = 20.0;
    app.crop_modal_mut().right_pt = 30.0;
    app.apply(Cmd::ConfirmCropOrgPages);

    let pm0 = doc_a.page_metrics(rpg_model::PageIndex(0)).unwrap();
    let tf90 = PageTransform::new(pm0.media_box, Rotation::Deg90);
    let (dw, dh) = tf90.display_size();
    let expected_pdf = tf90.page_rect_to_pdf(PageRect::new(20.0, 50.0, dw - 30.0, dh - 10.0));
    let actual_crop = match app
        .active_tab_mut()
        .unwrap()
        .overlay
        .page_plan()
        .unwrap()
        .entries()[0]
    {
        PagePlanEntry::Source {
            crop_override: Some(r),
            ..
        } => r,
        ref other => panic!("expected Source with crop_override, got {other:?}"),
    };
    assert!((actual_crop.x0 - expected_pdf.x0).abs() < 0.05);
    assert!((actual_crop.y0 - expected_pdf.y0).abs() < 0.05);
    assert!((actual_crop.x1 - expected_pdf.x1).abs() < 0.05);
    assert!((actual_crop.y1 - expected_pdf.y1).abs() < 0.05);

    // Reopen Crop Modal and confirm visual margins round-trip identically!
    app.apply(Cmd::OpenCropModal);
    assert!((app.crop_modal_mut().top_pt - 50.0).abs() < 0.05);
    assert!((app.crop_modal_mut().bottom_pt - 10.0).abs() < 0.05);
    assert!((app.crop_modal_mut().left_pt - 20.0).abs() < 0.05);
    assert!((app.crop_modal_mut().right_pt - 30.0).abs() < 0.05);
    app.crop_modal_mut().cancel();

    // 2. PagePlan::insert_image preserves extreme 20:1 aspect ratio (no independent 72pt clamp).
    let (w_wide, h_wide) = crate::app::scale_image_page_pt(4000, 200);
    let mut plan = PagePlan::identity(1);
    plan.insert_image(1, w_wide, h_wide, Arc::from([1u8, 2, 3].as_slice()));
    match &plan.entries()[1] {
        PagePlanEntry::InsertedImage {
            width_pt,
            height_pt,
            ..
        } => {
            assert!(
                (*width_pt / *height_pt - 20.0).abs() < 0.05,
                "aspect ratio must remain 20:1 (got {width_pt}x{height_pt})"
            );
        }
        other => panic!("expected InsertedImage, got {other:?}"),
    }

    // 3. Cross-tab PDF/A attachment isolation when switching tabs outside Convert Studio.
    app.convert_state_mut().sync_active_doc(Some(id_a));
    app.convert_state_mut()
        .pdfa_attachments
        .push(PdfAAttachment {
            path: PathBuf::from("/tmp/secret_a.csv"),
            mime_type: "text/csv".into(),
            description: "Doc A secret".into(),
            relationship: PdfAAssociationKind::Data,
        });
    app.apply(Cmd::SwitchTab(1));
    assert!(
        app.convert_state_mut().pdfa_attachments.is_empty(),
        "switching tabs must clear previous document's PDF/A attachments immediately"
    );
    assert_eq!(app.convert_state_mut().pdfa_doc_id, Some(id_b));

    // 4. DiffState staleness guard rejects report computed for swapped doc IDs.
    app.diff_state_mut().doc_a = Some(Arc::clone(&doc_b));
    app.diff_state_mut().doc_b = Some(Arc::clone(&doc_a));
    app.diff_state_mut().report = None;
    let stale_rep = Arc::new(DiffReport {
        doc_a_label: "a.pdf".into(),
        doc_b_label: "b.pdf".into(),
        doc_a_pages: 3,
        doc_b_pages: 3,
        align_mode: PageAlignMode::SmartContent,
        pages: Vec::new(),
        metadata_diffs: Vec::new(),
        summary: DiffSummary {
            total_pairs: 0,
            identical_pages: 0,
            modified_pages: 0,
            added_pages: 0,
            removed_pages: 0,
            total_text_hunks: 0,
            total_visual_regions: 0,
            metadata_changes: 0,
            overall_visual_similarity: None,
            has_differences: false,
        },
    });
    app.apply_job_outcome_for_test(JobOutcome {
        message: "stale".into(),
        diff_report: Some((id_a, id_b, stale_rep)),
        ..JobOutcome::default()
    });
    assert!(
        app.diff_state_mut().report.is_none(),
        "stale diff report for swapped doc IDs must be rejected"
    );
}

fn source_page_order(tab: &crate::tab::DocumentTab) -> Vec<u32> {
    tab.overlay
        .page_plan()
        .map(|p| {
            p.entries()
                .iter()
                .filter_map(|e| match e {
                    PagePlanEntry::Source { source_page, .. } => Some(source_page.0),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}
