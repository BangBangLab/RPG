//! Visual-review screenshot scenarios: Convert, PDF/A, Security, Diff, and Batch studios.

use super::fixtures::build_styled_multipage_pdf;
use super::screenshot::{SoftwareCanvas, capture_scenario};
use crate::app::RpgApp;
use crate::commands::{Cmd, SidebarTab, WorkspaceMode};
use crate::i18n::Locale;
use crate::theme::UiTheme;
use eframe::egui;
use rpg_convert::{CreateOptions, create_pdf};
use rpg_io::OpenPolicy;
use rpg_model::{
    BatchStep, DocMdpPermission, EncryptPolicy, EncryptionAlgorithm, JobToken, PageIndex, PageRect,
    PdfAConversionMode, PdfALevel, PdfPermissions, ResourceLimits, SignatureAppearance,
    SignatureSubFilter, WatermarkSpec,
};
use rpg_pdf::PdfDocument;
use rpg_security::{
    KeyAlgorithm, SelfSignedCertParams, SignOptions, TrustStore, encrypt_pdf,
    generate_root_ca_identity, issue_signed_pkcs12, sign_pdf,
};
use std::sync::Arc;

const SIZE: [usize; 2] = [1360, 860];

#[test]
fn capture_visual_studio_scenarios() {
    let limits = ResourceLimits::default();
    scenario_convert_studio(&limits);
    scenario_converted_md_to_pdf(&limits);
    scenario_security_studio_and_signed_banner(&limits);
    scenario_pdfa_archival_studio(&limits);
    scenario_diff_side_by_side(&limits);
    scenario_batch_workflow_studio(&limits);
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
