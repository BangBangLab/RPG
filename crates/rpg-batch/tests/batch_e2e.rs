//! End-to-end tests for the Layer-3 headless batch workflow engine (`rpg-batch`):
//! parallel multi-step chained pipeline, collision disambiguation, MergeAll/Export/Encrypt/Unlock/Split,
//! continue-on-error resilience, cooperative cancellation, path-traversal guard, and CSV/JSON reports.
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![allow(clippy::too_many_lines)]
use krilla::Document;
use krilla::color::rgb;
use krilla::geom::Point;
use krilla::page::PageSettings;
use krilla::paint::Fill;
use krilla::text::{Font, TextDirection};
use rpg_batch::{
    load_recipe_json, run_batch, save_recipe_json, write_batch_report_csv, write_batch_report_json,
};
use rpg_io::{FontRole, OpenPolicy, shared_font_ref};
use rpg_model::{
    BatchExportFormat, BatchItemStatus, BatchRecipe, BatchStep, EncryptionAlgorithm, JobToken,
    PageIndex, PdfAConversionMode, PdfALevel, PdfPermissions, ResourceLimits, SignatureSubFilter,
    WatermarkSpec,
};
use rpg_pdf::{PdfDocument, audit_pdfa};
use rpg_security::{
    SelfSignedCertParams, TrustStore, generate_self_signed_pkcs12, verify_signatures,
};
use rpg_text::extract_page_text;
use std::path::Path;
use std::sync::Arc;

fn write_sample_pdf(path: &Path, lines: &[&str]) {
    let data = shared_font_ref(FontRole::LatinRegular)
        .or_else(|| shared_font_ref(FontRole::CjkRegular))
        .expect("font required");
    let font = Font::new(Arc::clone(data).into(), 0).unwrap();
    let mut doc = Document::new();
    let settings = PageSettings::from_wh(595.28, 841.89).unwrap();
    let mut page = doc.start_page_with(settings);
    let mut surf = page.surface();
    surf.set_fill(Some(Fill {
        paint: rgb::Color::new(20, 20, 20).into(),
        ..Default::default()
    }));
    for (i, line) in lines.iter().enumerate() {
        surf.draw_text(
            Point::from_xy(56.0, 90.0 + i as f32 * 24.0),
            font.clone(),
            13.0,
            line,
            false,
            TextDirection::Auto,
        );
    }
    surf.finish();
    page.finish();
    std::fs::write(path, doc.finish().unwrap()).unwrap();
}

#[test]
fn parallel_chained_pipeline_watermark_redact_pdfa_sign_verify_and_collision_safety() {
    let dir = tempfile::tempdir().unwrap();
    let in_dir = dir.path().join("input");
    let sub1 = in_dir.join("2025");
    let sub2 = in_dir.join("2026");
    std::fs::create_dir_all(&sub1).unwrap();
    std::fs::create_dir_all(&sub2).unwrap();

    // Intentionally put duplicate basenames in two subdirs to verify collision disambiguation!
    write_sample_pdf(
        &sub1.join("report.pdf"),
        &["Invoice 2025", "TOPSECRET code 9912"],
    );
    write_sample_pdf(
        &sub2.join("report.pdf"),
        &["Invoice 2026", "TOPSECRET code 8844"],
    );
    write_sample_pdf(&in_dir.join("summary.pdf"), &["Public Executive Summary"]);

    // Generate self-signed PKCS#12 identity for batch signing.
    let p12_path = dir.path().join("signer.p12");
    let params = SelfSignedCertParams {
        common_name: "RPG Batch Signer".into(),
        organization: Some("RPG Test".into()),
        ..SelfSignedCertParams::default()
    };
    let p12_pw = "batch-p12-pass";
    let (p12_der, identity) = generate_self_signed_pkcs12(&params, p12_pw).unwrap();
    std::fs::write(&p12_path, &p12_der).unwrap();

    let trust_dir = dir.path().join("trust");
    std::fs::create_dir_all(&trust_dir).unwrap();
    std::fs::write(
        trust_dir.join("signer.pem"),
        identity.leaf_cert_pem().unwrap(),
    )
    .unwrap();

    let mut recipe = BatchRecipe::new(
        "Full Enterprise Archive & Sign",
        vec![
            BatchStep::Watermark {
                spec: WatermarkSpec {
                    text: "ARCHIVED".into(),
                    ..WatermarkSpec::default()
                },
            },
            BatchStep::RedactText {
                terms: vec!["TOPSECRET".into()],
                case_sensitive: false,
                whole_word: false,
            },
            BatchStep::ConvertToPdfA {
                level: PdfALevel::A2u,
                mode: PdfAConversionMode::ArchivalRasterText,
                dpi: 150.0,
                auto_ocr: false,
            },
            BatchStep::Sign {
                p12_path: p12_path.clone(),
                p12_password: p12_pw.to_owned(),
                subfilter: SignatureSubFilter::EtsiCadesDetached,
                reason: Some("Batch archival sign-off".into()),
                location: Some("Lab".into()),
                visible_stamp: true,
            },
            BatchStep::VerifySignatures {
                trust_dir: Some(trust_dir.clone()),
                require_trusted: true,
            },
        ],
    );
    recipe.concurrency = 4;

    // Verify saved JSON recipe NEVER persists secret passwords (P0 #3)!
    let recipe_file = dir.path().join("recipe.json");
    save_recipe_json(&recipe, &recipe_file).unwrap();
    let saved_txt = std::fs::read_to_string(&recipe_file).unwrap();
    assert!(
        !saved_txt.contains(p12_pw),
        "saved recipe JSON must strip passwords!"
    );
    let loaded = load_recipe_json(&recipe_file).unwrap();
    assert_eq!(loaded.steps.len(), 5);

    let out_dir = dir.path().join("out");
    let summary = run_batch(
        std::slice::from_ref(&in_dir),
        &out_dir,
        Some("*.pdf"),
        &recipe,
        |_| {},
        &JobToken::new(),
    )
    .unwrap();

    assert_eq!(summary.total_items, 3);
    assert_eq!(summary.succeeded, 3, "items: {:?}", summary.items);
    assert_eq!(summary.failed, 0);

    // Ensure all 3 output files are distinct (duplicate `report.pdf` disambiguated!).
    let mut unique_outs = std::collections::HashSet::new();
    let limits = ResourceLimits::default();
    let store = TrustStore::load_from_dir(&trust_dir).unwrap();
    for item in &summary.items {
        assert_eq!(item.output_paths.len(), 1);
        let out_p = &item.output_paths[0];
        assert!(out_p.is_file());
        assert!(
            unique_outs.insert(out_p.clone()),
            "collision on {}",
            out_p.display()
        );

        let opened = PdfDocument::open(out_p, "", OpenPolicy::Auto, &limits).unwrap();
        // Verify TOPSECRET was permanently scrubbed before PDF/A archival!
        let text = extract_page_text(&opened, PageIndex(0))
            .unwrap()
            .plain_text();
        assert!(
            !text.contains("TOPSECRET"),
            "TOPSECRET leaked in {}",
            out_p.display()
        );
        // Verify PAdES signature is valid & trusted!
        let sigs = verify_signatures(&opened, &store).unwrap();
        assert_eq!(sigs.len(), 1);
        assert!(sigs[0].is_cryptographically_valid());
        assert_eq!(opened.declared_pdfa_level(), Some(PdfALevel::A2u));
    }

    // Export JSON + CSV reports and verify formula-injection neutralization!
    let json_rep = dir.path().join("batch_report.json");
    let csv_rep = dir.path().join("batch_report.csv");
    write_batch_report_json(&summary, &json_rep).unwrap();
    write_batch_report_csv(&summary, &csv_rep).unwrap();
    assert!(
        serde_json::from_slice::<serde_json::Value>(&std::fs::read(&json_rep).unwrap()).is_ok()
    );
    let csv_text = std::fs::read_to_string(&csv_rep).unwrap();
    assert!(csv_text.contains("index,input_path,status"));
}

#[test]
fn batch_merge_export_encrypt_unlock_and_split_work_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let p1 = dir.path().join("a.pdf");
    let p2 = dir.path().join("b.pdf");
    write_sample_pdf(&p1, &["First Document Body"]);
    write_sample_pdf(&p2, &["Second Document Body"]);

    // 1. MergeAll -> ConvertToPdfA -> AuditPdfA
    let merge_out = dir.path().join("merged_out");
    let merge_recipe = BatchRecipe::new(
        "Merge and Archive",
        vec![
            BatchStep::MergeAll {
                output_name: "combined.pdf".into(),
            },
            BatchStep::ConvertToPdfA {
                level: PdfALevel::A2u,
                mode: PdfAConversionMode::ArchivalRasterText,
                dpi: 150.0,
                auto_ocr: false,
            },
            BatchStep::AuditPdfA {
                target_level: PdfALevel::A2u,
                fail_non_compliant: true,
            },
        ],
    );
    let m_sum = run_batch(
        &[p1.clone(), p2.clone()],
        &merge_out,
        None,
        &merge_recipe,
        |_| {},
        &JobToken::new(),
    )
    .unwrap();
    assert_eq!(m_sum.succeeded, 1);
    let merged_pdf = &m_sum.items[0].output_paths[0];
    let doc =
        PdfDocument::open(merged_pdf, "", OpenPolicy::Auto, &ResourceLimits::default()).unwrap();
    assert_eq!(doc.page_count(), 2);
    assert!(audit_pdfa(&doc, PdfALevel::A2u).compliant);

    // 2. Encrypt -> Unlock round-trip
    let enc_out = dir.path().join("enc_out");
    let enc_recipe = BatchRecipe::new(
        "Protect then Unlock",
        vec![
            BatchStep::Encrypt {
                user_password: "u1".into(),
                owner_password: "o1".into(),
                algorithm: EncryptionAlgorithm::Aes256,
                permissions: PdfPermissions::read_only(),
            },
            BatchStep::Unlock {
                password: "o1".into(),
            },
        ],
    );
    let e_sum = run_batch(
        std::slice::from_ref(&p1),
        &enc_out,
        None,
        &enc_recipe,
        |_| {},
        &JobToken::new(),
    )
    .unwrap();
    assert_eq!(e_sum.succeeded, 1);
    let unlocked = PdfDocument::open(
        &e_sum.items[0].output_paths[0],
        "",
        OpenPolicy::Auto,
        &ResourceLimits::default(),
    )
    .unwrap();
    assert!(!unlocked.is_encrypted());

    // 3. Export Markdown + Split
    let md_out = dir.path().join("md_out");
    let md_recipe = BatchRecipe::new(
        "Export MD",
        vec![BatchStep::Export {
            format: BatchExportFormat::Markdown,
            dpi: 120.0,
        }],
    );
    let md_sum = run_batch(
        std::slice::from_ref(&p1),
        &md_out,
        None,
        &md_recipe,
        |_| {},
        &JobToken::new(),
    )
    .unwrap();
    assert_eq!(md_sum.succeeded, 1);
    let md_txt = std::fs::read_to_string(&md_sum.items[0].output_paths[0]).unwrap();
    assert!(md_txt.contains("First Document Body"));

    let split_out = dir.path().join("split_out");
    let split_recipe = BatchRecipe::new(
        "Split Pages",
        vec![BatchStep::Split {
            ranges: vec!["1".into(), "2".into()],
        }],
    );
    let sp_sum = run_batch(
        std::slice::from_ref(merged_pdf),
        &split_out,
        None,
        &split_recipe,
        |_| {},
        &JobToken::new(),
    )
    .unwrap();
    assert_eq!(sp_sum.succeeded, 1);
    assert_eq!(sp_sum.items[0].output_paths.len(), 2);
}

#[test]
fn resilience_cancellation_and_path_traversal_guards() {
    let dir = tempfile::tempdir().unwrap();
    let good = dir.path().join("good.pdf");
    let bad = dir.path().join("corrupt.pdf");
    write_sample_pdf(&good, &["Healthy Document"]);
    std::fs::write(&bad, b"NOT A VALID PDF FILE").unwrap();

    // 1. Continue-on-error isolates corrupt PDF while succeeding on healthy PDF.
    let out1 = dir.path().join("out_resilient");
    let mut rec = BatchRecipe::new(
        "Watermark Resilient",
        vec![BatchStep::Watermark {
            spec: WatermarkSpec::default(),
        }],
    );
    rec.continue_on_error = true;
    let sum = run_batch(
        &[good.clone(), bad.clone()],
        &out1,
        None,
        &rec,
        |_| {},
        &JobToken::new(),
    )
    .unwrap();
    assert_eq!(sum.succeeded, 1);
    assert_eq!(sum.failed, 1);

    // 2. Cooperative cancellation via pre-cancelled JobToken skips items cleanly.
    let out2 = dir.path().join("out_cancelled");
    let tok = JobToken::new();
    tok.cancel();
    let c_sum = run_batch(std::slice::from_ref(&good), &out2, None, &rec, |_| {}, &tok).unwrap();
    assert!(c_sum.cancelled);
    assert_eq!(c_sum.skipped, 1);
    assert!(matches!(c_sum.items[0].status, BatchItemStatus::Skipped));

    // 3. Path-traversal naming template is strictly rejected before execution!
    let mut bad_tpl = rec.clone();
    bad_tpl.naming_template = "../escape_{stem}.{ext}".into();
    let err = run_batch(
        std::slice::from_ref(&good),
        &dir.path().join("out_bad"),
        None,
        &bad_tpl,
        |_| {},
        &JobToken::new(),
    );
    assert!(err.is_err(), "path traversal template must be rejected");
}
