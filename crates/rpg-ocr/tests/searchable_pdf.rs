//! End-to-end scanned-PDF -> offline PP-OCRv6 -> O(1) incremental `3 Tr` searchable PDF
//! -> cross-engine text extraction & coordinate verification test.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use lopdf::{Document as LopdfDoc, Object, Stream, dictionary};
use rpg_io::ResourceLocator;
use rpg_model::{OcrConfig, PageIndex, ResourceLimits, SearchOptions};
use rpg_ocr::{OcrEngine, recognize_page};
use rpg_pdf::{PdfDocument, bake_ocr_layers};
use rpg_render::{RenderTheme, rasterize_page};
use rpg_text::{extract_page_text, search_page};

/// Build a pure-image scanned PDF (zero native text operators!) by rasterizing a clean
/// text page into an uncompressed RGB image XObject and wrapping it in a fresh PDF.
fn synthesize_scanned_pdf() -> Vec<u8> {
    // 1. Build a source PDF with crisp bold Helvetica text so we get a realistic scan bitmap.
    let mut src = LopdfDoc::with_version("1.4");
    let pages_id = src.new_object_id();
    let font_id = src.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica-Bold",
    });
    let stream_text = b"BT /F1 36 Tf 72 680 Td (RUST PDF GLYPH 2026) Tj 0 -64 Td /F1 28 Tf (OFFLINE SEARCHABLE OCR TEST) Tj ET";
    let content_id = src.add_object(Stream::new(dictionary! {}, stream_text.to_vec()));
    let page_id = src.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
        "Contents" => content_id,
    });
    src.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![page_id.into()],
            "Count" => 1,
        }),
    );
    let cat_id = src.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    src.trailer.set("Root", cat_id);
    let mut src_bytes = Vec::new();
    src.save_to(&mut src_bytes).unwrap();

    // 2. Rasterize source PDF to RGB pixels (200 DPI) to simulate a scanner image.
    let limits = ResourceLimits::default();
    let src_doc = PdfDocument::from_bytes(src_bytes, "", &limits).unwrap();
    let bmp = rasterize_page(
        &src_doc,
        PageIndex(0),
        2.5,
        RenderTheme::Normal,
        false,
        &limits,
    )
    .unwrap();
    let mut rgb = Vec::with_capacity((bmp.width * bmp.height * 3) as usize);
    for px in bmp.rgba.as_chunks::<4>().0 {
        rgb.extend_from_slice(&px[..3]);
    }

    // 3. Wrap the raster pixels into a brand-new image-only PDF (ZERO text operators).
    let mut scan = LopdfDoc::with_version("1.4");
    let s_pages_id = scan.new_object_id();
    let img_id = scan.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => bmp.width as i64,
            "Height" => bmp.height as i64,
            "ColorSpace" => "DeviceRGB",
            "BitsPerComponent" => 8,
        },
        rgb,
    ));
    let draw_img = b"q 612 0 0 792 0 0 cm /Im0 Do Q";
    let s_content_id = scan.add_object(Stream::new(dictionary! {}, draw_img.to_vec()));
    let s_page_id = scan.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => s_pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Resources" => dictionary! { "XObject" => dictionary! { "Im0" => img_id } },
        "Contents" => s_content_id,
    });
    scan.objects.insert(
        s_pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![s_page_id.into()],
            "Count" => 1,
        }),
    );
    let s_cat_id = scan.add_object(dictionary! { "Type" => "Catalog", "Pages" => s_pages_id });
    scan.trailer.set("Root", s_cat_id);
    let mut out = Vec::new();
    scan.save_to(&mut out).unwrap();
    out
}

#[test]
fn scanned_pdf_ocr_roundtrip_creates_searchable_text_layer() {
    let limits = ResourceLimits::default();
    let scan_bytes = synthesize_scanned_pdf();
    let scan_doc = PdfDocument::from_bytes(scan_bytes.clone(), "", &limits).unwrap();

    // Confirm scan PDF has zero native text and is automatically flagged as scanned.
    let before = extract_page_text(&scan_doc, PageIndex(0)).unwrap();
    assert_eq!(before.non_whitespace_chars(), 0);
    assert!(
        before.is_likely_scanned(),
        "expected image-only page to be detected as scanned"
    );

    let locator = ResourceLocator::new();
    let engine = match OcrEngine::load(OcrConfig::default(), &locator) {
        Ok(eng) => eng,
        Err(err) => {
            eprintln!("Skipping live OCR assertion (set RPG_MODEL_DIR to run): {err}");
            return;
        }
    };

    let ocr_res = recognize_page(&engine, &scan_doc, PageIndex(0), &limits).unwrap();
    let recognized_text = ocr_res.layer.plain_text().to_uppercase();
    assert!(
        recognized_text.contains("RUST") && recognized_text.contains("GLYPH"),
        "expected OCR to recognize synthesized scan text, got: {recognized_text:?}"
    );

    // Bake the invisible `3 Tr` text layer via O(1) incremental update.
    let dir = tempfile::tempdir().unwrap();
    let out_path = dir.path().join("searchable.pdf");
    bake_ocr_layers(&scan_doc, &[ocr_res], &out_path, None).unwrap();

    let saved = std::fs::read(&out_path).unwrap();
    let delta = saved.len() - scan_bytes.len();
    assert!(
        delta < 64 * 1024,
        "incremental OCR layer should be tiny, got {delta} bytes"
    );

    // Verify with independent `hayro-interpret` text extractor (`rpg-text`)!
    let searchable_doc = PdfDocument::from_bytes(saved.clone(), "", &limits).unwrap();
    let after = extract_page_text(&searchable_doc, PageIndex(0)).unwrap();
    let extracted_upper = after.plain_text().to_uppercase();
    assert!(
        extracted_upper.contains("RUST") && extracted_upper.contains("GLYPH"),
        "expected baked 3 Tr layer to be extracted by hayro-interpret, got: {extracted_upper:?}"
    );
    let hits = search_page(&after, "GLYPH", SearchOptions::default()).unwrap();
    assert!(!hits.is_empty(), "expected search hit on baked OCR layer");
    assert!(
        !hits[0].rects.is_empty(),
        "expected valid highlight rect on baked OCR layer"
    );

    // Verify independent `lopdf` parser also reads the incrementally updated PDF cleanly.
    let lopdf_doc = LopdfDoc::load_mem(&saved).unwrap();
    assert_eq!(lopdf_doc.get_pages().len(), 1);
}
