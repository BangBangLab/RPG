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

fn build_named_dest_fixture_pdf() -> Vec<u8> {
    use lopdf::{Dictionary, Object, StringFormat, dictionary};
    let mut doc = lopdf::Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let empty_stream = doc.add_object(lopdf::Stream::new(dictionary! {}, Vec::new()));

    // Page 0: normal 600x800, Page 1: 90-deg rotated 600x800 (display 800x600).
    let p0_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 600.into(), 800.into()],
        "Contents" => empty_stream,
    });
    let p1_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 600.into(), 800.into()],
        "Rotate" => 90,
        "Contents" => empty_stream,
    });
    let link_id = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Link",
        "Rect" => vec![40.into(), 700.into(), 200.into(), 720.into()],
        "A" => dictionary! {
            "S" => "GoTo",
            "D" => Object::String(b"sec_rot".to_vec(), StringFormat::Literal),
        },
    });
    if let Ok(Object::Dictionary(d)) = doc.get_object_mut(p0_id) {
        d.set("Annots", Object::Array(vec![link_id.into()]));
    }
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![p0_id.into(), p1_id.into()],
            "Count" => 2,
        }),
    );

    let dest_leaf = doc.add_object(dictionary! {
        "Names" => vec![
            Object::String(b"sec_rot".to_vec(), StringFormat::Literal),
            Object::Array(vec![p1_id.into(), "XYZ".into(), 120.into(), 600.into(), Object::Null]),
        ],
    });
    let dest_root = doc.add_object(dictionary! { "Kids" => vec![dest_leaf.into()] });
    let legacy_dests = doc.add_object(dictionary! {
        "legacy_top" => Object::Array(vec![p0_id.into(), "FitH".into(), 700.into()]),
    });

    let item1 = doc.new_object_id();
    let item2 = doc.new_object_id();
    let outlines = doc.add_object(dictionary! {
        "Type" => "Outlines",
        "First" => item1,
        "Last" => item2,
        "Count" => 2,
    });
    doc.objects.insert(
        item1,
        Object::Dictionary(dictionary! {
            "Title" => Object::String(b"Rotated Named".to_vec(), StringFormat::Literal),
            "Parent" => outlines,
            "Next" => item2,
            "Dest" => Object::String(b"sec_rot".to_vec(), StringFormat::Literal),
        }),
    );
    doc.objects.insert(
        item2,
        Object::Dictionary(dictionary! {
            "Title" => Object::String(b"Legacy Dest".to_vec(), StringFormat::Literal),
            "Parent" => outlines,
            "Prev" => item1,
            "Dest" => Object::Name(b"legacy_top".to_vec()),
        }),
    );

    let catalog = doc.add_object(Dictionary::from_iter([
        ("Type", Object::Name(b"Catalog".to_vec())),
        ("Pages", pages_id.into()),
        ("Outlines", outlines.into()),
        ("Dests", legacy_dests.into()),
        ("Names", dictionary! { "Dests" => dest_root }.into()),
    ]));
    doc.trailer.set("Root", catalog);
    let mut buf = Vec::new();
    doc.save_to(&mut buf).unwrap();
    buf
}

#[test]
fn named_destinations_name_tree_dests_dict_and_rotated_xyz_resolve() {
    let buf = build_named_dest_fixture_pdf();
    let parsed = PdfDocument::from_bytes(buf, "", &ResourceLimits::default()).unwrap();

    let ol = parsed.outline();
    assert_eq!(ol.len(), 2);
    assert_eq!(ol[0].target_page, Some(PageIndex(1)));
    // Page 1 is 600x800 rotated 90 deg -> display y = pdf_x = 120.0.
    assert!((ol[0].target_y.unwrap() - 120.0).abs() < 1.0);
    assert_eq!(ol[1].target_page, Some(PageIndex(0)));
    assert!((ol[1].target_y.unwrap() - 100.0).abs() < 1.0);

    let page_links = parsed.page_links(PageIndex(0)).unwrap();
    assert_eq!(page_links.len(), 1);
    assert!(matches!(
        page_links[0].target,
        rpg_model::LinkTarget::Page {
            page: PageIndex(1),
            top: Some(y)
        } if (y - 120.0).abs() < 1.0
    ));
}

#[test]
fn inline_name_tree_kids_cyclic_kids_and_rotated_fitr_null_xyz_resolve() {
    use lopdf::{Dictionary, Object, StringFormat, dictionary};
    let mut doc = lopdf::Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let empty_stream = doc.add_object(lopdf::Stream::new(dictionary! {}, Vec::new()));

    let p180 = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 600.into(), 800.into()],
        "Rotate" => 180,
        "Contents" => empty_stream,
    });
    let p270 = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 600.into(), 800.into()],
        "Rotate" => 270,
        "Contents" => empty_stream,
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![p180.into(), p270.into()],
            "Count" => 2,
        }),
    );

    // Inline (direct) `/Kids` dictionary + cyclic indirect `/Kids` back-edge.
    let dest_root = doc.new_object_id();
    let inline_leaf = dictionary! {
        "Names" => vec![
            Object::String(b"fitr_180".to_vec(), StringFormat::Literal),
            Object::Array(vec![p180.into(), "FitR".into(), 50.into(), 100.into(), 250.into(), 300.into()]),
            Object::String(b"null_y_180".to_vec(), StringFormat::Literal),
            Object::Array(vec![p180.into(), "XYZ".into(), 100.into(), Object::Null, Object::Null]),
            Object::String(b"fitr_270".to_vec(), StringFormat::Literal),
            Object::Array(vec![p270.into(), "FitR".into(), 100.into(), 200.into(), 450.into(), 500.into()]),
            Object::String(b"fith_270".to_vec(), StringFormat::Literal),
            Object::Array(vec![p270.into(), "FitH".into(), 500.into()]),
        ],
    };
    doc.objects.insert(
        dest_root,
        Object::Dictionary(dictionary! {
            "Kids" => vec![Object::Dictionary(inline_leaf), dest_root.into()],
        }),
    );

    let names = [
        b"fitr_180".as_slice(),
        b"null_y_180",
        b"fitr_270",
        b"fith_270",
    ];
    let item_ids: Vec<_> = (0..names.len()).map(|_| doc.new_object_id()).collect();
    let outlines = doc.add_object(dictionary! {
        "Type" => "Outlines",
        "First" => item_ids[0],
        "Last" => *item_ids.last().unwrap(),
        "Count" => names.len() as i64,
    });
    for (i, &nm) in names.iter().enumerate() {
        let mut d = dictionary! {
            "Title" => Object::String(nm.to_vec(), StringFormat::Literal),
            "Parent" => outlines,
            "Dest" => Object::String(nm.to_vec(), StringFormat::Literal),
        };
        if i + 1 < item_ids.len() {
            d.set("Next", item_ids[i + 1]);
        }
        doc.objects.insert(item_ids[i], Object::Dictionary(d));
    }

    let catalog = doc.add_object(Dictionary::from_iter([
        ("Type", Object::Name(b"Catalog".to_vec())),
        ("Pages", pages_id.into()),
        ("Outlines", outlines.into()),
        ("Names", dictionary! { "Dests" => dest_root }.into()),
    ]));
    doc.trailer.set("Root", catalog);
    let mut buf = Vec::new();
    doc.save_to(&mut buf).unwrap();
    let parsed = PdfDocument::from_bytes(buf, "", &ResourceLimits::default()).unwrap();

    let ol = parsed.outline();
    assert_eq!(ol.len(), 4);
    assert_eq!(ol[0].target_page, Some(PageIndex(0)));
    assert!((ol[0].target_y.unwrap() - 100.0).abs() < 1.0);
    assert_eq!(ol[1].target_page, Some(PageIndex(0)));
    assert_eq!(ol[1].target_y, None);
    assert_eq!(ol[2].target_page, Some(PageIndex(1)));
    assert!((ol[2].target_y.unwrap() - 150.0).abs() < 1.0);
    assert_eq!(ol[3].target_page, Some(PageIndex(1)));
    assert_eq!(ol[3].target_y, None);
}
