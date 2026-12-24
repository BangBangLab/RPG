//! Low-level PDF `/FT /Sig` signature field extraction and shared emission spec
//! (incremental writer lives in [`crate::sig_write`]; zero crypto deps).

use crate::document::PdfDocument;
use crate::error::PdfError;
use crate::pdf_util::{decode_pdf_text_string, hayro_rect_to_pdf};
use hayro_syntax::Pdf;
use hayro_syntax::object::{
    Array, Dict, MaybeRef, Name, Object, Rect as HayroRect, String as PdfString,
};
use rpg_model::{DocMdpPermission, PageIndex, PageRect, SignatureAppearance, SignatureSubFilter};
use std::collections::{HashMap, HashSet};

pub use crate::sig_write::build_signature_incremental_tail;

/// Default binary DER capacity reserved in `/Contents <...>` (16 KiB = 32,768 hex chars).
pub const DEFAULT_SIG_PLACEHOLDER_BYTES: usize = 16_384;

/// Raw extracted PDF digital signature dictionary ready for cryptographic verification in `rpg-security`.
#[derive(Debug, Clone)]
pub struct RawPdfSignature {
    /// Qualified AcroForm field name (`/T`).
    pub field_name: String,
    /// Indirect object number and generation of the `/Type /Sig` dictionary (if indirect).
    pub sig_obj_id: Option<(u32, u16)>,
    /// Extracted `/ByteRange [b0, b1, b2, b3]` (or `None` if missing/malformed).
    pub byte_range: Option<[u64; 4]>,
    /// Whether the `/Type /Sig` dictionary contains a `/Contents` entry.
    pub has_contents: bool,
    /// Decoded `/Contents` bytes from the PDF parser when the PDF is unencrypted.
    pub contents_raw: Vec<u8>,
    /// Declared `/SubFilter`.
    pub sub_filter: SignatureSubFilter,
    /// Declared signer `/Name`.
    pub name: Option<String>,
    /// Declared `/Reason`.
    pub reason: Option<String>,
    /// Declared `/Location`.
    pub location: Option<String>,
    /// Declared `/ContactInfo`.
    pub contact_info: Option<String>,
    /// Declared PDF signing time string (`/M`, e.g., `D:20261223...`).
    pub signing_time: Option<String>,
    /// Optional DocMDP certification permission level (`/P 1|2|3`), verified against Catalog `/Perms /DocMDP`.
    pub doc_mdp: Option<DocMdpPermission>,
    /// Optional visible widget placement `(page, rect)` in display page space.
    pub widget: Option<(PageIndex, PageRect)>,
}

/// Parameters for creating a new incremental PDF signature revision before CMS signing.
#[derive(Debug, Clone)]
pub struct SignatureEmitSpec {
    /// Unique AcroForm field name (auto-generated as `Signature_<id>` when empty).
    pub field_name: String,
    /// Signer display name written to `/Name` and visible stamp.
    pub signer_name: String,
    /// Target `/SubFilter` (`adbe.pkcs7.detached` or `ETSI.CAdES.detached`).
    pub sub_filter: SignatureSubFilter,
    /// PDF date string written to `/M` (e.g., `D:20261223120000Z`).
    pub pdf_date: String,
    /// Display timestamp shown on visible stamp (e.g., `2026-12-23 12:00 UTC`).
    pub display_date: String,
    /// Visual appearance and metadata (`/Reason`, `/Location`, `/ContactInfo`, page/rect).
    pub appearance: SignatureAppearance,
    /// Optional DocMDP certification permission level (`/P 1|2|3`).
    pub doc_mdp: Option<DocMdpPermission>,
    /// Optional existing unsigned `/FT /Sig` widget indirect object number to sign in-place.
    pub existing_widget_obj: Option<u32>,
    /// Binary DER bytes reserved for `/Contents` (defaults to [`DEFAULT_SIG_PLACEHOLDER_BYTES`]).
    pub placeholder_bytes: usize,
}

/// Fast O(1)-ish check whether `acroform` references at least one signed `/FT /Sig` field.
pub(crate) fn has_any_sig_field(pdf: &Pdf, acroform: &Dict<'_>) -> bool {
    let Some(fields) = acroform.get::<Array<'_>>(b"Fields") else {
        return false;
    };
    let mut visited = HashSet::new();
    for item in fields.raw_iter() {
        if item_subtree_has_sig(pdf, item, false, 0, &mut visited) {
            return true;
        }
    }
    false
}

fn item_subtree_has_sig(
    pdf: &Pdf,
    item: MaybeRef<Object<'_>>,
    inherited_sig: bool,
    depth: usize,
    visited: &mut HashSet<u32>,
) -> bool {
    if depth >= 16 {
        return false;
    }
    let dict = match item {
        MaybeRef::Ref(r) => {
            if !visited.insert(r.obj_number) {
                return false;
            }
            let Some(d) = pdf.xref().get::<Dict<'_>>(r.into()) else {
                return false;
            };
            d
        }
        MaybeRef::NotRef(Object::Dict(d)) => d,
        MaybeRef::NotRef(_) => return false,
    };
    let is_sig = dict
        .get::<Name<'_>>(b"FT")
        .map_or(inherited_sig, |n| n.as_str() == "Sig");
    if is_sig && dict.contains_key(b"V") {
        return true;
    }
    if let Some(kids) = dict.get::<Array<'_>>(b"Kids") {
        for kid in kids.raw_iter() {
            if item_subtree_has_sig(pdf, kid, is_sig, depth + 1, visited) {
                return true;
            }
        }
    }
    false
}

/// Lazily extract all signed `/FT /Sig` fields from `doc` without touching page streams.
pub fn extract_raw_signatures(doc: &PdfDocument) -> Result<Vec<RawPdfSignature>, PdfError> {
    let pdf = doc.syntax();
    let xref = pdf.xref();
    let Some(catalog) = xref.get::<Dict<'_>>(xref.root_id()) else {
        return Ok(Vec::new());
    };
    let Some(acroform) = catalog.get::<Dict<'_>>(b"AcroForm") else {
        return Ok(Vec::new());
    };
    if !has_any_sig_field(pdf, &acroform) {
        return Ok(Vec::new());
    }

    // ISO 32000-1 §12.8.2.2: DocMDP certification is authoritative only when Catalog `/Perms /DocMDP`
    // references that specific `/Type /Sig` dictionary.
    let perms_doc_mdp_ref = catalog
        .get::<Dict<'_>>(b"Perms")
        .and_then(|p| p.get_ref(b"DocMDP"))
        .map(|r| (r.obj_number, r.gen_number as u16));

    let mut widget_locs: HashMap<u32, (PageIndex, PageRect)> = HashMap::new();
    for (page_i, raw_page) in pdf.pages().iter().enumerate() {
        let Ok(metrics) = doc.page_metrics(PageIndex(page_i as u32)) else {
            continue;
        };
        let Some(annots) = raw_page.raw().get::<Array<'_>>(b"Annots") else {
            continue;
        };
        let tf = metrics.transform();
        for item in annots.raw_iter() {
            let MaybeRef::Ref(r) = item else { continue };
            let Some(adict) = xref.get::<Dict<'_>>(r.into()) else {
                continue;
            };
            if adict
                .get::<Name<'_>>(b"Subtype")
                .is_some_and(|n| n.as_str() == "Widget")
                && let Some(raw_rect) = adict.get::<HayroRect>(b"Rect")
            {
                let rect = tf.pdf_rect_to_page(hayro_rect_to_pdf(raw_rect));
                if rect.width() >= 1.0 && rect.height() >= 1.0 {
                    widget_locs.insert(r.obj_number, (PageIndex(page_i as u32), rect));
                }
            }
        }
    }

    let mut ctx = SigScanCtx {
        pdf,
        is_encrypted: doc.is_encrypted(),
        perms_doc_mdp_ref,
        visited: HashSet::new(),
        widget_locs,
        out: Vec::new(),
    };
    if let Some(fields) = acroform.get::<Array<'_>>(b"Fields") {
        for item in fields.raw_iter() {
            ctx.collect_item(item, "", false, 0);
        }
    }
    Ok(ctx.out)
}

struct SigScanCtx<'a> {
    pdf: &'a Pdf,
    is_encrypted: bool,
    perms_doc_mdp_ref: Option<(u32, u16)>,
    visited: HashSet<u32>,
    widget_locs: HashMap<u32, (PageIndex, PageRect)>,
    out: Vec<RawPdfSignature>,
}

impl SigScanCtx<'_> {
    fn collect_item(
        &mut self,
        item: MaybeRef<Object<'_>>,
        prefix: &str,
        inherited_sig: bool,
        depth: usize,
    ) {
        if depth >= 16 {
            return;
        }
        let (obj_num_opt, dict) = match item {
            MaybeRef::Ref(r) => {
                if !self.visited.insert(r.obj_number) {
                    return;
                }
                let Some(d) = self.pdf.xref().get::<Dict<'_>>(r.into()) else {
                    return;
                };
                (Some(r.obj_number), d)
            }
            MaybeRef::NotRef(Object::Dict(d)) => (None, d),
            MaybeRef::NotRef(_) => return,
        };

        let part = dict
            .get::<PdfString<'_>>(b"T")
            .map(|s| decode_pdf_text_string(s.as_bytes()))
            .unwrap_or_default();
        let full_name = match (prefix.is_empty(), part.is_empty()) {
            (true, true) => format!("Signature_{}", obj_num_opt.unwrap_or(self.out.len() as u32)),
            (true, false) => part,
            (false, true) => prefix.to_owned(),
            (false, false) => format!("{prefix}.{part}"),
        };

        let is_sig = dict
            .get::<Name<'_>>(b"FT")
            .map_or(inherited_sig, |n| n.as_str() == "Sig");
        if is_sig && let Some(v_dict) = dict.get::<Dict<'_>>(b"V") {
            let sig_obj_id = dict
                .get_ref(b"V")
                .map(|r| (r.obj_number, r.gen_number as u16));
            let widget = obj_num_opt
                .and_then(|n| self.widget_locs.get(&n).copied())
                .or_else(|| {
                    dict.get::<Array<'_>>(b"Kids").and_then(|kids| {
                        kids.raw_iter().find_map(|k| match k {
                            MaybeRef::Ref(r) => self.widget_locs.get(&r.obj_number).copied(),
                            MaybeRef::NotRef(_) => None,
                        })
                    })
                });
            let allow_doc_mdp = self
                .perms_doc_mdp_ref
                .is_some_and(|p_ref| sig_obj_id == Some(p_ref));
            self.out.push(parse_sig_value_dict(
                &v_dict,
                full_name.clone(),
                sig_obj_id,
                widget,
                self.is_encrypted,
                allow_doc_mdp,
            ));
        }

        if let Some(kids) = dict.get::<Array<'_>>(b"Kids") {
            for kid in kids.raw_iter() {
                self.collect_item(kid, &full_name, is_sig, depth + 1);
            }
        }
    }
}

fn parse_sig_value_dict(
    v: &Dict<'_>,
    field_name: String,
    sig_obj_id: Option<(u32, u16)>,
    widget: Option<(PageIndex, PageRect)>,
    is_encrypted: bool,
    allow_doc_mdp: bool,
) -> RawPdfSignature {
    let byte_range = v.get::<Array<'_>>(b"ByteRange").and_then(|arr| {
        let nums: Vec<u64> = arr
            .iter::<i64>()
            .filter_map(|n| u64::try_from(n).ok())
            .collect();
        if nums.len() == 4 {
            Some([nums[0], nums[1], nums[2], nums[3]])
        } else {
            None
        }
    });
    let has_contents = v.contains_key(b"Contents");
    let contents_raw = if is_encrypted {
        Vec::new()
    } else {
        v.get::<PdfString<'_>>(b"Contents")
            .map(|s| s.as_bytes().to_vec())
            .unwrap_or_default()
    };
    let sub_filter = v
        .get::<Name<'_>>(b"SubFilter")
        .map(|n| SignatureSubFilter::from_pdf_name(n.as_str()))
        .unwrap_or_else(|| SignatureSubFilter::Unknown(String::new()));
    let str_opt = |key: &[u8]| {
        v.get::<PdfString<'_>>(key)
            .map(|s| decode_pdf_text_string(s.as_bytes()))
            .filter(|s| !s.is_empty())
    };
    let doc_mdp = if allow_doc_mdp {
        parse_doc_mdp_permission(v)
    } else {
        None
    };

    RawPdfSignature {
        field_name,
        sig_obj_id,
        byte_range,
        has_contents,
        contents_raw,
        sub_filter,
        name: str_opt(b"Name"),
        reason: str_opt(b"Reason"),
        location: str_opt(b"Location"),
        contact_info: str_opt(b"ContactInfo"),
        signing_time: str_opt(b"M"),
        doc_mdp,
        widget,
    }
}

fn parse_doc_mdp_permission(v: &Dict<'_>) -> Option<DocMdpPermission> {
    let refs = v.get::<Array<'_>>(b"Reference")?;
    for item in refs.iter::<Dict<'_>>() {
        if item
            .get::<Name<'_>>(b"TransformMethod")
            .is_some_and(|n| n.as_str() == "DocMDP")
            && let Some(tp) = item.get::<Dict<'_>>(b"TransformParams")
            && let Some(p) = tp.get::<i64>(b"P")
            && let Ok(p_u8) = u8::try_from(p)
        {
            return DocMdpPermission::from_u8(p_u8);
        }
    }
    None
}
