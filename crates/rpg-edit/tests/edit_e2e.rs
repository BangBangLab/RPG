//! End-to-end transaction overlay, undo/redo history, and smart save routing tests.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use lopdf::{Document as LopdfDoc, Object, Stream, StringFormat, dictionary};
use rpg_edit::{
    AddAnnotationCmd, CropPageCmd, DeleteAnnotationCmd, DeletePageCmd, DocumentOverlay,
    InsertBlankPageCmd, MovePageCmd, RotatePageCmd, SaveOutcome, SetFormFieldCmd, UndoStack,
    UpdateAnnotationCmd,
};
use rpg_io::OpenPolicy;
use rpg_model::{
    AnnotColor, Annotation, AnnotationKind, PageIndex, PageRect, PdfRect, ResourceLimits,
};
use rpg_pdf::PdfDocument;
use tempfile::tempdir;

fn make_two_page_form_pdf() -> Vec<u8> {
    let mut doc = LopdfDoc::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let p1 = doc.new_object_id();
    let field = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "FT" => "Tx",
        "T" => Object::String(b"Title".to_vec(), StringFormat::Literal),
        "V" => Object::String(b"Draft".to_vec(), StringFormat::Literal),
        "Rect" => vec![100.into(), 680.into(), 340.into(), 706.into()],
        "P" => p1,
    });
    let c1 = doc.add_object(Stream::new(
        dictionary! {},
        b"BT /F1 16 Tf 72 740 Td (Page One SecretXYZ) Tj ET".to_vec(),
    ));
    doc.objects.insert(
        p1,
        Object::Dictionary(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
            "Contents" => c1,
            "Annots" => vec![field.into()],
        }),
    );
    let c2 = doc.add_object(Stream::new(
        dictionary! {},
        b"BT /F1 16 Tf 72 740 Td (Page Two Body) Tj ET".to_vec(),
    ));
    let p2 = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
        "Contents" => c2,
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![p1.into(), p2.into()],
            "Count" => 2,
        }),
    );
    let catalog = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
        "AcroForm" => dictionary! { "Fields" => vec![field.into()] },
    });
    doc.trailer.set("Root", catalog);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

#[test]
fn undo_redo_commands_and_smart_incremental_vs_structural_save() {
    let dir = tempdir().unwrap();
    let limits = ResourceLimits::default();
    let doc = PdfDocument::from_bytes(make_two_page_form_pdf(), "", &limits).unwrap();

    let mut overlay = DocumentOverlay::from_document(&doc);
    let mut history = UndoStack::new();
    assert!(!overlay.is_dirty());

    // 1. Add, update, undo, redo, delete, undo annotation.
    let id = overlay.alloc_annot_id();
    let annot = Annotation {
        id,
        page: PageIndex(0),
        rect: PageRect::new(72.0, 90.0, 220.0, 114.0),
        color: AnnotColor::HIGHLIGHT_YELLOW,
        contents: "First note".into(),
        author: "Tester".into(),
        modified: String::new(),
        kind: AnnotationKind::StickyNote,
        pdf_obj_num: None,
    };
    history.execute(Box::new(AddAnnotationCmd::new(annot.clone())), &mut overlay);
    assert_eq!(overlay.annotations().count(), 1);

    let mut edited = annot.clone();
    edited.contents = "Edited note".into();
    history.execute(Box::new(UpdateAnnotationCmd::new(edited)), &mut overlay);
    assert_eq!(overlay.annotation(id).unwrap().contents, "Edited note");

    history.undo(&mut overlay);
    assert_eq!(overlay.annotation(id).unwrap().contents, "First note");
    history.redo(&mut overlay);
    assert_eq!(overlay.annotation(id).unwrap().contents, "Edited note");

    history.execute(Box::new(DeleteAnnotationCmd::new(id)), &mut overlay);
    assert_eq!(overlay.annotations().count(), 0);
    history.undo(&mut overlay);
    assert_eq!(overlay.annotations().count(), 1);

    // 2. Form field edit + rotate + crop -> must route to SaveOutcome::Incremental!
    let mut widget = overlay.form_widgets().next().unwrap().clone();
    assert!(widget.set_from_str("Final Approved"));
    history.execute(Box::new(SetFormFieldCmd::new(widget)), &mut overlay);
    history.execute(Box::new(RotatePageCmd::new(0, 2, 90)), &mut overlay);
    history.execute(
        Box::new(CropPageCmd::new(
            1,
            2,
            Some(PdfRect::new(20.0, 20.0, 560.0, 800.0)),
        )),
        &mut overlay,
    );

    let inc_path = dir.path().join("incremental.pdf");
    let outcome = overlay.commit_save(&doc, &inc_path, None).unwrap();
    assert!(matches!(outcome, SaveOutcome::Incremental(_)));

    // 3. Structural commands (move, insert blank, delete) -> SaveOutcome::StructuralRewrite!
    history.execute(Box::new(MovePageCmd::new(0, 1, 2)), &mut overlay);
    history.execute(
        Box::new(InsertBlankPageCmd::new(1, 2, 595.0, 842.0)),
        &mut overlay,
    );
    assert_eq!(overlay.page_plan().unwrap().len(), 3);
    history.execute(Box::new(DeletePageCmd::new(2, 2)), &mut overlay);
    assert_eq!(overlay.page_plan().unwrap().len(), 2);
    history.undo(&mut overlay);
    assert_eq!(overlay.page_plan().unwrap().len(), 3);

    let struct_path = dir.path().join("structural.pdf");
    let outcome2 = overlay.commit_save(&doc, &struct_path, None).unwrap();
    assert!(matches!(outcome2, SaveOutcome::StructuralRewrite(_)));
    let reopened = PdfDocument::open(&struct_path, "", OpenPolicy::Auto, &limits).unwrap();
    assert_eq!(reopened.page_count(), 3);
    // Page 0 moved to index 2 ([old P1, blank, old P0]); our edited annotation must survive on its remapped page!
    let survived_annots = reopened.page_annotations(PageIndex(2)).unwrap();
    assert!(
        survived_annots.iter().any(|a| a.contents == "Edited note"),
        "annotation must survive structural rewrite on remapped page 2, got {survived_annots:?}"
    );

    // 4. Redaction commit clears pending redaction markers from overlay.
    let rid = overlay.alloc_annot_id();
    let redact = Annotation {
        id: rid,
        page: PageIndex(0),
        rect: PageRect::new(68.0, 80.0, 320.0, 118.0),
        color: AnnotColor::RED,
        contents: String::new(),
        author: "Tester".into(),
        modified: String::new(),
        kind: AnnotationKind::Redaction {
            overlay_text: Some("REDACTED".into()),
            fill_color: AnnotColor::BLACK,
        },
        pdf_obj_num: None,
    };
    history.execute(Box::new(AddAnnotationCmd::new(redact)), &mut overlay);
    assert_eq!(overlay.pending_redaction_count(), 1);
    let red_path = dir.path().join("redacted.pdf");
    let (report, _) = overlay.commit_redactions(&doc, &red_path, None).unwrap();
    assert_eq!(report.pages_touched, 1);
    assert_eq!(overlay.pending_redaction_count(), 0);
}
