//! Unified PDF content-stream walker & text/image operator stripper shared by
//! both [`crate::redact`] and [`crate::content_edit`] (zero duplication).
//!
//! Resolves real per-font byte length (Type0 2-byte CID vs 1-byte simple fonts)
//! and glyph widths from `/Resources /Font`, tracks `Tc`/`Tw`/`Ts`/`TL`/`Tz`/`Tf`,
//! preserves `'`/`"` line breaks and `TJ` kerning displacements, computes 4-corner
//! transformed glyph bounding boxes, balances `q`/`Q` and `BT`/`ET`, and recurses
//! copy-on-write into `/Subtype /Form` XObjects.

pub(crate) use crate::stream_fonts::resolve_page_fonts;
use crate::stream_fonts::{FontMetricsInfo, strip_string_run};
use crate::stream_geom::{
    GfxState, attach_page_resource, ctm_unit_bbox, mat_mul, num, nums6, resolve_page_resource_id,
};
use lopdf::content::{Content, Operation};
use lopdf::{Document as LopdfDoc, Object, ObjectId, Stream};
use rpg_model::PdfRect;
use std::collections::BTreeMap;

/// Safety cap for decoded page content streams (64 MiB).
pub(crate) const MAX_CONTENT_STREAM_BYTES: usize = 64 * 1024 * 1024;
const MAX_FORM_RECURSION: usize = 6;

/// Target image draw to strip from a page content stream.
#[derive(Debug, Clone)]
pub(crate) struct ImageStripTarget {
    pub xobj_name: Option<Vec<u8>>,
    pub pdf_rect: PdfRect,
}

/// Statistics captured during content-stream operator stripping.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct StripStats {
    pub text_ops_stripped: usize,
    pub image_ops_stripped: usize,
}

/// Action returned by the `on_do` callback when a `Do` operator is encountered.
pub(crate) enum DoAction {
    /// Keep the `Do` operator verbatim.
    Keep,
    /// Strip this `Do` operator from the output stream.
    Strip,
}

/// Walk `ops` with full graphics/text state, stripping text intersecting `strip_text_rects`
/// and delegating `Do` operators to `on_do`. Also balances `q`/`Q` and unclosed `BT`.
pub(crate) fn rewrite_stream_operations<F>(
    ops: &[Operation],
    fonts: &BTreeMap<Vec<u8>, FontMetricsInfo>,
    strip_text_rects: &[PdfRect],
    stats: &mut StripStats,
    mut on_do: F,
) -> Vec<Operation>
where
    F: FnMut(&[u8], [f64; 6]) -> DoAction,
{
    let mut stack = vec![GfxState::default()];
    let mut tm = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let mut tlm = tm;
    let mut in_text = false;
    let mut out = Vec::with_capacity(ops.len());

    for op in ops {
        let cur = stack.last().cloned().unwrap_or_default();
        match op.operator.as_str() {
            "q" => {
                stack.push(cur);
                out.push(op.clone());
            }
            "Q" => {
                if stack.len() > 1 {
                    stack.pop();
                    out.push(op.clone());
                }
            }
            "cm" if op.operands.len() == 6 => {
                let m = nums6(&op.operands);
                if let Some(top) = stack.last_mut() {
                    top.ctm = mat_mul(m, top.ctm);
                }
                out.push(op.clone());
            }
            "BT" => {
                in_text = true;
                tm = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
                tlm = tm;
                out.push(op.clone());
            }
            "ET" => {
                in_text = false;
                out.push(op.clone());
            }
            "Tm" if op.operands.len() == 6 => {
                tm = nums6(&op.operands);
                tlm = tm;
                out.push(op.clone());
            }
            "Td" if op.operands.len() == 2 => {
                let tx = num(&op.operands[0]);
                let ty = num(&op.operands[1]);
                tlm = mat_mul([1.0, 0.0, 0.0, 1.0, tx, ty], tlm);
                tm = tlm;
                out.push(op.clone());
            }
            "TD" if op.operands.len() == 2 => {
                let tx = num(&op.operands[0]);
                let ty = num(&op.operands[1]);
                if let Some(top) = stack.last_mut() {
                    top.leading = -ty;
                }
                tlm = mat_mul([1.0, 0.0, 0.0, 1.0, tx, ty], tlm);
                tm = tlm;
                out.push(op.clone());
            }
            "T*" => {
                tlm = mat_mul([1.0, 0.0, 0.0, 1.0, 0.0, -cur.leading], tlm);
                tm = tlm;
                out.push(op.clone());
            }
            "TL" if !op.operands.is_empty() => {
                if let Some(top) = stack.last_mut() {
                    top.leading = num(&op.operands[0]);
                }
                out.push(op.clone());
            }
            "Tc" if !op.operands.is_empty() => {
                if let Some(top) = stack.last_mut() {
                    top.char_space = num(&op.operands[0]);
                }
                out.push(op.clone());
            }
            "Tw" if !op.operands.is_empty() => {
                if let Some(top) = stack.last_mut() {
                    top.word_space = num(&op.operands[0]);
                }
                out.push(op.clone());
            }
            "Ts" if !op.operands.is_empty() => {
                if let Some(top) = stack.last_mut() {
                    top.text_rise = num(&op.operands[0]);
                }
                out.push(op.clone());
            }
            "Tf" if op.operands.len() >= 2 => {
                if let Some(top) = stack.last_mut() {
                    if let Object::Name(name) = &op.operands[0] {
                        top.font_name = name.clone();
                    }
                    top.font_size = num(&op.operands[1]).abs().max(1e-6);
                }
                out.push(op.clone());
            }
            "Tz" if !op.operands.is_empty() => {
                if let Some(top) = stack.last_mut() {
                    top.h_scale = (num(&op.operands[0]) / 100.0).clamp(0.01, 100.0);
                }
                out.push(op.clone());
            }
            "Tj" | "'" | "\"" => {
                let mut cur_state = cur;
                if op.operator == "\"" && op.operands.len() >= 3 {
                    cur_state.word_space = num(&op.operands[0]);
                    cur_state.char_space = num(&op.operands[1]);
                    if let Some(top) = stack.last_mut() {
                        top.word_space = cur_state.word_space;
                        top.char_space = cur_state.char_space;
                    }
                }
                if op.operator == "'" || op.operator == "\"" {
                    tlm = mat_mul([1.0, 0.0, 0.0, 1.0, 0.0, -cur_state.leading], tlm);
                    tm = tlm;
                }
                if !strip_text_rects.is_empty()
                    && let Some(Object::String(bytes, fmt)) = op.operands.last()
                {
                    let finfo = fonts.get(&cur_state.font_name);
                    let (kept, stripped, adv_x) =
                        strip_string_run(bytes, *fmt, &cur_state, finfo, tm, strip_text_rects);
                    tm = mat_mul([1.0, 0.0, 0.0, 1.0, adv_x, 0.0], tm);
                    if stripped {
                        stats.text_ops_stripped += 1;
                        if op.operator == "\"" && op.operands.len() >= 3 {
                            out.push(Operation::new("Tw", vec![op.operands[0].clone()]));
                            out.push(Operation::new("Tc", vec![op.operands[1].clone()]));
                        }
                        if op.operator == "'" || op.operator == "\"" {
                            out.push(Operation::new("T*", Vec::new()));
                        }
                        if kept.iter().any(|o| matches!(o, Object::String(_, _))) {
                            out.push(Operation::new("TJ", vec![Object::Array(kept)]));
                        } else if adv_x.abs() > 1e-4 {
                            // Preserve horizontal advance for any subsequent Tj in the same BT block.
                            out.push(Operation::new(
                                "TJ",
                                vec![Object::Array(vec![Object::Real(
                                    (-adv_x / (cur_state.font_size * cur_state.h_scale).max(1e-6)
                                        * 1000.0) as f32,
                                )])],
                            ));
                        }
                    } else {
                        out.push(op.clone());
                    }
                } else {
                    out.push(op.clone());
                }
            }
            "TJ" => {
                if !strip_text_rects.is_empty()
                    && let Some(Object::Array(items)) = op.operands.first()
                {
                    let finfo = fonts.get(&cur.font_name);
                    let mut new_items = Vec::with_capacity(items.len());
                    let mut stripped_any = false;
                    let mut local_tm = tm;
                    for item in items {
                        match item {
                            Object::String(bytes, fmt) => {
                                let (kept, hit, adv_x) = strip_string_run(
                                    bytes,
                                    *fmt,
                                    &cur,
                                    finfo,
                                    local_tm,
                                    strip_text_rects,
                                );
                                local_tm = mat_mul([1.0, 0.0, 0.0, 1.0, adv_x, 0.0], local_tm);
                                if hit {
                                    stripped_any = true;
                                    new_items.extend(kept);
                                } else {
                                    new_items.push(item.clone());
                                }
                            }
                            Object::Integer(_) | Object::Real(_) => {
                                let adj = num(item);
                                let dx = -(adj / 1000.0) * cur.font_size * cur.h_scale;
                                local_tm = mat_mul([1.0, 0.0, 0.0, 1.0, dx, 0.0], local_tm);
                                new_items.push(item.clone());
                            }
                            _ => new_items.push(item.clone()),
                        }
                    }
                    tm = local_tm;
                    if stripped_any {
                        stats.text_ops_stripped += 1;
                        if new_items.iter().any(|o| matches!(o, Object::String(_, _))) {
                            out.push(Operation::new("TJ", vec![Object::Array(new_items)]));
                        }
                    } else {
                        out.push(op.clone());
                    }
                } else {
                    out.push(op.clone());
                }
            }
            "Do" => {
                if let Some(Object::Name(name)) = op.operands.first() {
                    match on_do(name, cur.ctm) {
                        DoAction::Keep => out.push(op.clone()),
                        DoAction::Strip => stats.image_ops_stripped += 1,
                    }
                } else {
                    out.push(op.clone());
                }
            }
            _ => out.push(op.clone()),
        }
    }

    if in_text {
        out.push(Operation::new("ET", Vec::new()));
    }
    while stack.len() > 1 {
        stack.pop();
        out.push(Operation::new("Q", Vec::new()));
    }
    out
}

/// Strip replaced/deleted text & image draws from a page stream, recursing copy-on-write
/// into `/Subtype /Form` XObjects when present.
pub(crate) fn strip_page_stream_with_forms(
    ldoc: &mut LopdfDoc,
    page_id: ObjectId,
    raw_content: &[u8],
    strip_text_rects: &[PdfRect],
    strip_images: &[ImageStripTarget],
) -> Result<(Vec<u8>, StripStats), crate::error::PdfError> {
    if raw_content.len() > MAX_CONTENT_STREAM_BYTES {
        return Err(crate::error::PdfError::Invalid(
            "page content stream exceeds 64 MiB safety limit".into(),
        ));
    }
    let content = Content::decode(raw_content).map_err(|e| {
        crate::error::PdfError::Invalid(format!("failed to decode page content stream: {e}"))
    })?;
    let fonts = resolve_page_fonts(ldoc, page_id);
    let expanded_text_rects: Vec<PdfRect> = strip_text_rects
        .iter()
        .map(|r| PdfRect::new(r.x0 - 1.5, r.y0 - 1.5, r.x1 + 1.5, r.y1 + 1.5))
        .collect();

    let mut stats = StripStats::default();
    let mut form_patches: Vec<(Vec<u8>, ObjectId, [f64; 6])> = Vec::new();

    let mut ops = rewrite_stream_operations(
        &content.operations,
        &fonts,
        &expanded_text_rects,
        &mut stats,
        |name, ctm| {
            if should_strip_image(name, ctm, strip_images) {
                return DoAction::Strip;
            }
            if let Some(xobj_id) = resolve_page_resource_id(ldoc, page_id, b"XObject", name)
                && is_form_xobject(ldoc, xobj_id)
            {
                form_patches.push((name.to_vec(), xobj_id, ctm));
            }
            DoAction::Keep
        },
    );

    // Recurse copy-on-write into Form XObjects if any were invoked on this page.
    let fctx = FormStripCtx {
        parent_fonts: &fonts,
        strip_text_rects: &expanded_text_rects,
        strip_images,
    };
    for (orig_name, form_id, ctm) in form_patches {
        if let Some(new_form_id) = strip_form_xobject_cow(ldoc, form_id, ctm, &fctx, &mut stats, 0)
        {
            let new_name = format!("RpgFm_{}_{}", new_form_id.0, orig_name.len());
            attach_page_resource(ldoc, page_id, b"XObject", new_name.as_bytes(), new_form_id);
            for op in &mut ops {
                if op.operator == "Do"
                    && matches!(op.operands.first(), Some(Object::Name(n)) if n == &orig_name)
                {
                    op.operands[0] = Object::Name(new_name.as_bytes().to_vec());
                }
            }
        }
    }

    let encoded = Content { operations: ops }.encode().map_err(|e| {
        crate::error::PdfError::Invalid(format!("failed to encode page content stream: {e}"))
    })?;
    Ok((encoded, stats))
}

struct FormStripCtx<'a> {
    parent_fonts: &'a BTreeMap<Vec<u8>, FontMetricsInfo>,
    strip_text_rects: &'a [PdfRect],
    strip_images: &'a [ImageStripTarget],
}

fn strip_form_xobject_cow(
    ldoc: &mut LopdfDoc,
    form_id: ObjectId,
    parent_ctm: [f64; 6],
    fctx: &FormStripCtx<'_>,
    stats: &mut StripStats,
    depth: usize,
) -> Option<ObjectId> {
    if depth >= MAX_FORM_RECURSION {
        return None;
    }
    let stream = ldoc
        .get_object(form_id)
        .and_then(Object::as_stream)
        .ok()?
        .clone();
    let form_mat = stream
        .dict
        .get(b"Matrix")
        .ok()
        .and_then(|o| o.as_array().ok())
        .filter(|a| a.len() == 6)
        .map(|a| nums6(a))
        .unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    let combined_ctm = mat_mul(form_mat, parent_ctm);
    let raw = stream
        .decompressed_content()
        .unwrap_or_else(|_| stream.content.clone());
    if raw.len() > MAX_CONTENT_STREAM_BYTES {
        return None;
    }
    let content = Content::decode(&raw).ok()?;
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

    let mut rewritten = rewrite_stream_operations(
        &prefixed,
        fctx.parent_fonts,
        fctx.strip_text_rects,
        stats,
        |name, ctm| {
            if should_strip_image(name, ctm, fctx.strip_images) {
                DoAction::Strip
            } else {
                DoAction::Keep
            }
        },
    );
    if stats.text_ops_stripped == before.text_ops_stripped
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
    let mut new_stream = Stream::new(stream.dict, encoded);
    let _ = new_stream.compress();
    Some(ldoc.add_object(new_stream))
}

fn is_form_xobject(ldoc: &LopdfDoc, id: ObjectId) -> bool {
    ldoc.get_object(id)
        .and_then(Object::as_stream)
        .ok()
        .and_then(|s| s.dict.get(b"Subtype").and_then(Object::as_name).ok())
        == Some(b"Form")
}

pub(crate) fn should_strip_image(name: &[u8], ctm: [f64; 6], targets: &[ImageStripTarget]) -> bool {
    if targets.is_empty() {
        return false;
    }
    let rect = ctm_unit_bbox(ctm);
    for t in targets {
        if let Some(expected) = &t.xobj_name
            && expected.as_slice() != name
        {
            continue;
        }
        let inter = rect.intersect(t.pdf_rect);
        let inter_area = inter.width().max(0.0) * inter.height().max(0.0);
        let target_area = (t.pdf_rect.width() * t.pdf_rect.height()).max(1e-3);
        let rect_area = (rect.width() * rect.height()).max(1e-3);
        if inter_area / target_area.min(rect_area) >= 0.45 {
            return true;
        }
    }
    false
}
