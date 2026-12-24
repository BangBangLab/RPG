//! End-to-end dual-engine (`hayro` + `lopdf` + `rpg-render`) tests for Phase 4.1:
//! - Shared CJK/Unicode Type0 `Identity-H` + `/ToUnicode` subset font embedding across
//!   annotation `/AP /N` (`FreeText`, `Stamp`) and AcroForm `/AP /N` (`Text`, `Choice`, `Signature`).
//! - Deep `lopdf` structural validation (`/Encoding /Identity-H`, `/DescendantFonts`, `/CIDSystemInfo`,
//!   `/W`, decompressed `/ToUnicode`, exact `/Matrix` values, `/QuadPoints`, preserved `/MK`, `/F 28`).
//! - Upright orientation parity across `0° / 90° / 180° / 270°` rotated pages verified via `hayro`.
//! - Encrypted (`AES-256` & `AES-128`) incremental CJK Type0 roundtrip + pixel verification.
//! - Fill-only permission enforcement refusing `FLAG_READ_ONLY` edits & schema overwrites.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]

use lopdf::{Document as LopdfDoc, Object, dictionary};
use rpg_io::{FontRole, shared_font_face};
use rpg_model::{
    AnnotColor, AnnotId, Annotation, AnnotationKind, EncryptPolicy, EncryptionAlgorithm,
    FormFieldId, FormFieldKind, FormWidget, PageIndex, PageRect, PdfPermissions, ResourceLimits,
    StampKind,
};
use rpg_pdf::{IncrementalBundle, PdfDocument, PdfError, encrypt_pdf};
use rpg_render::{RenderTheme, rasterize_page};

fn build_four_rotation_pdf() -> Vec<u8> {
    let mut doc = LopdfDoc::with_version("1.7");
    let pages_id = doc.new_object_id();
    let mut kids = Vec::new();
    for rot in [0_i64, 90, 180, 270] {
        let content_id = doc.add_object(lopdf::Stream::new(dictionary! {}, Vec::new()));
        let mut page_dict = dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Contents" => content_id,
        };
        if rot != 0 {
            page_dict.set("Rotate", rot);
        }
        let pid = doc.add_object(page_dict);
        kids.push(pid.into());
    }
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => 4_i64,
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

fn count_dark_pixels_in_rect(
    doc: &PdfDocument,
    page: PageIndex,
    rect: PageRect,
    limits: &ResourceLimits,
) -> usize {
    let scale = 2.0_f32;
    let bmp = rasterize_page(doc, page, scale, RenderTheme::Normal, true, limits).unwrap();
    let x0 = ((rect.x0 * scale).floor().max(0.0) as u32).min(bmp.width.saturating_sub(1));
    let y0 = ((rect.y0 * scale).floor().max(0.0) as u32).min(bmp.height.saturating_sub(1));
    let x1 = ((rect.x1 * scale).ceil().max(0.0) as u32).min(bmp.width);
    let y1 = ((rect.y1 * scale).ceil().max(0.0) as u32).min(bmp.height);
    let mut dark = 0usize;
    for y in y0..y1 {
        for x in x0..x1 {
            let idx = ((y * bmp.width + x) * 4) as usize;
            let (r, g, b) = (bmp.rgba[idx], bmp.rgba[idx + 1], bmp.rgba[idx + 2]);
            if r < 180 || g < 180 || b < 180 {
                dark += 1;
            }
        }
    }
    dark
}

fn count_type0_fonts(ldoc: &LopdfDoc) -> usize {
    ldoc.objects
        .values()
        .filter(|obj| {
            obj.as_dict().ok().is_some_and(|d| {
                d.get(b"Type").and_then(Object::as_name).ok() == Some(b"Font")
                    && d.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Type0")
            })
        })
        .count()
}

fn as_f64(o: &Object) -> f64 {
    match o {
        Object::Real(v) => f64::from(*v),
        Object::Integer(i) => *i as f64,
        _ => f64::NAN,
    }
}

fn assert_deep_type0_structure(ldoc: &LopdfDoc, expect_tounicode_hex: Option<&str>) {
    let mut verified_type0 = 0usize;
    let mut saw_expected_hex = false;
    for obj in ldoc.objects.values() {
        let Ok(d) = obj.as_dict() else { continue };
        if d.get(b"Type").and_then(Object::as_name).ok() != Some(b"Font")
            || d.get(b"Subtype").and_then(Object::as_name).ok() != Some(b"Type0")
        {
            continue;
        }
        verified_type0 += 1;
        assert_eq!(
            d.get(b"Encoding").and_then(Object::as_name).unwrap(),
            b"Identity-H",
            "Type0 /Encoding must be /Identity-H"
        );
        let desc_arr = d.get(b"DescendantFonts").unwrap().as_array().unwrap();
        assert_eq!(desc_arr.len(), 1);
        let cid_id = desc_arr[0].as_reference().unwrap();
        let cid = ldoc.get_dictionary(cid_id).unwrap();
        let cid_sub = cid.get(b"Subtype").and_then(Object::as_name).unwrap();
        assert!(cid_sub == b"CIDFontType2" || cid_sub == b"CIDFontType0");
        assert!(cid.get(b"CIDSystemInfo").is_ok());
        assert!(cid.get(b"W").unwrap().as_array().is_ok());
        let fd_id = cid.get(b"FontDescriptor").unwrap().as_reference().unwrap();
        let fd = ldoc.get_dictionary(fd_id).unwrap();
        if cid_sub == b"CIDFontType2" {
            assert_eq!(
                cid.get(b"CIDToGIDMap").and_then(Object::as_name).unwrap(),
                b"Identity"
            );
            let ff2_id = fd.get(b"FontFile2").unwrap().as_reference().unwrap();
            let ff2 = ldoc.get_object(ff2_id).unwrap().as_stream().unwrap();
            assert!(ff2.dict.get(b"Length1").unwrap().as_i64().unwrap() > 0);
        } else {
            let ff3_id = fd.get(b"FontFile3").unwrap().as_reference().unwrap();
            let ff3 = ldoc.get_object(ff3_id).unwrap().as_stream().unwrap();
            assert_eq!(
                ff3.dict.get(b"Subtype").and_then(Object::as_name).unwrap(),
                b"CIDFontType0C"
            );
        }
        let cmap_id = d.get(b"ToUnicode").unwrap().as_reference().unwrap();
        let cmap_stream = ldoc.get_object(cmap_id).unwrap().as_stream().unwrap();
        let cmap_bytes = cmap_stream
            .decompressed_content()
            .unwrap_or_else(|_| cmap_stream.content.clone());
        let cmap_text = String::from_utf8_lossy(&cmap_bytes);
        assert!(cmap_text.contains("beginbfchar") || cmap_text.contains("beginbfrange"));
        if let Some(needle) = expect_tounicode_hex
            && cmap_text.contains(needle)
        {
            saw_expected_hex = true;
        }
    }
    assert!(verified_type0 >= 1);
    if let Some(needle) = expect_tounicode_hex {
        assert!(
            saw_expected_hex,
            "expected /ToUnicode CMap to contain {needle}"
        );
    }
}

fn assert_rotated_matrix_and_annot_dicts(ldoc: &LopdfDoc) {
    let mut saw_m90 = false;
    let mut saw_m180 = false;
    let mut saw_m270 = false;
    let mut saw_quadpoints = 0usize;
    let mut checked_sticky = 0usize;
    for obj in ldoc.objects.values() {
        if let Ok(stream) = obj.as_stream()
            && stream.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Form")
            && let Ok(mat) = stream.dict.get(b"Matrix").and_then(Object::as_array)
        {
            assert_eq!(mat.len(), 6);
            let m: Vec<f64> = mat.iter().map(as_f64).collect();
            if (m[0] - 0.0).abs() < 1e-3 && (m[1] - 1.0).abs() < 1e-3 && (m[2] + 1.0).abs() < 1e-3 {
                saw_m90 = true;
            } else if (m[0] + 1.0).abs() < 1e-3 && (m[3] + 1.0).abs() < 1e-3 {
                saw_m180 = true;
            } else if (m[1] + 1.0).abs() < 1e-3 && (m[2] - 1.0).abs() < 1e-3 {
                saw_m270 = true;
            }
        }
        if let Ok(d) = obj.as_dict()
            && d.get(b"Type").and_then(Object::as_name).ok() == Some(b"Annot")
        {
            let sub = d.get(b"Subtype").and_then(Object::as_name).ok();
            if matches!(sub, Some(b"Underline" | b"StrikeOut"))
                && let Ok(qp) = d.get(b"QuadPoints").and_then(Object::as_array)
            {
                assert_eq!(qp.len(), 8);
                saw_quadpoints += 1;
            }
            if sub == Some(b"Text") {
                checked_sticky += 1;
                assert_eq!(d.get(b"F").and_then(Object::as_i64).unwrap(), 28);
                assert!(
                    d.get(b"Rotate").is_err(),
                    "/Subtype /Text must not emit /Rotate"
                );
                let ap_dict = d.get(b"AP").unwrap().as_dict().unwrap();
                let n_ref = ap_dict.get(b"N").unwrap().as_reference().unwrap();
                let n_stream = ldoc.get_object(n_ref).unwrap().as_stream().unwrap();
                assert!(
                    n_stream.dict.get(b"Matrix").is_err(),
                    "/Subtype /Text /AP /N must stay unrotated per ISO 32000-1 §12.5.6.4"
                );
            }
        }
    }
    assert!(
        saw_m90 && saw_m180 && saw_m270,
        "must emit exact 90°/180°/270° /Matrix"
    );
    assert_eq!(saw_quadpoints, 8);
    assert_eq!(checked_sticky, 4);
}

#[test]
fn cjk_annotations_and_forms_across_all_four_rotations_share_subset_and_render() {
    let limits = ResourceLimits::default();
    let has_cjk_font = shared_font_face(FontRole::CjkRegular).is_some();
    let base_bytes = build_four_rotation_pdf();
    let doc = PdfDocument::from_bytes(base_bytes.clone(), "", &limits).unwrap();

    let mut annots = Vec::new();
    let mut new_widgets = Vec::new();
    let mut next_id = 1u64;
    let mut next_draft = 1u64;

    for page_i in 0..4u32 {
        let page = PageIndex(page_i);
        // Tall single-line top-aligned FreeText: top half MUST have ink, bottom half MUST be empty.
        // Verifies upright orientation (catches 90°/180°/270° rotated or flipped /Matrix!).
        annots.push(Annotation {
            id: AnnotId(next_id),
            page,
            rect: PageRect::new(40.0, 40.0, 260.0, 120.0),
            color: AnnotColor::rgba(198, 34, 43, 255),
            contents: "stale one line".to_owned(),
            author: "审核员".to_owned(),
            modified: String::new(),
            kind: AnnotationKind::FreeText {
                text: "中文批注 TOP-ROW-ONLY 2026".to_owned(),
                font_size_pt: 13.0,
            },
            pdf_obj_num: None,
        });
        next_id += 1;

        // CJK Custom Stamp annotation.
        annots.push(Annotation {
            id: AnnotId(next_id),
            page,
            rect: PageRect::new(280.0, 40.0, 430.0, 84.0),
            color: AnnotColor::RED,
            contents: "已审批".to_owned(),
            author: "RPG".to_owned(),
            modified: String::new(),
            kind: AnnotationKind::Stamp {
                kind: StampKind::Custom("已审批 OK".to_owned()),
            },
            pdf_obj_num: None,
        });
        next_id += 1;

        // Rotated Underline + StrikeOut annotations.
        annots.push(Annotation {
            id: AnnotId(next_id),
            page,
            rect: PageRect::new(40.0, 130.0, 240.0, 148.0),
            color: AnnotColor::BLUE,
            contents: String::new(),
            author: "RPG".to_owned(),
            modified: String::new(),
            kind: AnnotationKind::Underline {
                quads: vec![PageRect::new(40.0, 130.0, 240.0, 148.0)],
            },
            pdf_obj_num: None,
        });
        next_id += 1;

        annots.push(Annotation {
            id: AnnotId(next_id),
            page,
            rect: PageRect::new(280.0, 130.0, 430.0, 148.0),
            color: AnnotColor::RED,
            contents: String::new(),
            author: "RPG".to_owned(),
            modified: String::new(),
            kind: AnnotationKind::StrikeOut {
                quads: vec![PageRect::new(280.0, 130.0, 430.0, 148.0)],
            },
            pdf_obj_num: None,
        });
        next_id += 1;

        // StickyNote (/Subtype /Text): must emit /F 28 (Print|NoZoom|NoRotate), NO /Rotate, NO /Matrix.
        annots.push(Annotation {
            id: AnnotId(next_id),
            page,
            rect: PageRect::new(460.0, 40.0, 484.0, 64.0),
            color: AnnotColor::HIGHLIGHT_YELLOW,
            contents: "便签内容 Note".to_owned(),
            author: "RPG".to_owned(),
            modified: String::new(),
            kind: AnnotationKind::StickyNote,
            pdf_obj_num: None,
        });
        next_id += 1;

        // CJK AcroForm singleline & multiline Text fields + Choice + Signature placeholder.
        new_widgets.push(FormWidget {
            field_id: FormFieldId(format!("applicant_p{page_i}")),
            label: "申请人姓名".to_owned(),
            page,
            rect: PageRect::new(40.0, 180.0, 240.0, 210.0),
            kind: FormFieldKind::Text {
                value: "张三 Zhang San".to_owned(),
                multiline: false,
                max_len: None,
            },
            read_only: false,
            required: true,
            widget_obj_num: 0,
            parent_obj_num: None,
            draft_id: Some(next_draft),
        });
        next_draft += 1;

        new_widgets.push(FormWidget {
            field_id: FormFieldId(format!("notes_p{page_i}")),
            label: "多行备注".to_owned(),
            page,
            rect: PageRect::new(40.0, 224.0, 240.0, 290.0),
            kind: FormFieldKind::Text {
                value: "第一行中文多行表单填写内容 Multiline".to_owned(),
                multiline: true,
                max_len: None,
            },
            read_only: false,
            required: false,
            widget_obj_num: 0,
            parent_obj_num: None,
            draft_id: Some(next_draft),
        });
        next_draft += 1;

        new_widgets.push(FormWidget {
            field_id: FormFieldId(format!("dept_p{page_i}")),
            label: "部门".to_owned(),
            page,
            rect: PageRect::new(280.0, 180.0, 430.0, 208.0),
            kind: FormFieldKind::Choice {
                selected: Some("研发中心 R&D".to_owned()),
                options: vec!["研发中心 R&D".to_owned(), "设计部 Design".to_owned()],
                editable: false,
            },
            read_only: false,
            required: false,
            widget_obj_num: 0,
            parent_obj_num: None,
            draft_id: Some(next_draft),
        });
        next_draft += 1;

        new_widgets.push(FormWidget {
            field_id: FormFieldId(format!("sig_p{page_i}")),
            label: "审批人签章 Sign".to_owned(),
            page,
            rect: PageRect::new(280.0, 224.0, 440.0, 274.0),
            kind: FormFieldKind::SignaturePlaceholder { signed: false },
            read_only: false,
            required: false,
            widget_obj_num: 0,
            parent_obj_num: None,
            draft_id: Some(next_draft),
        });
        next_draft += 1;
    }

    let tail = IncrementalBundle {
        annotations: &annots,
        new_form_widgets: &new_widgets,
        ..Default::default()
    }
    .build_tail(&doc)
    .unwrap();
    let mut saved = base_bytes;
    saved.extend_from_slice(&tail);

    // 1. Deep `lopdf` structural verification.
    let ldoc = LopdfDoc::load_mem(&saved).unwrap();
    let type0_count = count_type0_fonts(&ldoc);
    if has_cjk_font {
        assert!(
            (1..=2).contains(&type0_count),
            "expected 1..=2 shared Type0 subsets across all CJK items, got {type0_count}"
        );
        // '中' = U+4E2D must appear in the decompressed /ToUnicode CMap!
        assert_deep_type0_structure(&ldoc, Some("4E2D"));
    }
    assert_rotated_matrix_and_annot_dicts(&ldoc);

    // 2. Re-open via `PdfDocument` and verify exact Unicode roundtrip, FreeText /Contents sync,
    //    AND upright orientation parity across all 4 rotations via `hayro` pixels!
    let reopened = PdfDocument::from_bytes(saved.clone(), "", &limits).unwrap();
    let read_widgets = reopened.form_widgets();
    assert_eq!(read_widgets.len(), 16);
    for page_i in 0..4u32 {
        let page = PageIndex(page_i);
        let read_annots = reopened.page_annotations(page).unwrap();
        assert_eq!(read_annots.len(), 5);
        assert!(
            read_annots
                .iter()
                .any(|a| a.contents.contains("TOP-ROW-ONLY")),
            "FreeText /Contents must mirror FreeText text body (not stale annot.contents)"
        );

        // Orientation parity: top strip (y=42..68) of tall FreeText box has text ink,
        // while bottom interior strip (y=86..114) has zero text ink on ALL 4 rotations!
        let ft_top = count_dark_pixels_in_rect(
            &reopened,
            page,
            PageRect::new(44.0, 42.0, 250.0, 68.0),
            &limits,
        );
        let ft_bottom = count_dark_pixels_in_rect(
            &reopened,
            page,
            PageRect::new(44.0, 86.0, 250.0, 114.0),
            &limits,
        );
        assert!(
            ft_top > 80 && ft_bottom == 0,
            "page {page_i} FreeText orientation broken: top={ft_top}px bottom={ft_bottom}px"
        );

        let stamp_ink = count_dark_pixels_in_rect(
            &reopened,
            page,
            PageRect::new(288.0, 48.0, 420.0, 76.0),
            &limits,
        );
        assert!(stamp_ink > 60, "page {page_i} Stamp ink={stamp_ink}");

        let ul_ink = count_dark_pixels_in_rect(
            &reopened,
            page,
            PageRect::new(42.0, 140.0, 238.0, 150.0),
            &limits,
        );
        assert!(ul_ink > 100, "page {page_i} Underline ink={ul_ink}");

        let so_ink = count_dark_pixels_in_rect(
            &reopened,
            page,
            PageRect::new(282.0, 134.0, 428.0, 144.0),
            &limits,
        );
        assert!(so_ink > 60, "page {page_i} StrikeOut ink={so_ink}");

        let tx_ink = count_dark_pixels_in_rect(
            &reopened,
            page,
            PageRect::new(44.0, 184.0, 232.0, 206.0),
            &limits,
        );
        assert!(tx_ink > 80, "page {page_i} Text field ink={tx_ink}");

        let notes_ink = count_dark_pixels_in_rect(
            &reopened,
            page,
            PageRect::new(44.0, 228.0, 232.0, 260.0),
            &limits,
        );
        assert!(
            notes_ink > 80,
            "page {page_i} Multiline field ink={notes_ink}"
        );

        let ch_ink = count_dark_pixels_in_rect(
            &reopened,
            page,
            PageRect::new(284.0, 184.0, 420.0, 204.0),
            &limits,
        );
        assert!(ch_ink > 60, "page {page_i} Choice field ink={ch_ink}");

        let sig_ink = count_dark_pixels_in_rect(
            &reopened,
            page,
            PageRect::new(286.0, 234.0, 434.0, 264.0),
            &limits,
        );
        assert!(sig_ink > 40, "page {page_i} Signature field ink={sig_ink}");
    }

    // 3. Updating an existing CJK form field incrementally via `form_updates`.
    let mut updated_tx = read_widgets
        .into_iter()
        .find(|w| w.field_id.0 == "applicant_p1")
        .unwrap();
    updated_tx.kind = FormFieldKind::Text {
        value: "李四 · 更新于旋转90度页".to_owned(),
        multiline: false,
        max_len: None,
    };
    let tail2 = IncrementalBundle {
        form_updates: &[updated_tx],
        ..Default::default()
    }
    .build_tail(&reopened)
    .unwrap();
    let mut saved2 = saved;
    saved2.extend_from_slice(&tail2);
    let reopened2 = PdfDocument::from_bytes(saved2, "", &limits).unwrap();
    let updated_read = reopened2
        .form_widgets()
        .into_iter()
        .find(|w| w.field_id.0 == "applicant_p1")
        .unwrap();
    assert!(matches!(
        updated_read.kind,
        FormFieldKind::Text { ref value, .. } if value == "李四 · 更新于旋转90度页"
    ));
}

#[test]
fn pure_ascii_bundle_emits_zero_type0_fonts() {
    let limits = ResourceLimits::default();
    let base_bytes = build_four_rotation_pdf();
    let doc = PdfDocument::from_bytes(base_bytes.clone(), "", &limits).unwrap();
    let annot = Annotation {
        id: AnnotId(1),
        page: PageIndex(0),
        rect: PageRect::new(50.0, 50.0, 220.0, 90.0),
        color: AnnotColor::RED,
        contents: "Pure ASCII Note 123".to_owned(),
        author: "RPG".to_owned(),
        modified: String::new(),
        kind: AnnotationKind::FreeText {
            text: "Pure ASCII Note 123".to_owned(),
            font_size_pt: 12.0,
        },
        pdf_obj_num: None,
    };
    let tail = IncrementalBundle {
        annotations: &[annot],
        ..Default::default()
    }
    .build_tail(&doc)
    .unwrap();
    let mut saved = base_bytes;
    saved.extend_from_slice(&tail);
    let ldoc = LopdfDoc::load_mem(&saved).unwrap();
    assert_eq!(
        count_type0_fonts(&ldoc),
        0,
        "pure ASCII appearance streams must use lightweight /Helv with zero Type0 embedding overhead"
    );
}

#[test]
fn form_update_preserves_existing_mk_entries_and_enforces_fill_only_permissions() {
    let limits = ResourceLimits::default();
    let mut doc = LopdfDoc::with_version("1.7");
    let pages_id = doc.new_object_id();
    let page_id = doc.new_object_id();
    let content_id = doc.add_object(lopdf::Stream::new(dictionary! {}, Vec::new()));

    // Editable widget on a 90° rotated page carrying custom /MK << /BG [...] /BC [...] >>.
    let w_edit = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "FT" => "Tx",
        "T" => Object::string_literal("editable_field"),
        "TU" => Object::string_literal("Original Tooltip"),
        "Rect" => vec![50.into(), 50.into(), 220.into(), 80.into()],
        "MK" => dictionary! {
            "BG" => vec![0.95_f32.into(), 0.95_f32.into(), 0.90_f32.into()],
            "BC" => vec![0.10_f32.into(), 0.20_f32.into(), 0.30_f32.into()],
        },
        "P" => page_id,
    });
    // Read-only widget (Ff = 1).
    let w_ro = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "FT" => "Tx",
        "T" => Object::string_literal("locked_field"),
        "Ff" => 1_i64,
        "V" => Object::string_literal("Immutable"),
        "Rect" => vec![50.into(), 120.into(), 220.into(), 150.into()],
        "P" => page_id,
    });
    doc.objects.insert(
        page_id,
        Object::Dictionary(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Rotate" => 90_i64,
            "Contents" => content_id,
            "Annots" => vec![w_edit.into(), w_ro.into()],
        }),
    );
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![page_id.into()],
            "Count" => 1_i64,
        }),
    );
    let acro_id = doc.add_object(dictionary! {
        "Fields" => vec![w_edit.into(), w_ro.into()],
    });
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
        "AcroForm" => acro_id,
    });
    doc.trailer.set("Root", catalog_id);
    let mut raw_bytes = Vec::new();
    doc.save_to(&mut raw_bytes).unwrap();

    // Part A: Updating unencrypted rotated widget preserves /MK /BG & /BC while setting /R 90.
    let plain_doc = PdfDocument::from_bytes(raw_bytes.clone(), "", &limits).unwrap();
    let mut editable = plain_doc
        .form_widgets()
        .into_iter()
        .find(|w| w.field_id.0 == "editable_field")
        .unwrap();
    editable.kind = FormFieldKind::Text {
        value: "Updated Value".to_owned(),
        multiline: false,
        max_len: None,
    };
    let tail_plain = IncrementalBundle {
        form_updates: &[editable],
        ..Default::default()
    }
    .build_tail(&plain_doc)
    .unwrap();
    let mut updated_plain = raw_bytes;
    updated_plain.extend_from_slice(&tail_plain);
    let lplain = LopdfDoc::load_mem(&updated_plain).unwrap();
    let w_dict = lplain.get_dictionary(w_edit).unwrap();
    let mk = w_dict.get(b"MK").unwrap().as_dict().unwrap();
    assert_eq!(mk.get(b"R").and_then(Object::as_i64).unwrap(), 90);
    assert!(mk.get(b"BG").is_ok(), "existing /MK /BG must be preserved");
    assert!(mk.get(b"BC").is_ok(), "existing /MK /BC must be preserved");

    // Part B: Encrypt with fill-only permissions (`fill_forms = true`, `annotate = false`, `modify = false`).
    let tmp = tempfile::tempdir().unwrap();
    let enc_path = tmp.path().join("fill_only.pdf");
    let fill_only = PdfPermissions {
        print_low: true,
        modify_contents: false,
        copy_extract: true,
        annotate_forms: false,
        fill_forms: true,
        accessibility: true,
        assemble: false,
        print_high: true,
    };
    encrypt_pdf(
        &plain_doc,
        &EncryptPolicy {
            user_password: "user123".into(),
            owner_password: "owner123".into(),
            algorithm: EncryptionAlgorithm::Aes256,
            permissions: fill_only,
            encrypt_metadata: true,
        },
        None,
        &enc_path,
        None,
    )
    .unwrap();
    let enc_bytes = std::fs::read(&enc_path).unwrap();
    let enc_doc = PdfDocument::from_bytes(enc_bytes.clone(), "user123", &limits).unwrap();
    assert!(enc_doc.security_info().can_fill_forms());
    assert!(!enc_doc.security_info().can_annotate());

    // Attempting to mutate the read-only field MUST fail!
    let mut ro_w = enc_doc
        .form_widgets()
        .into_iter()
        .find(|w| w.field_id.0 == "locked_field")
        .unwrap();
    ro_w.read_only = false;
    ro_w.kind = FormFieldKind::Text {
        value: "Hacked".into(),
        multiline: false,
        max_len: None,
    };
    let ro_err = IncrementalBundle {
        form_updates: &[ro_w],
        ..Default::default()
    }
    .build_tail(&enc_doc);
    assert!(
        matches!(ro_err, Err(PdfError::Unsupported(_))),
        "fill-only user must be blocked from mutating FLAG_READ_ONLY widget"
    );

    // Mutating the writable field updates /V while strictly preserving original /Rect, /T, /TU!
    let mut ed_w = enc_doc
        .form_widgets()
        .into_iter()
        .find(|w| w.field_id.0 == "editable_field")
        .unwrap();
    let orig_rect = ed_w.rect;
    ed_w.field_id = FormFieldId("tampered_name".into());
    ed_w.label = "Tampered Tooltip".into();
    ed_w.rect = PageRect::new(10.0, 10.0, 500.0, 500.0);
    ed_w.kind = FormFieldKind::Text {
        value: "Legit Fill".into(),
        multiline: false,
        max_len: None,
    };
    let tail_enc = IncrementalBundle {
        form_updates: &[ed_w],
        ..Default::default()
    }
    .build_tail(&enc_doc)
    .unwrap();
    let mut saved_enc = enc_bytes;
    saved_enc.extend_from_slice(&tail_enc);
    let reopened_enc = PdfDocument::from_bytes(saved_enc, "user123", &limits).unwrap();
    let check_w = reopened_enc
        .form_widgets()
        .into_iter()
        .find(|w| w.widget_obj_num == w_edit.0)
        .unwrap();
    assert_eq!(check_w.field_id.0, "editable_field");
    assert_eq!(check_w.label, "Original Tooltip");
    assert!((check_w.rect.x0 - orig_rect.x0).abs() < 0.5);
    assert!(matches!(
        check_w.kind,
        FormFieldKind::Text { ref value, .. } if value == "Legit Fill"
    ));
}

#[test]
fn encrypted_aes256_and_aes128_incremental_cjk_type0_roundtrip_and_render() {
    let limits = ResourceLimits::default();
    let base_bytes = build_four_rotation_pdf();
    let plain = PdfDocument::from_bytes(base_bytes, "", &limits).unwrap();
    let tmp = tempfile::tempdir().unwrap();

    for (tag, alg) in [
        ("aes256", EncryptionAlgorithm::Aes256),
        ("aes128", EncryptionAlgorithm::Aes128),
    ] {
        let enc_path = tmp.path().join(format!("{tag}_cjk.pdf"));
        encrypt_pdf(
            &plain,
            &EncryptPolicy {
                user_password: "u_pw".into(),
                owner_password: "o_pw".into(),
                algorithm: alg,
                permissions: PdfPermissions::all(),
                encrypt_metadata: true,
            },
            None,
            &enc_path,
            None,
        )
        .unwrap();
        let enc_bytes = std::fs::read(&enc_path).unwrap();
        let enc_doc = PdfDocument::from_bytes(enc_bytes.clone(), "u_pw", &limits).unwrap();

        let annot = Annotation {
            id: AnnotId(10),
            page: PageIndex(1), // 90° rotated encrypted page
            rect: PageRect::new(40.0, 40.0, 260.0, 90.0),
            color: AnnotColor::RED,
            contents: "加密中文批注 Encrypted CJK".to_owned(),
            author: "RPG".to_owned(),
            modified: String::new(),
            kind: AnnotationKind::FreeText {
                text: "加密中文批注 Encrypted CJK".to_owned(),
                font_size_pt: 13.0,
            },
            pdf_obj_num: None,
        };
        let tail = IncrementalBundle {
            annotations: &[annot],
            ..Default::default()
        }
        .build_tail(&enc_doc)
        .unwrap();
        let mut out_bytes = enc_bytes;
        out_bytes.extend_from_slice(&tail);

        let reopened = PdfDocument::from_bytes(out_bytes, "u_pw", &limits).unwrap();
        let read_annots = reopened.page_annotations(PageIndex(1)).unwrap();
        assert_eq!(read_annots.len(), 1);
        assert!(read_annots[0].contents.contains("加密中文批注"));
        let ink = count_dark_pixels_in_rect(
            &reopened,
            PageIndex(1),
            PageRect::new(44.0, 44.0, 250.0, 86.0),
            &limits,
        );
        assert!(
            ink > 80,
            "{tag} encrypted incremental CJK FreeText must render visible glyph pixels (got {ink} px)"
        );
    }
}

#[test]
fn split_page_plan_preserves_reordered_rotated_plan_and_cjk_prefix() {
    use rpg_model::{PagePlan, PageRangeSpec};
    use rpg_pdf::{sanitize_split_prefix, split_page_plan};

    // 1. Validate sanitize_split_prefix accepts Unicode/CJK and rejects traversal/separators.
    assert_eq!(
        sanitize_split_prefix("年度报告_2026").unwrap(),
        "年度报告_2026"
    );
    assert!(sanitize_split_prefix("").is_err());
    assert!(sanitize_split_prefix("..").is_err());
    assert!(sanitize_split_prefix("../escape").is_err());
    assert!(sanitize_split_prefix("dir/file").is_err());
    assert!(sanitize_split_prefix("dir\\file").is_err());

    let limits = ResourceLimits::default();
    let base_bytes = build_four_rotation_pdf();
    let doc = PdfDocument::from_bytes(base_bytes, "", &limits).unwrap();

    // 2. Reorder [0,1,2,3] -> [3,2,1,0] and rotate slot 0 by +90° (native 270° + 90° = 0°).
    let mut plan = PagePlan::identity(4);
    plan.move_page(3, 0);
    plan.move_page(3, 1);
    plan.move_page(3, 2);
    plan.rotate_at(0, 90);

    let ranges = vec![
        PageRangeSpec::parse("1-2", plan.len()).unwrap(),
        PageRangeSpec::parse("3-4", plan.len()).unwrap(),
    ];
    let dir = tempfile::tempdir().unwrap();
    let out_files = split_page_plan(&doc, &plan, &ranges, dir.path(), "年度报告").unwrap();
    assert_eq!(out_files.len(), 2);
    assert_eq!(
        out_files[0].file_name().unwrap().to_string_lossy(),
        "年度报告-001.pdf"
    );
    let part1 = PdfDocument::open(&out_files[0], "", rpg_io::OpenPolicy::Auto, &limits).unwrap();
    assert_eq!(part1.page_count(), 2);
    // Original page 3 had native /Rotate 270; +90° in PagePlan normalizes to 0°!
    assert_eq!(
        part1.page_metrics(PageIndex(0)).unwrap().rotation,
        rpg_model::Rotation::Deg0
    );
}

#[test]
fn mixed_form_updates_and_new_widgets_clears_need_appearances_cleanly() {
    let limits = ResourceLimits::default();
    let base_bytes = build_four_rotation_pdf();
    let base_doc = PdfDocument::from_bytes(base_bytes.clone(), "", &limits).unwrap();

    // Seed 1 existing text widget in rev 1.
    let w1 = FormWidget {
        field_id: FormFieldId("existing_field".to_owned()),
        label: "Existing".to_owned(),
        page: PageIndex(0),
        rect: PageRect::new(40.0, 40.0, 220.0, 70.0),
        kind: FormFieldKind::Text {
            value: "initial".to_owned(),
            multiline: false,
            max_len: None,
        },
        read_only: false,
        required: false,
        widget_obj_num: 0,
        parent_obj_num: None,
        draft_id: Some(1),
    };
    let tail1 = IncrementalBundle {
        new_form_widgets: &[w1],
        ..Default::default()
    }
    .build_tail(&base_doc)
    .unwrap();
    let mut rev1_bytes = base_bytes;
    rev1_bytes.extend_from_slice(&tail1);
    let rev1_doc = PdfDocument::from_bytes(rev1_bytes.clone(), "", &limits).unwrap();
    let mut existing = rev1_doc.form_widgets()[0].clone();
    existing.kind = FormFieldKind::Text {
        value: "updated_value".to_owned(),
        multiline: false,
        max_len: None,
    };

    // In rev 2, simultaneously update `existing` via `form_updates` AND add a brand-new widget!
    let w2 = FormWidget {
        field_id: FormFieldId("brand_new_field".to_owned()),
        label: "Brand New".to_owned(),
        page: PageIndex(0),
        rect: PageRect::new(40.0, 90.0, 220.0, 120.0),
        kind: FormFieldKind::Text {
            value: "hello".to_owned(),
            multiline: false,
            max_len: None,
        },
        read_only: false,
        required: false,
        widget_obj_num: 0,
        parent_obj_num: None,
        draft_id: Some(2),
    };
    let tail2 = IncrementalBundle {
        form_updates: &[existing],
        new_form_widgets: &[w2],
        ..Default::default()
    }
    .build_tail(&rev1_doc)
    .unwrap();
    let mut rev2_bytes = rev1_bytes;
    rev2_bytes.extend_from_slice(&tail2);

    let ldoc = lopdf::Document::load_mem(&rev2_bytes).unwrap();
    let cat_ref = ldoc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    let cat = ldoc.get_object(cat_ref).unwrap().as_dict().unwrap();
    let af = match cat.get(b"AcroForm").unwrap() {
        lopdf::Object::Reference(r) => ldoc.get_object(*r).unwrap().as_dict().unwrap(),
        lopdf::Object::Dictionary(d) => d,
        other => panic!("unexpected AcroForm: {other:?}"),
    };
    if let Ok(na) = af.get(b"NeedAppearances") {
        assert!(
            !na.as_bool().unwrap(),
            "/NeedAppearances must be false when all remaining widgets have /AP /N"
        );
    }
    let rev2_doc = PdfDocument::from_bytes(rev2_bytes, "", &limits).unwrap();
    assert_eq!(rev2_doc.form_widgets().len(), 2);
}
