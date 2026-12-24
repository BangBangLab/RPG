//! Visual-review screenshot scenarios: Reader, Dark Night, Annotate, Organizer, Forms, Redaction.

use super::fixtures::{build_styled_acroform_pdf, build_styled_multipage_pdf};
use super::screenshot::{SoftwareCanvas, capture_scenario};
use crate::app::RpgApp;
use crate::commands::{Cmd, PointerTool, SidebarTab, WorkspaceMode};
use crate::i18n::Locale;
use crate::theme::UiTheme;
use eframe::egui;
use rpg_edit::{AddAnnotationCmd, SetFormFieldCmd};
use rpg_io::OpenPolicy;
use rpg_model::{
    AnnotColor, Annotation, AnnotationKind, PageIndex, PagePoint, PageRect, ResourceLimits,
    StampKind,
};
use rpg_pdf::PdfDocument;
use rpg_render::RenderTheme;
use std::path::PathBuf;
use std::sync::Arc;

const SIZE: [usize; 2] = [1360, 860];

#[test]
fn capture_visual_reader_and_annotate_scenarios() {
    let limits = ResourceLimits::default();
    scenario_reader_zh_light(&limits);
    scenario_reader_dark_night(&limits);
    scenario_annotate_and_notes(&limits);
    scenario_page_organizer(&limits);
    scenario_acroform_interactive(&limits);
    scenario_redaction_and_palette(&limits);
}

fn scenario_reader_zh_light(limits: &ResourceLimits) {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let mut canvas = SoftwareCanvas::default();
    app.set_locale(Locale::ZhCn);
    app.set_ui_theme(UiTheme::Light);

    let sample_path = std::env::var_os("RPG_SAMPLE_PDF").map(PathBuf::from);
    if let Some(path) = sample_path.filter(|p| p.is_file()) {
        let title = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "sample.pdf".into());
        let doc = Arc::new(PdfDocument::open(&path, "", OpenPolicy::Auto, limits).unwrap());
        app.push_document(title, Some(path), doc);
        app.set_search_query_and_run("斜率");
    } else {
        let doc =
            Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(4), "", limits).unwrap());
        app.push_document("技术规格.pdf".into(), None, doc);
        app.set_search_query_and_run("Architecture");
    }
    app.apply(Cmd::SetSidebarTab(SidebarTab::Thumbnails));
    capture_scenario(&ctx, &mut app, &mut canvas, SIZE, "01_reader_zh_light");
}

fn scenario_reader_dark_night(limits: &ResourceLimits) {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let mut canvas = SoftwareCanvas::default();
    app.set_locale(Locale::ZhCn);
    app.set_ui_theme(UiTheme::Dark);
    app.set_render_theme(RenderTheme::DarkInvert);

    let doc = Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(4), "", limits).unwrap());
    app.push_document("架构白皮书.pdf".into(), None, doc);
    app.apply(Cmd::SetSidebarTab(SidebarTab::Outline));
    capture_scenario(&ctx, &mut app, &mut canvas, SIZE, "02_reader_dark_night");
}

fn scenario_annotate_and_notes(limits: &ResourceLimits) {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let mut canvas = SoftwareCanvas::default();
    app.set_locale(Locale::ZhCn);
    app.set_ui_theme(UiTheme::Light);

    let doc = Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(3), "", limits).unwrap());
    app.push_document("规格评审稿.pdf".into(), None, doc);
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Annotate));
    app.apply(Cmd::SetTool(PointerTool::Highlight));
    app.apply(Cmd::SetSidebarTab(SidebarTab::Annotations));
    app.apply(Cmd::FitPage);

    if let Some(tab) = app.active_tab_mut() {
        let mut add = |rect: PageRect, color: AnnotColor, contents: &str, kind: AnnotationKind| {
            let id = tab.overlay.alloc_annot_id();
            let a = Annotation {
                id,
                page: PageIndex(0),
                rect,
                color,
                contents: contents.to_owned(),
                author: "王工".into(),
                modified: String::new(),
                kind,
                pdf_obj_num: None,
            };
            tab.history
                .execute(Box::new(AddAnnotationCmd::new(a)), &mut tab.overlay);
            id
        };
        let hl = PageRect::new(46.0, 134.0, 442.0, 152.0);
        add(
            hl,
            AnnotColor::HIGHLIGHT_YELLOW,
            "确认大文件打开 <10ms 目标",
            AnnotationKind::Highlight { quads: vec![hl] },
        );
        let ul = PageRect::new(46.0, 158.0, 470.0, 174.0);
        add(
            ul,
            AnnotColor::BLUE,
            "ISO 32000 增量追加",
            AnnotationKind::Underline { quads: vec![ul] },
        );
        let st = PageRect::new(46.0, 240.0, 352.0, 256.0);
        add(
            st,
            AnnotColor::RED,
            "发布前移除旧状态",
            AnnotationKind::StrikeOut { quads: vec![st] },
        );
        let note_id = add(
            PageRect::new(506.0, 132.0, 530.0, 156.0),
            AnnotColor::NOTE_AMBER,
            "第 1 节内存占用与并发渲染指标已通过回归验证。",
            AnnotationKind::StickyNote,
        );
        add(
            PageRect::new(56.0, 396.0, 276.0, 442.0),
            AnnotColor::BLUE,
            "已复核：2000 页仅需 5.2ms",
            AnnotationKind::FreeText {
                text: "已复核：2000 页仅需 5.2ms".into(),
                font_size_pt: 12.0,
            },
        );
        add(
            PageRect::new(310.0, 390.0, 495.0, 460.0),
            AnnotColor::GREEN,
            "性能指标区",
            AnnotationKind::Rectangle {
                stroke_width: 2.0,
                fill: None,
            },
        );
        add(
            PageRect::new(62.0, 472.0, 224.0, 530.0),
            AnnotColor::RED,
            "手绘签名",
            AnnotationKind::Ink {
                strokes: vec![vec![
                    PagePoint::new(72.0, 512.0),
                    PagePoint::new(108.0, 482.0),
                    PagePoint::new(146.0, 516.0),
                    PagePoint::new(186.0, 486.0),
                    PagePoint::new(216.0, 502.0),
                ]],
                stroke_width: 2.4,
            },
        );
        add(
            PageRect::new(252.0, 466.0, 338.0, 512.0),
            AnnotColor::RED,
            "指向重点",
            AnnotationKind::Arrow {
                start: PagePoint::new(258.0, 508.0),
                end: PagePoint::new(334.0, 468.0),
                stroke_width: 2.2,
            },
        );
        add(
            PageRect::new(358.0, 490.0, 520.0, 540.0),
            AnnotColor::RED,
            "审批通过",
            AnnotationKind::Stamp {
                kind: StampKind::Approved,
            },
        );
        tab.selected_annot = Some(note_id);
    }
    capture_scenario(&ctx, &mut app, &mut canvas, SIZE, "03_annotate_and_notes");
}

fn scenario_page_organizer(limits: &ResourceLimits) {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let mut canvas = SoftwareCanvas::default();
    app.set_locale(Locale::ZhCn);
    app.set_ui_theme(UiTheme::Light);

    let doc = Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(6), "", limits).unwrap());
    app.push_document("产品手册_合集.pdf".into(), None, doc);
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Organize));
    app.apply(Cmd::RotatePage(1, 90));
    app.apply(Cmd::InsertBlankPage(3));
    if let Some(tab) = app.active_tab_mut() {
        tab.org_selected.clear();
        tab.org_selected.insert(1);
    }
    capture_scenario(&ctx, &mut app, &mut canvas, SIZE, "04_page_organizer");
}

fn scenario_acroform_interactive(limits: &ResourceLimits) {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let mut canvas = SoftwareCanvas::default();
    app.set_locale(Locale::ZhCn);
    app.set_ui_theme(UiTheme::Light);

    let doc = Arc::new(PdfDocument::from_bytes(build_styled_acroform_pdf(), "", limits).unwrap());
    app.push_document("企业部署申请表.pdf".into(), None, doc);
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Forms));
    if let Some(tab) = app.active_tab_mut() {
        let found = tab
            .overlay
            .form_widgets()
            .find(|w| w.field_id.0 == "FullName")
            .cloned();
        if let Some(mut w) = found {
            w.set_from_str("Ada Lovelace (Verified)");
            tab.history
                .execute(Box::new(SetFormFieldCmd::new(w)), &mut tab.overlay);
        }
    }
    capture_scenario(&ctx, &mut app, &mut canvas, SIZE, "05_acroform_interactive");
}

fn scenario_redaction_and_palette(limits: &ResourceLimits) {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let mut canvas = SoftwareCanvas::default();
    app.set_locale(Locale::ZhCn);
    app.set_ui_theme(UiTheme::Light);

    let doc = Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(2), "", limits).unwrap());
    app.push_document("机密合同_待脱敏.pdf".into(), None, doc);
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Annotate));
    app.apply(Cmd::SetTool(PointerTool::Redact));
    if let Some(tab) = app.active_tab_mut() {
        for rect in [
            PageRect::new(166.0, 209.0, 274.0, 229.0),
            PageRect::new(350.0, 209.0, 466.0, 229.0),
        ] {
            let id = tab.overlay.alloc_annot_id();
            let r = Annotation {
                id,
                page: PageIndex(0),
                rect,
                color: AnnotColor::RED,
                contents: "敏感编号待永久抹除".into(),
                author: "法务审核".into(),
                modified: String::new(),
                kind: AnnotationKind::Redaction {
                    overlay_text: Some("REDACTED".into()),
                    fill_color: AnnotColor::BLACK,
                },
                pdf_obj_num: None,
            };
            tab.history
                .execute(Box::new(AddAnnotationCmd::new(r)), &mut tab.overlay);
        }
    }
    app.apply(Cmd::TogglePalette);
    capture_scenario(
        &ctx,
        &mut app,
        &mut canvas,
        SIZE,
        "06_redaction_and_palette",
    );
}
