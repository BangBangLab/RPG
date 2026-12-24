//! Low-level PDF `/FT /Sig` signature field extraction and two-pass incremental
//! `/ByteRange` + visible seal `/AP /N` writer primitives (zero crypto deps).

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
use crate::sig_stamp::emit_signature_stamp_ap;
use hayro_syntax::Pdf;
use hayro_syntax::object::{
    Array, Dict, MaybeRef, Name, Object, Rect as HayroRect, String as PdfString,
};
use rpg_model::{
    DocMdpPermission, PageIndex, PageRect, PdfRect, SignatureAppearance, SignatureSubFilter,
};
use std::collections::{HashMap, HashSet};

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

/// Build an incremental PDF signature revision with fixed-width `/ByteRange` and `/Contents` placeholders.
///
/// Preserves all existing AcroForm fields (direct and indirect) and prior signatures cleanly for countersigning.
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

    let existing_names: HashSet<String> = extract_raw_signatures(doc)?
        .into_iter()
        .map(|s| s.field_name)
        .collect();

    let mut writer = IncrementalWriter::for_document(doc)?;
    let sig_obj_id = writer.reserve_object_id();
    let widget_obj_id = writer.reserve_object_id();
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
    writer.update_object(sig_obj_id, 0, PdfObj::Dict(sig_entries));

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
        (b"F".to_vec(), PdfObj::Int(132)), // Print (4) | Locked (128)
        (
            b"P".to_vec(),
            PdfObj::Ref(page_obj_id.obj_number, page_obj_id.gen_number as u16),
        ),
    ];
    if spec.appearance.visible {
        let helv_id = add_helvetica_font(&mut writer);
        let ap_id = emit_signature_stamp_ap(&mut writer, pdf_rect, spec, helv_id);
        widget_entries.push((
            b"AP".to_vec(),
            PdfObj::dict(vec![("N", PdfObj::Ref(ap_id, 0))]),
        ));
    }
    writer.update_object(widget_obj_id, 0, PdfObj::Dict(widget_entries));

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

    let root_id = xref.root_id();
    let catalog = xref
        .get::<Dict<'_>>(root_id)
        .ok_or_else(|| PdfError::Invalid("missing PDF Catalog".into()))?;
    let mut cat_entries = clone_hayro_dict_entries(&catalog);
    let mut af_entries = catalog
        .get::<Dict<'_>>(b"AcroForm")
        .map(|d| clone_hayro_dict_entries(&d))
        .unwrap_or_default();
    let mut fields_vec = resolve_array_entries(xref, &af_entries, b"Fields");
    fields_vec.push(PdfObj::Ref(widget_obj_id, 0));
    set_dict_key(&mut af_entries, b"Fields", PdfObj::Array(fields_vec));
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

    writer.finish_for_signature()
}

fn resolve_array_entries(
    xref: &hayro_syntax::xref::XRef,
    dict_entries: &[(Vec<u8>, PdfObj)],
    key: &[u8],
) -> Vec<PdfObj> {
    match dict_entries.iter().find(|(k, _)| k == key) {
        Some((_, PdfObj::Array(items))) => items.clone(),
        Some((_, PdfObj::Ref(num, gen_num))) => xref
            .get::<Array<'_>>(hayro_syntax::object::ObjectIdentifier::new(
                *num,
                i32::from(*gen_num),
            ))
            .map(|arr| {
                arr.raw_iter()
                    .map(|it| maybe_ref_to_pdf_obj(it, 1))
                    .collect()
            })
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}
