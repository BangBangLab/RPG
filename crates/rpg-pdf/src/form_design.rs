//! O(1) incremental AcroForm designer writer: creates new interactive form fields
//! (Text, Checkbox, Radio group, Dropdown Choice, Signature Placeholder), merges
//! into existing radio parent fields & `/AcroForm /DR /Font`, and cleanly deletes
//! fields up multi-level `/Parent` chains while keeping `parent_patches` coherent.

use crate::document::PdfDocument;
use crate::error::PdfError;
use crate::form_ap::{
    FLAG_COMBO, FLAG_EDITABLE_CHOICE, FLAG_MULTILINE, FLAG_RADIO, FLAG_READ_ONLY, FLAG_REQUIRED,
    emit_checkbox_ap, emit_radio_ap, emit_signature_placeholder_ap, emit_text_widget_ap,
};
use crate::form_design_catalog::{
    delete_widgets_up_parent_chain, extract_kids_from_entries, patch_catalog_acroform,
};
use crate::incremental::{IncrementalWriter, PdfObj, clone_hayro_dict_entries};
use crate::pdf_util::{encode_utf16be, patch_page_annots, pdf_rect_obj, set_dict_key};
use hayro_syntax::object::{Dict, ObjectIdentifier};
use rpg_model::{FormFieldKind, FormWidget, PageIndex, Rotation};
use std::collections::{BTreeMap, BTreeSet};

/// Emit newly designed form widgets and remove deleted widgets via O(1) incremental update.
pub(crate) fn emit_form_design_incremental(
    doc: &PdfDocument,
    writer: &mut IncrementalWriter,
    new_widgets: &[FormWidget],
    deleted_widgets: &BTreeSet<(PageIndex, u32)>,
    helv_font_id: u32,
    page_patches: &mut BTreeMap<PageIndex, Vec<(Vec<u8>, PdfObj)>>,
    parent_patches: &mut BTreeMap<u32, Vec<(Vec<u8>, PdfObj)>>,
) -> Result<(), PdfError> {
    if new_widgets.is_empty() && deleted_widgets.is_empty() {
        return Ok(());
    }

    let mut page_added_refs: BTreeMap<PageIndex, Vec<PdfObj>> = BTreeMap::new();
    let mut new_root_fields: Vec<PdfObj> = Vec::new();
    let mut radio_groups: BTreeMap<String, Vec<&FormWidget>> = BTreeMap::new();

    // Index existing radio parent field object numbers by field_id so newly added radio
    // options join the existing parent instead of creating duplicate conflicting root fields.
    let mut existing_radio_parents: BTreeMap<String, u32> = BTreeMap::new();
    for existing in doc.form_widgets() {
        if matches!(existing.kind, FormFieldKind::Radio { .. })
            && let Some(pid) = existing.parent_obj_num
        {
            existing_radio_parents
                .entry(existing.field_id.0.clone())
                .or_insert(pid);
        }
    }

    // 1. Emit standalone new fields; group new Radio widgets by `field_id`.
    for widget in new_widgets {
        if matches!(widget.kind, FormFieldKind::Radio { .. }) {
            radio_groups
                .entry(widget.field_id.0.clone())
                .or_default()
                .push(widget);
            continue;
        }
        let widget_id = emit_standalone_widget(doc, writer, widget, helv_font_id)?;
        page_added_refs
            .entry(widget.page)
            .or_default()
            .push(PdfObj::Ref(widget_id, 0));
        new_root_fields.push(PdfObj::Ref(widget_id, 0));
    }

    for (group_name, members) in radio_groups {
        let Some(first) = members.first() else {
            continue;
        };
        if let Some(&existing_pid) = existing_radio_parents.get(&group_name)
            && let Some(pdict) = doc
                .syntax()
                .xref()
                .get::<Dict<'_>>(ObjectIdentifier::new(existing_pid, 0))
        {
            let mut extra_kids = Vec::with_capacity(members.len());
            for w in &members {
                let kid_id = emit_radio_kid_widget(doc, writer, w, existing_pid)?;
                extra_kids.push(PdfObj::Ref(kid_id, 0));
                page_added_refs
                    .entry(w.page)
                    .or_default()
                    .push(PdfObj::Ref(kid_id, 0));
            }
            let pe = parent_patches
                .entry(existing_pid)
                .or_insert_with(|| clone_hayro_dict_entries(&pdict));
            let mut kids = extract_kids_from_entries(pe, Some(&pdict));
            kids.extend(extra_kids);
            set_dict_key(pe, b"Kids", PdfObj::Array(kids));
            continue;
        }

        let parent_id = writer.reserve_object_id();
        let mut kid_refs = Vec::with_capacity(members.len());
        let mut selected_val: Option<String> = None;

        for w in &members {
            if let FormFieldKind::Radio {
                selected: Some(s), ..
            } = &w.kind
            {
                selected_val = Some(s.clone());
            }
            let kid_id = emit_radio_kid_widget(doc, writer, w, parent_id)?;
            kid_refs.push(PdfObj::Ref(kid_id, 0));
            page_added_refs
                .entry(w.page)
                .or_default()
                .push(PdfObj::Ref(kid_id, 0));
        }

        let mut ff = FLAG_RADIO;
        if first.read_only {
            ff |= FLAG_READ_ONLY;
        }
        if first.required {
            ff |= FLAG_REQUIRED;
        }
        let mut parent_entries = vec![
            (b"FT".to_vec(), PdfObj::name("Btn")),
            (b"T".to_vec(), PdfObj::String(encode_utf16be(&group_name))),
            (b"TU".to_vec(), PdfObj::String(encode_utf16be(&first.label))),
            (b"Ff".to_vec(), PdfObj::Int(i64::from(ff))),
            (b"Kids".to_vec(), PdfObj::Array(kid_refs)),
        ];
        if let Some(sel) = selected_val {
            parent_entries.push((b"V".to_vec(), PdfObj::name(&sel)));
        }
        writer.update_object(parent_id, 0, PdfObj::Dict(parent_entries));
        new_root_fields.push(PdfObj::Ref(parent_id, 0));
    }

    // 2. Delete widgets and walk multi-level `/Parent` -> `/Kids` chains upward cleanly.
    let (deleted_by_page, deleted_root_fields) =
        delete_widgets_up_parent_chain(doc, deleted_widgets, parent_patches);

    // 3. Patch page `/Annots` arrays composably.
    let mut touched_pages: BTreeSet<PageIndex> = page_added_refs.keys().copied().collect();
    touched_pages.extend(deleted_by_page.keys().copied());
    for page in touched_pages {
        let Some(raw_page) = doc.syntax().pages().get(page.as_usize()) else {
            return Err(PdfError::PageOutOfRange {
                page,
                total: doc.page_count(),
            });
        };
        let empty_del = BTreeSet::new();
        let del_set = deleted_by_page.get(&page).unwrap_or(&empty_del);
        let add_refs = page_added_refs.get(&page).map(Vec::as_slice).unwrap_or(&[]);
        patch_page_annots(raw_page.raw(), page, page_patches, del_set, add_refs);
    }

    // 4. Patch or initialize Catalog `/AcroForm` (merging `/Helv` into existing `/DR /Font`!).
    patch_catalog_acroform(
        doc,
        writer,
        &new_root_fields,
        &deleted_root_fields,
        helv_font_id,
    )?;

    Ok(())
}

fn emit_standalone_widget(
    doc: &PdfDocument,
    writer: &mut IncrementalWriter,
    widget: &FormWidget,
    helv_font_id: u32,
) -> Result<u32, PdfError> {
    let metrics = doc.page_metrics(widget.page)?;
    let pdf_rect = metrics.transform().page_rect_to_pdf(widget.rect);
    let w = widget.rect.width().max(8.0);
    let h = widget.rect.height().max(8.0);
    let rot = metrics.rotation;
    let page_ref = doc
        .syntax()
        .pages()
        .get(widget.page.as_usize())
        .and_then(|p| p.raw().obj_id())
        .map(|id| PdfObj::Ref(id.obj_number, id.gen_number as u16));

    let mut base_ff = 0u32;
    if widget.read_only {
        base_ff |= FLAG_READ_ONLY;
    }
    if widget.required {
        base_ff |= FLAG_REQUIRED;
    }

    let mut entries = vec![
        (b"Type".to_vec(), PdfObj::name("Annot")),
        (b"Subtype".to_vec(), PdfObj::name("Widget")),
        (b"Rect".to_vec(), pdf_rect_obj(pdf_rect)),
        (b"F".to_vec(), PdfObj::Int(4)),
        (
            b"T".to_vec(),
            PdfObj::String(encode_utf16be(&widget.field_id.0)),
        ),
        (
            b"TU".to_vec(),
            PdfObj::String(encode_utf16be(&widget.label)),
        ),
    ];
    if rot != Rotation::Deg0 {
        entries.push((
            b"MK".to_vec(),
            PdfObj::dict(vec![("R", PdfObj::Int(i64::from(rot.degrees())))]),
        ));
    }
    if let Some(p_ref) = page_ref {
        entries.push((b"P".to_vec(), p_ref));
    }

    match &widget.kind {
        FormFieldKind::Text {
            value,
            multiline,
            max_len,
        } => {
            if *multiline {
                base_ff |= FLAG_MULTILINE;
            }
            entries.push((b"FT".to_vec(), PdfObj::name("Tx")));
            entries.push((b"Ff".to_vec(), PdfObj::Int(i64::from(base_ff))));
            entries.push((b"DA".to_vec(), PdfObj::String(b"/Helv 11 Tf 0 g".to_vec())));
            if !value.is_empty() {
                entries.push((b"V".to_vec(), PdfObj::String(encode_utf16be(value))));
            }
            if let Some(limit) = max_len {
                entries.push((b"MaxLen".to_vec(), PdfObj::Int(*limit as i64)));
            }
            let ap_id = emit_text_widget_ap(writer, value, *multiline, w, h, rot, helv_font_id);
            entries.push((
                b"AP".to_vec(),
                PdfObj::dict(vec![("N", PdfObj::Ref(ap_id, 0))]),
            ));
        }
        FormFieldKind::Checkbox { checked, on_state } => {
            let state = if *checked { on_state.as_str() } else { "Off" };
            entries.push((b"FT".to_vec(), PdfObj::name("Btn")));
            entries.push((b"Ff".to_vec(), PdfObj::Int(i64::from(base_ff))));
            entries.push((b"V".to_vec(), PdfObj::name(state)));
            entries.push((b"AS".to_vec(), PdfObj::name(state)));
            let off_ap = emit_checkbox_ap(writer, false, w, h, rot);
            let on_ap = emit_checkbox_ap(writer, true, w, h, rot);
            entries.push((
                b"AP".to_vec(),
                PdfObj::dict(vec![(
                    "N",
                    PdfObj::dict(vec![
                        ("Off", PdfObj::Ref(off_ap, 0)),
                        (on_state.as_str(), PdfObj::Ref(on_ap, 0)),
                    ]),
                )]),
            ));
        }
        FormFieldKind::Choice {
            selected,
            options,
            editable,
        } => {
            base_ff |= FLAG_COMBO;
            if *editable {
                base_ff |= FLAG_EDITABLE_CHOICE;
            }
            entries.push((b"FT".to_vec(), PdfObj::name("Ch")));
            entries.push((b"Ff".to_vec(), PdfObj::Int(i64::from(base_ff))));
            entries.push((b"DA".to_vec(), PdfObj::String(b"/Helv 11 Tf 0 g".to_vec())));
            let opt_objs: Vec<PdfObj> = options
                .iter()
                .map(|o| PdfObj::String(encode_utf16be(o)))
                .collect();
            entries.push((b"Opt".to_vec(), PdfObj::Array(opt_objs)));
            let val = selected.as_deref().unwrap_or("");
            if !val.is_empty() {
                entries.push((b"V".to_vec(), PdfObj::String(encode_utf16be(val))));
            }
            let ap_id = emit_text_widget_ap(writer, val, false, w, h, rot, helv_font_id);
            entries.push((
                b"AP".to_vec(),
                PdfObj::dict(vec![("N", PdfObj::Ref(ap_id, 0))]),
            ));
        }
        FormFieldKind::SignaturePlaceholder { .. } => {
            entries.push((b"FT".to_vec(), PdfObj::name("Sig")));
            entries.push((b"Ff".to_vec(), PdfObj::Int(i64::from(base_ff))));
            let ap_id =
                emit_signature_placeholder_ap(writer, &widget.label, w, h, rot, helv_font_id);
            entries.push((
                b"AP".to_vec(),
                PdfObj::dict(vec![("N", PdfObj::Ref(ap_id, 0))]),
            ));
        }
        FormFieldKind::Radio { .. } => {}
    }

    Ok(writer.add_object(PdfObj::Dict(entries)))
}

fn emit_radio_kid_widget(
    doc: &PdfDocument,
    writer: &mut IncrementalWriter,
    widget: &FormWidget,
    parent_id: u32,
) -> Result<u32, PdfError> {
    let metrics = doc.page_metrics(widget.page)?;
    let pdf_rect = metrics.transform().page_rect_to_pdf(widget.rect);
    let w = widget.rect.width().max(8.0);
    let h = widget.rect.height().max(8.0);
    let rot = metrics.rotation;
    let page_ref = doc
        .syntax()
        .pages()
        .get(widget.page.as_usize())
        .and_then(|p| p.raw().obj_id())
        .map(|id| PdfObj::Ref(id.obj_number, id.gen_number as u16));

    let (option_value, is_on) = match &widget.kind {
        FormFieldKind::Radio {
            option_value,
            selected,
            ..
        } => (
            option_value.as_str(),
            selected.as_deref() == Some(option_value.as_str()),
        ),
        _ => ("Option1", false),
    };
    let as_name = if is_on { option_value } else { "Off" };
    let off_ap = emit_radio_ap(writer, false, w, h, rot);
    let on_ap = emit_radio_ap(writer, true, w, h, rot);

    let mut entries = vec![
        (b"Type".to_vec(), PdfObj::name("Annot")),
        (b"Subtype".to_vec(), PdfObj::name("Widget")),
        (b"Rect".to_vec(), pdf_rect_obj(pdf_rect)),
        (b"F".to_vec(), PdfObj::Int(4)),
        (b"Parent".to_vec(), PdfObj::Ref(parent_id, 0)),
        (b"AS".to_vec(), PdfObj::name(as_name)),
        (
            b"AP".to_vec(),
            PdfObj::dict(vec![(
                "N",
                PdfObj::dict(vec![
                    ("Off", PdfObj::Ref(off_ap, 0)),
                    (option_value, PdfObj::Ref(on_ap, 0)),
                ]),
            )]),
        ),
    ];
    if rot != Rotation::Deg0 {
        entries.push((
            b"MK".to_vec(),
            PdfObj::dict(vec![("R", PdfObj::Int(i64::from(rot.degrees())))]),
        ));
    }
    if let Some(p_ref) = page_ref {
        entries.push((b"P".to_vec(), p_ref));
    }
    Ok(writer.add_object(PdfObj::Dict(entries)))
}
