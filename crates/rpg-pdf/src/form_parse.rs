//! Inherited AcroForm field-tree inspection and flag-merging helpers extracted
//! from [`crate::forms`] to keep form read/write modules focused and concise.

use crate::form_ap::{FLAG_EDITABLE_CHOICE, FLAG_MULTILINE, FLAG_READ_ONLY, FLAG_REQUIRED};
use crate::pdf_util::decode_pdf_text_string;
use hayro_syntax::Pdf;
use hayro_syntax::object::{Array, Dict, Name, Object, String as PdfString};
use rpg_model::{FormFieldKind, FormWidget};

const MAX_PARENT_DEPTH: usize = 16;

pub(crate) fn compute_updated_flags(orig_ff: u32, widget: &FormWidget) -> u32 {
    let mut ff =
        orig_ff & !(FLAG_READ_ONLY | FLAG_REQUIRED | FLAG_MULTILINE | FLAG_EDITABLE_CHOICE);
    if widget.read_only {
        ff |= FLAG_READ_ONLY;
    }
    if widget.required {
        ff |= FLAG_REQUIRED;
    }
    match &widget.kind {
        FormFieldKind::Text {
            multiline: true, ..
        } => ff |= FLAG_MULTILINE,
        FormFieldKind::Choice { editable: true, .. } => ff |= FLAG_EDITABLE_CHOICE,
        _ => {}
    }
    ff
}

pub(crate) fn collect_parent_chain<'a>(pdf: &'a Pdf, leaf: &Dict<'a>) -> Vec<Dict<'a>> {
    let mut chain = vec![leaf.clone()];
    let mut cur = leaf.get_ref(b"Parent");
    for _ in 0..MAX_PARENT_DEPTH {
        let Some(r) = cur else { break };
        let Some(parent) = pdf.xref().get::<Dict<'a>>(r.into()) else {
            break;
        };
        cur = parent.get_ref(b"Parent");
        chain.push(parent);
    }
    chain
}

pub(crate) fn inherited_name(chain: &[Dict<'_>], key: &[u8]) -> Option<String> {
    chain
        .iter()
        .find_map(|d| d.get::<Name<'_>>(key).map(|n| n.as_str().to_owned()))
}

pub(crate) fn inherited_string(chain: &[Dict<'_>], key: &[u8]) -> Option<String> {
    chain.iter().find_map(|d| {
        d.get::<PdfString<'_>>(key)
            .map(|s| decode_pdf_text_string(s.as_bytes()))
            .or_else(|| d.get::<Name<'_>>(key).map(|n| n.as_str().to_owned()))
    })
}

pub(crate) fn inherited_u32(chain: &[Dict<'_>], key: &[u8]) -> Option<u32> {
    chain.iter().find_map(|d| d.get::<u32>(key))
}

pub(crate) fn build_qualified_name(chain: &[Dict<'_>], obj_num: u32) -> String {
    let parts: Vec<String> = chain
        .iter()
        .rev()
        .filter_map(|d| {
            d.get::<PdfString<'_>>(b"T")
                .map(|s| decode_pdf_text_string(s.as_bytes()))
        })
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        format!("field_{obj_num}")
    } else {
        parts.join(".")
    }
}

pub(crate) fn detect_on_state(widget: &Dict<'_>) -> Option<String> {
    let ap = widget.get::<Dict<'_>>(b"AP")?;
    let n = ap.get::<Dict<'_>>(b"N")?;
    for key in n.keys() {
        let name = key.as_str();
        if !name.eq_ignore_ascii_case("Off") {
            return Some(name.to_owned());
        }
    }
    None
}

pub(crate) fn parse_choice_options(chain: &[Dict<'_>]) -> Vec<String> {
    let Some(arr) = chain.iter().find_map(|d| d.get::<Array<'_>>(b"Opt")) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in arr.iter::<Object<'_>>() {
        match item {
            Object::String(s) => out.push(decode_pdf_text_string(s.as_bytes())),
            Object::Array(pair) => {
                let strs: Vec<String> = pair
                    .iter::<PdfString<'_>>()
                    .map(|s| decode_pdf_text_string(s.as_bytes()))
                    .collect();
                if let Some(label) = strs.last() {
                    out.push(label.clone());
                }
            }
            _ => {}
        }
    }
    out
}
