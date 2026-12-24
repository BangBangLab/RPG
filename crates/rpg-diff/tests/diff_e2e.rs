//! End-to-end tests for multi-document PDF comparison (`rpg-diff`):
//! identical docs, English+CJK word diff with `PageRect`s, Smart LCS page alignment,
//! pixel visual-only change detection, multi-doc comparison, and XSS-safe HTML/JSON/MD/PDF reports.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use krilla::Document;
use krilla::color::rgb;
use krilla::geom::{PathBuilder, Point, Rect};
use krilla::metadata::Metadata;
use krilla::page::PageSettings;
use krilla::paint::Fill;
use krilla::text::{Font, TextDirection};
use rpg_diff::{
    ReportRenderContext, compare_many, compare_pdfs, write_diff_report_html,
    write_diff_report_json, write_diff_report_markdown, write_diff_report_pdf,
};
use rpg_io::{FontRole, OpenPolicy, shared_font_ref};
use rpg_model::{DiffOptions, JobToken, PageAlignMode, PageDiffStatus, ResourceLimits};
use rpg_pdf::PdfDocument;
use std::path::Path;
use std::sync::Arc;

fn load_test_font(cjk: bool) -> Font {
    let data = if cjk {
        shared_font_ref(FontRole::CjkRegular).or_else(|| shared_font_ref(FontRole::LatinRegular))
    } else {
        shared_font_ref(FontRole::LatinRegular).or_else(|| shared_font_ref(FontRole::CjkRegular))
    }
    .expect("system TrueType font required");
    Font::new(Arc::clone(data).into(), 0).expect("valid font")
}

fn build_pdf(path: &Path, title: &str, pages: &[(&[&str], Option<[u8; 3]>)]) {
    let latin = load_test_font(false);
    let cjk = load_test_font(true);
    let mut doc = Document::new();
    doc.set_metadata(
        Metadata::new()
            .title(title.to_owned())
            .producer("RPG Diff Test".to_owned()),
    );
    let settings = PageSettings::from_wh(595.28, 841.89).unwrap();
    for &(lines, box_rgb) in pages {
        let mut page = doc.start_page_with(settings.clone());
        let mut surf = page.surface();
        if let Some([r, g, b]) = box_rgb {
            let mut pb = PathBuilder::new();
            pb.push_rect(Rect::from_xywh(60.0, 260.0, 220.0, 90.0).unwrap());
            surf.set_fill(Some(Fill {
                paint: rgb::Color::new(r, g, b).into(),
                ..Default::default()
            }));
            surf.draw_path(&pb.finish().unwrap());
        }
        surf.set_fill(Some(Fill {
            paint: rgb::Color::new(15, 23, 42).into(),
            ..Default::default()
        }));
        for (idx, line) in lines.iter().enumerate() {
            let font = if line.is_ascii() {
                latin.clone()
            } else {
                cjk.clone()
            };
            surf.draw_text(
                Point::from_xy(60.0, 90.0 + idx as f32 * 24.0),
                font,
                13.0,
                line,
                false,
                TextDirection::Auto,
            );
        }
        surf.finish();
        page.finish();
    }
    let bytes = doc.finish().unwrap();
    std::fs::write(path, bytes).unwrap();
}

#[test]
fn identical_pdfs_produce_zero_differences() {
    let dir = tempfile::tempdir().unwrap();
    let a_path = dir.path().join("same_a.pdf");
    let b_path = dir.path().join("same_b.pdf");
    let pages = &[
        (
            &[
                "Master Services Agreement",
                "Clause 1: Payment due in 30 days.",
            ][..],
            None,
        ),
        (
            &["Clause 2: Governing Law", "All terms remain unchanged."][..],
            None,
        ),
    ];
    build_pdf(&a_path, "MSA v1", pages);
    build_pdf(&b_path, "MSA v1", pages);

    let limits = ResourceLimits::default();
    let doc_a = PdfDocument::open(&a_path, "", OpenPolicy::Auto, &limits).unwrap();
    let doc_b = PdfDocument::open(&b_path, "", OpenPolicy::Auto, &limits).unwrap();
    let rep = compare_pdfs(
        &doc_a,
        &doc_b,
        &DiffOptions::default(),
        None,
        &JobToken::new(),
    )
    .unwrap();

    assert!(!rep.summary.has_differences);
    assert_eq!(rep.summary.identical_pages, 2);
    assert_eq!(rep.summary.modified_pages, 0);
    assert_eq!(rep.summary.total_text_hunks, 0);
    assert!(rep.summary.overall_visual_similarity.unwrap() >= 99.9);
}

#[test]
fn semantic_word_diff_preserves_bounding_rects_for_latin_and_cjk() {
    let dir = tempfile::tempdir().unwrap();
    let a_path = dir.path().join("rev1.pdf");
    let b_path = dir.path().join("rev2.pdf");
    build_pdf(
        &a_path,
        "Contract Rev 1",
        &[(
            &[
                "Payment shall be settled within 30 days of invoice.",
                "合同金额为人民币十万元整。",
            ][..],
            None,
        )],
    );
    build_pdf(
        &b_path,
        "Contract Rev 2",
        &[(
            &[
                "Payment shall be settled within 45 days of invoice.",
                "合同金额为人民币十五万元整。",
            ][..],
            None,
        )],
    );

    let limits = ResourceLimits::default();
    let doc_a = PdfDocument::open(&a_path, "", OpenPolicy::Auto, &limits).unwrap();
    let doc_b = PdfDocument::open(&b_path, "", OpenPolicy::Auto, &limits).unwrap();
    let rep = compare_pdfs(
        &doc_a,
        &doc_b,
        &DiffOptions::default(),
        None,
        &JobToken::new(),
    )
    .unwrap();

    assert!(rep.summary.has_differences);
    assert_eq!(rep.summary.modified_pages, 1);
    assert!(rep.summary.metadata_changes >= 1); // Title changed
    let p = &rep.pages[0];
    assert_eq!(p.status, PageDiffStatus::Modified);
    assert!(!p.text_hunks.is_empty());
    let all_del: String = p
        .text_hunks
        .iter()
        .map(|h| h.deleted_text.as_str())
        .collect();
    let all_ins: String = p
        .text_hunks
        .iter()
        .map(|h| h.inserted_text.as_str())
        .collect();
    assert!(
        all_del.contains("30"),
        "expected '30' deleted, got: {all_del}"
    );
    assert!(
        all_ins.contains("45"),
        "expected '45' inserted, got: {all_ins}"
    );
    if shared_font_ref(FontRole::CjkRegular).is_some() {
        assert!(
            all_ins.contains('五'),
            "expected CJK insertion, got: {all_ins}"
        );
    }
    assert!(
        p.text_hunks
            .iter()
            .any(|h| !h.rects_a.is_empty() && !h.rects_b.is_empty())
    );
}

#[test]
fn smart_lcs_aligns_inserted_cover_page_unlike_positional() {
    let dir = tempfile::tempdir().unwrap();
    let a_path = dir.path().join("base3.pdf");
    let b_path = dir.path().join("rev4.pdf");
    build_pdf(
        &a_path,
        "Spec",
        &[
            (
                &["Chapter One: Introduction to pure Rust PDF processing."][..],
                None,
            ),
            (
                &["Chapter Two: Archival PDF/A compliance rules and fonts."][..],
                None,
            ),
            (
                &["Chapter Three: Appendix and closing signatures."][..],
                None,
            ),
        ],
    );
    build_pdf(
        &b_path,
        "Spec",
        &[
            (
                &["EXECUTIVE COVER SHEET - CONFIDENTIAL RELEASE 2026"][..],
                None,
            ),
            (
                &["Chapter One: Introduction to pure Rust PDF processing."][..],
                None,
            ),
            (
                &["Chapter Two: Archival PDF/A compliance rules and ICC profiles."][..],
                None,
            ),
            (
                &["Chapter Three: Appendix and closing signatures."][..],
                None,
            ),
        ],
    );

    let limits = ResourceLimits::default();
    let doc_a = PdfDocument::open(&a_path, "", OpenPolicy::Auto, &limits).unwrap();
    let doc_b = PdfDocument::open(&b_path, "", OpenPolicy::Auto, &limits).unwrap();

    let smart = compare_pdfs(
        &doc_a,
        &doc_b,
        &DiffOptions {
            align_mode: PageAlignMode::SmartContent,
            ..DiffOptions::default()
        },
        None,
        &JobToken::new(),
    )
    .unwrap();
    assert_eq!(smart.summary.added_pages, 1);
    assert_eq!(smart.summary.identical_pages, 2);
    assert_eq!(smart.summary.modified_pages, 1);
    assert_eq!(smart.pages[0].status, PageDiffStatus::AddedInB);

    let pos = compare_pdfs(
        &doc_a,
        &doc_b,
        &DiffOptions {
            align_mode: PageAlignMode::Positional,
            ..DiffOptions::default()
        },
        None,
        &JobToken::new(),
    )
    .unwrap();
    assert_eq!(pos.summary.modified_pages, 3);
    assert_eq!(pos.summary.added_pages, 1);
}

#[test]
fn visual_only_graphic_change_detected_and_all_four_reports_exported_safely() {
    let dir = tempfile::tempdir().unwrap();
    let a_path = dir.path().join("gfx_a.pdf");
    let b_path = dir.path().join("gfx_b.pdf");
    let c_path = dir.path().join("gfx_c.pdf");

    // Identical text, different banner fill color (visual-only change!) + XSS payload in title.
    build_pdf(
        &a_path,
        "<script>alert('xss')</script>",
        &[(&["Visual Regression Banner Test"][..], Some([24, 90, 219]))],
    );
    build_pdf(
        &b_path,
        "Clean Title <img src=x onerror=alert(1)>",
        &[(&["Visual Regression Banner Test"][..], Some([220, 38, 38]))],
    );
    build_pdf(
        &c_path,
        "Revision 3",
        &[(
            &["Visual Regression Banner Test Updated"][..],
            Some([22, 163, 74]),
        )],
    );

    let limits = ResourceLimits::default();
    let doc_a = PdfDocument::open(&a_path, "", OpenPolicy::Auto, &limits).unwrap();
    let doc_b = PdfDocument::open(&b_path, "", OpenPolicy::Auto, &limits).unwrap();

    let rep = compare_pdfs(
        &doc_a,
        &doc_b,
        &DiffOptions::default(),
        None,
        &JobToken::new(),
    )
    .unwrap();
    assert_eq!(rep.pages[0].text_hunks.len(), 0);
    assert_eq!(rep.pages[0].status, PageDiffStatus::Modified);
    assert!(!rep.pages[0].visual_regions.is_empty());
    assert!(rep.pages[0].visual_similarity.unwrap() < 99.5);

    // Multi-document comparison (Base vs Rev1, Rev2).
    let multi = compare_many(
        &a_path,
        &[b_path.clone(), c_path.clone()],
        "",
        "",
        &DiffOptions::default(),
        None,
        &JobToken::new(),
    )
    .unwrap();
    assert_eq!(multi.comparisons.len(), 2);

    // Export all 4 formats & verify parsing + strict HTML XSS escaping!
    let html_p = dir.path().join("report.html");
    let json_p = dir.path().join("report.json");
    let md_p = dir.path().join("report.md");
    let pdf_p = dir.path().join("report.pdf");
    let ctx = ReportRenderContext {
        doc_a: Some(&doc_a),
        doc_b: Some(&doc_b),
        dpi: 96.0,
        pixel_threshold: 18,
        limits,
        token: JobToken::new(),
    };
    write_diff_report_html(&rep, &ctx, &html_p).unwrap();
    write_diff_report_json(&rep, &json_p).unwrap();
    write_diff_report_markdown(&rep, &md_p).unwrap();
    write_diff_report_pdf(&rep, &ctx, &pdf_p).unwrap();

    let html = std::fs::read_to_string(&html_p).unwrap();
    assert!(
        !html.contains("<script>alert"),
        "HTML report must escape script tags!"
    );
    assert!(html.contains("&lt;script&gt;"));
    assert!(html.contains("data:image/png;base64,"));

    let parsed_json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&json_p).unwrap()).unwrap();
    assert_eq!(parsed_json["summary"]["modified_pages"], 1);

    let md = std::fs::read_to_string(&md_p).unwrap();
    assert!(md.contains("# PDF Comparison Report"));
    assert!(!md.contains("<script>"));

    let diff_pdf = PdfDocument::open(&pdf_p, "", OpenPolicy::Auto, &limits).unwrap();
    assert!(diff_pdf.page_count() >= 2);
}
