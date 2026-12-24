//! AcroForm parent-chain deletion & Catalog `/AcroForm` incremental patching helpers
//! extracted from [`crate::form_design`] to keep each module focused and concise.

use crate::document::PdfDocument;
use crate::error::PdfError;
use crate::incremental::{
    IncrementalWriter, PdfObj, clone_hayro_dict_entries, hayro_object_to_pdf_obj,
};
use crate::pdf_util::{decode_pdf_text_string, set_dict_key};
use hayro_syntax::object::{Array, Dict, MaybeRef, ObjectIdentifier};
use rpg_model::PageIndex;
use std::collections::{BTreeMap, BTreeSet};

/// Walk deleted widgets upward along multi-level `/Parent` -> `/Kids` chains, updating
/// `parent_patches` and returning `(deleted_by_page, deleted_root_fields)`.
pub(crate) fn delete_widgets_up_parent_chain(
    doc: &PdfDocument,
    deleted_widgets: &BTreeSet<(PageIndex, u32)>,
    parent_patches: &mut BTreeMap<u32, Vec<(Vec<u8>, PdfObj)>>,
) -> (BTreeMap<PageIndex, BTreeSet<u32>>, BTreeSet<u32>) {
    let mut deleted_by_page: BTreeMap<PageIndex, BTreeSet<u32>> = BTreeMap::new();
    let mut deleted_root_fields: BTreeSet<u32> = BTreeSet::new();
    let mut pending_removals: Vec<(u32, Option<String>)> = Vec::new();

    for &(page, obj_num) in deleted_widgets {
        deleted_by_page.entry(page).or_default().insert(obj_num);
        deleted_root_fields.insert(obj_num);
        let removed_as = doc
            .syntax()
            .xref()
            .get::<Dict<'_>>(ObjectIdentifier::new(obj_num, 0))
            .and_then(|d| {
                d.get::<Dict<'_>>(b"AP")
                    .and_then(|ap| ap.get::<Dict<'_>>(b"N"))
                    .and_then(|n| {
                        n.keys()
                            .find(|k| !k.as_str().eq_ignore_ascii_case("Off"))
                            .map(|k| k.as_str().to_owned())
                    })
            });
        pending_removals.push((obj_num, removed_as));
    }

    let mut visited_parents = BTreeSet::new();
    while let Some((child_num, removed_state)) = pending_removals.pop() {
        let Some(cdict) = doc
            .syntax()
            .xref()
            .get::<Dict<'_>>(ObjectIdentifier::new(child_num, 0))
        else {
            continue;
        };
        let Some(parent_ref) = cdict.get_ref(b"Parent") else {
            continue;
        };
        let parent_num = parent_ref.obj_number;
        let Some(pdict) = doc
            .syntax()
            .xref()
            .get::<Dict<'_>>(ObjectIdentifier::new(parent_num, 0))
        else {
            continue;
        };
        let pe = parent_patches
            .entry(parent_num)
            .or_insert_with(|| clone_hayro_dict_entries(&pdict));
        let mut kids = extract_kids_from_entries(pe, Some(&pdict));
        kids.retain(|k| !matches!(k, PdfObj::Ref(n, _) if *n == child_num));

        // Reset parent `/V` to `/Off` if it matched the deleted radio option state.
        if let Some(ref state) = removed_state {
            let cur_v_matches =
                pe.iter()
                    .find(|(k, _)| k.as_slice() == b"V")
                    .is_some_and(|(_, v)| match v {
                        PdfObj::Name(n) => n.as_slice() == state.as_bytes(),
                        PdfObj::String(s) => decode_pdf_text_string(s) == *state,
                        _ => false,
                    });
            if cur_v_matches {
                set_dict_key(pe, b"V", PdfObj::name("Off"));
            }
        }

        if kids.is_empty() {
            deleted_root_fields.insert(parent_num);
            parent_patches.remove(&parent_num);
            if visited_parents.insert(parent_num) {
                pending_removals.push((parent_num, None));
            }
        } else {
            set_dict_key(pe, b"Kids", PdfObj::Array(kids));
        }
    }

    (deleted_by_page, deleted_root_fields)
}

/// Extract current `/Kids` array from patched dictionary entries or fall back to original `hayro` dict.
pub(crate) fn extract_kids_from_entries(
    entries: &[(Vec<u8>, PdfObj)],
    orig: Option<&Dict<'_>>,
) -> Vec<PdfObj> {
    if let Some((_, PdfObj::Array(existing))) =
        entries.iter().find(|(k, _)| k.as_slice() == b"Kids")
    {
        return existing.clone();
    }
    let mut out = Vec::new();
    if let Some(d) = orig
        && let Some(arr) = d.get::<Array<'_>>(b"Kids")
    {
        for item in arr.raw_iter() {
            match item {
                MaybeRef::Ref(r) => out.push(PdfObj::Ref(r.obj_number, r.gen_number as u16)),
                MaybeRef::NotRef(obj) => out.push(hayro_object_to_pdf_obj(obj, 0)),
            }
        }
    }
    out
}

/// Patch or create Catalog `/AcroForm` incrementally, preserving existing `/DR /Font` entries.
pub(crate) fn patch_catalog_acroform(
    doc: &PdfDocument,
    writer: &mut IncrementalWriter,
    add_fields: &[PdfObj],
    delete_fields: &BTreeSet<u32>,
    updated_ap_objs: &BTreeSet<u32>,
    helv_font_id: u32,
) -> Result<(), PdfError> {
    let xref = doc.syntax().xref();
    let root_id = xref.root_id();
    let Some(catalog) = xref.get::<Dict<'_>>(root_id) else {
        return Err(PdfError::Invalid("missing PDF Catalog dictionary".into()));
    };

    let existing_acro_ref = catalog.get_ref(b"AcroForm");
    let existing_acro_dict = catalog.get::<Dict<'_>>(b"AcroForm");

    let mut field_refs: Vec<PdfObj> = Vec::new();
    if let Some(acro) = &existing_acro_dict
        && let Some(fields) = acro.get::<Array<'_>>(b"Fields")
    {
        for item in fields.raw_iter() {
            match item {
                MaybeRef::Ref(r) if !delete_fields.contains(&r.obj_number) => {
                    field_refs.push(PdfObj::Ref(r.obj_number, r.gen_number as u16));
                }
                MaybeRef::NotRef(obj) => field_refs.push(hayro_object_to_pdf_obj(obj, 0)),
                _ => {}
            }
        }
    }
    field_refs.extend(add_fields.iter().cloned());

    let mut acro_entries = existing_acro_dict
        .as_ref()
        .map(clone_hayro_dict_entries)
        .unwrap_or_default();
    set_dict_key(&mut acro_entries, b"Fields", PdfObj::Array(field_refs));
    if !acro_entries.iter().any(|(k, _)| k.as_slice() == b"DA") {
        set_dict_key(
            &mut acro_entries,
            b"DA",
            PdfObj::String(b"/Helv 11 Tf 0 g".to_vec()),
        );
    }
    if acro_entries
        .iter()
        .any(|(k, _)| k.as_slice() == b"NeedAppearances")
        && all_remaining_widgets_have_ap(doc, delete_fields, updated_ap_objs)
    {
        acro_entries.retain(|(k, _)| k.as_slice() != b"NeedAppearances");
    }

    // Ensure `/DR /Font /Helv` exists even when an existing `/DR` lacked `/Helv`.
    let mut dr_entries = existing_acro_dict
        .as_ref()
        .and_then(|a| a.get::<Dict<'_>>(b"DR"))
        .map(|d| clone_hayro_dict_entries(&d))
        .unwrap_or_default();
    let mut dr_fonts = existing_acro_dict
        .as_ref()
        .and_then(|a| a.get::<Dict<'_>>(b"DR"))
        .and_then(|d| d.get::<Dict<'_>>(b"Font"))
        .map(|f| clone_hayro_dict_entries(&f))
        .unwrap_or_default();
    if !dr_fonts.iter().any(|(k, _)| k.as_slice() == b"Helv") && helv_font_id != 0 {
        set_dict_key(&mut dr_fonts, b"Helv", PdfObj::Ref(helv_font_id, 0));
    }
    set_dict_key(&mut dr_entries, b"Font", PdfObj::Dict(dr_fonts));
    set_dict_key(&mut acro_entries, b"DR", PdfObj::Dict(dr_entries));

    if let Some(acro_ref) = existing_acro_ref {
        writer.update_object(
            acro_ref.obj_number,
            acro_ref.gen_number as u16,
            PdfObj::Dict(acro_entries),
        );
    } else {
        let acro_id = writer.add_object(PdfObj::Dict(acro_entries));
        let mut cat_entries = clone_hayro_dict_entries(&catalog);
        set_dict_key(&mut cat_entries, b"AcroForm", PdfObj::Ref(acro_id, 0));
        writer.update_object(
            root_id.obj_number,
            root_id.gen_number as u16,
            PdfObj::Dict(cat_entries),
        );
    }

    Ok(())
}

/// Remove `/AcroForm /NeedAppearances true` when all untouched widgets already carry `/AP`,
/// so Adobe Acrobat renders our newly generated CJK Type0 `/AP /N` streams instead of
/// discarding them and regenerating WinAnsi-only appearances.
pub(crate) fn clear_need_appearances_if_all_have_ap(
    doc: &PdfDocument,
    writer: &mut IncrementalWriter,
    updated_widget_objs: &BTreeSet<u32>,
) {
    let xref = doc.syntax().xref();
    let root_id = xref.root_id();
    let Some(catalog) = xref.get::<Dict<'_>>(root_id) else {
        return;
    };
    let Some(acro_dict) = catalog.get::<Dict<'_>>(b"AcroForm") else {
        return;
    };
    if acro_dict.get::<bool>(b"NeedAppearances") != Some(true) {
        return;
    }
    if !all_remaining_widgets_have_ap(doc, &BTreeSet::new(), updated_widget_objs) {
        return;
    }
    let mut acro_entries = clone_hayro_dict_entries(&acro_dict);
    acro_entries.retain(|(k, _)| k.as_slice() != b"NeedAppearances");
    if let Some(acro_ref) = catalog.get_ref(b"AcroForm") {
        writer.update_object(
            acro_ref.obj_number,
            acro_ref.gen_number as u16,
            PdfObj::Dict(acro_entries),
        );
    } else {
        let acro_id = writer.add_object(PdfObj::Dict(acro_entries));
        let mut cat_entries = clone_hayro_dict_entries(&catalog);
        set_dict_key(&mut cat_entries, b"AcroForm", PdfObj::Ref(acro_id, 0));
        writer.update_object(
            root_id.obj_number,
            root_id.gen_number as u16,
            PdfObj::Dict(cat_entries),
        );
    }
}

fn all_remaining_widgets_have_ap(
    doc: &PdfDocument,
    deleted_objs: &BTreeSet<u32>,
    updated_objs: &BTreeSet<u32>,
) -> bool {
    let xref = doc.syntax().xref();
    for raw_page in doc.syntax().pages().iter() {
        let Some(annots) = raw_page.raw().get::<Array<'_>>(b"Annots") else {
            continue;
        };
        for item in annots.raw_iter() {
            let dict = match item {
                MaybeRef::Ref(r) => {
                    if deleted_objs.contains(&r.obj_number) || updated_objs.contains(&r.obj_number)
                    {
                        continue;
                    }
                    let Some(d) = xref.get::<Dict<'_>>(r.into()) else {
                        continue;
                    };
                    d
                }
                MaybeRef::NotRef(hayro_syntax::object::Object::Dict(d)) => d,
                MaybeRef::NotRef(_) => continue,
            };
            let is_widget = dict
                .get::<hayro_syntax::object::Name<'_>>(b"Subtype")
                .is_some_and(|n| n.as_str() == "Widget");
            let has_ap_n = dict
                .get::<Dict<'_>>(b"AP")
                .is_some_and(|ap| ap.contains_key(b"N"));
            if is_widget && !has_ap_n {
                return false;
            }
        }
    }
    true
}
