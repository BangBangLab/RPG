//! Lazy AcroForm widget reader (`hayro-syntax`) and O(1) incremental value +
//! geometry + appearance stream updater supporting Text, Checkbox, Radio,
//! Choice, and Signature fields across all page rotations.

use crate::ap_font::ApFontSet;
use crate::document::PdfDocument;
use crate::error::PdfError;
use crate::form_ap::{
    FLAG_EDITABLE_CHOICE, FLAG_MULTILINE, FLAG_PUSHBUTTON, FLAG_RADIO, FLAG_READ_ONLY,
    FLAG_REQUIRED, emit_checkbox_ap, emit_radio_ap, emit_signature_placeholder_ap,
    emit_text_widget_ap,
};
use crate::form_parse::{
    build_qualified_name, collect_parent_chain, compute_updated_flags, detect_on_state,
    inherited_name, inherited_string, inherited_u32, parse_choice_options,
};
use crate::incremental::{IncrementalWriter, PdfObj, clone_hayro_dict_entries};
use crate::pdf_util::{encode_utf16be, hayro_rect_to_pdf, pdf_rect_obj, set_dict_key};
use hayro_syntax::Pdf;
use hayro_syntax::object::{Array, Dict, MaybeRef, Name, ObjectIdentifier, Rect as HayroRect};
use rpg_model::{FormFieldId, FormFieldKind, FormWidget, PageIndex, PageMetrics, Rotation};
use std::collections::{BTreeMap, HashMap};

/// Extract all interactive AcroForm widgets lazily across document pages.
pub(crate) fn extract_form_widgets(pdf: &Pdf, all_metrics: &[PageMetrics]) -> Vec<FormWidget> {
    let xref = pdf.xref();
    let has_acroform = xref
        .get::<Dict<'_>>(xref.root_id())
        .is_some_and(|catalog| catalog.contains_key(b"AcroForm"));
    if !has_acroform {
        return Vec::new();
    }

    let mut widgets = Vec::new();
    let mut radio_options_by_field: HashMap<String, Vec<String>> = HashMap::new();

    for (page_i, raw_page) in pdf.pages().iter().enumerate() {
        let Some(metrics) = all_metrics.get(page_i) else {
            continue;
        };
        let Some(annots) = raw_page.raw().get::<Array<'_>>(b"Annots") else {
            continue;
        };
        let tf = metrics.transform();

        for item in annots.raw_iter() {
            let MaybeRef::Ref(r) = item else { continue };
            let Some(dict) = xref.get::<Dict<'_>>(r.into()) else {
                continue;
            };
            if let Some(widget) = parse_widget_dict(
                pdf,
                &dict,
                r.obj_number,
                PageIndex(page_i as u32),
                &tf,
                &mut radio_options_by_field,
            ) {
                widgets.push(widget);
            }
        }
    }

    for w in &mut widgets {
        if let FormFieldKind::Radio { options, .. } = &mut w.kind
            && let Some(group_opts) = radio_options_by_field.get(&w.field_id.0)
        {
            *options = group_opts.clone();
        }
    }

    widgets
}

fn parse_widget_dict(
    pdf: &Pdf,
    dict: &Dict<'_>,
    widget_obj_num: u32,
    page: PageIndex,
    tf: &rpg_model::PageTransform,
    radio_options_by_field: &mut HashMap<String, Vec<String>>,
) -> Option<FormWidget> {
    if !dict
        .get::<Name<'_>>(b"Subtype")
        .is_some_and(|n| n.as_str() == "Widget")
    {
        return None;
    }
    let raw_rect = dict.get::<HayroRect>(b"Rect")?;
    let page_rect = tf.pdf_rect_to_page(hayro_rect_to_pdf(raw_rect));

    let chain = collect_parent_chain(pdf, dict);
    let parent_obj_num = dict.get_ref(b"Parent").map(|r| r.obj_number);
    let ft = inherited_name(&chain, b"FT")?;
    let flags = inherited_u32(&chain, b"Ff").unwrap_or(0);
    let read_only = (flags & FLAG_READ_ONLY) != 0;
    let required = (flags & FLAG_REQUIRED) != 0;
    let qualified_name = build_qualified_name(&chain, widget_obj_num);
    let label = inherited_string(&chain, b"TU").unwrap_or_else(|| qualified_name.clone());

    let kind = match ft.as_str() {
        "Tx" => FormFieldKind::Text {
            value: inherited_string(&chain, b"V").unwrap_or_default(),
            multiline: (flags & FLAG_MULTILINE) != 0,
            max_len: inherited_u32(&chain, b"MaxLen").map(|n| n as usize),
        },
        "Btn" => {
            if (flags & FLAG_PUSHBUTTON) != 0 {
                return None;
            }
            let on_state = detect_on_state(dict)
                .or_else(|| {
                    dict.get::<Name<'_>>(b"AS")
                        .map(|n| n.as_str().to_owned())
                        .filter(|s| !s.eq_ignore_ascii_case("Off"))
                })
                .unwrap_or_else(|| "Yes".to_owned());
            if (flags & FLAG_RADIO) != 0 {
                let selected = inherited_name(&chain, b"V")
                    .or_else(|| dict.get::<Name<'_>>(b"AS").map(|n| n.as_str().to_owned()))
                    .filter(|s| !s.eq_ignore_ascii_case("Off"));
                radio_options_by_field
                    .entry(qualified_name.clone())
                    .or_default()
                    .push(on_state.clone());
                FormFieldKind::Radio {
                    option_value: on_state,
                    selected,
                    options: Vec::new(),
                }
            } else {
                let cur = dict
                    .get::<Name<'_>>(b"AS")
                    .map(|n| n.as_str().to_owned())
                    .or_else(|| inherited_name(&chain, b"V"))
                    .unwrap_or_else(|| "Off".to_owned());
                FormFieldKind::Checkbox {
                    checked: !cur.eq_ignore_ascii_case("Off"),
                    on_state,
                }
            }
        }
        "Ch" => FormFieldKind::Choice {
            selected: inherited_string(&chain, b"V").filter(|s| !s.is_empty()),
            options: parse_choice_options(&chain),
            editable: (flags & FLAG_EDITABLE_CHOICE) != 0,
        },
        "Sig" => FormFieldKind::SignaturePlaceholder {
            signed: chain.iter().any(|d| d.contains_key(b"V")),
        },
        _ => return None,
    };

    Some(FormWidget {
        field_id: FormFieldId(qualified_name),
        label,
        page,
        rect: page_rect,
        kind,
        read_only,
        required,
        widget_obj_num,
        parent_obj_num,
        draft_id: None,
    })
}

/// Emit updated AcroForm field values, geometry, flags, and `/AP /N` appearance streams
/// via O(1) incremental update, composing parent-field edits into shared `parent_patches`.
pub(crate) fn emit_form_updates_incremental(
    doc: &PdfDocument,
    writer: &mut IncrementalWriter,
    updates: &[FormWidget],
    fonts: &ApFontSet,
    parent_patches: &mut BTreeMap<u32, Vec<(Vec<u8>, PdfObj)>>,
) -> Result<(), PdfError> {
    if updates.is_empty() {
        return Ok(());
    }

    let can_modify_schema = doc.security_info().can_annotate() && doc.security_info().can_modify();

    for widget in updates {
        if widget.is_new() {
            continue;
        }
        let obj_id = ObjectIdentifier::new(widget.widget_obj_num, 0);
        let Some(orig_dict) = doc.syntax().xref().get::<Dict<'_>>(obj_id) else {
            continue;
        };
        if !can_modify_schema {
            let chain = collect_parent_chain(doc.syntax(), &orig_dict);
            let orig_flags = inherited_u32(&chain, b"Ff").unwrap_or(0);
            if (orig_flags & FLAG_READ_ONLY) != 0 {
                return Err(PdfError::Unsupported(format!(
                    "form field `{}` is read-only under current document permissions",
                    widget.field_id.0
                )));
            }
        }
        let metrics = doc.page_metrics(widget.page)?;
        let effective_rect = if can_modify_schema {
            widget.rect
        } else {
            orig_dict
                .get::<HayroRect>(b"Rect")
                .map_or(widget.rect, |r| {
                    metrics.transform().pdf_rect_to_page(hayro_rect_to_pdf(r))
                })
        };
        let disp_w = effective_rect.width().max(8.0);
        let disp_h = effective_rect.height().max(8.0);
        let rot = metrics.rotation;

        let mut entries = clone_hayro_dict_entries(&orig_dict);
        if can_modify_schema {
            let pdf_rect = metrics.transform().page_rect_to_pdf(widget.rect);
            set_dict_key(&mut entries, b"Rect", pdf_rect_obj(pdf_rect));
        }
        merge_widget_mk_rotation(&orig_dict, &mut entries, rot);

        if can_modify_schema {
            update_widget_schema_metadata(doc, widget, &orig_dict, &mut entries, parent_patches);
        }

        apply_widget_value_and_ap(
            doc,
            writer,
            widget,
            &mut entries,
            parent_patches,
            WidgetApGeom {
                w: disp_w,
                h: disp_h,
                rot,
                fonts,
                can_modify_schema,
            },
        );
        writer.update_object(widget.widget_obj_num, 0, PdfObj::Dict(entries));
    }

    Ok(())
}

fn merge_widget_mk_rotation(
    orig_dict: &Dict<'_>,
    entries: &mut Vec<(Vec<u8>, PdfObj)>,
    rot: Rotation,
) {
    let orig_mk = orig_dict.get::<Dict<'_>>(b"MK");
    let orig_has_nonzero_r = orig_mk
        .as_ref()
        .and_then(|mk| mk.get::<i32>(b"R"))
        .is_some_and(|r| r.rem_euclid(360) != 0);
    if rot == Rotation::Deg0 && !orig_has_nonzero_r {
        return;
    }
    let mut mk_entries = orig_mk
        .as_ref()
        .map(clone_hayro_dict_entries)
        .unwrap_or_default();
    if rot == Rotation::Deg0 {
        mk_entries.retain(|(k, _)| k.as_slice() != b"R");
    } else {
        set_dict_key(&mut mk_entries, b"R", PdfObj::Int(i64::from(rot.degrees())));
    }
    if mk_entries.is_empty() {
        entries.retain(|(k, _)| k.as_slice() != b"MK");
    } else {
        set_dict_key(entries, b"MK", PdfObj::Dict(mk_entries));
    }
}

fn update_widget_schema_metadata(
    doc: &PdfDocument,
    widget: &FormWidget,
    orig_dict: &Dict<'_>,
    entries: &mut Vec<(Vec<u8>, PdfObj)>,
    parent_patches: &mut BTreeMap<u32, Vec<(Vec<u8>, PdfObj)>>,
) {
    let leaf_name = widget
        .field_id
        .0
        .rsplit('.')
        .next()
        .unwrap_or(&widget.field_id.0);
    if let Some(parent_num) = widget.parent_obj_num {
        let pid = ObjectIdentifier::new(parent_num, 0);
        if let Some(pdict) = doc.syntax().xref().get::<Dict<'_>>(pid) {
            let p_entries = parent_patches
                .entry(parent_num)
                .or_insert_with(|| clone_hayro_dict_entries(&pdict));
            set_dict_key(p_entries, b"T", PdfObj::String(encode_utf16be(leaf_name)));
            set_dict_key(
                p_entries,
                b"TU",
                PdfObj::String(encode_utf16be(&widget.label)),
            );
            let orig_ff = pdict.get::<u32>(b"Ff").unwrap_or(0);
            let next_ff = compute_updated_flags(orig_ff, widget);
            set_dict_key(p_entries, b"Ff", PdfObj::Int(i64::from(next_ff)));
        }
    } else {
        set_dict_key(
            entries,
            b"TU",
            PdfObj::String(encode_utf16be(&widget.label)),
        );
        set_dict_key(entries, b"T", PdfObj::String(encode_utf16be(leaf_name)));
        let orig_ff = orig_dict.get::<u32>(b"Ff").unwrap_or(0);
        let next_ff = compute_updated_flags(orig_ff, widget);
        set_dict_key(entries, b"Ff", PdfObj::Int(i64::from(next_ff)));
    }
}

struct WidgetApGeom<'a> {
    w: f32,
    h: f32,
    rot: Rotation,
    fonts: &'a ApFontSet,
    can_modify_schema: bool,
}

fn set_form_field_key(
    doc: &PdfDocument,
    widget: &FormWidget,
    entries: &mut Vec<(Vec<u8>, PdfObj)>,
    parent_patches: &mut BTreeMap<u32, Vec<(Vec<u8>, PdfObj)>>,
    key: &[u8],
    val: Option<PdfObj>,
) {
    if let Some(parent_num) = widget.parent_obj_num {
        let pid = ObjectIdentifier::new(parent_num, 0);
        if let Some(pdict) = doc.syntax().xref().get::<Dict<'_>>(pid) {
            let pe = parent_patches
                .entry(parent_num)
                .or_insert_with(|| clone_hayro_dict_entries(&pdict));
            if let Some(v) = val {
                set_dict_key(pe, key, v);
            } else {
                pe.retain(|(k, _)| k.as_slice() != key);
            }
        }
    } else if let Some(v) = val {
        set_dict_key(entries, key, v);
    } else {
        entries.retain(|(k, _)| k.as_slice() != key);
    }
}

fn apply_widget_value_and_ap(
    doc: &PdfDocument,
    writer: &mut IncrementalWriter,
    widget: &FormWidget,
    entries: &mut Vec<(Vec<u8>, PdfObj)>,
    parent_patches: &mut BTreeMap<u32, Vec<(Vec<u8>, PdfObj)>>,
    geom: WidgetApGeom<'_>,
) {
    let mut set_key = |key: &[u8], val: Option<PdfObj>| {
        set_form_field_key(doc, widget, entries, parent_patches, key, val);
    };
    match &widget.kind {
        FormFieldKind::Text {
            value,
            multiline,
            max_len,
        } => {
            set_key(b"V", Some(PdfObj::String(encode_utf16be(value))));
            set_key(b"RV", None);
            if geom.can_modify_schema
                && let Some(limit) = max_len
            {
                set_key(b"MaxLen", Some(PdfObj::Int(*limit as i64)));
            }
            let ap = emit_text_widget_ap(
                writer, value, *multiline, geom.w, geom.h, geom.rot, geom.fonts,
            );
            set_single_ap(entries, ap);
        }
        FormFieldKind::Checkbox { checked, on_state } => {
            let state = if *checked { on_state.as_str() } else { "Off" };
            set_key(b"V", Some(PdfObj::name(state)));
            set_dict_key(entries, b"AS", PdfObj::name(state));
            let off_ap = emit_checkbox_ap(writer, false, geom.w, geom.h, geom.rot);
            let on_ap = emit_checkbox_ap(writer, true, geom.w, geom.h, geom.rot);
            set_toggle_ap(entries, on_state, off_ap, on_ap);
        }
        FormFieldKind::Radio {
            option_value,
            selected,
            ..
        } => {
            let as_name = if selected.as_deref() == Some(option_value.as_str()) {
                option_value.as_str()
            } else {
                "Off"
            };
            set_key(
                b"V",
                Some(PdfObj::name(selected.as_deref().unwrap_or("Off"))),
            );
            set_dict_key(entries, b"AS", PdfObj::name(as_name));
            let off_ap = emit_radio_ap(writer, false, geom.w, geom.h, geom.rot);
            let on_ap = emit_radio_ap(writer, true, geom.w, geom.h, geom.rot);
            set_toggle_ap(entries, option_value, off_ap, on_ap);
        }
        FormFieldKind::Choice {
            selected, options, ..
        } => {
            let val = selected.as_deref().unwrap_or("");
            set_key(b"V", Some(PdfObj::String(encode_utf16be(val))));
            set_key(b"I", None);
            if geom.can_modify_schema {
                let opt_objs = options
                    .iter()
                    .map(|o| PdfObj::String(encode_utf16be(o)))
                    .collect();
                set_key(b"Opt", Some(PdfObj::Array(opt_objs)));
            }
            let ap = emit_text_widget_ap(writer, val, false, geom.w, geom.h, geom.rot, geom.fonts);
            set_single_ap(entries, ap);
        }
        FormFieldKind::SignaturePlaceholder { signed } if !*signed => {
            let ap = emit_signature_placeholder_ap(
                writer,
                &widget.label,
                geom.w,
                geom.h,
                geom.rot,
                geom.fonts,
            );
            set_single_ap(entries, ap);
        }
        FormFieldKind::SignaturePlaceholder { .. } => {}
    }
}

fn set_single_ap(entries: &mut Vec<(Vec<u8>, PdfObj)>, ap_id: u32) {
    set_dict_key(
        entries,
        b"AP",
        PdfObj::dict(vec![("N", PdfObj::Ref(ap_id, 0))]),
    );
}

fn set_toggle_ap(entries: &mut Vec<(Vec<u8>, PdfObj)>, on_state: &str, off_ap: u32, on_ap: u32) {
    set_dict_key(
        entries,
        b"AP",
        PdfObj::dict(vec![(
            "N",
            PdfObj::dict(vec![
                ("Off", PdfObj::Ref(off_ap, 0)),
                (on_state, PdfObj::Ref(on_ap, 0)),
            ]),
        )]),
    );
}
