//! Comprehensive Milestone 2 end-to-end tests covering:
//! 1. All 10 annotation kinds + `/AP /N` appearance rendering + deletion + dual-engine verification
//! 2. True irreversible text redaction (content stream + raw object inspection + pixels)
//! 3. True irreversible raster redaction (scrubbing embedded Image XObject pixels)
//! 4. Interactive AcroForm (Text, Checkbox, Radio, Choice) O(1) incremental fill round-trip
//! 5. Page Organizer (merge with bookmarks, split, structural rewrite, image insert, O(1) rotate)
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![allow(clippy::too_many_lines)]
use flate2::{Compression, write::ZlibEncoder};
use image::{ImageBuffer, Rgba};
use lopdf::{Document as LopdfDoc, Object, Stream, StringFormat, dictionary};
use rpg_io::OpenPolicy;
use rpg_model::{
    AnnotColor, AnnotId, Annotation, AnnotationKind, FormFieldKind, PageIndex, PagePlan,
    PagePlanEntry, PagePoint, PageRangeSpec, PageRect, PdfRect, ResourceLimits, Rotation,
    StampKind,
};
use rpg_pdf::{
    IncrementalBundle, PdfDocument, RedactionSpec, apply_page_plan_rewrite, apply_redactions,
    merge_pdfs, split_pdf,
};
use rpg_render::{RenderTheme, rasterize_page};
use rpg_text::extract_page_text;
use std::collections::BTreeSet;
use std::io::Write;
use tempfile::tempdir;

fn build_text_pdf(pages: &[(&str, &str)], bookmark_title: Option<&str>) -> Vec<u8> {
    let mut doc = LopdfDoc::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });

    let mut kids = Vec::new();
    let mut first_page_id = None;
    for (line1, line2) in pages {
        let stream_src = format!("BT /F1 18 Tf 72 740 Td ({line1}) Tj 0 -48 Td ({line2}) Tj ET");
        let content_id = doc.add_object(Stream::new(dictionary! {}, stream_src.into_bytes()));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
            "Contents" => content_id,
        });
        if first_page_id.is_none() {
            first_page_id = Some(page_id);
        }
        kids.push(page_id.into());
    }

    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => pages.len() as i64,
        }),
    );

    let mut catalog = dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    };

    if let (Some(title), Some(target)) = (bookmark_title, first_page_id) {
        let outlines_id = doc.new_object_id();
        let item_id = doc.add_object(dictionary! {
            "Title" => Object::String(title.as_bytes().to_vec(), StringFormat::Literal),
            "Parent" => outlines_id,
            "Dest" => vec![target.into(), Object::Name(b"Fit".to_vec())],
        });
        doc.objects.insert(
            outlines_id,
            Object::Dictionary(dictionary! {
                "Type" => "Outlines",
                "First" => item_id,
                "Last" => item_id,
                "Count" => 1,
            }),
        );
        catalog.set("Outlines", outlines_id);
    }

    let catalog_id = doc.add_object(catalog);
    doc.trailer.set("Root", catalog_id);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

fn build_scanned_image_pdf() -> Vec<u8> {
    let mut doc = LopdfDoc::with_version("1.5");
    let pages_id = doc.new_object_id();
    let w = 200u32;
    let h = 200u32;
    let mut raw_rgb = Vec::with_capacity((w * h * 3) as usize);
    for _ in 0..(w * h) {
        // Bright sky-blue pixels everywhere so any scrubbed black pixel stands out unmistakably.
        raw_rgb.extend_from_slice(&[200, 220, 250]);
    }
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&raw_rgb).unwrap();
    let compressed = encoder.finish().unwrap();

    let img_id = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => w as i64,
            "Height" => h as i64,
            "ColorSpace" => "DeviceRGB",
            "BitsPerComponent" => 8,
            "Filter" => "FlateDecode",
        },
        compressed,
    ));

    // Place the 200x200 image spanning the full 400x400 page.
    let content_id = doc.add_object(Stream::new(
        dictionary! {},
        b"q 400 0 0 400 0 0 cm /Im0 Do Q".to_vec(),
    ));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 400.into(), 400.into()],
        "Resources" => dictionary! {
            "XObject" => dictionary! { "Im0" => img_id },
        },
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
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

fn build_acroform_pdf() -> Vec<u8> {
    let mut doc = LopdfDoc::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });

    let page_id = doc.new_object_id();

    let text_widget = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "FT" => "Tx",
        "T" => Object::String(b"FullName".to_vec(), StringFormat::Literal),
        "TU" => Object::String(b"Applicant Full Name".to_vec(), StringFormat::Literal),
        "V" => Object::String(b"Initial".to_vec(), StringFormat::Literal),
        "Rect" => vec![180.into(), 700.into(), 440.into(), 728.into()],
        "P" => page_id,
    });

    let checkbox_widget = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "FT" => "Btn",
        "T" => Object::String(b"AgreeTerms".to_vec(), StringFormat::Literal),
        "V" => "Off",
        "AS" => "Off",
        "Rect" => vec![180.into(), 650.into(), 202.into(), 672.into()],
        "P" => page_id,
    });

    let radio_parent = doc.new_object_id();
    let radio_a = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "Parent" => radio_parent,
        "AS" => "OptionA",
        "AP" => dictionary! { "N" => dictionary! { "OptionA" => Object::Null, "Off" => Object::Null } },
        "Rect" => vec![180.into(), 600.into(), 200.into(), 620.into()],
        "P" => page_id,
    });
    let radio_b = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "Parent" => radio_parent,
        "AS" => "Off",
        "AP" => dictionary! { "N" => dictionary! { "OptionB" => Object::Null, "Off" => Object::Null } },
        "Rect" => vec![260.into(), 600.into(), 280.into(), 620.into()],
        "P" => page_id,
    });
    doc.objects.insert(
        radio_parent,
        Object::Dictionary(dictionary! {
            "FT" => "Btn",
            "Ff" => (1i64 << 15),
            "T" => Object::String(b"PlanTier".to_vec(), StringFormat::Literal),
            "V" => "OptionA",
            "Kids" => vec![radio_a.into(), radio_b.into()],
        }),
    );

    let choice_widget = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "FT" => "Ch",
        "Ff" => (1i64 << 17),
        "T" => Object::String(b"Region".to_vec(), StringFormat::Literal),
        "Opt" => vec![
            Object::String(b"APAC".to_vec(), StringFormat::Literal),
            Object::String(b"EMEA".to_vec(), StringFormat::Literal),
            Object::String(b"AMER".to_vec(), StringFormat::Literal),
        ],
        "V" => Object::String(b"APAC".to_vec(), StringFormat::Literal),
        "Rect" => vec![180.into(), 540.into(), 360.into(), 568.into()],
        "P" => page_id,
    });

    let content_id = doc.add_object(Stream::new(
        dictionary! {},
        b"BT /F1 14 Tf 72 710 Td (Full Name:) Tj 0 -52 Td (Agree:) Tj 0 -52 Td (Tier:) Tj 0 -58 Td (Region:) Tj ET".to_vec(),
    ));
    doc.objects.insert(
        page_id,
        Object::Dictionary(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
            "Contents" => content_id,
            "Annots" => vec![text_widget.into(), checkbox_widget.into(), radio_a.into(), radio_b.into(), choice_widget.into()],
        }),
    );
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
        "AcroForm" => dictionary! {
            "Fields" => vec![text_widget.into(), checkbox_widget.into(), radio_parent.into(), choice_widget.into()],
            "DR" => dictionary! { "Font" => dictionary! { "Helv" => font_id } },
        },
    });
    doc.trailer.set("Root", catalog_id);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

#[test]
fn all_ten_annotation_types_incremental_save_dual_engine_and_pixels() {
    let dir = tempdir().unwrap();
    let src_bytes = build_text_pdf(
        &[("RPG Annotation E2E", "Testing all 10 annotation kinds")],
        None,
    );
    let limits = ResourceLimits::default();
    let doc = PdfDocument::from_bytes(src_bytes.clone(), "", &limits).unwrap();

    let mk = |id: u64, rect: PageRect, color: AnnotColor, contents: &str, kind: AnnotationKind| {
        Annotation {
            id: AnnotId(id),
            page: PageIndex(0),
            rect,
            color,
            contents: contents.to_owned(),
            author: "Reviewer".to_owned(),
            modified: String::new(),
            kind,
            pdf_obj_num: None,
        }
    };

    let r1 = PageRect::new(72.0, 90.0, 260.0, 114.0);
    let r2 = PageRect::new(72.0, 138.0, 260.0, 160.0);
    let r3 = PageRect::new(280.0, 138.0, 420.0, 160.0);
    let annots = vec![
        mk(
            1,
            r1,
            AnnotColor::HIGHLIGHT_YELLOW,
            "Highlight note",
            AnnotationKind::Highlight { quads: vec![r1] },
        ),
        mk(
            2,
            r2,
            AnnotColor::BLUE,
            "Underline note",
            AnnotationKind::Underline { quads: vec![r2] },
        ),
        mk(
            3,
            r3,
            AnnotColor::RED,
            "Strike note",
            AnnotationKind::StrikeOut { quads: vec![r3] },
        ),
        mk(
            4,
            PageRect::new(460.0, 95.0, 484.0, 119.0),
            AnnotColor::NOTE_AMBER,
            "Check citation",
            AnnotationKind::StickyNote,
        ),
        mk(
            5,
            PageRect::new(72.0, 200.0, 280.0, 240.0),
            AnnotColor::BLUE,
            "Free text body",
            AnnotationKind::FreeText {
                text: "Free text body".into(),
                font_size_pt: 13.0,
            },
        ),
        mk(
            6,
            PageRect::new(72.0, 260.0, 240.0, 320.0),
            AnnotColor::RED,
            "Ink sig",
            AnnotationKind::Ink {
                strokes: vec![vec![
                    PagePoint::new(80.0, 280.0),
                    PagePoint::new(150.0, 305.0),
                    PagePoint::new(220.0, 270.0),
                ]],
                stroke_width: 2.5,
            },
        ),
        mk(
            7,
            PageRect::new(300.0, 260.0, 440.0, 330.0),
            AnnotColor::GREEN,
            "Rect box",
            AnnotationKind::Rectangle {
                stroke_width: 2.0,
                fill: None,
            },
        ),
        mk(
            8,
            PageRect::new(72.0, 360.0, 210.0, 430.0),
            AnnotColor::PINK,
            "Oval callout",
            AnnotationKind::Ellipse {
                stroke_width: 2.0,
                fill: None,
            },
        ),
        mk(
            9,
            PageRect::new(250.0, 370.0, 420.0, 430.0),
            AnnotColor::RED,
            "Arrow",
            AnnotationKind::Arrow {
                start: PagePoint::new(260.0, 420.0),
                end: PagePoint::new(410.0, 380.0),
                stroke_width: 2.2,
            },
        ),
        mk(
            10,
            PageRect::new(320.0, 480.0, 490.0, 528.0),
            AnnotColor::RED,
            "Approved",
            AnnotationKind::Stamp {
                kind: StampKind::Approved,
            },
        ),
    ];

    let out_path = dir.path().join("annotated.pdf");
    let bundle = IncrementalBundle {
        annotations: &annots,
        ..Default::default()
    };
    bundle.save_to(&doc, &out_path, None).unwrap();

    // 1. O(1) incremental byte-prefix guarantee.
    let saved = std::fs::read(&out_path).unwrap();
    assert!(
        saved.starts_with(&src_bytes),
        "incremental update must preserve original bytes verbatim"
    );

    // 2. Reopen in hayro-based PdfDocument and verify all 10 annotations round-trip.
    let reopened = PdfDocument::open(&out_path, "", OpenPolicy::Auto, &limits).unwrap();
    let parsed = reopened.page_annotations(PageIndex(0)).unwrap();
    assert_eq!(parsed.len(), 10, "expected all 10 annotations on reopen");
    assert!(
        parsed
            .iter()
            .any(|a| matches!(a.kind, AnnotationKind::Stamp { .. }))
    );
    assert!(parsed.iter().any(|a| a.contents == "Check citation"));

    // 3. Cross-engine lopdf structural validation.
    let lo = LopdfDoc::load_mem(&saved).unwrap();
    let p1 = *lo.get_pages().get(&1).unwrap();
    let annots_arr = lo
        .get_object(p1)
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"Annots")
        .unwrap()
        .as_array()
        .unwrap();
    assert_eq!(annots_arr.len(), 10);

    // 4. Pixel rasterization verifies `/AP /N` appearance streams visibly paint on the page.
    let bmp = rasterize_page(
        &reopened,
        PageIndex(0),
        1.0,
        RenderTheme::Normal,
        true,
        &limits,
    )
    .unwrap();
    let colored_pixels = bmp
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|px| {
            let max_c = px[0].max(px[1]).max(px[2]);
            let min_c = px[0].min(px[1]).min(px[2]);
            max_c.saturating_sub(min_c) > 40
        })
        .count();
    assert!(
        colored_pixels > 500,
        "expected rich colored annotation pixels, got {colored_pixels}"
    );

    // 5. Deleting one pre-existing annotation incrementally reduces count 10 -> 9.
    let obj_to_delete = parsed[0].pdf_obj_num.expect("persisted annot has obj_num");
    let mut del = BTreeSet::new();
    del.insert((PageIndex(0), obj_to_delete));
    let out_del = dir.path().join("annotated_del.pdf");
    IncrementalBundle {
        deleted_pdf_annots: Some(&del),
        ..Default::default()
    }
    .save_to(&reopened, &out_del, None)
    .unwrap();
    let after_del = PdfDocument::open(&out_del, "", OpenPolicy::Auto, &limits).unwrap();
    assert_eq!(after_del.page_annotations(PageIndex(0)).unwrap().len(), 9);
}

#[test]
fn true_redaction_permanently_destroys_underlying_text_and_history() {
    let dir = tempdir().unwrap();
    let src_bytes = build_text_pdf(&[("PUBLIC-HEADER-OK", "TOP-SECRET-SSN-999")], None);
    let limits = ResourceLimits::default();
    let doc = PdfDocument::from_bytes(src_bytes, "", &limits).unwrap();

    // Locate the exact bounding box of the secret line via rpg-text.
    let layer = extract_page_text(&doc, PageIndex(0)).unwrap();
    let secret_line = layer
        .lines
        .iter()
        .find(|l| l.text.contains("TOP-SECRET-SSN-999"))
        .expect("secret line must exist before redaction");
    let redact_rect = PageRect::new(
        (secret_line.rect.x0 - 4.0).max(0.0),
        (secret_line.rect.y0 - 4.0).max(0.0),
        secret_line.rect.x1 + 4.0,
        secret_line.rect.y1 + 4.0,
    );

    let out_path = dir.path().join("redacted_text.pdf");
    let (report, _) = apply_redactions(
        &doc,
        &[RedactionSpec {
            page: PageIndex(0),
            rect: redact_rect,
            overlay_text: Some("REDACTED".into()),
            fill_color: AnnotColor::BLACK,
        }],
        &out_path,
        None,
    )
    .unwrap();
    assert_eq!(report.pages_touched, 1);
    assert!(report.text_ops_redacted >= 1);

    // 1. Reopened text extraction keeps PUBLIC-HEADER-OK and has ZERO trace of secret.
    let reopened = PdfDocument::open(&out_path, "", OpenPolicy::Auto, &limits).unwrap();
    let after_text = extract_page_text(&reopened, PageIndex(0))
        .unwrap()
        .plain_text();
    assert!(
        after_text.contains("PUBLIC-HEADER-OK"),
        "public text must survive: {after_text}"
    );
    assert!(
        !after_text.contains("TOP-SECRET"),
        "secret text survived extraction: {after_text}"
    );
    assert!(
        !after_text.contains("999"),
        "secret digits survived extraction: {after_text}"
    );

    // 2. Deep binary + decompressed-stream forensic audit across EVERY PDF object.
    let saved = std::fs::read(&out_path).unwrap();
    assert!(
        !saved.windows(b"/Prev".len()).any(|w| w == b"/Prev"),
        "redacted PDF must be a single clean revision without /Prev history"
    );
    let lo = LopdfDoc::load_mem(&saved).unwrap();
    for obj in lo.objects.values() {
        let blob = match obj {
            Object::Stream(s) => s
                .decompressed_content()
                .unwrap_or_else(|_| s.content.clone()),
            Object::String(b, _) => b.clone(),
            _ => continue,
        };
        assert!(
            !blob
                .windows(b"TOP-SECRET".len())
                .any(|w| w == b"TOP-SECRET"),
            "forensic leak: TOP-SECRET found inside PDF object!"
        );
        assert!(
            !blob.windows(b"999".len()).any(|w| w == b"999"),
            "forensic leak: 999 found inside PDF object!"
        );
    }

    // 3. Visual pixel verification: majority of pixels inside the redaction box are burned solid black.
    let bmp = rasterize_page(
        &reopened,
        PageIndex(0),
        1.0,
        RenderTheme::Normal,
        true,
        &limits,
    )
    .unwrap();
    let x0 = (redact_rect.x0.ceil() as u32).min(bmp.width.saturating_sub(1));
    let x1 = (redact_rect.x1.floor() as u32).min(bmp.width);
    let y0 = (redact_rect.y0.ceil() as u32).min(bmp.height.saturating_sub(1));
    let y1 = (redact_rect.y1.floor() as u32).min(bmp.height);
    let mut total_box = 0usize;
    let mut dark_box = 0usize;
    for y in y0..y1 {
        for x in x0..x1 {
            let idx = ((y * bmp.width + x) * 4) as usize;
            total_box += 1;
            if bmp.rgba[idx] < 40 && bmp.rgba[idx + 1] < 40 && bmp.rgba[idx + 2] < 40 {
                dark_box += 1;
            }
        }
    }
    assert!(
        total_box > 100 && dark_box * 100 / total_box >= 70,
        "expected >=70% opaque black burn inside redaction box ({dark_box}/{total_box})"
    );
}

#[test]
fn true_redaction_scrubs_embedded_raster_image_pixels_in_scanned_pdf() {
    let dir = tempdir().unwrap();
    let src_bytes = build_scanned_image_pdf();
    let limits = ResourceLimits::default();
    let doc = PdfDocument::from_bytes(src_bytes, "", &limits).unwrap();

    // Redact the central 100x100 square (points 150..250 on the 400x400 page).
    let out_path = dir.path().join("redacted_scan.pdf");
    let (report, _) = apply_redactions(
        &doc,
        &[RedactionSpec {
            page: PageIndex(0),
            rect: PageRect::new(150.0, 150.0, 250.0, 250.0),
            overlay_text: None,
            fill_color: AnnotColor::BLACK,
        }],
        &out_path,
        None,
    )
    .unwrap();
    assert!(
        report.images_scrubbed >= 1,
        "expected embedded image pixels to be scrubbed"
    );

    // Forensic check: inspect the raw embedded Image XObject pixels directly via lopdf!
    let saved = std::fs::read(&out_path).unwrap();
    let lo = LopdfDoc::load_mem(&saved).unwrap();
    let img_stream = lo
        .objects
        .values()
        .find_map(|o| {
            let Object::Stream(s) = o else { return None };
            let is_img = s
                .dict
                .get(b"Subtype")
                .ok()
                .and_then(|v| v.as_name().ok())
                .is_some_and(|n| n == b"Image");
            is_img.then_some(s)
        })
        .expect("embedded image XObject must exist");
    let raw = img_stream.decompressed_content().unwrap();
    assert_eq!(raw.len(), 200 * 200 * 3);

    // Pixel (100, 100) lies strictly inside the redacted square -> must be permanently zeroed!
    let inside = (100 * 200 + 100) * 3;
    assert!(
        raw[inside] < 25 && raw[inside + 1] < 25 && raw[inside + 2] < 25,
        "embedded image center pixel was not scrubbed: {:?}",
        &raw[inside..inside + 3]
    );
    // Pixel (10, 10) lies outside the redacted square -> original bright sky-blue untouched!
    let outside = (10 * 200 + 10) * 3;
    assert!(
        raw[outside] >= 180 && raw[outside + 1] >= 200 && raw[outside + 2] >= 230,
        "unredacted corner pixel was unexpectedly modified: {:?}",
        &raw[outside..outside + 3]
    );
}

#[test]
fn acroform_all_field_types_incremental_fill_and_dual_engine_roundtrip() {
    let dir = tempdir().unwrap();
    let src_bytes = build_acroform_pdf();
    let limits = ResourceLimits::default();
    let doc = PdfDocument::from_bytes(src_bytes.clone(), "", &limits).unwrap();

    let mut widgets = doc.form_widgets();
    assert_eq!(
        widgets.len(),
        5,
        "expected Text + Checkbox + 2 Radio widgets + Choice"
    );

    for w in &mut widgets {
        match w.field_id.0.as_str() {
            "FullName" => assert!(w.set_from_str("Ada Lovelace")),
            "AgreeTerms" => assert!(w.set_from_str("true")),
            "PlanTier" => assert!(w.set_from_str("OptionB")),
            "Region" => assert!(w.set_from_str("EMEA")),
            _ => {}
        }
    }

    let out_path = dir.path().join("filled_form.pdf");
    IncrementalBundle {
        form_updates: &widgets,
        ..Default::default()
    }
    .save_to(&doc, &out_path, None)
    .unwrap();

    let saved = std::fs::read(&out_path).unwrap();
    assert!(
        saved.starts_with(&src_bytes),
        "AcroForm fill must be O(1) incremental"
    );

    // Reopen in PdfDocument and verify every updated value persisted.
    let reopened = PdfDocument::open(&out_path, "", OpenPolicy::Auto, &limits).unwrap();
    let after = reopened.form_widgets();
    assert_eq!(
        after
            .iter()
            .find(|w| w.field_id.0 == "FullName")
            .unwrap()
            .display_value(),
        "Ada Lovelace"
    );
    assert_eq!(
        after
            .iter()
            .find(|w| w.field_id.0 == "AgreeTerms")
            .unwrap()
            .display_value(),
        "true"
    );
    assert_eq!(
        after
            .iter()
            .find(|w| w.field_id.0 == "Region")
            .unwrap()
            .display_value(),
        "EMEA"
    );
    assert!(after.iter().any(|w| {
        w.field_id.0 == "PlanTier"
            && matches!(&w.kind, FormFieldKind::Radio { selected: Some(s), .. } if s == "OptionB")
    }));

    // Verify lopdf parses the incrementally saved form cleanly.
    let lo = LopdfDoc::load_mem(&saved).unwrap();
    assert_eq!(lo.get_pages().len(), 1);
}

#[test]
fn page_organizer_merge_split_structural_rewrite_and_incremental_rotate() {
    let dir = tempdir().unwrap();
    let limits = ResourceLimits::default();

    let a_path = dir.path().join("doc_a.pdf");
    let b_path = dir.path().join("doc_b.pdf");
    std::fs::write(
        &a_path,
        build_text_pdf(
            &[("DOC-A-P1", "Alpha"), ("DOC-A-P2", "Beta")],
            Some("Chapter A"),
        ),
    )
    .unwrap();
    std::fs::write(
        &b_path,
        build_text_pdf(
            &[("DOC-B-P1", "Gamma"), ("DOC-B-P2", "Delta")],
            Some("Chapter B"),
        ),
    )
    .unwrap();

    // 1. Merge 2 multi-page PDFs with bookmarks.
    let merged_path = dir.path().join("merged.pdf");
    merge_pdfs(&[a_path.as_path(), b_path.as_path()], &merged_path).unwrap();
    let merged = PdfDocument::open(&merged_path, "", OpenPolicy::Auto, &limits).unwrap();
    assert_eq!(merged.page_count(), 4);
    assert!(
        extract_page_text(&merged, PageIndex(0))
            .unwrap()
            .plain_text()
            .contains("DOC-A-P1")
    );
    assert!(
        extract_page_text(&merged, PageIndex(2))
            .unwrap()
            .plain_text()
            .contains("DOC-B-P1")
    );
    assert!(
        extract_page_text(&merged, PageIndex(3))
            .unwrap()
            .plain_text()
            .contains("DOC-B-P2")
    );
    assert!(
        merged.outline().len() >= 2,
        "merged PDF should preserve top-level bookmarks, got {:?}",
        merged.outline()
    );

    // 2. Split into 2 parts ("1-2" and "3-4").
    let split_dir = dir.path().join("splits");
    let specs = vec![
        PageRangeSpec::parse("1-2", 4).unwrap(),
        PageRangeSpec::parse("3-4", 4).unwrap(),
    ];
    let parts = split_pdf(&merged, &specs, &split_dir, "sec").unwrap();
    assert_eq!(parts.len(), 2);
    let p1 = PdfDocument::open(&parts[0], "", OpenPolicy::Auto, &limits).unwrap();
    let p2 = PdfDocument::open(&parts[1], "", OpenPolicy::Auto, &limits).unwrap();
    assert_eq!(p1.page_count(), 2);
    assert_eq!(p2.page_count(), 2);
    assert!(
        extract_page_text(&p2, PageIndex(0))
            .unwrap()
            .plain_text()
            .contains("DOC-B-P1")
    );

    // 3. Incremental-only rotation (O(1) append, swaps portrait width/height).
    let mut rot_plan = PagePlan::identity(4);
    rot_plan.rotate_at(0, 90);
    let rot_path = dir.path().join("rotated_inc.pdf");
    let merged_raw = std::fs::read(&merged_path).unwrap();
    IncrementalBundle {
        page_plan: Some(&rot_plan),
        ..Default::default()
    }
    .save_to(&merged, &rot_path, None)
    .unwrap();
    let rot_saved = std::fs::read(&rot_path).unwrap();
    assert!(rot_saved.starts_with(&merged_raw));
    let rot_doc = PdfDocument::open(&rot_path, "", OpenPolicy::Auto, &limits).unwrap();
    let pm0 = rot_doc.page_metrics(PageIndex(0)).unwrap();
    assert!(
        pm0.width_pt > pm0.height_pt,
        "90° rotated A4 page must be landscape: {pm0:?}"
    );

    // 4. Structural rewrite: reorder [P4, P1], crop P1, insert blank page, insert PNG image page.
    let mut img = ImageBuffer::from_pixel(64, 64, Rgba([220u8, 40, 40, 255]));
    img.put_pixel(10, 10, Rgba([20, 200, 40, 255]));
    let mut png_bytes = Vec::new();
    img.write_to(
        &mut std::io::Cursor::new(&mut png_bytes),
        image::ImageFormat::Png,
    )
    .unwrap();

    let struct_plan = PagePlan::from_entries(vec![
        PagePlanEntry::Source {
            source_page: PageIndex(3),
            extra_rotation: Rotation::Deg90,
            crop_override: None,
        },
        PagePlanEntry::Source {
            source_page: PageIndex(0),
            extra_rotation: Rotation::Deg0,
            crop_override: Some(PdfRect::new(40.0, 40.0, 500.0, 700.0)),
        },
        PagePlanEntry::Blank {
            width_pt: 400.0,
            height_pt: 500.0,
        },
        PagePlanEntry::InsertedImage {
            image_bytes: png_bytes.into(),
            width_pt: 300.0,
            height_pt: 300.0,
        },
    ]);
    let organized_path = dir.path().join("organized.pdf");
    apply_page_plan_rewrite(&merged, &struct_plan, &organized_path, None).unwrap();

    let org = PdfDocument::open(&organized_path, "", OpenPolicy::Auto, &limits).unwrap();
    assert_eq!(org.page_count(), 4);
    assert!(
        extract_page_text(&org, PageIndex(0))
            .unwrap()
            .plain_text()
            .contains("DOC-B-P2")
    );
    assert!(
        org.page_metrics(PageIndex(0)).unwrap().width_pt
            > org.page_metrics(PageIndex(0)).unwrap().height_pt
    );
    let cropped_pm = org.page_metrics(PageIndex(1)).unwrap();
    assert!(
        (cropped_pm.width_pt - 460.0).abs() < 2.0,
        "expected cropped width ~460, got {cropped_pm:?}"
    );
    let img_bmp =
        rasterize_page(&org, PageIndex(3), 0.5, RenderTheme::Normal, false, &limits).unwrap();
    let red_px = img_bmp
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|px| px[0] > 180 && px[1] < 80 && px[2] < 80)
        .count();
    assert!(
        red_px > 500,
        "inserted image page should render red pixels, got {red_px}"
    );
}
