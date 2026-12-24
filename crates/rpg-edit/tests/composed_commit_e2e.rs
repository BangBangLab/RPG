//! Composed `DocumentOverlay` + `UndoStack` integration test verifying that
//! simultaneous direct content edits, external PDF page insertions, and visual
//! AcroForm designer fields compose accurately in one atomic `commit_save`.
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![allow(clippy::too_many_lines)]
use lopdf::{Document as LopdfDoc, Object, Stream, dictionary};
use rpg_edit::{
    AddFormFieldCmd, DeleteAnnotationCmd, DeleteFormFieldCmd, DocumentOverlay,
    InsertExternalPagesCmd, SaveOutcome, SetFormFieldCmd, UndoStack, UpdateTextBlockCmd,
};
use rpg_io::OpenPolicy;
use rpg_model::{
    AnnotColor, AnnotId, Annotation, AnnotationKind, FormFieldId, FormFieldKind, FormWidget,
    PageIndex, PagePlanEntry, PageRect, ResourceLimits, Rotation,
};
use rpg_pdf::{IncrementalBundle, PdfDocument};
use rpg_text::{extract_editable_page, extract_page_text};

fn make_pdf(labels: &[&str]) -> Vec<u8> {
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
    out
}

#[test]
fn composed_content_edit_external_insert_and_form_design_atomic_commit() {
    let tmp = tempfile::tempdir().unwrap();
    let base_path = tmp.path().join("base.pdf");
    let cover_path = tmp.path().join("cover.pdf");
    let out_path = tmp.path().join("composed.pdf");
    std::fs::write(&base_path, make_pdf(&["OriginalBodyTitle"])).unwrap();
    std::fs::write(&cover_path, make_pdf(&["ExternalCoverPage"])).unwrap();

    let limits = ResourceLimits::default();
    let doc = PdfDocument::open(&base_path, "", OpenPolicy::Auto, &limits).unwrap();
    let mut overlay = DocumentOverlay::from_document(&doc);
    let mut history = UndoStack::new();

    // 1. Seed lazily inspected page 0 and edit its native text block with undo/redo verification.
    let snap = extract_editable_page(&doc, PageIndex(0), &limits).unwrap();
    overlay.seed_inspected_page(PageIndex(0), snap.text_blocks.clone(), Vec::new());
    assert!(
        !overlay.is_dirty(),
        "seeding inspection must not mark dirty"
    );

    let mut block = snap.text_blocks[0].clone();
    block.text = "EditedComposedTitle".to_owned();
    history.execute(Box::new(UpdateTextBlockCmd::new(block)), &mut overlay);
    assert!(overlay.is_dirty());
    assert!(history.undo(&mut overlay).is_some());
    assert!(!overlay.is_dirty(), "undoing sole edit must clear dirty");
    assert!(history.redo(&mut overlay).is_some());
    assert!(overlay.is_dirty());

    // 2. Insert an external cover page at index 0 (shifting base page 0 -> output page 1!).
    let ext_entry = PagePlanEntry::ExternalPdfPage {
        source_path: cover_path,
        source_page: PageIndex(0),
        width_pt: 595.0,
        height_pt: 842.0,
        extra_rotation: Rotation::Deg0,
        crop_override: None,
    };
    history.execute(
        Box::new(InsertExternalPagesCmd::new(0, 1, vec![ext_entry])),
        &mut overlay,
    );

    // 3. Design two new AcroForm fields on original page 0 (must remap onto output page 1!).
    let d1 = overlay.alloc_form_draft_id();
    history.execute(
        Box::new(AddFormFieldCmd::new(FormWidget {
            field_id: FormFieldId("reviewer".into()),
            label: "Reviewer".into(),
            page: PageIndex(0),
            rect: PageRect::new(72.0, 260.0, 260.0, 286.0),
            kind: FormFieldKind::Text {
                value: "Approved".into(),
                multiline: false,
                max_len: None,
            },
            read_only: false,
            required: true,
            widget_obj_num: 0,
            parent_obj_num: None,
            draft_id: Some(d1),
        })),
        &mut overlay,
    );
    let d2 = overlay.alloc_form_draft_id();
    history.execute(
        Box::new(AddFormFieldCmd::new(FormWidget {
            field_id: FormFieldId("reviewer_sig".into()),
            label: "Reviewer Signature".into(),
            page: PageIndex(0),
            rect: PageRect::new(72.0, 310.0, 260.0, 364.0),
            kind: FormFieldKind::SignaturePlaceholder { signed: false },
            read_only: false,
            required: false,
            widget_obj_num: 0,
            parent_obj_num: None,
            draft_id: Some(d2),
        })),
        &mut overlay,
    );

    // 4. Commit all three edit classes in one atomic save!
    let outcome = overlay.commit_save(&doc, &out_path, None).unwrap();
    assert!(matches!(outcome, SaveOutcome::StructuralRewrite(_)));
    assert!(!overlay.is_dirty());

    // 5. Re-open and verify every edit landed on its exact remapped page!
    let final_doc = PdfDocument::open(&out_path, "", OpenPolicy::Auto, &limits).unwrap();
    assert_eq!(final_doc.page_count(), 2);
    let p0_text = extract_page_text(&final_doc, PageIndex(0))
        .unwrap()
        .plain_text();
    let p1_text = extract_page_text(&final_doc, PageIndex(1))
        .unwrap()
        .plain_text();
    assert!(
        p0_text.contains("ExternalCoverPage"),
        "page 0 should be external cover: {p0_text}"
    );
    assert!(
        !p1_text.contains("OriginalBodyTitle"),
        "ghost text must be stripped: {p1_text}"
    );
    assert!(
        p1_text.contains("EditedComposedTitle"),
        "edited text must appear on page 1: {p1_text}"
    );

    let widgets = final_doc.form_widgets();
    assert_eq!(
        widgets.len(),
        2,
        "both designed form fields must survive remap"
    );
    assert!(
        widgets.iter().all(|w| w.page == PageIndex(1)),
        "form fields must remap to page 1"
    );
    assert!(
        widgets
            .iter()
            .any(|w| w.field_id.0 == "reviewer" && w.display_value() == "Approved")
    );
    assert!(widgets.iter().any(|w| w.field_id.0 == "reviewer_sig"));
}

#[test]
fn composed_save_handles_deleted_annot_radio_siblings_and_renamed_field() {
    let tmp = tempfile::tempdir().unwrap();
    let seed_path = tmp.path().join("seed.pdf");
    let pre_path = tmp.path().join("pre.pdf");
    let out_path = tmp.path().join("out.pdf");
    std::fs::write(&seed_path, make_pdf(&["PreExistingLine"])).unwrap();

    let limits = ResourceLimits::default();
    let seed_doc = PdfDocument::open(&seed_path, "", OpenPolicy::Auto, &limits).unwrap();

    // Seed pre.pdf with 1 sticky note, 2 radio siblings sharing `/T (plan)`, and 1 text field.
    let ann = Annotation {
        id: AnnotId(1),
        page: PageIndex(0),
        kind: AnnotationKind::StickyNote,
        contents: "Remove me".into(),
        rect: PageRect::new(40.0, 40.0, 64.0, 64.0),
        color: AnnotColor::NOTE_AMBER,
        author: "tester".into(),
        modified: String::new(),
        pdf_obj_num: None,
    };
    let seeded_widgets = vec![
        FormWidget {
            field_id: FormFieldId("plan".into()),
            label: "Plan A".into(),
            page: PageIndex(0),
            rect: PageRect::new(72.0, 200.0, 88.0, 216.0),
            kind: FormFieldKind::Radio {
                option_value: "Basic".into(),
                selected: None,
                options: vec!["Basic".into(), "Pro".into()],
            },
            read_only: false,
            required: false,
            widget_obj_num: 0,
            parent_obj_num: None,
            draft_id: Some(1),
        },
        FormWidget {
            field_id: FormFieldId("plan".into()),
            label: "Plan B".into(),
            page: PageIndex(0),
            rect: PageRect::new(120.0, 200.0, 136.0, 216.0),
            kind: FormFieldKind::Radio {
                option_value: "Pro".into(),
                selected: None,
                options: vec!["Basic".into(), "Pro".into()],
            },
            read_only: false,
            required: false,
            widget_obj_num: 0,
            parent_obj_num: None,
            draft_id: Some(2),
        },
        FormWidget {
            field_id: FormFieldId("old_name".into()),
            label: "Old".into(),
            page: PageIndex(0),
            rect: PageRect::new(72.0, 240.0, 240.0, 264.0),
            kind: FormFieldKind::Text {
                value: "v1".into(),
                multiline: false,
                max_len: None,
            },
            read_only: false,
            required: false,
            widget_obj_num: 0,
            parent_obj_num: None,
            draft_id: Some(3),
        },
    ];
    let bundle = IncrementalBundle {
        annotations: &[ann],
        new_form_widgets: &seeded_widgets,
        ..Default::default()
    };
    bundle.save_to(&seed_doc, &pre_path, None).unwrap();

    // Reopen pre.pdf and perform all tricky mutations simultaneously with a content edit:
    //  1) Edit native text (forces structural rewrite)
    //  2) Delete pre-existing sticky note
    //  3) Delete ONLY the "Pro" radio sibling (leaving "Basic" alive!)
    //  4) Rename & edit value of `old_name` -> `new_name`
    let pre_doc = PdfDocument::open(&pre_path, "", OpenPolicy::Auto, &limits).unwrap();
    assert_eq!(pre_doc.page_annotations(PageIndex(0)).unwrap().len(), 1);
    assert_eq!(pre_doc.form_widgets().len(), 3);

    let mut overlay = DocumentOverlay::from_document(&pre_doc);
    let mut history = UndoStack::new();

    let snap = extract_editable_page(&pre_doc, PageIndex(0), &limits).unwrap();
    overlay.seed_inspected_page(PageIndex(0), snap.text_blocks.clone(), Vec::new());
    let mut edited_block = snap.text_blocks[0].clone();
    edited_block.text = "UpdatedHeading".into();
    history.execute(
        Box::new(UpdateTextBlockCmd::new(edited_block)),
        &mut overlay,
    );

    let note_id = overlay.annotations().next().unwrap().id;
    history.execute(Box::new(DeleteAnnotationCmd::new(note_id)), &mut overlay);

    let pro_key = overlay
        .form_widgets()
        .find(|w| {
            matches!(
                &w.kind,
                FormFieldKind::Radio { option_value, .. } if option_value == "Pro"
            )
        })
        .unwrap()
        .session_key();
    history.execute(Box::new(DeleteFormFieldCmd::new(pro_key)), &mut overlay);

    let mut renamed = overlay
        .form_widgets()
        .find(|w| w.field_id.0 == "old_name")
        .unwrap()
        .clone();
    renamed.field_id = FormFieldId("new_name".into());
    renamed.label = "New".into();
    renamed.kind = FormFieldKind::Text {
        value: "v2".into(),
        multiline: false,
        max_len: None,
    };
    history.execute(Box::new(SetFormFieldCmd::new(renamed)), &mut overlay);

    overlay.commit_save(&pre_doc, &out_path, None).unwrap();

    let final_doc = PdfDocument::open(&out_path, "", OpenPolicy::Auto, &limits).unwrap();
    assert_eq!(
        final_doc.page_annotations(PageIndex(0)).unwrap().len(),
        0,
        "deleted pre-existing annotation must not resurrect after structural rewrite"
    );
    let text = extract_page_text(&final_doc, PageIndex(0))
        .unwrap()
        .plain_text();
    assert!(text.contains("UpdatedHeading"));
    assert!(!text.contains("PreExistingLine"));

    let widgets = final_doc.form_widgets();
    assert_eq!(
        widgets.len(),
        2,
        "expected Basic radio + renamed text field"
    );
    assert!(
        widgets.iter().any(|w| {
            matches!(
                &w.kind,
                FormFieldKind::Radio { option_value, .. } if option_value == "Basic"
            )
        }),
        "Basic radio sibling must survive deletion of Pro sibling"
    );
    assert!(
        !widgets.iter().any(|w| {
            matches!(
                &w.kind,
                FormFieldKind::Radio { option_value, .. } if option_value == "Pro"
            )
        }),
        "deleted Pro radio sibling must stay deleted"
    );
    assert!(
        widgets
            .iter()
            .any(|w| w.field_id.0 == "new_name" && w.display_value() == "v2"),
        "renamed text field must keep its new name & value"
    );
}
