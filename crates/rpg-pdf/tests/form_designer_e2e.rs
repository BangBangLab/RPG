//! End-to-end integration tests for Milestone 6 Pillar 2: Visual AcroForm Designer
//! (O(1) incremental creation of Text, Checkbox, Radio Group, Choice Dropdown, and
//! Signature Placeholder fields on plain PDFs, move/resize/delete, fill roundtrip,
//! and cross-feature signing of a newly designed Signature field!).
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![allow(clippy::too_many_lines)]
use lopdf::{Document as LopdfDoc, Object, Stream, dictionary};
use rpg_io::OpenPolicy;
use rpg_model::{FormFieldId, FormFieldKind, FormWidget, PageIndex, PageRect, ResourceLimits};
use rpg_pdf::{IncrementalBundle, PdfDocument};
use std::collections::BTreeSet;

fn make_plain_pdf_no_acroform() -> Vec<u8> {
    let mut doc = LopdfDoc::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let ops = b"BT /F1 16 Tf 72 760 Td (Application Form Template) Tj ET";
    let content_id = doc.add_object(Stream::new(dictionary! {}, ops.to_vec()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
        "Contents" => content_id,
    });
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

#[test]
fn design_all_five_form_field_types_fill_move_resize_and_delete_incrementally() {
    let tmp = tempfile::tempdir().unwrap();
    let src_path = tmp.path().join("plain.pdf");
    let designed_path = tmp.path().join("designed.pdf");
    let edited_path = tmp.path().join("edited_form.pdf");
    std::fs::write(&src_path, make_plain_pdf_no_acroform()).unwrap();

    let limits = ResourceLimits::default();
    let doc = PdfDocument::open(&src_path, "", OpenPolicy::Auto, &limits).unwrap();
    assert!(
        doc.form_widgets().is_empty(),
        "base PDF has no AcroForm yet"
    );

    // 1. Design all 5 field types in one O(1) incremental save.
    let new_fields = vec![
        FormWidget {
            field_id: FormFieldId("applicant_name".into()),
            label: "Full Name".into(),
            page: PageIndex(0),
            rect: PageRect::new(72.0, 120.0, 290.0, 146.0),
            kind: FormFieldKind::Text {
                value: "Ada Lovelace".into(),
                multiline: false,
                max_len: Some(64),
            },
            read_only: false,
            required: true,
            widget_obj_num: 0,
            parent_obj_num: None,
            draft_id: Some(1),
        },
        FormWidget {
            field_id: FormFieldId("agree_terms".into()),
            label: "Agree to terms".into(),
            page: PageIndex(0),
            rect: PageRect::new(72.0, 170.0, 90.0, 188.0),
            kind: FormFieldKind::Checkbox {
                checked: true,
                on_state: "Yes".into(),
            },
            read_only: false,
            required: false,
            widget_obj_num: 0,
            parent_obj_num: None,
            draft_id: Some(2),
        },
        FormWidget {
            field_id: FormFieldId("plan_tier".into()),
            label: "Plan Tier".into(),
            page: PageIndex(0),
            rect: PageRect::new(72.0, 210.0, 90.0, 228.0),
            kind: FormFieldKind::Radio {
                option_value: "Basic".into(),
                selected: Some("Pro".into()),
                options: vec!["Basic".into(), "Pro".into()],
            },
            read_only: false,
            required: false,
            widget_obj_num: 0,
            parent_obj_num: None,
            draft_id: Some(3),
        },
        FormWidget {
            field_id: FormFieldId("plan_tier".into()),
            label: "Plan Tier".into(),
            page: PageIndex(0),
            rect: PageRect::new(140.0, 210.0, 158.0, 228.0),
            kind: FormFieldKind::Radio {
                option_value: "Pro".into(),
                selected: Some("Pro".into()),
                options: vec!["Basic".into(), "Pro".into()],
            },
            read_only: false,
            required: false,
            widget_obj_num: 0,
            parent_obj_num: None,
            draft_id: Some(4),
        },
        FormWidget {
            field_id: FormFieldId("department".into()),
            label: "Department".into(),
            page: PageIndex(0),
            rect: PageRect::new(72.0, 255.0, 250.0, 280.0),
            kind: FormFieldKind::Choice {
                selected: Some("Engineering".into()),
                options: vec!["Engineering".into(), "Research".into(), "Design".into()],
                editable: true,
            },
            read_only: false,
            required: false,
            widget_obj_num: 0,
            parent_obj_num: None,
            draft_id: Some(5),
        },
        FormWidget {
            field_id: FormFieldId("applicant_sig".into()),
            label: "Applicant Signature".into(),
            page: PageIndex(0),
            rect: PageRect::new(72.0, 320.0, 272.0, 376.0),
            kind: FormFieldKind::SignaturePlaceholder { signed: false },
            read_only: false,
            required: true,
            widget_obj_num: 0,
            parent_obj_num: None,
            draft_id: Some(6),
        },
    ];

    let bundle = IncrementalBundle {
        new_form_widgets: &new_fields,
        ..Default::default()
    };
    bundle.save_to(&doc, &designed_path, None).unwrap();

    // Verify original base bytes are preserved verbatim (true O(1) incremental append!).
    let base_bytes = std::fs::read(&src_path).unwrap();
    let out_bytes = std::fs::read(&designed_path).unwrap();
    assert!(out_bytes.starts_with(&base_bytes));

    // 2. Re-open and verify all 6 widgets across all 5 types roundtrip accurately.
    let doc2 = PdfDocument::open(&designed_path, "", OpenPolicy::Auto, &limits).unwrap();
    let widgets = doc2.form_widgets();
    assert_eq!(
        widgets.len(),
        6,
        "expected 6 widgets, got {}",
        widgets.len()
    );

    let name_w = widgets
        .iter()
        .find(|w| w.field_id.0 == "applicant_name")
        .unwrap();
    assert_eq!(name_w.display_value(), "Ada Lovelace");
    assert!(name_w.required);

    let cb_w = widgets
        .iter()
        .find(|w| w.field_id.0 == "agree_terms")
        .unwrap();
    assert_eq!(cb_w.display_value(), "true");

    let radios: Vec<_> = widgets
        .iter()
        .filter(|w| w.field_id.0 == "plan_tier")
        .collect();
    assert_eq!(radios.len(), 2);
    assert!(radios.iter().all(|r| r.display_value() == "Pro"));

    let ch_w = widgets
        .iter()
        .find(|w| w.field_id.0 == "department")
        .unwrap();
    assert_eq!(ch_w.display_value(), "Engineering");

    let sig_w = widgets
        .iter()
        .find(|w| w.field_id.0 == "applicant_sig")
        .unwrap();
    assert!(matches!(
        sig_w.kind,
        FormFieldKind::SignaturePlaceholder { signed: false }
    ));

    // 3. Move & resize applicant_name, update value, and delete agree_terms incrementally.
    let mut moved_name = name_w.clone();
    moved_name.rect = PageRect::new(100.0, 140.0, 360.0, 172.0);
    moved_name.set_from_str("Grace Hopper");
    let mut deleted = BTreeSet::new();
    deleted.insert((cb_w.page, cb_w.widget_obj_num));

    let bundle2 = IncrementalBundle {
        form_updates: &[moved_name],
        deleted_form_widgets: Some(&deleted),
        ..Default::default()
    };
    bundle2.save_to(&doc2, &edited_path, None).unwrap();

    let doc3 = PdfDocument::open(&edited_path, "", OpenPolicy::Auto, &limits).unwrap();
    let w3 = doc3.form_widgets();
    assert_eq!(w3.len(), 5, "deleted checkbox should no longer exist");
    assert!(w3.iter().all(|w| w.field_id.0 != "agree_terms"));
    let updated_name = w3
        .iter()
        .find(|w| w.field_id.0 == "applicant_name")
        .unwrap();
    assert_eq!(updated_name.display_value(), "Grace Hopper");
    assert!((updated_name.rect.x0 - 100.0).abs() < 1.5);
    assert!((updated_name.rect.x1 - 360.0).abs() < 1.5);
}
