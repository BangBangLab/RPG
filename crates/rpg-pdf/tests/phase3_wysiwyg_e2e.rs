//! Phase 3 end-to-end integration tests for Acrobat-grade WYSIWYG direct PDF editing:
//! - Mixed inline rich runs (Serif/Sans/Mono, Bold, Italic, Underline, RGB Color, CJK)
//! - Smart paragraph clustering (2-column separation, TOC dot-leader split, `3 Tr` OCR skip, soft-wrap)
//! - Tier-1 original font lossless reuse & automatic Tier-2 CJK subset fallback
//! - Form XObject local `/Resources /Font` & repeated `Do` copy-on-write stripping
//! - Compact baseline JPEG `/DCTDecode` passthrough
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![allow(clippy::too_many_lines)]

use image::codecs::jpeg::JpegEncoder;
use image::{ColorType, Rgb, RgbImage};
use lopdf::{Document as LopdfDoc, Object, Stream, dictionary};
use rpg_io::{FontRole, OpenPolicy, shared_font_ref};
use rpg_model::{
    ContentEditId, EditableImage, EditableTextBlock, PageContentEdits, PageIndex, PageRect,
    ResourceLimits, TextAlign, TextFontFamily,
};
use rpg_pdf::{PdfDocument, apply_content_edits};
use rpg_text::{extract_editable_page, extract_page_structured, extract_page_text};
use std::sync::Arc;

/// Build a multi-style showcase PDF with Serif mixed runs, 2-column layout,
/// TOC dot-leaders, and a `3 Tr` invisible OCR layer.
fn make_rich_layout_pdf() -> Vec<u8> {
    let mut doc = LopdfDoc::with_version("1.7");
    let pages_id = doc.new_object_id();
    let f_times = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Times-Roman",
    });
    let f_times_b = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Times-Bold",
    });
    let f_times_i = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Times-Italic",
    });
    let f_helv = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    });

    // Page layout (595 x 842):
    // 1. Mixed-run 2-line wrapped Serif paragraph at y = 740, 722
    // 2. Two-column paragraphs at y = 640 (Left col x=72..240, Right col x=330..510)
    // 3. TOC entry with dot leaders at y = 540
    // 4. Invisible OCR overlay (3 Tr) at y = 460
    let ops = "\
        BT 0 0 0 rg /F2 13 Tf 72 740 Td (Summary:) Tj \
           /F1 13 Tf 60 0 Td ( Serif editorial paragraph with ) Tj \
           0.78 0.13 0.17 rg /F3 13 Tf 172 0 Td (italic crimson) Tj ET\n\
        BT 0 0 0 rg /F1 13 Tf 72 722 Td (continuing seamlessly onto the wrapped second line.) Tj ET\n\
        BT 0 0 0 rg /F4 11 Tf 72 640 Td (Left column item alpha) Tj ET\n\
        BT 0 0 0 rg /F4 11 Tf 72 624 Td (Left column second line) Tj ET\n\
        BT 0 0 0 rg /F4 11 Tf 330 640 Td (Right column item beta) Tj ET\n\
        BT 0 0 0 rg /F4 11 Tf 330 624 Td (Right column second line) Tj ET\n\
        BT 0 0 0 rg /F4 11 Tf 72 540 Td (Chapter One Architecture) Tj ET\n\
        BT 0 0 0 rg /F4 11 Tf 210 540 Td (.......................) Tj ET\n\
        BT 0 0 0 rg /F4 11 Tf 490 540 Td (42) Tj ET\n\
        BT 3 Tr /F4 12 Tf 72 460 Td (INVISIBLE-OCR-LAYER-SECRET) Tj 0 Tr ET\n";
    let content_id = doc.add_object(Stream::new(dictionary! {}, ops.as_bytes().to_vec()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        "Resources" => dictionary! {
            "Font" => dictionary! {
                "F1" => f_times,
                "F2" => f_times_b,
                "F3" => f_times_i,
                "F4" => f_helv,
            },
        },
        "Contents" => content_id,
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1_i64,
        }),
    );
    let catalog_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog_id);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

/// Build a PDF with one Form XObject (`/Fm1`) owning its own `/Resources /Font /Flocal`,
/// invoked twice at distinct positions so we can test copy-on-write stripping.
fn make_repeated_form_xobject_pdf() -> Vec<u8> {
    let mut doc = LopdfDoc::with_version("1.7");
    let pages_id = doc.new_object_id();
    let local_font_id = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica-Bold",
    });
    let form_ops = b"BT /Flocal 14 Tf 10 10 Td (Shared Form Label) Tj ET\n";
    let form_id = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 220.into(), 40.into()],
            "Resources" => dictionary! {
                "Font" => dictionary! { "Flocal" => local_font_id },
            },
        },
        form_ops.to_vec(),
    ));

    let page_ops = b"q 1 0 0 1 72 700 cm /Fm1 Do Q\nq 1 0 0 1 72 520 cm /Fm1 Do Q\n";
    let content_id = doc.add_object(Stream::new(dictionary! {}, page_ops.to_vec()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        "Resources" => dictionary! {
            "XObject" => dictionary! { "Fm1" => form_id },
        },
        "Contents" => content_id,
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1_i64,
        }),
    );
    let catalog_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog_id);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

fn make_rgb_jpeg(w: u32, h: u32) -> Vec<u8> {
    let mut img = RgbImage::new(w, h);
    for (x, y, px) in img.enumerate_pixels_mut() {
        *px = Rgb([
            ((x * 255) / w.max(1)) as u8,
            ((y * 255) / h.max(1)) as u8,
            140,
        ]);
    }
    let mut out = Vec::new();
    let mut enc = JpegEncoder::new_with_quality(&mut out, 85);
    enc.encode(img.as_raw(), w, h, ColorType::Rgb8.into())
        .unwrap();
    out
}

#[test]
fn rich_multi_run_extraction_layout_and_roundtrip_preserve_typography() {
    let tmp = tempfile::tempdir().unwrap();
    let src_path = tmp.path().join("rich_src.pdf");
    let out_path = tmp.path().join("rich_edited.pdf");
    std::fs::write(&src_path, make_rich_layout_pdf()).unwrap();

    let limits = ResourceLimits::default();
    let doc = PdfDocument::open(&src_path, "", OpenPolicy::Auto, &limits).unwrap();
    let snap = extract_editable_page(&doc, PageIndex(0), &limits).unwrap();

    // 1. `3 Tr` invisible OCR layer must NOT pollute editable blocks.
    assert!(
        !snap
            .text_blocks
            .iter()
            .any(|b| b.text.contains("INVISIBLE-OCR-LAYER-SECRET")),
        "3 Tr invisible OCR text leaked into editable blocks"
    );

    // 2. Two-column blocks must stay separate (never merged across the central gutter).
    let left_col = snap
        .text_blocks
        .iter()
        .find(|b| b.text.contains("Left column item alpha"))
        .expect("left column block must exist");
    assert!(
        !left_col.text.contains("Right column"),
        "left column erroneously merged with right column: {:?}",
        left_col.text
    );
    let right_col = snap
        .text_blocks
        .iter()
        .find(|b| b.text.contains("Right column item beta"))
        .expect("right column block must exist");
    assert!(
        !right_col.text.contains("Left column"),
        "right column erroneously merged with left column: {:?}",
        right_col.text
    );

    // 3. TOC title and page number separated by dot-leaders must NOT merge into one block.
    let toc_title = snap
        .text_blocks
        .iter()
        .find(|b| b.text.contains("Chapter One Architecture"))
        .expect("TOC title block must exist");
    assert!(
        !toc_title.text.contains("42"),
        "TOC title erroneously merged page number across dot leaders: {:?}",
        toc_title.text
    );

    // 4. Mixed-run Serif paragraph must preserve soft-wrap, Serif family, inline bold/italic/color,
    //    `orig_line_rects`, and `first_baseline_y`.
    let mut para = snap
        .text_blocks
        .iter()
        .find(|b| b.text.contains("Summary:"))
        .cloned()
        .expect("mixed-run editorial paragraph must exist");
    assert_eq!(para.style.family, TextFontFamily::Serif);
    assert!(
        para.text.contains("continuing seamlessly"),
        "wrapped second line should soft-join into one paragraph: {:?}",
        para.text
    );
    assert!(
        !para.text.contains('\n'),
        "soft-wrapped prose lines must not contain spurious hard newlines: {:?}",
        para.text
    );
    assert!(
        para.orig_line_rects.len() >= 2,
        "expected >=2 orig_line_rects, got {}",
        para.orig_line_rects.len()
    );
    assert!(
        para.first_baseline_y.is_some(),
        "first_baseline_y must be recorded"
    );
    assert!(
        para.runs.iter().any(|r| r.style.is_bold()),
        "expected inline bold run"
    );
    assert!(
        para.runs.iter().any(|r| r.style.italic),
        "expected inline italic run"
    );
    assert!(
        para.runs
            .iter()
            .any(|r| r.style.color.r > 150 && r.style.color.g < 80),
        "expected crimson inline run color"
    );

    // 5. Perform rich inline edit: keep bold lead-in, add underline + CJK, reflow with Justify.
    let edit_pos = para.text.find("editorial").unwrap();
    let style_here = para.style_at_byte(edit_pos);
    para.replace_range(
        edit_pos..edit_pos + "editorial".len(),
        "WYSIWYG 排版",
        style_here,
    );
    let ul_start = para.text.find("italic crimson").unwrap();
    para.apply_style_range(ul_start..ul_start + "italic crimson".len(), |s| {
        s.underline = true;
    });
    para.style.align = TextAlign::Justify;

    // Also add a Tier-2 italic Serif note to verify ISO /Flags Italic subsetting alongside
    // Tier-1 lossless Times-Italic reuse on `"italic crimson"`.
    let added_italic = EditableTextBlock::new_plain(
        ContentEditId(9090),
        PageIndex(0),
        PageRect::new(72.0, 340.0, 380.0, 370.0),
        None,
        "Embedded Serif Italic Subset Note",
        rpg_model::TextBlockStyle {
            family: TextFontFamily::Serif,
            font_size_pt: 12.0,
            bold: false,
            italic: true,
            color: rpg_model::AnnotColor::BLACK,
            align: TextAlign::Left,
            line_height_ratio: 1.25,
        },
    );

    let (report, _) = apply_content_edits(
        &doc,
        &PageContentEdits {
            text_blocks: vec![para, added_italic],
            images: Vec::new(),
        },
        &out_path,
        None,
    )
    .unwrap();
    assert_eq!(report.text_blocks_written, 2);

    // 6. Verify roundtrip via BOTH hayro AND lopdf.
    let reopened = PdfDocument::open(&out_path, "", OpenPolicy::Auto, &limits).unwrap();
    let text = extract_page_text(&reopened, PageIndex(0))
        .unwrap()
        .plain_text();
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        !flat.contains("editorial") && !flat.contains("ltihnee"),
        "replaced word or ghost tail must be stripped (zero ghost): {text}"
    );
    assert!(
        flat.contains("Summary:") && flat.contains("WYSIWYG") && flat.contains("italic crimson"),
        "rich edited text must extract cleanly: {text}"
    );
    if shared_font_ref(FontRole::CjkSerifRegular).is_some()
        || shared_font_ref(FontRole::CjkRegular).is_some()
    {
        assert!(
            text.contains("排版"),
            "CJK text in serif paragraph must roundtrip cleanly: {text}"
        );
    }
    assert!(
        text.contains("Left column item alpha") && text.contains("Right column item beta"),
        "untouched 2-column paragraphs must remain intact"
    );

    let structured = extract_page_structured(&reopened, PageIndex(0), false, &limits).unwrap();
    let has_serif = structured.lines.iter().any(|l| {
        l.spans
            .iter()
            .any(|s| s.text.contains("Summary") && s.style.family == TextFontFamily::Serif)
    });
    let has_italic_crimson = structured.lines.iter().any(|l| {
        l.spans.iter().any(|s| {
            s.text.contains("crimson")
                && s.style.italic
                && s.style.color_rgb[0] > 150
                && s.style.color_rgb[1] < 80
        })
    });
    assert!(
        has_serif,
        "Serif font family metadata must survive PDF roundtrip; lines={:#?}",
        structured
            .lines
            .iter()
            .map(|l| l
                .spans
                .iter()
                .map(|s| (
                    &s.text,
                    s.style.family,
                    s.style.italic,
                    s.style.color_rgb,
                    &s.style.source_font_key
                ))
                .collect::<Vec<_>>())
            .collect::<Vec<_>>()
    );
    assert!(
        has_italic_crimson,
        "Italic + crimson RGB color must survive PDF roundtrip; lines={:#?}",
        structured
            .lines
            .iter()
            .map(|l| l
                .spans
                .iter()
                .map(|s| (
                    &s.text,
                    s.style.italic,
                    s.style.color_rgb,
                    &s.style.source_font_key
                ))
                .collect::<Vec<_>>())
            .collect::<Vec<_>>()
    );

    // Verify lopdf FontDescriptor emits real ISO 32000 Serif/Italic flags on embedded subsets.
    let lopdf_doc = LopdfDoc::load(&out_path).unwrap();
    let mut saw_serif_flag = false;
    let mut saw_italic_flag = false;
    for obj in lopdf_doc.objects.values() {
        let Ok(d) = obj.as_dict() else {
            continue;
        };
        if d.get(b"Type").and_then(Object::as_name).ok() != Some(b"FontDescriptor".as_slice()) {
            continue;
        }
        if let Ok(flags) = d.get(b"Flags").and_then(Object::as_i64) {
            if (flags & (1 << 1)) != 0 {
                saw_serif_flag = true;
            }
            if (flags & (1 << 6)) != 0 {
                saw_italic_flag = true;
            }
        }
    }
    assert!(
        saw_serif_flag,
        "embedded serif subset must set ISO /Flags Serif bit"
    );
    assert!(
        saw_italic_flag,
        "embedded italic subset must set ISO /Flags Italic bit"
    );
}

#[test]
fn tier1_original_font_reuse_and_tier2_cjk_fallback() {
    let tmp = tempfile::tempdir().unwrap();
    let src_path = tmp.path().join("t1_src.pdf");
    let out_ascii = tmp.path().join("t1_ascii.pdf");
    let out_cjk = tmp.path().join("t1_cjk.pdf");
    std::fs::write(&src_path, make_rich_layout_pdf()).unwrap();

    let limits = ResourceLimits::default();
    let doc = PdfDocument::open(&src_path, "", OpenPolicy::Auto, &limits).unwrap();
    let snap = extract_editable_page(&doc, PageIndex(0), &limits).unwrap();

    // Edit ONLY ASCII text inside Left Column (Helvetica /F4) -> Tier-1 must reuse /F4 with ZERO new subset!
    let mut col = snap
        .text_blocks
        .iter()
        .find(|b| b.text.contains("Left column item alpha"))
        .cloned()
        .expect("left column must exist");
    let orig_len = col.text.len();
    let st = col.style_at_byte(0);
    col.replace_range(0..orig_len, "Left column updated cleanly", st);

    apply_content_edits(
        &doc,
        &PageContentEdits {
            text_blocks: vec![col.clone()],
            images: Vec::new(),
        },
        &out_ascii,
        None,
    )
    .unwrap();

    let lopdf_ascii = LopdfDoc::load(&out_ascii).unwrap();
    let subset_count = lopdf_ascii
        .objects
        .values()
        .filter(|obj| {
            obj.as_dict()
                .ok()
                .and_then(|d| d.get(b"Subtype").and_then(Object::as_name).ok())
                == Some(b"Type0".as_slice())
        })
        .count();
    assert_eq!(
        subset_count, 0,
        "Tier-1 ASCII edit in Helvetica must reuse original /F4 without embedding Type0 subsets"
    );

    let reopened_ascii = PdfDocument::open(&out_ascii, "", OpenPolicy::Auto, &limits).unwrap();
    let txt_ascii = extract_page_text(&reopened_ascii, PageIndex(0))
        .unwrap()
        .plain_text();
    let flat_ascii = txt_ascii.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        flat_ascii.contains("Left column updated cleanly"),
        "Tier-1 updated text missing: {txt_ascii}"
    );
    assert!(!flat_ascii.contains("Left column item alpha"));

    // Now append CJK to the same block -> Tier-2 CJK subset kicks in automatically!
    let end = col.text.len();
    let st2 = col.style_at_byte(end);
    col.replace_range(end..end, " 中文回退", st2);
    apply_content_edits(
        &doc,
        &PageContentEdits {
            text_blocks: vec![col],
            images: Vec::new(),
        },
        &out_cjk,
        None,
    )
    .unwrap();

    let reopened_cjk = PdfDocument::open(&out_cjk, "", OpenPolicy::Auto, &limits).unwrap();
    let txt_cjk = extract_page_text(&reopened_cjk, PageIndex(0))
        .unwrap()
        .plain_text();
    let flat_cjk = txt_cjk.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(flat_cjk.contains("Left column updated cleanly"));
    if shared_font_ref(FontRole::CjkRegular).is_some() {
        assert!(flat_cjk.contains("中文回退"));
    }
}

#[test]
fn form_xobject_local_font_and_repeated_do_copy_on_write() {
    let tmp = tempfile::tempdir().unwrap();
    let src_path = tmp.path().join("form_src.pdf");
    let out_path = tmp.path().join("form_edited.pdf");
    std::fs::write(&src_path, make_repeated_form_xobject_pdf()).unwrap();

    let limits = ResourceLimits::default();
    let doc = PdfDocument::open(&src_path, "", OpenPolicy::Auto, &limits).unwrap();
    let snap = extract_editable_page(&doc, PageIndex(0), &limits).unwrap();

    let mut labels: Vec<EditableTextBlock> = snap
        .text_blocks
        .into_iter()
        .filter(|b| b.text.contains("Shared Form Label"))
        .collect();
    assert_eq!(
        labels.len(),
        2,
        "expected 2 distinct blocks from repeated /Fm1 Do invocations"
    );
    labels.sort_by(|a, b| a.rect.y0.total_cmp(&b.rect.y0));

    // Edit ONLY the upper instance; the lower instance must remain untouched!
    let mut upper = labels.remove(0);
    let len = upper.text.len();
    let st = upper.style_at_byte(0);
    upper.replace_range(0..len, "Modified Upper Form", st);

    let (report, _) = apply_content_edits(
        &doc,
        &PageContentEdits {
            text_blocks: vec![upper],
            images: Vec::new(),
        },
        &out_path,
        None,
    )
    .unwrap();
    assert!(report.text_ops_stripped >= 1);

    let reopened = PdfDocument::open(&out_path, "", OpenPolicy::Auto, &limits).unwrap();
    let txt = extract_page_text(&reopened, PageIndex(0))
        .unwrap()
        .plain_text();
    assert!(
        txt.contains("Modified Upper Form"),
        "upper edited Form text missing: {txt}"
    );
    assert!(
        txt.contains("Shared Form Label"),
        "untouched second /Fm1 Do instance was corrupted! Copy-on-write failed: {txt}"
    );
}

#[test]
fn compressed_form_xobject_stripping_and_form_nested_image_reposition() {
    let mut doc = LopdfDoc::with_version("1.7");
    let pages_id = doc.new_object_id();
    let local_font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    });
    let mut img_rgb = Vec::with_capacity(16 * 16 * 3);
    for _ in 0..(16 * 16) {
        img_rgb.extend_from_slice(&[200u8, 40, 60]);
    }
    let mut img_stream = Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Image",
            "Width" => 16_i64, "Height" => 16_i64,
            "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8_i64,
        },
        img_rgb,
    );
    let _ = img_stream.compress();
    let local_img = doc.add_object(img_stream);

    // Compressed (/Filter /FlateDecode) Form XObject containing BOTH text AND a local image!
    let form_ops = b"BT /Flocal 12 Tf 10 100 Td (Old Compressed Form Text) Tj ET\n\
                     BT /Flocal 12 Tf 10 60 Td (Keep Compressed Form Sibling) Tj ET\n\
                     q 60 0 0 60 10 10 cm /FormIm Do Q\n";
    let mut form_stream = Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 260.into(), 140.into()],
            "Resources" => dictionary! {
                "Font" => dictionary! { "Flocal" => local_font },
                "XObject" => dictionary! { "FormIm" => local_img },
            },
        },
        form_ops.to_vec(),
    );
    form_stream.compress().unwrap();
    let form_id = doc.add_object(form_stream);

    let page_ops = b"q 1 0 0 1 72 600 cm /FmComp Do Q\n";
    let content_id = doc.add_object(Stream::new(dictionary! {}, page_ops.to_vec()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        "Resources" => dictionary! { "XObject" => dictionary! { "FmComp" => form_id } },
        "Contents" => content_id,
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1_i64,
        }),
    );
    let catalog_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog_id);
    let mut pdf_bytes = Vec::new();
    doc.save_to(&mut pdf_bytes).unwrap();

    let tmp = tempfile::tempdir().unwrap();
    let src_path = tmp.path().join("comp_form_src.pdf");
    let out_path = tmp.path().join("comp_form_out.pdf");
    std::fs::write(&src_path, pdf_bytes).unwrap();

    let limits = ResourceLimits::default();
    let opened = PdfDocument::open(&src_path, "", OpenPolicy::Auto, &limits).unwrap();
    let snap = extract_editable_page(&opened, PageIndex(0), &limits).unwrap();
    let mut old_blk = snap
        .text_blocks
        .iter()
        .find(|b| b.text.contains("Old Compressed Form Text"))
        .cloned()
        .expect("compressed form text must extract");
    let blen = old_blk.text.len();
    let st = old_blk.style_at_byte(0);
    old_blk.replace_range(0..blen, "New Valid Form Text", st);

    let mut moved_im = snap
        .images
        .first()
        .expect("form-nested image must extract")
        .image
        .clone();
    moved_im.rect = PageRect::new(350.0, 200.0, 430.0, 280.0);

    apply_content_edits(
        &opened,
        &PageContentEdits {
            text_blocks: vec![old_blk],
            images: vec![moved_im],
        },
        &out_path,
        None,
    )
    .unwrap();

    // Reopen and verify: compressed Form XObject is NOT corrupt (sibling survives!),
    // old text is stripped, AND moved Form-nested image renders at its new coordinates!
    let reopened = PdfDocument::open(&out_path, "", OpenPolicy::Auto, &limits).unwrap();
    let txt = extract_page_text(&reopened, PageIndex(0))
        .unwrap()
        .plain_text();
    assert!(!txt.contains("Old Compressed Form Text"));
    assert!(txt.contains("New Valid Form Text"));
    assert!(
        txt.contains("Keep Compressed Form Sibling"),
        "compressed Form XObject stream corrupted after COW stripping! Got: {txt}"
    );
    let structured = extract_page_structured(&reopened, PageIndex(0), true, &limits).unwrap();
    assert!(
        structured
            .images
            .iter()
            .any(|im| (im.rect.x0 - 350.0).abs() < 6.0 && (im.rect.y0 - 200.0).abs() < 6.0),
        "Form-nested image must be promoted into page /Resources and survive repositioning"
    );
}

#[test]
fn jpeg_passthrough_preserves_dct_decode_filter_and_compact_size() {
    let tmp = tempfile::tempdir().unwrap();
    let src_path = tmp.path().join("jpg_src.pdf");
    let out_path = tmp.path().join("jpg_out.pdf");
    std::fs::write(&src_path, make_rich_layout_pdf()).unwrap();

    let jpg = make_rgb_jpeg(128, 96);
    let jpg_len = jpg.len() as u64;
    let limits = ResourceLimits::default();
    let doc = PdfDocument::open(&src_path, "", OpenPolicy::Auto, &limits).unwrap();
    let img = EditableImage {
        id: ContentEditId(777),
        page: PageIndex(0),
        rect: PageRect::new(340.0, 420.0, 500.0, 540.0),
        orig_rect: None,
        orig_xobj_name: None,
        replacement_bytes: Some(Arc::from(jpg)),
        rotation_deg: 0,
        opacity: 1.0,
        deleted: false,
    };

    apply_content_edits(
        &doc,
        &PageContentEdits {
            text_blocks: Vec::new(),
            images: vec![img],
        },
        &out_path,
        None,
    )
    .unwrap();

    let lopdf_doc = LopdfDoc::load(&out_path).unwrap();
    let has_dct = lopdf_doc.objects.values().any(|obj| {
        obj.as_stream().ok().is_some_and(|s| {
            s.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Image".as_slice())
                && s.dict.get(b"Filter").and_then(Object::as_name).ok()
                    == Some(b"DCTDecode".as_slice())
        })
    });
    assert!(
        has_dct,
        "RGB baseline JPEG must be embedded with /Filter /DCTDecode passthrough"
    );
    let out_size = std::fs::metadata(&out_path).unwrap().len();
    assert!(
        out_size < jpg_len + 16_384,
        "JPEG passthrough PDF should stay compact: out={out_size}, jpg={jpg_len}"
    );
}

#[test]
fn optional_real_world_pdf_wysiwyg_smoke() {
    let Ok(sample_path) = std::env::var("RPG_SAMPLE_PDF") else {
        return;
    };
    let limits = ResourceLimits::default();
    let doc = PdfDocument::open(sample_path.as_ref(), "", OpenPolicy::Auto, &limits).unwrap();
    let snap = extract_editable_page(&doc, PageIndex(0), &limits).unwrap();
    let Some(mut first) = snap.text_blocks.first().cloned() else {
        return;
    };
    let end = first.text.len();
    let st = first.style_at_byte(end);
    first.replace_range(end..end, " [Edited]", st);
    let tmp = tempfile::tempdir().unwrap();
    let out_path = tmp.path().join("sample_out.pdf");
    apply_content_edits(
        &doc,
        &PageContentEdits {
            text_blocks: vec![first],
            images: Vec::new(),
        },
        &out_path,
        None,
    )
    .unwrap();
    let reopened = PdfDocument::open(&out_path, "", OpenPolicy::Auto, &limits).unwrap();
    assert!(
        extract_page_text(&reopened, PageIndex(0))
            .unwrap()
            .plain_text()
            .contains("[Edited]")
    );
}
