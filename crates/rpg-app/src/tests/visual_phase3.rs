//! Phase 3 visual screenshot verification suite (`RPG_SCREENSHOT_DIR`).

use super::phase3_wysiwyg::{build_phase3_rich_pdf, mock_valid_signature};
use super::screenshot::{SoftwareCanvas, capture_scenario};
use crate::app::RpgApp;
use crate::canvas::wysiwyg::WysiwygSession;
use crate::commands::{Cmd, WorkspaceMode};
use crate::i18n::Locale;
use crate::tab::SelectedEditObject;
use crate::theme::{AccentTheme, UiTheme};
use eframe::egui::{self, Pos2, RawInput, Rect, Vec2};
use rpg_edit::{EditOpKind, UpdateTextBlockCmd};
use rpg_io::OpenPolicy;
use rpg_model::{AnnotColor, PageIndex, ResourceLimits};
use rpg_pdf::{PdfDocument, apply_content_edits};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

const SIZE: [usize; 2] = [1360, 860];

fn pump_until_extracted(ctx: &egui::Context, app: &mut RpgApp, canvas: &mut SoftwareCanvas) {
    for i in 0..40 {
        let input = RawInput {
            time: Some(i as f64 * 0.05),
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                Vec2::new(SIZE[0] as f32, SIZE[1] as f32),
            )),
            max_texture_side: Some(4096),
            ..Default::default()
        };
        let out = ctx.run_ui(input, |ui| app.frame(ui));
        canvas.update(&out);
        if app
            .active_tab_mut()
            .is_some_and(|tab| !tab.overlay.page_all_text_blocks(PageIndex(0)).is_empty())
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

#[test]
fn visual_phase3_wysiwyg_editing_screenshots() {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    app.set_locale(Locale::ZhCn);
    app.set_ui_theme(UiTheme::Light);
    app.set_accent_theme(AccentTheme::Crimson);

    let limits = ResourceLimits::default();
    let pdf_bytes = build_phase3_rich_pdf();
    let doc = Arc::new(PdfDocument::from_bytes(pdf_bytes.clone(), "", &limits).unwrap());
    app.push_document(
        "WYSIWYG排版样张.pdf".into(),
        Some(PathBuf::from("/docs/WYSIWYG排版样张.pdf")),
        doc,
    );
    let mut canvas = SoftwareCanvas::default();

    // 1. Edit mode with detected minimalist dashed bounding boxes + right Format Inspector.
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Edit));
    app.apply(Cmd::FitWidth);
    pump_until_extracted(&ctx, &mut app, &mut canvas);
    capture_scenario(
        &ctx,
        &mut app,
        &mut canvas,
        SIZE,
        "p3_01_edit_mode_detected_blocks",
    );

    // 2. Active WYSIWYG inline editing on mixed-run Serif paragraph + floating formatting toolbar!
    let (banner_id, para_id) = {
        let tab = app.active_tab_mut().unwrap();
        let blocks = tab.overlay.page_all_text_blocks(PageIndex(0));
        let banner = blocks
            .iter()
            .find(|b| b.text.contains("RPG Acrobat-Grade"))
            .unwrap()
            .id;
        let para = blocks
            .iter()
            .find(|b| b.text.contains("Lead Note:"))
            .unwrap()
            .id;
        (banner, para)
    };
    {
        let tab = app.active_tab_mut().unwrap();
        let mut blk = tab.overlay.text_block(para_id).unwrap().clone();
        let ul_start = blk.text.find("original serif style").unwrap_or(0);
        let ul_end = (ul_start + "original serif style".len()).min(blk.text.len());
        blk.apply_style_range(ul_start..ul_end, |s| s.underline = true);
        tab.history.execute(
            Box::new(UpdateTextBlockCmd::with_kind(
                blk.clone(),
                EditOpKind::Formatting,
            )),
            &mut tab.overlay,
        );
        tab.selected_edit = Some(SelectedEditObject::Text(para_id));
        let mut sess = WysiwygSession::enter(&blk, ul_end, 1.0);
        sess.anchor = ul_start;
        sess.head = ul_end;
        tab.wysiwyg = Some(sess);
    }
    capture_scenario(
        &ctx,
        &mut app,
        &mut canvas,
        SIZE,
        "p3_02_wysiwyg_inline_active_floating_bar",
    );

    // 3. Edit title inside navy banner (local backdrop sampling -> navy mask, NOT white box!)
    //    AND reflow mixed-run paragraph with inserted CJK + crimson text!
    {
        let tab = app.active_tab_mut().unwrap();
        let mut banner = tab.overlay.text_block(banner_id).unwrap().clone();
        let blen = banner.text.len();
        let bst = banner.style_at_byte(0);
        banner.replace_range(0..blen, "RPG 所见即所得直接编辑 · 保留原版排版", bst);
        tab.history.execute(
            Box::new(UpdateTextBlockCmd::with_kind(banner, EditOpKind::Typing)),
            &mut tab.overlay,
        );

        let mut para = tab.overlay.text_block(para_id).unwrap().clone();
        let ins = para.text.find("Direct canvas").unwrap_or(0);
        let mut pst = para.style_at_byte(ins);
        pst.color = AnnotColor::rgba(198, 34, 43, 255);
        para.replace_range(ins..ins, "中文混排实时重排 · ", pst);
        tab.history.execute(
            Box::new(UpdateTextBlockCmd::with_kind(
                para.clone(),
                EditOpKind::Typing,
            )),
            &mut tab.overlay,
        );
        tab.selected_edit = Some(SelectedEditObject::Text(para_id));
        tab.wysiwyg = Some(WysiwygSession::enter(
            &para,
            ins + "中文混排实时重排 · ".len(),
            2.0,
        ));
        tab.edit_props_popover_open = true;
    }
    capture_scenario(
        &ctx,
        &mut app,
        &mut canvas,
        SIZE,
        "p3_03_wysiwyg_colored_banner_mask_and_reflow",
    );

    // 4. Dark UI + DarkInvert Paper + Signed Document Guard Banner + Active WYSIWYG Editor!
    app.set_ui_theme(UiTheme::Dark);
    app.apply(Cmd::CycleRenderTheme); // Normal -> Sepia
    app.apply(Cmd::CycleRenderTheme); // Sepia -> DarkInvert
    if let Some(tab) = app.active_tab_mut() {
        tab.edit_props_popover_open = false;
        tab.signatures = Some(vec![mock_valid_signature("Editorial Board")]);
    }
    capture_scenario(
        &ctx,
        &mut app,
        &mut canvas,
        SIZE,
        "p3_04_wysiwyg_dark_mode_and_guard_banner",
    );

    // 5. Save real edited PDF to disk via `apply_content_edits`, reopen via hayro, render in Read mode!
    let tmp = tempfile::tempdir().unwrap();
    let src_path = tmp.path().join("src_visual.pdf");
    let saved_path = tmp.path().join("saved_visual.pdf");
    std::fs::write(&src_path, pdf_bytes).unwrap();
    let src_doc = PdfDocument::open(&src_path, "", OpenPolicy::Auto, &limits).unwrap();
    let page_edits = app
        .active_tab_mut()
        .unwrap()
        .overlay
        .pending_content_edits();
    apply_content_edits(&src_doc, &page_edits, &saved_path, None).unwrap();

    let reopened_doc =
        Arc::new(PdfDocument::open(&saved_path, "", OpenPolicy::Auto, &limits).unwrap());
    app.set_ui_theme(UiTheme::Light);
    app.apply(Cmd::CycleRenderTheme); // DarkInvert -> Normal
    app.push_document(
        "已保存复检_WYSIWYG.pdf".into(),
        Some(saved_path),
        reopened_doc,
    );
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Read));
    app.apply(Cmd::FitWidth);
    capture_scenario(
        &ctx,
        &mut app,
        &mut canvas,
        SIZE,
        "p3_05_saved_reopened_roundtrip",
    );
}
