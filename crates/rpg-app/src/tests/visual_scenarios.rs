//! Deterministic 1360x860 visual-review screenshot scenarios across all desktop modes.

use super::fixtures::{build_styled_acroform_pdf, build_styled_multipage_pdf};
use super::screenshot::{SoftwareCanvas, capture_scenario};
use crate::app::RpgApp;
use crate::commands::{Cmd, FormMode, PointerTool, SidebarTab, WorkspaceMode};
use crate::i18n::Locale;
use crate::tab::SelectedEditObject;
use crate::theme::UiTheme;
use eframe::egui::{self, ColorImage, TextureOptions};
use rpg_convert::{CreateOptions, create_pdf};
use rpg_edit::{
    AddAnnotationCmd, AddFormFieldCmd, AddImageCmd, AddTextBlockCmd, InsertExternalPagesCmd,
    InsertImagePagesCmd, SetFormFieldCmd, UpdateTextBlockCmd,
};
use rpg_io::OpenPolicy;
use rpg_model::{
    AnnotColor, Annotation, AnnotationKind, BatchStep, DocMdpPermission, EditableImage,
    EditableTextBlock, EncryptPolicy, EncryptionAlgorithm, FormFieldId, FormFieldKind, FormWidget,
    JobToken, PageIndex, PagePlanEntry, PagePoint, PageRect, PdfAConversionMode, PdfALevel,
    PdfPermissions, ResourceLimits, Rotation, SignatureAppearance, SignatureSubFilter, StampKind,
    TextAlign, TextBlockStyle, TextFontFamily, WatermarkSpec,
};
use rpg_pdf::PdfDocument;
use rpg_render::RenderTheme;
use rpg_security::{
    KeyAlgorithm, SelfSignedCertParams, SignOptions, TrustStore, encrypt_pdf,
    generate_root_ca_identity, issue_signed_pkcs12, sign_pdf,
};
use rpg_text::extract_editable_page;
use std::path::PathBuf;
use std::sync::Arc;

const SIZE: [usize; 2] = [1360, 860];

#[test]
fn capture_milestone6_visual_review_screenshots() {
    let limits = ResourceLimits::default();
    scenario_reader_zh_light(&limits);
    scenario_reader_dark_night(&limits);
    scenario_annotate_and_notes(&limits);
    scenario_page_organizer(&limits);
    scenario_acroform_interactive(&limits);
    scenario_redaction_and_palette(&limits);
    scenario_convert_studio(&limits);
    scenario_converted_md_to_pdf(&limits);
    scenario_security_studio_and_signed_banner(&limits);
    scenario_pdfa_archival_studio(&limits);
    scenario_diff_side_by_side(&limits);
    scenario_batch_workflow_studio(&limits);
    scenario_direct_pdf_text_image_edit(&limits);
    scenario_form_designer_studio(&limits);
    scenario_organizer_external_insert(&limits);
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

fn scenario_convert_studio(limits: &ResourceLimits) {
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let mut canvas = SoftwareCanvas::default();
    app.set_locale(Locale::ZhCn);
    app.set_ui_theme(UiTheme::Light);

    let doc = Arc::new(PdfDocument::from_bytes(build_styled_multipage_pdf(5), "", limits).unwrap());
    app.push_document("季度架构评审报告.pdf".into(), None, doc);
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Convert));
    capture_scenario(&ctx, &mut app, &mut canvas, SIZE, "07_convert_studio");
}

fn scenario_converted_md_to_pdf(limits: &ResourceLimits) {
    let dir = tempfile::tempdir().unwrap();
    let md_path = dir.path().join("rpg_m3_showcase.md");
    let md_content = "\
# RPG (Rust PDF Glyph) 双向转换引擎白皮书

**RPG** 是 100% 纯 Rust 实现的 PDF 阅读、编辑、离线 OCR 与双向格式转换套件，完全离线且零外部运行时依赖。

## 1. 支持的格式矩阵

| 方向 | 格式 | 核心引擎 | 特性 |
| --- | --- | --- | --- |
| PDF 导出 | Markdown / HTML5 | rpg-convert | 标题/双栏/表格/插图重建 |
| PDF 导出 | Word (.docx) | 纯 Rust OOXML | 样式、超链接、边框表与插图 |
| PDF 导出 | Excel (.xlsx) / CSV | 规则+列聚簇 | 多工作表数值保真与防注入 |
| PDF 导出 | PNG / JPEG / WebP / TIFF | rpg-render | 支持流式多页 TIFF 归档 |
| 创建 PDF | MD / DOCX / HTML / XLSX | krilla 0.8.2 | 中英文混排、自动目录书签 |
| 创建 PDF | 图像 / 多页 TIFF / SVG | krilla-svg + OCR | 可选注入 3 Tr 隐形搜索层 |

## 2. 核心设计原则

- **严格无环分层**：Layer 0 (`rpg-model`/`rpg-io`) → Layer 1 → Layer 2 (`rpg-edit`/`rpg-convert`) → Layer 3
- **零阻塞异步作业**：所有导出、建档与 OCR 均在 `AsyncJobRunner` 后台线程执行并支持随时取消
- **安全边界隔离**：防路径穿越、SVG 本地文件读取阻断、ZIP/像素解压炸弹预算上限

### 2.1 CLI 调用示例

```bash
rpg-cli create whitepaper.md --out whitepaper.pdf --page-size a4
rpg-cli export whitepaper.pdf --to docx --out whitepaper.docx
rpg-cli export whitepaper.pdf --to xlsx --out tables.xlsx
```

> 结论：本页面本身即由 `rpg-convert` 从 Markdown 实时编译生成，并由 RPG 原生光栅引擎与 `/Outlines` 书签目录树同步渲染。
";
    std::fs::write(&md_path, md_content).unwrap();
    let pdf_path = dir.path().join("RPG_M3_白皮书.pdf");
    create_pdf(
        &[md_path],
        &CreateOptions::default(),
        None,
        &pdf_path,
        &JobToken::new(),
    )
    .unwrap();

    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let mut canvas = SoftwareCanvas::default();
    app.set_locale(Locale::ZhCn);
    app.set_ui_theme(UiTheme::Light);

    let doc = Arc::new(PdfDocument::open(&pdf_path, "", OpenPolicy::Auto, limits).unwrap());
    app.push_document("RPG_M3_白皮书.pdf".into(), Some(pdf_path), doc);
    app.apply(Cmd::SetSidebarTab(SidebarTab::Outline));
    app.apply(Cmd::FitPage);
    capture_scenario(&ctx, &mut app, &mut canvas, SIZE, "08_converted_md_to_pdf");
}

fn scenario_security_studio_and_signed_banner(limits: &ResourceLimits) {
    let dir = tempfile::tempdir().unwrap();
    let base_path = dir.path().join("contract_base.pdf");
    std::fs::write(&base_path, build_styled_multipage_pdf(3)).unwrap();
    let base_doc = PdfDocument::open(&base_path, "", OpenPolicy::Auto, limits).unwrap();

    // Protect with AES-256 (Owner PW != User PW, Copy disabled, Fill/Sign allowed).
    let enc_path = dir.path().join("contract_aes256.pdf");
    let policy = EncryptPolicy {
        user_password: "user123".to_owned(),
        owner_password: "owner999".to_owned(),
        algorithm: EncryptionAlgorithm::Aes256,
        permissions: PdfPermissions {
            print_low: true,
            print_high: true,
            copy_extract: false,
            modify_contents: false,
            annotate_forms: true,
            fill_forms: true,
            accessibility: true,
            assemble: false,
        },
        encrypt_metadata: true,
    };
    encrypt_pdf(&base_doc, &policy, None, &enc_path, None).unwrap();

    // Generate offline Root CA -> CA-signed P-256 Leaf certificate and apply visible PAdES seal.
    let root_ca = generate_root_ca_identity(&SelfSignedCertParams {
        common_name: "RPG Enterprise Root CA".to_owned(),
        organization: Some("RPG Trust".to_owned()),
        country: Some("US".to_owned()),
        validity_days: 3650,
        algorithm: KeyAlgorithm::P256,
    })
    .unwrap();
    let (_, signer_id) = issue_signed_pkcs12(
        &root_ca,
        &SelfSignedCertParams {
            common_name: "Alice Zhang (Legal)".to_owned(),
            organization: Some("RPG Corp".to_owned()),
            country: Some("CN".to_owned()),
            validity_days: 365,
            algorithm: KeyAlgorithm::P256,
        },
        "leaf-pw",
    )
    .unwrap();

    let enc_doc = PdfDocument::open(&enc_path, "user123", OpenPolicy::Auto, limits).unwrap();
    let signed_path = dir.path().join("年度合作协议_已加密签章.pdf");
    sign_pdf(
        &enc_doc,
        &signer_id,
        &SignOptions {
            sub_filter: SignatureSubFilter::EtsiCadesDetached,
            appearance: SignatureAppearance {
                visible: true,
                page: PageIndex(0),
                rect: PageRect::new(330.0, 710.0, 560.0, 782.0),
                reason: Some("Contract Approved".to_owned()),
                location: Some("Shanghai".to_owned()),
                contact_info: None,
            },
            doc_mdp: Some(DocMdpPermission::FormFillAndSign),
            ..SignOptions::default()
        },
        &signed_path,
        None,
    )
    .unwrap();

    let mut store = TrustStore::empty();
    store
        .add_pem_str(&root_ca.leaf_cert_pem().unwrap())
        .unwrap();

    // Scenario 9: Security & Signatures Studio (dual-card view)
    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let mut canvas = SoftwareCanvas::default();
    app.set_locale(Locale::ZhCn);
    app.set_ui_theme(UiTheme::Light);

    let signed_doc =
        Arc::new(PdfDocument::open(&signed_path, "user123", OpenPolicy::Auto, limits).unwrap());
    app.push_document(
        "年度合作协议_已加密签章.pdf".into(),
        Some(signed_path.clone()),
        Arc::clone(&signed_doc),
    );
    app.verify_active_signatures_sync(&store);
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Security));
    capture_scenario(&ctx, &mut app, &mut canvas, SIZE, "09_security_studio");

    // Scenario 10: Read mode showing verified green signature banner + visible seal stamp + status lock badge
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Read));
    app.apply(Cmd::FitPage);
    capture_scenario(
        &ctx,
        &mut app,
        &mut canvas,
        SIZE,
        "10_signed_pdf_banner_and_stamp",
    );
}

fn scenario_pdfa_archival_studio(limits: &ResourceLimits) {
    let dir = tempfile::tempdir().unwrap();
    let md_path = dir.path().join("archival_dossier.md");
    std::fs::write(
        &md_path,
        "# ISO 19005-2 PDF/A-2u 长期归档技术规范\n\n\
         本归档文件由 RPG 纯 Rust 引擎直接生成，包含 ICC v4 sRGB 色彩配置、同步 XMP pdfaid 元数据与嵌入子集字体。\n",
    )
    .unwrap();
    let pdfa_path = dir.path().join("企业归档合规文件_PDFA2u.pdf");
    create_pdf(
        &[md_path],
        &CreateOptions {
            pdfa_level: Some(PdfALevel::A2u),
            title: Some("ISO 19005-2 Archival Dossier".into()),
            ..CreateOptions::default()
        },
        None,
        &pdfa_path,
        &JobToken::new(),
    )
    .unwrap();

    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let mut canvas = SoftwareCanvas::default();
    app.set_locale(Locale::ZhCn);
    app.set_ui_theme(UiTheme::Light);

    let doc = Arc::new(PdfDocument::open(&pdfa_path, "", OpenPolicy::Auto, limits).unwrap());
    app.push_document("企业归档合规文件_PDFA2u.pdf".into(), Some(pdfa_path), doc);
    app.open_pdfa_studio_and_audit_sync(PdfALevel::A2u);
    capture_scenario(&ctx, &mut app, &mut canvas, SIZE, "11_pdfa_archival_studio");
}

fn scenario_diff_side_by_side(limits: &ResourceLimits) {
    let dir = tempfile::tempdir().unwrap();
    let md_a = dir.path().join("msa_v1.md");
    let md_b = dir.path().join("msa_v2.md");
    std::fs::write(
        &md_a,
        "# 年度软件采购主协议 (v1.0)\n\n\
         ## 第一条 结算条款\n\n\
         甲方应在收到发票后 **30 日** 内完成结算，年度服务费总额为 **人民币 120,000 元**。\n\n\
         ## 第二条 数据合规与归档\n\n\
         所有合同副本须以标准 PDF 格式保存 5 年，不支持离线批量签章。\n",
    )
    .unwrap();
    std::fs::write(
        &md_b,
        "# 年度软件采购主协议 (v2.0 修订版)\n\n\
         ## 第一条 结算条款\n\n\
         甲方应在收到发票后 **45 日** 内完成结算，年度服务费总额调整为 **人民币 158,000 元**。\n\n\
         ## 第二条 数据合规与归档\n\n\
         所有合同副本须以 ISO 19005 **PDF/A-2u** 格式长期保存 10 年，并附带 PAdES 数字签名印章。\n",
    )
    .unwrap();

    let pdf_a = dir.path().join("协议_v1.pdf");
    let pdf_b = dir.path().join("协议_v2.pdf");
    create_pdf(
        &[md_a],
        &CreateOptions::default(),
        None,
        &pdf_a,
        &JobToken::new(),
    )
    .unwrap();
    create_pdf(
        &[md_b],
        &CreateOptions::default(),
        None,
        &pdf_b,
        &JobToken::new(),
    )
    .unwrap();

    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let mut canvas = SoftwareCanvas::default();
    app.set_locale(Locale::ZhCn);
    app.set_ui_theme(UiTheme::Light);

    let doc_a = Arc::new(PdfDocument::open(&pdf_a, "", OpenPolicy::Auto, limits).unwrap());
    let doc_b = Arc::new(PdfDocument::open(&pdf_b, "", OpenPolicy::Auto, limits).unwrap());
    app.push_document("协议_v1.pdf".into(), Some(pdf_a), Arc::clone(&doc_a));
    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Diff));
    app.load_diff_docs_and_compare_sync("协议_v1.pdf", doc_a, "协议_v2.pdf", doc_b);
    capture_scenario(&ctx, &mut app, &mut canvas, SIZE, "12_diff_side_by_side");
}

fn scenario_batch_workflow_studio(_limits: &ResourceLimits) {
    let dir = tempfile::tempdir().unwrap();
    let in_dir = dir.path().join("contracts");
    let out_dir = dir.path().join("archived_out");
    std::fs::create_dir_all(&in_dir).unwrap();

    for (name, body) in [
        (
            "01_采购合同_Q1.pdf",
            "# Q1 采购合同\n\n机密编号 SECRET-001，正常归档。",
        ),
        (
            "02_财务审计报告.pdf",
            "# 年度财务审计报告\n\n包含内部核算字段 SECRET-002。",
        ),
        (
            "03_法务合规声明.pdf",
            "# 法务合规声明\n\n符合 ISO 19005-2 归档标准。",
        ),
        (
            "04_供应商资质归档.pdf",
            "# 供应商资质\n\n离线批量验证与签章完成。",
        ),
    ] {
        let md = dir.path().join(format!("{name}.md"));
        std::fs::write(&md, body).unwrap();
        create_pdf(
            &[md],
            &CreateOptions::default(),
            None,
            &in_dir.join(name),
            &JobToken::new(),
        )
        .unwrap();
    }

    let steps = vec![
        BatchStep::Watermark {
            spec: WatermarkSpec {
                text: "CONFIDENTIAL".into(),
                ..WatermarkSpec::default()
            },
        },
        BatchStep::RedactText {
            terms: vec!["SECRET".into()],
            case_sensitive: false,
            whole_word: false,
        },
        BatchStep::ConvertToPdfA {
            level: PdfALevel::A2u,
            mode: PdfAConversionMode::ArchivalRasterText,
            dpi: 140.0,
            auto_ocr: false,
        },
        BatchStep::AuditPdfA {
            target_level: PdfALevel::A2u,
            fail_non_compliant: true,
        },
    ];

    let ctx = egui::Context::default();
    let mut app = RpgApp::new_headless(ctx.clone());
    let mut canvas = SoftwareCanvas::default();
    app.set_locale(Locale::ZhCn);
    app.set_ui_theme(UiTheme::Light);

    app.apply(Cmd::SetWorkspaceMode(WorkspaceMode::Batch));
    app.run_batch_sync_for_test(vec![in_dir], out_dir, steps);
    capture_scenario(
        &ctx,
        &mut app,
        &mut canvas,
        SIZE,
        "13_batch_workflow_studio",
    );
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
            Box::new(AddTextBlockCmd::new(EditableTextBlock {
                id: new_tid,
                page: PageIndex(0),
                rect: PageRect::new(56.0, 428.0, 316.0, 488.0),
                orig_rect: None,
                text: "新增段落：零重影回写 + 8 点拖拽缩放 + 右侧格式检查器".into(),
                style: TextBlockStyle {
                    family: TextFontFamily::Sans,
                    font_size_pt: 12.0,
                    bold: false,
                    italic: false,
                    color: AnnotColor::rgba(15, 118, 110, 255),
                    align: TextAlign::Left,
                    line_height_ratio: 1.35,
                },
                deleted: false,
            })),
            &mut tab.overlay,
        );

        // 3. Insert an embedded raster chart badge with preview texture.
        let (png_bytes, rgba) = make_demo_badge_png(180, 110);
        let ptr_key = Some(png_bytes.as_ptr() as usize);
        let img_id = tab.overlay.alloc_content_edit_id();
        let tex = ctx.load_texture(
            format!("rpg_demo_edit_img_{}", img_id.0),
            ColorImage::from_rgba_unmultiplied([180, 110], &rgba),
            TextureOptions::LINEAR,
        );
        tab.cache_edit_image_texture((img_id, ptr_key), tex);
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
        let ptr_key = Arc::as_ptr(&img_bytes) as *const () as usize;
        let tex = ctx.load_texture(
            format!("rpg_org_demo_img_{ptr_key}"),
            ColorImage::from_rgba_unmultiplied([220, 160], &rgba),
            TextureOptions::LINEAR,
        );
        tab.inserted_img_textures.insert(ptr_key, tex);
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
