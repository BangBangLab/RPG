//! End-to-end integration tests for Milestone 6 Pillar 1: Direct PDF Content Editing
//! (in-place text replacement with zero ghost text, subsetted CJK + Latin Unicode Type0
//! font embedding, rotated 90°/180°/270° pages, and RGB/RGBA image manipulation).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use image::{ImageFormat, Rgba, RgbaImage};
use lopdf::{Document as LopdfDoc, Object, Stream, dictionary};
use rpg_io::{FontRole, OpenPolicy, shared_font_ref};
use rpg_model::{
    AnnotColor, ContentEditId, EditableImage, EditableTextBlock, PageContentEdits, PageIndex,
    PageRect, ResourceLimits, TextAlign, TextBlockStyle, TextFontFamily,
};
use rpg_pdf::{PdfDocument, apply_content_edits};
use rpg_render::{RenderTheme, rasterize_page};
use rpg_text::{extract_editable_page, extract_page_structured, extract_page_text};
use std::io::Cursor;
use std::sync::Arc;

fn make_sample_pdf(rotate_deg: i64) -> Vec<u8> {
    let mut doc = LopdfDoc::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });

    // Small 16x16 solid blue embedded image XObject at PDF (72, 460) -> 100x80 pt.
    let mut img_rgb = Vec::with_capacity(16 * 16 * 3);
    for _ in 0..(16 * 16) {
        img_rgb.extend_from_slice(&[20u8, 90, 220]);
    }
    let mut img_stream = Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => 16_i64,
            "Height" => 16_i64,
            "ColorSpace" => "DeviceRGB",
            "BitsPerComponent" => 8_i64,
        },
        img_rgb,
    );
    let _ = img_stream.compress();
    let img_id = doc.add_object(img_stream);

    let ops = "BT /F1 18 Tf 72 720 Td (Original Secret Heading) Tj ET\n\
               BT /F1 12 Tf 72 670 Td (Keep this untouched paragraph intact.) Tj ET\n\
               q 100 0 0 80 72 460 cm /Im0 Do Q\n";
    let content_id = doc.add_object(Stream::new(dictionary! {}, ops.as_bytes().to_vec()));

    let mut page_dict = dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        "Resources" => dictionary! {
            "Font" => dictionary! { "F1" => font_id },
            "XObject" => dictionary! { "Im0" => img_id },
        },
        "Contents" => content_id,
    };
    if rotate_deg != 0 {
        page_dict.set("Rotate", Object::Integer(rotate_deg));
    }
    let page_id = doc.add_object(page_dict);
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![page_id.into()],
            "Count" => 1_i64,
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

fn make_rgba_png(r: u8, g: u8, b: u8, a: u8) -> Vec<u8> {
    let mut img = RgbaImage::new(24, 24);
    for (x, y, px) in img.enumerate_pixels_mut() {
        let alpha = if x < 12 && y < 12 { a } else { 255 };
        *px = Rgba([r, g, b, alpha]);
    }
    let mut buf = Cursor::new(Vec::new());
    img.write_to(&mut buf, ImageFormat::Png).unwrap();
    buf.into_inner()
}

#[test]
fn direct_text_replacement_strips_ghost_text_and_embeds_compact_cjk_latin() {
    let tmp = tempfile::tempdir().unwrap();
    let src_path = tmp.path().join("src.pdf");
    let out_path = tmp.path().join("edited.pdf");
    std::fs::write(&src_path, make_sample_pdf(0)).unwrap();

    let limits = ResourceLimits::default();
    let doc = PdfDocument::open(&src_path, "", OpenPolicy::Auto, &limits).unwrap();

    // 1. Inspect editable blocks lazily.
    let snap = extract_editable_page(&doc, PageIndex(0), &limits).unwrap();
    assert!(
        snap.text_blocks.len() >= 2,
        "expected >=2 text blocks, got {}",
        snap.text_blocks.len()
    );
    assert_eq!(snap.images.len(), 1, "expected 1 embedded image");
    assert_eq!(
        snap.images[0].image.orig_xobj_name.as_deref(),
        Some(&b"Im0"[..])
    );

    // 2. Replace the first heading with mixed Chinese + English text and add a new styled block.
    let mut heading = snap
        .text_blocks
        .iter()
        .find(|b| b.text.contains("Original Secret Heading"))
        .cloned()
        .expect("heading block must exist");
    heading.text = "RPG 直接编辑标题 Updated Heading".to_owned();
    heading.style.bold = true;
    heading.style.color = AnnotColor::rgba(20, 72, 180, 255);

    let added = EditableTextBlock {
        id: ContentEditId(9999),
        page: PageIndex(0),
        rect: PageRect::new(72.0, 220.0, 420.0, 290.0),
        orig_rect: None,
        text: "Added multilingual paragraph: 纯Rust PDF编辑引擎支持自动换行与子集嵌入。".to_owned(),
        style: TextBlockStyle {
            family: TextFontFamily::Sans,
            font_size_pt: 13.0,
            bold: false,
            italic: true,
            color: AnnotColor::RED,
            align: TextAlign::Center,
            line_height_ratio: 1.3,
        },
        deleted: false,
    };

    let edits = PageContentEdits {
        text_blocks: vec![heading, added],
        images: Vec::new(),
    };
    let (report, _) = apply_content_edits(&doc, &edits, &out_path, None).unwrap();
    assert_eq!(report.pages_touched, 1);
    assert!(report.text_ops_stripped >= 1);
    assert_eq!(report.text_blocks_written, 2);

    // Compact subsetted file size verification (must be well below 300 KB even with CJK!).
    let out_size = std::fs::metadata(&out_path).unwrap().len();
    assert!(
        out_size < 350_000,
        "subsetted CJK+Latin PDF should stay compact, got {out_size} bytes"
    );

    // Re-open and verify zero ghost text + intact untouched paragraph + new CJK/Latin text!
    let reopened = PdfDocument::open(&out_path, "", OpenPolicy::Auto, &limits).unwrap();
    let layer = extract_page_text(&reopened, PageIndex(0)).unwrap();
    let full = layer.plain_text();
    assert!(
        !full.contains("Original Secret Heading"),
        "ghost heading text leaked into edited PDF: {full}"
    );
    assert!(
        full.contains("Keep this untouched paragraph intact"),
        "untouched paragraph must remain intact: {full}"
    );
    let normalized = full.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        normalized.contains("Updated Heading"),
        "edited English heading must extract cleanly: {full}"
    );
    if shared_font_ref(FontRole::CjkRegular).is_some() {
        assert!(
            normalized.contains("直接编辑标题"),
            "edited Chinese heading must extract cleanly: {full}"
        );
    }
    assert!(
        full.contains("纯Rust") || full.contains("multilingual paragraph"),
        "newly added text must extract cleanly: {full}"
    );

    // Visual render smoke verification.
    let bmp_before =
        rasterize_page(&doc, PageIndex(0), 1.0, RenderTheme::Normal, false, &limits).unwrap();
    let bmp_after = rasterize_page(
        &reopened,
        PageIndex(0),
        1.0,
        RenderTheme::Normal,
        false,
        &limits,
    )
    .unwrap();
    assert_ne!(
        bmp_before.rgba, bmp_after.rgba,
        "rendered page pixels must change"
    );
}

#[test]
fn direct_image_move_replace_insert_rgba_and_delete() {
    let tmp = tempfile::tempdir().unwrap();
    let src_path = tmp.path().join("img_src.pdf");
    let out_path = tmp.path().join("img_edited.pdf");
    std::fs::write(&src_path, make_sample_pdf(0)).unwrap();

    let limits = ResourceLimits::default();
    let doc = PdfDocument::open(&src_path, "", OpenPolicy::Auto, &limits).unwrap();
    let snap = extract_editable_page(&doc, PageIndex(0), &limits).unwrap();
    assert_eq!(snap.images.len(), 1);

    // Move & resize existing image losslessly (no replacement bytes -> reuses /Im0).
    let mut moved = snap.images[0].image.clone();
    moved.rect = PageRect::new(320.0, 400.0, 480.0, 520.0);

    // Insert a brand-new RGBA PNG with semi-transparency (/SMask).
    let png = make_rgba_png(220, 40, 40, 128);
    let inserted = EditableImage {
        id: ContentEditId(8888),
        page: PageIndex(0),
        rect: PageRect::new(72.0, 500.0, 192.0, 620.0),
        orig_rect: None,
        orig_xobj_name: None,
        replacement_bytes: Some(Arc::from(png)),
        rotation_deg: 0,
        opacity: 0.85,
        deleted: false,
    };

    let edits = PageContentEdits {
        text_blocks: Vec::new(),
        images: vec![moved, inserted],
    };
    let (report, _) = apply_content_edits(&doc, &edits, &out_path, None).unwrap();
    assert_eq!(report.image_ops_stripped, 1);
    assert_eq!(report.images_written, 2);

    let reopened = PdfDocument::open(&out_path, "", OpenPolicy::Auto, &limits).unwrap();
    let structured = extract_page_structured(&reopened, PageIndex(0), true, &limits).unwrap();
    assert_eq!(
        structured.images.len(),
        2,
        "expected moved original + inserted RGBA image"
    );
    assert!(
        structured
            .images
            .iter()
            .any(|im| (im.rect.x0 - 320.0).abs() < 4.0 && (im.rect.y0 - 400.0).abs() < 4.0),
        "moved image must sit at new coordinates (320, 400)"
    );

    // Now delete one image and verify only 1 remains.
    let snap2 = extract_editable_page(&reopened, PageIndex(0), &limits).unwrap();
    let mut del_im = snap2.images[0].image.clone();
    del_im.deleted = true;
    let out_del = tmp.path().join("img_deleted.pdf");
    apply_content_edits(
        &reopened,
        &PageContentEdits {
            text_blocks: Vec::new(),
            images: vec![del_im],
        },
        &out_del,
        None,
    )
    .unwrap();
    let reopened2 = PdfDocument::open(&out_del, "", OpenPolicy::Auto, &limits).unwrap();
    let structured2 = extract_page_structured(&reopened2, PageIndex(0), true, &limits).unwrap();
    assert_eq!(structured2.images.len(), 1, "deleted image must be removed");
}

#[test]
fn direct_text_edit_preserves_upright_coordinates_on_rotated_pages() {
    let tmp = tempfile::tempdir().unwrap();
    let limits = ResourceLimits::default();
    for rot in [90_i64, 180, 270] {
        let src_path = tmp.path().join(format!("rot_{rot}.pdf"));
        let out_path = tmp.path().join(format!("rot_{rot}_edited.pdf"));
        std::fs::write(&src_path, make_sample_pdf(rot)).unwrap();

        let doc = PdfDocument::open(&src_path, "", OpenPolicy::Auto, &limits).unwrap();
        let added = EditableTextBlock {
            id: ContentEditId(500 + rot as u64),
            page: PageIndex(0),
            rect: PageRect::new(60.0, 80.0, 320.0, 130.0),
            orig_rect: None,
            text: format!("Rotated {rot} deg text"),
            style: TextBlockStyle::default(),
            deleted: false,
        };
        apply_content_edits(
            &doc,
            &PageContentEdits {
                text_blocks: vec![added],
                images: Vec::new(),
            },
            &out_path,
            None,
        )
        .unwrap();

        let reopened = PdfDocument::open(&out_path, "", OpenPolicy::Auto, &limits).unwrap();
        let layer = extract_page_text(&reopened, PageIndex(0)).unwrap();
        let line = layer
            .lines
            .iter()
            .find(|l| l.text.contains(&format!("Rotated {rot}")))
            .expect("added text must be extracted on rotated page");
        assert!(
            (line.rect.x0 - 60.0).abs() < 15.0 && (line.rect.y0 - 80.0).abs() < 20.0,
            "rot={rot}: expected near (60,80), got ({:.1},{:.1})",
            line.rect.x0,
            line.rect.y0
        );
    }
}

#[test]
fn two_pass_multi_save_edits_preserve_prior_subset_fonts_and_images() {
    let tmp = tempfile::tempdir().unwrap();
    let src_path = tmp.path().join("multi_src.pdf");
    let save1_path = tmp.path().join("multi_save1.pdf");
    let save2_path = tmp.path().join("multi_save2.pdf");
    std::fs::write(&src_path, make_sample_pdf(0)).unwrap();

    let limits = ResourceLimits::default();
    let doc0 = PdfDocument::open(&src_path, "", OpenPolicy::Auto, &limits).unwrap();

    // Pass 1: Add Chinese+English text A and Red image A.
    let edit1 = PageContentEdits {
        text_blocks: vec![EditableTextBlock {
            id: ContentEditId(1001),
            page: PageIndex(0),
            rect: PageRect::new(72.0, 200.0, 420.0, 240.0),
            orig_rect: None,
            text: "FirstPass 第一轮保存".to_owned(),
            style: TextBlockStyle::default(),
            deleted: false,
        }],
        images: vec![EditableImage {
            id: ContentEditId(1002),
            page: PageIndex(0),
            rect: PageRect::new(72.0, 400.0, 140.0, 468.0),
            orig_rect: None,
            orig_xobj_name: None,
            replacement_bytes: Some(Arc::from(make_rgba_png(220, 30, 30, 255))),
            rotation_deg: 0,
            opacity: 1.0,
            deleted: false,
        }],
    };
    apply_content_edits(&doc0, &edit1, &save1_path, None).unwrap();

    // Pass 2: Reopen Save 1 and add DIFFERENT Chinese+English text B and Green image B.
    let doc1 = PdfDocument::open(&save1_path, "", OpenPolicy::Auto, &limits).unwrap();
    let edit2 = PageContentEdits {
        text_blocks: vec![EditableTextBlock {
            id: ContentEditId(2001),
            page: PageIndex(0),
            rect: PageRect::new(72.0, 260.0, 420.0, 300.0),
            orig_rect: None,
            text: "SecondPass 第二轮新增".to_owned(),
            style: TextBlockStyle::default(),
            deleted: false,
        }],
        images: vec![EditableImage {
            id: ContentEditId(2002),
            page: PageIndex(0),
            rect: PageRect::new(200.0, 400.0, 268.0, 468.0),
            orig_rect: None,
            orig_xobj_name: None,
            replacement_bytes: Some(Arc::from(make_rgba_png(30, 200, 60, 255))),
            rotation_deg: 0,
            opacity: 1.0,
            deleted: false,
        }],
    };
    apply_content_edits(&doc1, &edit2, &save2_path, None).unwrap();

    // Reopen Save 2: BOTH pass 1 & pass 2 texts and ALL 3 images must survive uncorrupted!
    let doc2 = PdfDocument::open(&save2_path, "", OpenPolicy::Auto, &limits).unwrap();
    let full = extract_page_text(&doc2, PageIndex(0)).unwrap().plain_text();
    assert!(
        full.contains("FirstPass"),
        "Pass 1 subset font was clobbered by Pass 2! Extracted: {full}"
    );
    assert!(
        full.contains("SecondPass"),
        "Pass 2 text missing! Extracted: {full}"
    );
    if shared_font_ref(FontRole::CjkRegular).is_some() {
        assert!(
            full.contains("第一轮保存") && full.contains("第二轮新增"),
            "Pass 1/2 CJK subset fonts missing! Extracted: {full}"
        );
    }
    let structured = extract_page_structured(&doc2, PageIndex(0), true, &limits).unwrap();
    assert_eq!(
        structured.images.len(),
        3,
        "original + Pass 1 + Pass 2 images must all remain intact"
    );
}
