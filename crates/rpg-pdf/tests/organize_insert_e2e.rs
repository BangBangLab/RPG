//! End-to-end integration tests for Milestone 6 Pillar 3: Precision External PDF
//! Page Insertion, In-Place Page Replacement, Image-Page Insertion, and Combined
//! Session Commit (text edit + external PDF insert + form design in one atomic save!).
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![allow(clippy::too_many_lines)]
use image::{ImageFormat, Rgb, RgbImage};
use lopdf::{Document as LopdfDoc, Object, Stream, dictionary};
use rpg_io::OpenPolicy;
use rpg_model::{PageIndex, PagePlan, PagePlanEntry, ResourceLimits, Rotation};
use rpg_pdf::{PdfDocument, apply_page_plan_rewrite};
use rpg_text::extract_page_text;
use std::io::Cursor;
use std::sync::Arc;

fn make_labeled_pdf(labels: &[&str]) -> Vec<u8> {
    let mut doc = LopdfDoc::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let mut kids = Vec::new();
    for label in labels {
        let ops = format!("BT /F1 18 Tf 72 720 Td ({label}) Tj ET");
        let cid = doc.add_object(Stream::new(dictionary! {}, ops.into_bytes()));
        let pid = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
            "Contents" => cid,
        });
        kids.push(Object::Reference(pid));
    }
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => labels.len() as i64,
        }),
    );
    let cat_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", cat_id);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

fn make_png_bytes() -> Vec<u8> {
    let mut img = RgbImage::new(32, 24);
    for px in img.pixels_mut() {
        *px = Rgb([40, 180, 120]);
    }
    let mut buf = Cursor::new(Vec::new());
    img.write_to(&mut buf, ImageFormat::Png).unwrap();
    buf.into_inner()
}

#[test]
fn external_pdf_insert_replace_and_image_page_preserve_exact_order() {
    let tmp = tempfile::tempdir().unwrap();
    let base_path = tmp.path().join("base.pdf");
    let ext_path = tmp.path().join("external.pdf");
    let out_insert = tmp.path().join("inserted.pdf");
    let out_replace = tmp.path().join("replaced.pdf");

    std::fs::write(
        &base_path,
        make_labeled_pdf(&["BasePage1", "BasePage2", "BasePage3"]),
    )
    .unwrap();
    std::fs::write(
        &ext_path,
        make_labeled_pdf(&["ExtPageA", "ExtPageB", "ExtPageC"]),
    )
    .unwrap();

    let limits = ResourceLimits::default();
    let base_doc = PdfDocument::open(&base_path, "", OpenPolicy::Auto, &limits).unwrap();

    // 1. Insert external pages 2..=3 (ExtPageB, ExtPageC) right at index 1 (between BasePage1 & BasePage2)
    //    AND insert a PNG image page at index 0!
    let mut plan = PagePlan::identity(base_doc.page_count());
    plan.insert_external_pages(
        1,
        vec![
            PagePlanEntry::ExternalPdfPage {
                source_path: ext_path.clone(),
                source_page: PageIndex(1),
                width_pt: 595.0,
                height_pt: 842.0,
                extra_rotation: Rotation::Deg90,
                crop_override: None,
            },
            PagePlanEntry::ExternalPdfPage {
                source_path: ext_path.clone(),
                source_page: PageIndex(2),
                width_pt: 595.0,
                height_pt: 842.0,
                extra_rotation: Rotation::Deg0,
                crop_override: None,
            },
        ],
    );
    plan.insert_image(0, 400.0, 300.0, Arc::from(make_png_bytes()));
    apply_page_plan_rewrite(&base_doc, &plan, &out_insert, None).unwrap();

    let inserted_doc = PdfDocument::open(&out_insert, "", OpenPolicy::Auto, &limits).unwrap();
    assert_eq!(inserted_doc.page_count(), 6);
    assert!(
        extract_page_text(&inserted_doc, PageIndex(1))
            .unwrap()
            .plain_text()
            .contains("BasePage1")
    );
    assert!(
        extract_page_text(&inserted_doc, PageIndex(2))
            .unwrap()
            .plain_text()
            .contains("ExtPageB")
    );
    assert_eq!(
        inserted_doc.page_metrics(PageIndex(2)).unwrap().rotation,
        Rotation::Deg90
    );
    assert!(
        extract_page_text(&inserted_doc, PageIndex(3))
            .unwrap()
            .plain_text()
            .contains("ExtPageC")
    );
    assert!(
        extract_page_text(&inserted_doc, PageIndex(4))
            .unwrap()
            .plain_text()
            .contains("BasePage2")
    );
    assert!(
        extract_page_text(&inserted_doc, PageIndex(5))
            .unwrap()
            .plain_text()
            .contains("BasePage3")
    );

    // 2. Replace BasePage2 (index 1) in-place with ExtPageA & ExtPageC.
    let mut rep_plan = PagePlan::identity(base_doc.page_count());
    assert!(rep_plan.replace_pages(
        &[1],
        vec![
            PagePlanEntry::ExternalPdfPage {
                source_path: ext_path.clone(),
                source_page: PageIndex(0),
                width_pt: 595.0,
                height_pt: 842.0,
                extra_rotation: Rotation::Deg0,
                crop_override: None,
            },
            PagePlanEntry::ExternalPdfPage {
                source_path: ext_path,
                source_page: PageIndex(2),
                width_pt: 595.0,
                height_pt: 842.0,
                extra_rotation: Rotation::Deg0,
                crop_override: None,
            },
        ]
    ));
    apply_page_plan_rewrite(&base_doc, &rep_plan, &out_replace, None).unwrap();

    let rep_doc = PdfDocument::open(&out_replace, "", OpenPolicy::Auto, &limits).unwrap();
    assert_eq!(rep_doc.page_count(), 4);
    assert!(
        extract_page_text(&rep_doc, PageIndex(0))
            .unwrap()
            .plain_text()
            .contains("BasePage1")
    );
    assert!(
        extract_page_text(&rep_doc, PageIndex(1))
            .unwrap()
            .plain_text()
            .contains("ExtPageA")
    );
    assert!(
        extract_page_text(&rep_doc, PageIndex(2))
            .unwrap()
            .plain_text()
            .contains("ExtPageC")
    );
    assert!(
        extract_page_text(&rep_doc, PageIndex(3))
            .unwrap()
            .plain_text()
            .contains("BasePage3")
    );
}
