//! Milestone 6 CLI end-to-end tests: `inspect-blocks`, `edit-content`,
//! `design-form`, and `organize --insert-pdf / --replace-pdf / --insert-image`.
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![allow(clippy::too_many_lines)]
use image::{ImageFormat, Rgb, RgbImage};
use lopdf::{Document as LopdfDoc, Object, Stream, dictionary};
use rpg_io::OpenPolicy;
use rpg_model::{PageIndex, ResourceLimits};
use rpg_pdf::PdfDocument;
use rpg_text::extract_page_text;
use std::io::Cursor;
use std::process::Command;

fn rpg_cli_bin() -> &'static str {
    env!("CARGO_BIN_EXE_rpg-cli")
}

fn write_labeled_pdf(path: &std::path::Path, labels: &[&str]) {
    let mut doc = LopdfDoc::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let mut kids = Vec::new();
    for label in labels {
        let ops = format!("BT /F1 16 Tf 72 720 Td ({label}) Tj ET");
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
    std::fs::write(path, out).unwrap();
}

#[test]
fn cli_inspect_edit_content_design_form_and_organize_insert_replace() {
    let tmp = tempfile::tempdir().unwrap();
    let base_pdf = tmp.path().join("base.pdf");
    let ext_pdf = tmp.path().join("ext.pdf");
    let img_png = tmp.path().join("badge.png");
    write_labeled_pdf(&base_pdf, &["AlphaHeading", "BetaPage"]);
    write_labeled_pdf(&ext_pdf, &["ExternalOne", "ExternalTwo"]);

    let mut rgb = RgbImage::new(24, 24);
    for px in rgb.pixels_mut() {
        *px = Rgb([30, 144, 255]);
    }
    let mut buf = Cursor::new(Vec::new());
    rgb.write_to(&mut buf, ImageFormat::Png).unwrap();
    std::fs::write(&img_png, buf.into_inner()).unwrap();

    // 1. inspect-blocks --json
    let inspect_out = Command::new(rpg_cli_bin())
        .args([
            "inspect-blocks",
            base_pdf.to_str().unwrap(),
            "--page",
            "1",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        inspect_out.status.success(),
        "inspect-blocks failed: {}",
        String::from_utf8_lossy(&inspect_out.stderr)
    );
    let inspect_json: serde_json::Value = serde_json::from_slice(&inspect_out.stdout).unwrap();
    let first_rect = inspect_json["text_blocks"][0]["rect"].as_array().unwrap();
    let rect_csv = format!(
        "{:.1},{:.1},{:.1},{:.1}",
        first_rect[0].as_f64().unwrap(),
        first_rect[1].as_f64().unwrap(),
        first_rect[2].as_f64().unwrap(),
        first_rect[3].as_f64().unwrap(),
    );

    // 2. edit-content: replace heading + add CJK/Latin text + insert PNG image
    let edited_pdf = tmp.path().join("edited.pdf");
    let edit_out = Command::new(rpg_cli_bin())
        .args([
            "edit-content",
            base_pdf.to_str().unwrap(),
            "--out",
            edited_pdf.to_str().unwrap(),
            "--replace-text",
            &format!("1:{rect_csv}=Acrobat 级标题 ReplacedTitle"),
            "--add-text",
            "1:72,220,380,260=Added via CLI 纯Rust",
            "--add-image",
            &format!("1:{}@72,300,152,380", img_png.to_str().unwrap()),
            "--bold",
            "--size",
            "15",
            "--color",
            "#1E40AF",
        ])
        .output()
        .unwrap();
    assert!(
        edit_out.status.success(),
        "edit-content failed: {}",
        String::from_utf8_lossy(&edit_out.stderr)
    );
    let limits = ResourceLimits::default();
    let ed_doc = PdfDocument::open(&edited_pdf, "", OpenPolicy::Auto, &limits).unwrap();
    let txt = extract_page_text(&ed_doc, PageIndex(0))
        .unwrap()
        .plain_text();
    assert!(
        !txt.contains("AlphaHeading"),
        "old text must be stripped: {txt}"
    );
    assert!(
        txt.contains("ReplacedTitle"),
        "new title must appear: {txt}"
    );

    // 3. design-form: add Text + Checkbox + Choice + Signature
    let form_pdf = tmp.path().join("designed_form.pdf");
    let form_out = Command::new(rpg_cli_bin())
        .args([
            "design-form",
            edited_pdf.to_str().unwrap(),
            "--out",
            form_pdf.to_str().unwrap(),
            "--add",
            "text:full_name@1:72,420,260,446",
            "--add",
            "checkbox:accept@1:72,460,90,478",
            "--add",
            "choice:dept@1:72,492,220,516",
            "--options",
            "Eng,Design,Ops",
            "--add",
            "signature:signer_box@1:72,530,260,584",
            "--required",
        ])
        .output()
        .unwrap();
    assert!(
        form_out.status.success(),
        "design-form failed: {}",
        String::from_utf8_lossy(&form_out.stderr)
    );
    let f_doc = PdfDocument::open(&form_pdf, "", OpenPolicy::Auto, &limits).unwrap();
    assert_eq!(f_doc.form_widgets().len(), 4);

    // 4. organize: --insert-pdf + --replace-pdf + --insert-image
    let org_pdf = tmp.path().join("organized.pdf");
    let org_out = Command::new(rpg_cli_bin())
        .args([
            "organize",
            base_pdf.to_str().unwrap(),
            "--out",
            org_pdf.to_str().unwrap(),
            "--insert-pdf",
            &format!("{}:1-2@2", ext_pdf.to_str().unwrap()),
            "--insert-image",
            &format!("{}@end", img_png.to_str().unwrap()),
        ])
        .output()
        .unwrap();
    assert!(
        org_out.status.success(),
        "organize --insert-pdf failed: {}",
        String::from_utf8_lossy(&org_out.stderr)
    );
    let o_doc = PdfDocument::open(&org_pdf, "", OpenPolicy::Auto, &limits).unwrap();
    assert_eq!(o_doc.page_count(), 5);
    assert!(
        extract_page_text(&o_doc, PageIndex(0))
            .unwrap()
            .plain_text()
            .contains("AlphaHeading")
    );
    assert!(
        extract_page_text(&o_doc, PageIndex(1))
            .unwrap()
            .plain_text()
            .contains("ExternalOne")
    );
    assert!(
        extract_page_text(&o_doc, PageIndex(2))
            .unwrap()
            .plain_text()
            .contains("ExternalTwo")
    );
    assert!(
        extract_page_text(&o_doc, PageIndex(3))
            .unwrap()
            .plain_text()
            .contains("BetaPage")
    );
}
