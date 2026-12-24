//! Visual-review screenshot scenarios: Direct PDF Text/Image Edit, Form Designer, External Insert.

use super::fixtures::build_styled_multipage_pdf;
use super::screenshot::{SoftwareCanvas, capture_scenario};
use crate::app::RpgApp;
use crate::commands::{Cmd, FormMode, WorkspaceMode};
use crate::i18n::Locale;
use crate::tab::SelectedEditObject;
use crate::theme::UiTheme;
use eframe::egui::{self, ColorImage, TextureOptions};
use rpg_convert::{CreateOptions, create_pdf};
use rpg_edit::{
    AddFormFieldCmd, AddImageCmd, AddTextBlockCmd, InsertExternalPagesCmd, InsertImagePagesCmd,
    UpdateTextBlockCmd,
};
use rpg_io::OpenPolicy;
use rpg_model::{
    AnnotColor, EditableImage, EditableTextBlock, FormFieldId, FormFieldKind, FormWidget, JobToken,
    PageIndex, PagePlanEntry, PageRect, ResourceLimits, Rotation, TextAlign, TextBlockStyle,
    TextFontFamily,
};
use rpg_pdf::PdfDocument;
use rpg_text::extract_editable_page;
use std::sync::Arc;

const SIZE: [usize; 2] = [1360, 860];

#[test]
fn capture_visual_authoring_scenarios() {
    let limits = ResourceLimits::default();
    scenario_direct_pdf_text_image_edit(&limits);
    scenario_form_designer_studio(&limits);
    scenario_organizer_external_insert(&limits);
}

fn make_demo_badge_png(w: u32, h: u32) -> (Arc<[u8]>, Vec<u8>) {
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            let border = x < 4 || y < 4 || x + 4 >= w || y + 4 >= h;
            let bar = y > h / 2 && (x / 18) % 2 == 0 && y < h - 10;
            if border {
                rgba[i..i + 4].copy_from_slice(&[13, 148, 136, 255]);
            } else if bar {
                rgba[i..i + 4].copy_from_slice(&[37, 99, 235, 255]);
            } else {
                let r = 230 + ((x * 22) / w.max(1)) as u8;
                let g = 244 - ((y * 18) / h.max(1)) as u8;
                rgba[i..i + 4].copy_from_slice(&[r, g, 252, 255]);
            }
        }
    }
    let img = image::RgbaImage::from_raw(w, h, rgba.clone()).unwrap();
    let mut png = Vec::new();
    let mut cur = std::io::Cursor::new(&mut png);
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut cur, image::ImageFormat::Png)
        .unwrap();
    (Arc::from(png), rgba)
}

fn scenario_direct_pdf_text_image_edit(limits: &ResourceLimits) {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let mut canvas = SoftwareCanvas::default();
    app.set_locale(Locale::ZhCn);
    app.set_ui_theme(UiTheme::Light);

    let doc = Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(3), "", limits).unwrap());
    let snap = extract_editable_page(&doc, PageIndex(0), limits).unwrap();
    app.push_document("产品发布白皮书_修订稿.pdf".into(), None, doc);
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Edit));
    app.apply(Cmd::FitPage);

    if let Some(tab) = app.active_tab_mut() {
        tab.overlay.seed_inspected_page(
            PageIndex(0),
            snap.text_blocks.clone(),
            snap.images.into_iter().map(|p| p.image).collect(),
        );
        tab.edit_inspect_requested.insert(PageIndex(0));

        // 1. Modify a native white-paper section heading block directly in-place with CJK + Latin copy.
        let target_block = snap
            .text_blocks
            .iter()
            .find(|b| b.text.contains("Architecture"))
            .or_else(|| snap.text_blocks.get(1))
            .or_else(|| snap.text_blocks.first())
            .cloned();
        if let Some(mut blk) = target_block {
            blk.text = "1. RPG 1.6 原生 PDF 内容直编引擎（中英混排字形子集嵌入）".into();
            blk.style.font_size_pt = 15.0;
            blk.style.bold = true;
            blk.style.color = AnnotColor::rgba(29, 78, 216, 255);
            let sel_id = blk.id;
            tab.history
                .execute(Box::new(UpdateTextBlockCmd::new(blk)), &mut tab.overlay);
            tab.selected_edit = Some(SelectedEditObject::Text(sel_id));
        }

        // 2. Add a new floating callout text block on the page with clean vertical spacing.
        let new_tid = tab.overlay.alloc_content_edit_id();
        tab.history.execute(
            Box::new(AddTextBlockCmd::new(EditableTextBlock::new_plain(
                new_tid,
                PageIndex(0),
                PageRect::new(56.0, 428.0, 316.0, 488.0),
                None,
                "新增段落：零重影回写 + 8 点拖拽缩放 + 右侧格式检查器",
                TextBlockStyle {
                    family: TextFontFamily::Sans,
                    font_size_pt: 12.0,
                    bold: false,
                    italic: false,
                    color: AnnotColor::rgba(15, 118, 110, 255),
                    align: TextAlign::Left,
                    line_height_ratio: 1.35,
                },
            ))),
            &mut tab.overlay,
        );

        // 3. Insert an embedded raster chart badge with preview texture.
        let (png_bytes, rgba) = make_demo_badge_png(180, 110);
        let img_id = tab.overlay.alloc_content_edit_id();
        let tex = ctx.load_texture(
            format!("rpg_demo_edit_img_{}", img_id.0),
            ColorImage::from_rgba_unmultiplied([180, 110], &rgba),
            TextureOptions::LINEAR,
        );
        tab.cache_edit_image_texture(img_id, Some(&png_bytes), tex);
        tab.history.execute(
            Box::new(AddImageCmd::new(EditableImage {
                id: img_id,
                page: PageIndex(0),
                rect: PageRect::new(340.0, 424.0, 520.0, 534.0),
                orig_rect: None,
                orig_xobj_name: None,
                replacement_bytes: Some(png_bytes),
                rotation_deg: 0,
                opacity: 1.0,
                deleted: false,
            })),
            &mut tab.overlay,
        );
    }

    capture_scenario(
        &ctx,
        &mut app,
        &mut canvas,
        SIZE,
        "14_direct_pdf_text_image_edit",
    );
}

fn scenario_form_designer_studio(limits: &ResourceLimits) {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let mut canvas = SoftwareCanvas::default();
    app.set_locale(Locale::ZhCn);
    app.set_ui_theme(UiTheme::Light);

    let doc = Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(2), "", limits).unwrap());
    app.push_document("采购审批表_表单设计.pdf".into(), None, doc);
    app.apply(Cmd::SetFormMode(FormMode::Design));
    app.apply(Cmd::FitPage);

    if let Some(tab) = app.active_tab_mut() {
        let mut add = |field_id: &str, label: &str, rect: PageRect, required: bool, kind| -> u64 {
            let did = tab.overlay.alloc_form_draft_id();
            let w = FormWidget {
                field_id: FormFieldId(field_id.into()),
                label: label.into(),
                page: PageIndex(0),
                rect,
                kind,
                read_only: false,
                required,
                widget_obj_num: 0,
                parent_obj_num: None,
                draft_id: Some(did),
            };
            let key = w.session_key();
            tab.history
                .execute(Box::new(AddFormFieldCmd::new(w)), &mut tab.overlay);
            key
        };

        add(
            "applicant_name",
            "申请人姓名",
            PageRect::new(62.0, 424.0, 270.0, 452.0),
            true,
            FormFieldKind::Text {
                value: "张明（研发中心）".into(),
                multiline: false,
                max_len: Some(64),
            },
        );
        let sel_key = add(
            "department",
            "审批部门",
            PageRect::new(300.0, 424.0, 520.0, 452.0),
            true,
            FormFieldKind::Choice {
                selected: Some("研发中心".into()),
                options: vec!["研发中心".into(), "法务合规部".into(), "财务审计部".into()],
                editable: false,
            },
        );
        add(
            "agree_nda",
            "已阅读并同意保密条款",
            PageRect::new(62.0, 474.0, 82.0, 494.0),
            true,
            FormFieldKind::Checkbox {
                checked: true,
                on_state: "Yes".into(),
            },
        );
        add(
            "priority",
            "紧急程度 · 高",
            PageRect::new(200.0, 474.0, 220.0, 494.0),
            false,
            FormFieldKind::Radio {
                option_value: "High".into(),
                selected: Some("High".into()),
                options: vec!["High".into(), "Standard".into()],
            },
        );
        add(
            "priority",
            "紧急程度 · 标准",
            PageRect::new(270.0, 474.0, 290.0, 494.0),
            false,
            FormFieldKind::Radio {
                option_value: "Standard".into(),
                selected: Some("High".into()),
                options: vec!["High".into(), "Standard".into()],
            },
        );
        add(
            "approver_sig",
            "审批人数字签名栏",
            PageRect::new(62.0, 522.0, 286.0, 580.0),
            true,
            FormFieldKind::SignaturePlaceholder { signed: false },
        );
        tab.selected_form_key = Some(sel_key);
    }

    capture_scenario(&ctx, &mut app, &mut canvas, SIZE, "15_form_designer_studio");
}

fn scenario_organizer_external_insert(limits: &ResourceLimits) {
    let dir = tempfile::tempdir().unwrap();
    let ext_md = dir.path().join("appendix.md");
    std::fs::write(
        &ext_md,
        "# 外部附录 A：合规审计报告\n\n\
         本页来自外部 PDF 文件，通过页面组织器精确插入并实时渲染真实缩略图。\n\n\
         ---\n\n\
         ## 外部附录 B：安全与性能验收指标\n\n\
         - 2,000 页 / 256 MiB 大文档零拷贝秒开\n\
         - 100% 纯 Rust 离线执行，无外部运行时依赖\n",
    )
    .unwrap();
    let ext_pdf_path = dir.path().join("附录_合规报告.pdf");
    create_pdf(
        &[ext_md],
        &CreateOptions::default(),
        None,
        &ext_pdf_path,
        &JobToken::new(),
    )
    .unwrap();
    let ext_doc = Arc::new(PdfDocument::open(&ext_pdf_path, "", OpenPolicy::Auto, limits).unwrap());

    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let mut canvas = SoftwareCanvas::default();
    app.set_locale(Locale::ZhCn);
    app.set_ui_theme(UiTheme::Light);

    let main_doc =
        Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(4), "", limits).unwrap());
    app.push_document("产品方案_总装版.pdf".into(), None, main_doc);
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Organize));

    if let Some(tab) = app.active_tab_mut() {
        let total = tab.doc.page_count();
        let ext_pages = ext_doc.page_count();
        let mut ext_entries = Vec::new();
        for i in 0..ext_pages {
            let p = PageIndex(i as u32);
            let (w, h) = ext_doc
                .page_metrics(p)
                .map_or((595.28, 841.89), |m| (m.width_pt, m.height_pt));
            ext_entries.push(PagePlanEntry::ExternalPdfPage {
                source_path: ext_pdf_path.clone(),
                source_page: p,
                width_pt: w,
                height_pt: h,
                extra_rotation: Rotation::Deg0,
                crop_override: None,
            });
        }
        tab.ext_pdf_docs.insert(ext_pdf_path, ext_doc);
        tab.history.execute(
            Box::new(InsertExternalPagesCmd::new(2, total, ext_entries)),
            &mut tab.overlay,
        );

        // Also insert 1 image page with cached preview texture.
        let (img_bytes, rgba) = make_demo_badge_png(220, 160);
        let tex = ctx.load_texture(
            "rpg_org_demo_img_badge",
            ColorImage::from_rgba_unmultiplied([220, 160], &rgba),
            TextureOptions::LINEAR,
        );
        tab.cache_org_image_texture(&img_bytes, tex);
        tab.history.execute(
            Box::new(InsertImagePagesCmd::new(
                4,
                total,
                vec![(595.28, 432.0, img_bytes)],
            )),
            &mut tab.overlay,
        );

        tab.org_selected.clear();
        tab.org_selected.insert(2);
    }

    capture_scenario(
        &ctx,
        &mut app,
        &mut canvas,
        SIZE,
        "16_organizer_external_insert",
    );
}
