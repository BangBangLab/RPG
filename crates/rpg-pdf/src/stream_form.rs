//! Bounded copy-on-write Form XObject recursion for [`crate::stream_ops`].
//!
//! Resolves each Form XObject's own `/Resources /Font` over parent fonts, supports
//! nested Form XObjects up to depth 6 with both cycle and DAG visit budgets, strips
//! stale `/Filter`+`/DecodeParms` before re-compressing, promotes stripped Form-nested
//! Image XObjects for lossless repositioning, and allocates collision-free resource names.

use crate::stream_fonts::{FontMetricsInfo, resolve_resources_fonts};
use crate::stream_geom::{
    MAX_FORM_VISITS, alloc_unique_resource_name, decompress_stream_bounded, lookup_category_ref,
    mat_mul, nums6,
};
use crate::stream_ops::{
    DoAction, ImageStripTarget, MAX_CONTENT_STREAM_BYTES, StripStats, is_form_xobject,
    rewrite_stream_operations, should_strip_image,
};
use lopdf::content::{Content, Operation};
use lopdf::{Document as LopdfDoc, Object, ObjectId, Stream, dictionary};
use rpg_model::PdfRect;
use std::collections::{BTreeMap, BTreeSet};

const MAX_FORM_RECURSION: usize = 6;

pub(crate) struct FormStripCtx<'a> {
    pub parent_fonts: &'a BTreeMap<Vec<u8>, FontMetricsInfo>,
    pub parent_res: Option<&'a lopdf::Dictionary>,
    pub strip_text_rects: &'a [PdfRect],
    pub strip_images: &'a [ImageStripTarget],
}

pub(crate) struct FormVisitBudget {
    pub visited: BTreeSet<ObjectId>,
    pub total_visits: usize,
    pub promoted_images: BTreeMap<Vec<u8>, ObjectId>,
}

impl FormVisitBudget {
    pub(crate) fn new() -> Self {
        Self {
            visited: BTreeSet::new(),
            total_visits: 0,
            promoted_images: BTreeMap::new(),
        }
    }
}

pub(crate) fn strip_form_xobject_cow(
    ldoc: &mut LopdfDoc,
    form_id: ObjectId,
    parent_ctm: [f64; 6],
    fctx: &FormStripCtx<'_>,
    stats: &mut StripStats,
    budget: &mut FormVisitBudget,
    depth: usize,
) -> Option<ObjectId> {
    if depth >= MAX_FORM_RECURSION
        || budget.total_visits >= MAX_FORM_VISITS
        || !budget.visited.insert(form_id)
    {
        return None;
    }
    budget.total_visits += 1;
    let res = strip_form_xobject_inner(ldoc, form_id, parent_ctm, fctx, stats, budget, depth);
    budget.visited.remove(&form_id);
    res
}

fn strip_form_xobject_inner(
    ldoc: &mut LopdfDoc,
    form_id: ObjectId,
    parent_ctm: [f64; 6],
    fctx: &FormStripCtx<'_>,
    stats: &mut StripStats,
    budget: &mut FormVisitBudget,
    depth: usize,
) -> Option<ObjectId> {
    let mut stream = ldoc
        .get_object(form_id)
        .and_then(Object::as_stream)
        .ok()?
        .clone();
    let form_mat = extract_form_matrix(ldoc, &stream.dict);
    let combined_ctm = mat_mul(form_mat, parent_ctm);
    let raw = decompress_stream_bounded(&stream, MAX_CONTENT_STREAM_BYTES)?;
    let content = Content::decode(&raw).ok()?;

    let local_res_dict = stream
        .dict
        .get(b"Resources")
        .ok()
        .and_then(|o| ldoc.dereference(o).ok())
        .and_then(|(_, o)| o.as_dict().ok().cloned());
    let effective_res = local_res_dict.as_ref().or(fctx.parent_res);

    let local_fonts_owned = merge_local_fonts(ldoc, local_res_dict.as_ref(), fctx.parent_fonts);
    let active_fonts = local_fonts_owned.as_ref().unwrap_or(fctx.parent_fonts);

    let before = *stats;
    let mut prefixed = Vec::with_capacity(content.operations.len() + 1);
    prefixed.push(Operation::new(
        "cm",
        combined_ctm
            .iter()
            .map(|&v| Object::Real(v as f32))
            .collect(),
    ));
    prefixed.extend(content.operations);

    let mut child_dos: Vec<(Vec<u8>, Option<ObjectId>, [f64; 6])> = Vec::new();
    let mut rewritten = rewrite_stream_operations(
        &prefixed,
        active_fonts,
        fctx.strip_text_rects,
        stats,
        |name, ctm| {
            if should_strip_image(name, ctm, fctx.strip_images) {
                if let Some(img_id) =
                    effective_res.and_then(|rd| lookup_category_ref(ldoc, rd, b"XObject", name))
                {
                    budget
                        .promoted_images
                        .entry(name.to_vec())
                        .or_insert(img_id);
                }
                return DoAction::Strip;
            }
            let child_id = effective_res
                .and_then(|rd| lookup_category_ref(ldoc, rd, b"XObject", name))
                .filter(|&id| is_form_xobject(ldoc, id));
            child_dos.push((name.to_vec(), child_id, ctm));
            DoAction::Keep
        },
    );

    let child_ctx = FormStripCtx {
        parent_fonts: active_fonts,
        parent_res: effective_res,
        strip_text_rects: fctx.strip_text_rects,
        strip_images: fctx.strip_images,
    };
    let child_modified = patch_nested_forms(
        ldoc,
        &mut stream.dict,
        effective_res.cloned(),
        &child_ctx,
        &child_dos,
        &mut rewritten,
        stats,
        budget,
        depth,
    );

    if !child_modified
        && stats.text_ops_stripped == before.text_ops_stripped
        && stats.image_ops_stripped == before.image_ops_stripped
    {
        return None;
    }
    if !rewritten.is_empty() && rewritten[0].operator == "cm" {
        rewritten.remove(0);
    }
    let encoded = Content {
        operations: rewritten,
    }
    .encode()
    .ok()?;
    // Strip stale Filter/DecodeParms so `Stream::compress()` actually compresses `encoded`
    // instead of writing uncompressed bytes under an inherited `/Filter /FlateDecode`.
    stream.dict.remove(b"Filter");
    stream.dict.remove(b"DecodeParms");
    let mut new_stream = Stream::new(stream.dict, encoded);
    let _ = new_stream.compress();
    Some(ldoc.add_object(new_stream))
}

fn extract_form_matrix(ldoc: &LopdfDoc, dict: &lopdf::Dictionary) -> [f64; 6] {
    dict.get(b"Matrix")
        .ok()
        .and_then(|o| ldoc.dereference(o).ok())
        .and_then(|(_, o)| o.as_array().ok())
        .filter(|a| a.len() == 6)
        .map(|a| nums6(a))
        .unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0])
}

fn merge_local_fonts(
    ldoc: &LopdfDoc,
    local_res: Option<&lopdf::Dictionary>,
    parent_fonts: &BTreeMap<Vec<u8>, FontMetricsInfo>,
) -> Option<BTreeMap<Vec<u8>, FontMetricsInfo>> {
    let res_dict = local_res?;
    res_dict.get(b"Font").ok()?;
    let mut merged = parent_fonts.clone();
    resolve_resources_fonts(ldoc, res_dict, &mut merged);
    Some(merged)
}

#[allow(clippy::too_many_arguments)]
fn patch_nested_forms(
    ldoc: &mut LopdfDoc,
    form_dict: &mut lopdf::Dictionary,
    base_res_dict: Option<lopdf::Dictionary>,
    child_ctx: &FormStripCtx<'_>,
    child_dos: &[(Vec<u8>, Option<ObjectId>, [f64; 6])],
    rewritten: &mut [Operation],
    stats: &mut StripStats,
    budget: &mut FormVisitBudget,
    depth: usize,
) -> bool {
    let mut local_xobj_keys = BTreeSet::new();
    if let Some(ref rd) = base_res_dict
        && let Ok(xo) = rd.get(b"XObject")
        && let Ok((_, obj)) = ldoc.dereference(xo)
        && let Ok(dict) = obj.as_dict()
    {
        for (k, _) in dict.iter() {
            local_xobj_keys.insert(k.clone());
        }
    }
    let mut cloned_res = base_res_dict.unwrap_or_else(|| dictionary! {});
    let mut child_modified = false;
    let mut do_cursor = 0usize;

    for op in rewritten.iter_mut() {
        if op.operator != "Do" || !matches!(op.operands.first(), Some(Object::Name(_))) {
            continue;
        }
        let Some((orig_name, child_opt, child_ctm)) = child_dos.get(do_cursor) else {
            break;
        };
        do_cursor += 1;
        let Some(child_id) = *child_opt else {
            continue;
        };
        if let Some(new_child_id) = strip_form_xobject_cow(
            ldoc,
            child_id,
            *child_ctm,
            child_ctx,
            stats,
            budget,
            depth + 1,
        ) {
            let prefix = format!("RpgFm_{}", new_child_id.0);
            let new_name = alloc_unique_resource_name(&mut local_xobj_keys, &prefix);
            let mut xsub = cloned_res
                .get(b"XObject")
                .ok()
                .and_then(|s| ldoc.dereference(s).ok().map(|(_, o)| o.clone()))
                .and_then(|o| o.as_dict().ok().cloned())
                .unwrap_or_default();
            xsub.set(new_name.as_bytes(), Object::Reference(new_child_id));
            cloned_res.set("XObject", Object::Dictionary(xsub));
            if matches!(op.operands.first(), Some(Object::Name(n)) if n == orig_name) {
                op.operands[0] = Object::Name(new_name.into_bytes());
            }
            child_modified = true;
        }
    }
    if child_modified {
        form_dict.set("Resources", Object::Dictionary(cloned_res));
    }
    child_modified
}
