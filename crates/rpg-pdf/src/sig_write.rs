//! Two-pass incremental `/ByteRange` + visible seal `/AP /N` signature writer
//! split from [`crate::sig_io`], supporting both brand-new approval/certification
//! signature fields and in-place signing of pre-existing unsigned `/FT /Sig` placeholders.

use crate::document::PdfDocument;
use crate::error::PdfError;
use crate::incremental::{
    IncrementalWriter, PdfObj, PreparedSignatureTail, clone_hayro_dict_entries,
    maybe_ref_to_pdf_obj,
};
use crate::pdf_util::{
    add_helvetica_font, decode_pdf_text_string, encode_utf16be, hayro_rect_to_pdf, pdf_rect_obj,
    set_dict_key,
};
use crate::sig_io::SignatureEmitSpec;
use crate::sig_stamp::emit_signature_stamp_ap;
use hayro_syntax::object::{
    Array, Dict, MaybeRef, Name, Object, ObjectIdentifier, Rect as HayroRect, String as PdfString,
};
use rpg_model::PdfRect;
use std::collections::HashSet;

/// Build an incremental PDF signature revision with fixed-width `/ByteRange` and `/Contents` placeholders.
///
/// When `spec.existing_widget_obj` references an existing unsigned `/FT /Sig` widget, updates that
/// widget in-place with `/V`, `/F 132`, and `/AP /N` (ISO 32000-1 §12.7.3.2 compliant, zero duplicate `/T`).
/// Otherwise creates a new uniquely named `/FT /Sig` widget and appends it to `/Annots` and `/AcroForm /Fields`.
pub fn build_signature_incremental_tail(
    doc: &PdfDocument,
    spec: &SignatureEmitSpec,
) -> Result<PreparedSignatureTail, PdfError> {
    let target_page = spec.appearance.page;
    let metrics = doc.page_metrics(target_page)?;
    let raw_page =
        doc.syntax()
            .pages()
            .get(target_page.as_usize())
            .ok_or(PdfError::PageOutOfRange {
                page: target_page,
                total: doc.page_count(),
            })?;
    let page_obj_id = raw_page.raw().obj_id().ok_or_else(|| {
        PdfError::Invalid(format!(
            "page {} dictionary is not an indirect object",
            target_page.to_number()
        ))
    })?;

    let mut writer = IncrementalWriter::for_document(doc)?;
    let sig_obj_id = writer.reserve_object_id();
    let sig_entries = build_sig_value_entries(spec);
    writer.update_object(sig_obj_id, 0, PdfObj::Dict(sig_entries));

    let existing_target = spec
        .existing_widget_obj
        .filter(|&obj| is_unsigned_sig_widget(doc, obj));

    let newly_added_widget = if let Some(existing_obj) = existing_target {
        sign_existing_widget_in_place(doc, &mut writer, existing_obj, sig_obj_id, spec, &metrics)?;
        None
    } else {
        let existing_names = collect_all_sig_field_names(doc);
        let widget_obj_id = emit_new_sig_widget(
            &mut writer,
            sig_obj_id,
            page_obj_id,
            spec,
            &metrics,
            &existing_names,
        );
        let xref = doc.syntax().xref();
        let mut page_entries = clone_hayro_dict_entries(raw_page.raw());
        let mut annots_vec = resolve_array_entries(xref, &page_entries, b"Annots");
        annots_vec.push(PdfObj::Ref(widget_obj_id, 0));
        set_dict_key(&mut page_entries, b"Annots", PdfObj::Array(annots_vec));
        writer.update_object(
            page_obj_id.obj_number,
            page_obj_id.gen_number as u16,
            PdfObj::Dict(page_entries),
        );
        Some(widget_obj_id)
    };

    patch_catalog_for_signature(doc, &mut writer, sig_obj_id, newly_added_widget, spec)?;
    writer.finish_for_signature()
}

fn build_sig_value_entries(spec: &SignatureEmitSpec) -> Vec<(Vec<u8>, PdfObj)> {
    let placeholder_cap = spec.placeholder_bytes.max(4096);
    let mut sig_entries = vec![
        (b"Type".to_vec(), PdfObj::name("Sig")),
        (b"Filter".to_vec(), PdfObj::name("Adobe.PPKLite")),
        (
            b"SubFilter".to_vec(),
            PdfObj::name(spec.sub_filter.as_pdf_name()),
        ),
        (b"ByteRange".to_vec(), PdfObj::ByteRangePlaceholder),
        (
            b"Contents".to_vec(),
            PdfObj::SigContentsPlaceholder(placeholder_cap),
        ),
        (
            b"M".to_vec(),
            PdfObj::String(spec.pdf_date.as_bytes().to_vec()),
        ),
    ];
    if !spec.signer_name.is_empty() {
        sig_entries.push((
            b"Name".to_vec(),
            PdfObj::String(encode_utf16be(&spec.signer_name)),
        ));
    }
    if let Some(reason) = &spec.appearance.reason
        && !reason.is_empty()
    {
        sig_entries.push((b"Reason".to_vec(), PdfObj::String(encode_utf16be(reason))));
    }
    if let Some(loc) = &spec.appearance.location
        && !loc.is_empty()
    {
        sig_entries.push((b"Location".to_vec(), PdfObj::String(encode_utf16be(loc))));
    }
    if let Some(contact) = &spec.appearance.contact_info
        && !contact.is_empty()
    {
        sig_entries.push((
            b"ContactInfo".to_vec(),
            PdfObj::String(encode_utf16be(contact)),
        ));
    }
    if let Some(mdp) = spec.doc_mdp {
        let sig_ref = PdfObj::dict(vec![
            ("Type", PdfObj::name("SigRef")),
            ("TransformMethod", PdfObj::name("DocMDP")),
            (
                "TransformParams",
                PdfObj::dict(vec![
                    ("Type", PdfObj::name("TransformParams")),
                    ("P", PdfObj::Int(i64::from(mdp as u8))),
                    ("V", PdfObj::name("1.2")),
                ]),
            ),
        ]);
        sig_entries.push((b"Reference".to_vec(), PdfObj::Array(vec![sig_ref])));
    }
    sig_entries
}

fn is_unsigned_sig_widget(doc: &PdfDocument, obj_num: u32) -> bool {
    let xref = doc.syntax().xref();
    let Some(dict) = xref.get::<Dict<'_>>(ObjectIdentifier::new(obj_num, 0)) else {
        return false;
    };
    let is_widget = dict
        .get::<Name<'_>>(b"Subtype")
        .is_some_and(|n| n.as_str() == "Widget");
    if !is_widget || dict.contains_key(b"V") {
        return false;
    }
    if dict
        .get::<Name<'_>>(b"FT")
        .is_some_and(|n| n.as_str() == "Sig")
    {
        return true;
    }
    if let Some(parent_ref) = dict.get_ref(b"Parent")
        && let Some(pdict) = xref.get::<Dict<'_>>(parent_ref.into())
    {
        return pdict
            .get::<Name<'_>>(b"FT")
            .is_some_and(|n| n.as_str() == "Sig")
            && !pdict.contains_key(b"V");
    }
    false
}

fn sign_existing_widget_in_place(
    doc: &PdfDocument,
    writer: &mut IncrementalWriter,
    widget_obj_num: u32,
    sig_obj_id: u32,
    spec: &SignatureEmitSpec,
    metrics: &rpg_model::PageMetrics,
) -> Result<(), PdfError> {
    let xref = doc.syntax().xref();
    let widget_dict = xref
        .get::<Dict<'_>>(ObjectIdentifier::new(widget_obj_num, 0))
        .ok_or_else(|| PdfError::Invalid("missing target signature widget".into()))?;
    let mut entries = clone_hayro_dict_entries(&widget_dict);
    let existing_rect = widget_dict
        .get::<HayroRect>(b"Rect")
        .map(hayro_rect_to_pdf)
        .filter(|r| (r.x1 - r.x0).abs() >= 1.0 && (r.y1 - r.y0).abs() >= 1.0)
        .unwrap_or_else(|| metrics.transform().page_rect_to_pdf(spec.appearance.rect));

    if let Some(parent_ref) = widget_dict.get_ref(b"Parent")
        && let Some(pdict) = xref.get::<Dict<'_>>(parent_ref.into())
    {
        let mut pentries = clone_hayro_dict_entries(&pdict);
        set_dict_key(&mut pentries, b"V", PdfObj::Ref(sig_obj_id, 0));
        writer.update_object(
            parent_ref.obj_number,
            parent_ref.gen_number as u16,
            PdfObj::Dict(pentries),
        );
    } else {
        set_dict_key(&mut entries, b"V", PdfObj::Ref(sig_obj_id, 0));
    }

    set_dict_key(&mut entries, b"F", PdfObj::Int(132));
    if spec.appearance.visible {
        let helv_id = add_helvetica_font(writer);
        let ap_id = emit_signature_stamp_ap(writer, existing_rect, spec, helv_id);
        set_dict_key(
            &mut entries,
            b"AP",
            PdfObj::dict(vec![("N", PdfObj::Ref(ap_id, 0))]),
        );
    }
    writer.update_object(widget_obj_num, 0, PdfObj::Dict(entries));
    Ok(())
}

fn emit_new_sig_widget(
    writer: &mut IncrementalWriter,
    sig_obj_id: u32,
    page_obj_id: ObjectIdentifier,
    spec: &SignatureEmitSpec,
    metrics: &rpg_model::PageMetrics,
    existing_names: &HashSet<String>,
) -> u32 {
    let widget_obj_id = writer.reserve_object_id();
    let pdf_rect = if spec.appearance.visible {
        metrics.transform().page_rect_to_pdf(spec.appearance.rect)
    } else {
        PdfRect::new(0.0, 0.0, 0.0, 0.0)
    };
    let mut field_name = if spec.field_name.trim().is_empty() {
        format!("Signature_{sig_obj_id}")
    } else {
        spec.field_name.trim().to_owned()
    };
    if existing_names.contains(&field_name) {
        field_name = format!("{field_name}_{sig_obj_id}");
    }

    let mut widget_entries = vec![
        (b"Type".to_vec(), PdfObj::name("Annot")),
        (b"Subtype".to_vec(), PdfObj::name("Widget")),
        (b"FT".to_vec(), PdfObj::name("Sig")),
        (b"T".to_vec(), PdfObj::String(encode_utf16be(&field_name))),
        (b"V".to_vec(), PdfObj::Ref(sig_obj_id, 0)),
        (b"Rect".to_vec(), pdf_rect_obj(pdf_rect)),
        (b"F".to_vec(), PdfObj::Int(132)),
        (
            b"P".to_vec(),
            PdfObj::Ref(page_obj_id.obj_number, page_obj_id.gen_number as u16),
        ),
    ];
    if spec.appearance.visible {
        let helv_id = add_helvetica_font(writer);
        let ap_id = emit_signature_stamp_ap(writer, pdf_rect, spec, helv_id);
        widget_entries.push((
            b"AP".to_vec(),
            PdfObj::dict(vec![("N", PdfObj::Ref(ap_id, 0))]),
        ));
    }
    writer.update_object(widget_obj_id, 0, PdfObj::Dict(widget_entries));
    widget_obj_id
}

fn patch_catalog_for_signature(
    doc: &PdfDocument,
    writer: &mut IncrementalWriter,
    sig_obj_id: u32,
    new_widget_obj_id: Option<u32>,
    spec: &SignatureEmitSpec,
) -> Result<(), PdfError> {
    let xref = doc.syntax().xref();
    let root_id = xref.root_id();
    let catalog = xref
        .get::<Dict<'_>>(root_id)
        .ok_or_else(|| PdfError::Invalid("missing PDF Catalog".into()))?;
    let mut cat_entries = clone_hayro_dict_entries(&catalog);
    let mut af_entries = catalog
        .get::<Dict<'_>>(b"AcroForm")
        .map(|d| clone_hayro_dict_entries(&d))
        .unwrap_or_default();
    if let Some(widget_id) = new_widget_obj_id {
        let mut fields_vec = resolve_array_entries(xref, &af_entries, b"Fields");
        fields_vec.push(PdfObj::Ref(widget_id, 0));
        set_dict_key(&mut af_entries, b"Fields", PdfObj::Array(fields_vec));
    }
    set_dict_key(&mut af_entries, b"SigFlags", PdfObj::Int(3));

    if let Some(af_ref) = catalog.get_ref(b"AcroForm") {
        writer.update_object(
            af_ref.obj_number,
            af_ref.gen_number as u16,
            PdfObj::Dict(af_entries),
        );
    } else {
        let new_af = writer.add_object(PdfObj::Dict(af_entries));
        set_dict_key(&mut cat_entries, b"AcroForm", PdfObj::Ref(new_af, 0));
    }

    if spec.doc_mdp.is_some() {
        let mut perms_entries = catalog
            .get::<Dict<'_>>(b"Perms")
            .map(|d| clone_hayro_dict_entries(&d))
            .unwrap_or_default();
        set_dict_key(&mut perms_entries, b"DocMDP", PdfObj::Ref(sig_obj_id, 0));
        set_dict_key(&mut cat_entries, b"Perms", PdfObj::Dict(perms_entries));
    }

    writer.update_object(
        root_id.obj_number,
        root_id.gen_number as u16,
        PdfObj::Dict(cat_entries),
    );
    Ok(())
}

/// Collect ALL `/FT /Sig` field names (both signed and unsigned) to prevent `/T` collisions.
fn collect_all_sig_field_names(doc: &PdfDocument) -> HashSet<String> {
    let mut names = HashSet::new();
    let xref = doc.syntax().xref();
    let Some(catalog) = xref.get::<Dict<'_>>(xref.root_id()) else {
        return names;
    };
    let Some(acro) = catalog.get::<Dict<'_>>(b"AcroForm") else {
        return names;
    };
    let Some(fields) = acro.get::<Array<'_>>(b"Fields") else {
        return names;
    };
    let mut visited = HashSet::new();
    for item in fields.raw_iter() {
        collect_sig_names_rec(xref, item, "", false, 0, &mut visited, &mut names);
    }
    names
}

fn collect_sig_names_rec(
    xref: &hayro_syntax::xref::XRef,
    item: MaybeRef<Object<'_>>,
    prefix: &str,
    inherited_sig: bool,
    depth: usize,
    visited: &mut HashSet<u32>,
    out: &mut HashSet<String>,
) {
    if depth >= 16 {
        return;
    }
    let dict = match item {
        MaybeRef::Ref(r) => {
            if !visited.insert(r.obj_number) {
                return;
            }
            let Some(d) = xref.get::<Dict<'_>>(r.into()) else {
                return;
            };
            d
        }
        MaybeRef::NotRef(Object::Dict(d)) => d,
        MaybeRef::NotRef(_) => return,
    };
    let part = dict
        .get::<PdfString<'_>>(b"T")
        .map(|s| decode_pdf_text_string(s.as_bytes()))
        .unwrap_or_default();
    let full = match (prefix.is_empty(), part.is_empty()) {
        (true, true) => String::new(),
        (true, false) => part,
        (false, true) => prefix.to_owned(),
        (false, false) => format!("{prefix}.{part}"),
    };
    let is_sig = dict
        .get::<Name<'_>>(b"FT")
        .map_or(inherited_sig, |n| n.as_str() == "Sig");
    if is_sig && !full.is_empty() {
        out.insert(full.clone());
    }
    if let Some(kids) = dict.get::<Array<'_>>(b"Kids") {
        for kid in kids.raw_iter() {
            collect_sig_names_rec(xref, kid, &full, is_sig, depth + 1, visited, out);
        }
    }
}

fn resolve_array_entries(
    xref: &hayro_syntax::xref::XRef,
    dict_entries: &[(Vec<u8>, PdfObj)],
    key: &[u8],
) -> Vec<PdfObj> {
    match dict_entries.iter().find(|(k, _)| k == key) {
        Some((_, PdfObj::Array(items))) => items.clone(),
        Some((_, PdfObj::Ref(num, gen_num))) => xref
            .get::<Array<'_>>(ObjectIdentifier::new(*num, i32::from(*gen_num)))
            .map(|arr| {
                arr.raw_iter()
                    .map(|it| maybe_ref_to_pdf_obj(it, 1))
                    .collect()
            })
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}
