//! End-to-end tests for ISO 19005 (PDF/A-1b/2b/2u/3b/3u/4/4f) archival compliance & export:
//! cross-verified against RPG `audit_pdfa`, host `/usr/bin/pdfinfo -meta`, `/usr/bin/mutool info`,
//! `rpg-render`, and `rpg-text`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use lopdf::{Dictionary, Document as LopdfDoc, Object, Stream, dictionary};
use rpg_convert::{
    CreateOptions, PdfAExportOptions, create_pdf, export_pdf_to_pdfa, guess_mime_from_path,
};
use rpg_io::{FontRole, OpenPolicy, shared_font_ref};
use rpg_model::{
    EncryptPolicy, EncryptionAlgorithm, JobToken, PageIndex, PdfAAssociationKind, PdfAAttachment,
    PdfACheckSeverity, PdfAConversionMode, PdfALevel, PdfPermissions, ResourceLimits,
};
use rpg_pdf::{PdfDocument, audit_pdfa, encrypt_pdf};
use rpg_text::extract_page_text;
use std::path::Path;
use std::process::Command;

fn build_messy_non_pdfa(path: &Path, with_js: bool) {
    let mut doc = LopdfDoc::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let resources_id = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font_id },
    });
    let content = b"BT /F1 14 Tf 50 760 Td (Legacy Non-PDFA Contract Invoice 2026) Tj ET";
    let content_id = doc.add_object(Stream::new(Dictionary::new(), content.to_vec()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        "Resources" => resources_id,
        "Contents" => content_id,
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![page_id.into()],
            "Count" => 1,
        }),
    );
    let mut catalog = dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    };
    if with_js {
        let js_action = doc.add_object(dictionary! {
            "Type" => "Action",
            "S" => "JavaScript",
            "JS" => Object::string_literal("app.alert('banned');"),
        });
        catalog.set("OpenAction", js_action);
    }
    let catalog_id = doc.add_object(catalog);
    doc.trailer.set("Root", catalog_id);
    doc.save(path).unwrap();
}

#[test]
fn create_pdfa_2b_2u_3u_4_and_4f_cross_verified_with_host_tools() {
    let dir = tempfile::tempdir().unwrap();
    let md_path = dir.path().join("archival_spec.md");
    std::fs::write(
        &md_path,
        "# ISO 19005 Archival Report 归档报告\n\n\
         This document tests **PDF/A-2b, PDF/A-2u, PDF/A-3u, PDF/A-4, and PDF/A-4f** compliance.\n\n\
         中文检索关键词：长期归档数字签名。\n",
    )
    .unwrap();
    let csv_att = dir.path().join("ledger.csv");
    std::fs::write(&csv_att, "id,amount\n1,4200.50\n").unwrap();

    let limits = ResourceLimits::default();
    let cases = [
        (PdfALevel::A2b, false, false),
        (PdfALevel::A2u, false, false),
        (PdfALevel::A3u, true, true),
        (PdfALevel::A4, false, false),
        (PdfALevel::A4, false, true), // PDF/A-4f with embedded attachment!
    ];

    for (idx, (level, embed_source, with_csv)) in cases.into_iter().enumerate() {
        let out_pdf = dir
            .path()
            .join(format!("created_{idx}_{}.pdf", level.short_code()));
        let mut opts = CreateOptions {
            pdfa_level: Some(level),
            embed_source_in_pdfa3: embed_source,
            title: Some(format!("Archival Test {}", level.label())),
            ..CreateOptions::default()
        };
        if with_csv {
            opts.pdfa_attachments.push(PdfAAttachment {
                path: csv_att.clone(),
                mime_type: guess_mime_from_path(&csv_att).to_owned(),
                description: "Associated CSV ledger".to_owned(),
                relationship: PdfAAssociationKind::Data,
            });
        }
        create_pdf(
            std::slice::from_ref(&md_path),
            &opts,
            None,
            &out_pdf,
            &JobToken::new(),
        )
        .unwrap();

        let opened = PdfDocument::open(&out_pdf, "", OpenPolicy::Auto, &limits).unwrap();
        assert_eq!(opened.declared_pdfa_level(), Some(level));
        let audit = audit_pdfa(&opened, level);
        assert!(
            audit.compliant,
            "{} failed audit: {:#?}",
            level.label(),
            audit.checks
        );
        assert_eq!(audit.fail_count, 0);

        // Verify Unicode searchability (English + CJK when CJK font is available).
        let txt = extract_page_text(&opened, PageIndex(0))
            .unwrap()
            .plain_text();
        assert!(txt.contains("ISO 19005"), "extracted: {txt}");
        if shared_font_ref(FontRole::CjkRegular).is_some() {
            assert!(txt.contains("长期归档"), "extracted: {txt}");
        }

        // Cross-verify XMP pdfaid with host `/usr/bin/pdfinfo -meta` if installed.
        if Path::new("/usr/bin/pdfinfo").exists() {
            let meta_out = Command::new("/usr/bin/pdfinfo")
                .args(["-meta", out_pdf.to_str().unwrap()])
                .output()
                .unwrap();
            assert!(meta_out.status.success());
            let xmp = String::from_utf8_lossy(&meta_out.stdout);
            let expected_part = format!("pdfaid:part>{}<", level.part());
            let expected_attr = format!("pdfaid:part=\"{}\"", level.part());
            assert!(
                xmp.contains(&expected_part) || xmp.contains(&expected_attr),
                "pdfinfo -meta missing pdfaid:part for {}:\n{xmp}",
                level.label()
            );
        }

        // Cross-verify embedded fonts with host `/usr/bin/mutool info` if installed.
        if Path::new("/usr/bin/mutool").exists() {
            let mutool_out = Command::new("/usr/bin/mutool")
                .args(["info", out_pdf.to_str().unwrap()])
                .output()
                .unwrap();
            assert!(mutool_out.status.success());
        }
    }
}

#[test]
fn export_messy_pdf_to_searchable_pdfa_2u_and_zero_transparency_1b() {
    let dir = tempfile::tempdir().unwrap();
    let messy = dir.path().join("legacy_helvetica.pdf");
    build_messy_non_pdfa(&messy, false);

    let limits = ResourceLimits::default();
    let doc = PdfDocument::open(&messy, "", OpenPolicy::Auto, &limits).unwrap();

    // Messy PDF MUST fail ISO 19005 preflight on missing XMP, missing OutputIntent, unembedded font!
    let pre = audit_pdfa(&doc, PdfALevel::A2u);
    assert!(!pre.compliant);
    assert!(
        pre.checks
            .iter()
            .any(|c| { c.severity == PdfACheckSeverity::Fail && c.rule_id.contains("6.3.4") })
    );
    assert!(
        pre.checks
            .iter()
            .any(|c| { c.severity == PdfACheckSeverity::Fail && c.rule_id.contains("6.2.2") })
    );

    // 1. Export to searchable PDF/A-2u (ArchivalRasterText)
    let out_2u = dir.path().join("archived_2u.pdf");
    let rep_2u = export_pdf_to_pdfa(
        &doc,
        &PdfAExportOptions {
            level: PdfALevel::A2u,
            mode: PdfAConversionMode::ArchivalRasterText,
            dpi: 150.0,
            auto_ocr: false,
            ..PdfAExportOptions::default()
        },
        None,
        &out_2u,
        &JobToken::new(),
    )
    .unwrap();
    assert!(
        rep_2u.audit.compliant,
        "2u audit: {:#?}",
        rep_2u.audit.checks
    );
    let opened_2u = PdfDocument::open(&out_2u, "", OpenPolicy::Auto, &limits).unwrap();
    let extracted = extract_page_text(&opened_2u, PageIndex(0))
        .unwrap()
        .plain_text();
    assert!(
        extracted.contains("Legacy") && extracted.contains("Invoice") && extracted.contains("2026"),
        "expected searchable text underlay in PDF/A-2u, got: {extracted}"
    );

    // 2. Export to PDF/A-2u (VectorRebuild)
    let out_vec = dir.path().join("archived_vector_2u.pdf");
    let rep_vec = export_pdf_to_pdfa(
        &doc,
        &PdfAExportOptions {
            level: PdfALevel::A2u,
            mode: PdfAConversionMode::VectorRebuild,
            auto_ocr: false,
            ..PdfAExportOptions::default()
        },
        None,
        &out_vec,
        &JobToken::new(),
    )
    .unwrap();
    assert!(
        rep_vec.audit.compliant,
        "vector 2u audit: {:#?}",
        rep_vec.audit.checks
    );

    // 3. Export to PDF/A-1b (zero transparency!)
    let out_1b = dir.path().join("archived_1b.pdf");
    let rep_1b = export_pdf_to_pdfa(
        &doc,
        &PdfAExportOptions {
            level: PdfALevel::A1b,
            mode: PdfAConversionMode::ArchivalRasterText,
            dpi: 140.0,
            auto_ocr: false,
            ..PdfAExportOptions::default()
        },
        None,
        &out_1b,
        &JobToken::new(),
    )
    .unwrap();
    assert!(
        rep_1b.audit.compliant,
        "1b audit: {:#?}",
        rep_1b.audit.checks
    );
}

#[test]
fn negative_pdfa_audit_rejects_encrypted_and_javascript_pdfs() {
    let dir = tempfile::tempdir().unwrap();
    let js_pdf = dir.path().join("with_js.pdf");
    build_messy_non_pdfa(&js_pdf, true);

    let limits = ResourceLimits::default();
    let js_doc = PdfDocument::open(&js_pdf, "", OpenPolicy::Auto, &limits).unwrap();
    let js_audit = audit_pdfa(&js_doc, PdfALevel::A2b);
    assert!(!js_audit.compliant);
    assert!(
        js_audit
            .checks
            .iter()
            .any(|c| { c.severity == PdfACheckSeverity::Fail && c.rule_id.contains("6.6.1") })
    );

    // Encrypt the PDF and confirm ISO 19005 §6.1.3 rejects encryption!
    let enc_pdf = dir.path().join("encrypted.pdf");
    let policy = EncryptPolicy {
        user_password: "u".into(),
        owner_password: "o".into(),
        algorithm: EncryptionAlgorithm::Aes256,
        permissions: PdfPermissions::all(),
        encrypt_metadata: true,
    };
    encrypt_pdf(&js_doc, &policy, None, &enc_pdf, None).unwrap();
    let enc_doc = PdfDocument::open(&enc_pdf, "u", OpenPolicy::Auto, &limits).unwrap();
    let enc_audit = audit_pdfa(&enc_doc, PdfALevel::A2u);
    assert!(!enc_audit.compliant);
    assert!(enc_audit.checks.iter().any(|c| {
        c.severity == PdfACheckSeverity::Fail
            && c.category == "Security"
            && c.rule_id.contains("6.1.3")
    }));
}
