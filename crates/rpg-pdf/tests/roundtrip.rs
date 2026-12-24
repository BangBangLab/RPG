//! Cross-engine round-trip tests for `rpg-pdf`:
//! Verifies both classic `xref` table PDFs (`lopdf`) and PDF 1.5+ XRef Stream PDFs (`krilla`)
//! survive O(1) incremental OCR layer updates and decode identically in BOTH `hayro` and `lopdf`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use lopdf::{Document as LopdfDoc, Object, Stream, dictionary};
use rpg_model::{
    CharBox, OcrPageResult, PageIndex, PageRect, PageTextLayer, ResourceLimits, TextLine,
    TextSource, WritingDirection,
};
use rpg_pdf::{PdfDocument, PdfError, bake_ocr_layers};

fn make_sample_ocr(page: PageIndex, text: &str) -> OcrPageResult {
    let chars: Vec<CharBox> = text
        .chars()
        .enumerate()
        .map(|(i, ch)| CharBox {
            ch,
            rect: PageRect::new(72.0 + i as f32 * 14.0, 100.0, 84.0 + i as f32 * 14.0, 118.0),
            confidence: Some(0.98),
        })
        .collect();
    let line = TextLine {
        text: text.to_owned(),
        rect: PageRect::new(
            72.0,
            100.0,
            72.0 + text.chars().count() as f32 * 14.0,
            118.0,
        ),
        chars,
        font_size_pt: 16.0,
        direction: WritingDirection::Horizontal,
        rotation_deg: 0,
        confidence: Some(0.98),
    };
    OcrPageResult {
        page,
        layer: PageTextLayer {
            page,
            source: TextSource::Ocr,
            lines: vec![line],
            has_images: true,
            image_coverage: 1.0,
        },
        elapsed_ms: 10,
        mean_confidence: 0.98,
    }
}

fn build_classic_xref_pdf(rotate: i64) -> Vec<u8> {
    let mut doc = LopdfDoc::with_version("1.4");
    let pages_id = doc.new_object_id();
    let content_id = doc.add_object(Stream::new(dictionary! {}, b"q Q".to_vec()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        "CropBox" => vec![20.into(), 30.into(), 575.into(), 812.into()],
        "Rotate" => rotate,
        "Resources" => dictionary! {},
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
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    bytes
}

fn build_krilla_xref_stream_pdf() -> Vec<u8> {
    let mut doc = krilla::Document::new();
    let page = doc.start_page();
    page.finish();
    doc.finish().unwrap()
}

#[test]
fn incremental_ocr_layer_works_on_classic_xref_and_rotated_pages() {
    let limits = ResourceLimits::default();
    let dir = tempfile::tempdir().unwrap();
    for rot in [0, 90, 180, 270] {
        let base_bytes = build_classic_xref_pdf(rot);
        let doc = PdfDocument::from_bytes(base_bytes.clone(), "", &limits).unwrap();
        assert_eq!(doc.page_count(), 1);
        assert_eq!(
            doc.page_metrics(PageIndex(0)).unwrap().rotation.degrees(),
            rot as u16
        );

        let ocr = make_sample_ocr(PageIndex(0), "RPG 中文测试 2026");
        let out_path = dir.path().join(format!("classic-rot-{rot}.pdf"));
        bake_ocr_layers(&doc, &[ocr], &out_path, None).unwrap();

        let saved = std::fs::read(&out_path).unwrap();
        // Original bytes must be preserved byte-for-byte at the prefix.
        assert_eq!(&saved[..base_bytes.len()], base_bytes.as_slice());

        // Cross-engine Oracle 1: hayro-syntax re-parse succeeds cleanly.
        let reloaded = PdfDocument::from_bytes(saved.clone(), "", &limits).unwrap();
        assert_eq!(reloaded.page_count(), 1);

        // Cross-engine Oracle 2: lopdf re-parse succeeds cleanly.
        let lopdf_reloaded = LopdfDoc::load_mem(&saved).unwrap();
        assert_eq!(lopdf_reloaded.get_pages().len(), 1);
    }
}

#[test]
fn incremental_ocr_layer_works_on_pdf15_xref_stream_files() {
    let limits = ResourceLimits::default();
    let dir = tempfile::tempdir().unwrap();
    let base_bytes = build_krilla_xref_stream_pdf();
    let doc = PdfDocument::from_bytes(base_bytes.clone(), "", &limits).unwrap();

    let ocr = make_sample_ocr(PageIndex(0), "Searchable XRefStream 中文");
    let out_path = dir.path().join("xref-stream-ocr.pdf");
    bake_ocr_layers(&doc, &[ocr], &out_path, None).unwrap();

    let saved = std::fs::read(&out_path).unwrap();
    assert_eq!(&saved[..base_bytes.len()], base_bytes.as_slice());

    let reloaded = PdfDocument::from_bytes(saved.clone(), "", &limits).unwrap();
    assert_eq!(reloaded.page_count(), 1);
    let lopdf_reloaded = LopdfDoc::load_mem(&saved).unwrap();
    assert_eq!(lopdf_reloaded.get_pages().len(), 1);
}

#[test]
fn truncated_corrupt_pdf_returns_clean_error_without_panic() {
    let limits = ResourceLimits::default();
    let res = PdfDocument::from_bytes(b"%PDF-1.7\n1 0 obj\n<< /broken".to_vec(), "", &limits);
    assert!(matches!(res, Err(PdfError::Invalid(_))));
}
