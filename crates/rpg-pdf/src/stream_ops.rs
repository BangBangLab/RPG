//! Unified PDF content-stream walker & text/image operator stripper shared by
//! both [`crate::redact`] and [`crate::content_edit`] (zero duplication).
//!
//! Resolves real per-font byte length (Type0 2-byte CID vs 1-byte simple fonts)
//! and glyph widths from effective `/Resources /Font`, tracks `Tc`/`Tw`/`Ts`/`TL`/`Tz`/`Tf`,
//! preserves `'`/`"` line breaks and `TJ` kerning displacements, computes 4-corner
//! transformed glyph bounding boxes, balances `q`/`Q` and `BT`/`ET`, and recurses
//! copy-on-write into `/Subtype /Form` XObjects.

pub(crate) use crate::stream_fonts::resolve_page_fonts;
use crate::stream_fonts::{FontMetricsInfo, strip_string_run};
use crate::stream_form::{FormStripCtx, FormVisitBudget, strip_form_xobject_cow};
use crate::stream_geom::{
    GfxState, MAX_GFX_STACK_DEPTH, MAX_STREAM_OPS, alloc_unique_resource_name,
    attach_page_resource, collect_page_resource_keys, ctm_unit_bbox, mat_mul, num, nums6,
    resolve_effective_page_resources, resolve_page_resource_id,
};
use lopdf::content::{Content, Operation};
use lopdf::{Document as LopdfDoc, Object, ObjectId};
use rpg_model::PdfRect;
use std::collections::BTreeMap;

/// Safety cap for decoded page content streams (64 MiB).
pub(crate) const MAX_CONTENT_STREAM_BYTES: usize = 64 * 1024 * 1024;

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

/// Output of [`strip_page_stream_with_forms`] including promoted Form-nested Image XObjects.
pub(crate) struct StripStreamOutcome {
    pub bytes: Vec<u8>,
    pub stats: StripStats,
    /// Stripped Form-local image XObject names mapped to their indirect `ObjectId`,
    /// enabling lossless promotion into page `/Resources /XObject` when repositioned.
    pub promoted_images: BTreeMap<Vec<u8>, ObjectId>,
}

/// Action returned by the `on_do` callback when a `Do` operator is encountered.
pub(crate) enum DoAction {
    /// Keep the `Do` operator verbatim.
    Keep,
    /// Strip this `Do` operator from the output stream.
    Strip,
}

struct StreamWalkerState {
    stack: Vec<GfxState>,
    tm: [f64; 6],
    tlm: [f64; 6],
    in_text: bool,
}

impl StreamWalkerState {
    fn new() -> Self {
        let id = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        Self {
            stack: vec![GfxState::default()],
            tm: id,
            tlm: id,
            in_text: false,
        }
    }

    fn top(&self) -> &GfxState {
        self.stack.last().unwrap_or(&DEFAULT_GFX)
    }

    fn top_mut(&mut self) -> Option<&mut GfxState> {
        self.stack.last_mut()
    }
}

static DEFAULT_GFX: GfxState = GfxState {
    ctm: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
    font_size: 12.0,
    h_scale: 1.0,
    leading: 0.0,
    char_space: 0.0,
    word_space: 0.0,
    text_rise: 0.0,
    font_name: Vec::new(),
};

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
    let mut ws = StreamWalkerState::new();
    let mut out = Vec::with_capacity(ops.len());

    for op in ops.iter().take(MAX_STREAM_OPS) {
        match op.operator.as_str() {
            "Tj" | "'" | "\"" => {
                rewrite_show_text_op(op, &mut ws, fonts, strip_text_rects, stats, &mut out);
            }
            "TJ" => {
                rewrite_tj_array_op(op, &mut ws, fonts, strip_text_rects, stats, &mut out);
            }
            "Do" => {
                if let Some(Object::Name(name)) = op.operands.first() {
                    match on_do(name, ws.top().ctm) {
                        DoAction::Keep => out.push(op.clone()),
                        DoAction::Strip => stats.image_ops_stripped += 1,
                    }
                } else {
                    out.push(op.clone());
                }
            }
            _ => apply_state_op(op, &mut ws, &mut out),
        }
    }

    if ws.in_text {
        out.push(Operation::new("ET", Vec::new()));
    }
    while ws.stack.len() > 1 {
        ws.stack.pop();
        out.push(Operation::new("Q", Vec::new()));
    }
    out
}

fn apply_state_op(op: &Operation, ws: &mut StreamWalkerState, out: &mut Vec<Operation>) {
    match op.operator.as_str() {
        "q" => {
            if ws.stack.len() < MAX_GFX_STACK_DEPTH {
                let cloned = ws.top().clone();
                ws.stack.push(cloned);
                out.push(op.clone());
            }
            return;
        }
        "Q" => {
            if ws.stack.len() > 1 {
                ws.stack.pop();
                out.push(op.clone());
            }
            return;
        }
        "cm" if op.operands.len() == 6 => {
            let m = nums6(&op.operands);
            if let Some(top) = ws.top_mut() {
                top.ctm = mat_mul(m, top.ctm);
            }
        }
        "BT" => {
            ws.in_text = true;
            ws.tm = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
            ws.tlm = ws.tm;
        }
        "ET" => ws.in_text = false,
        "Tm" if op.operands.len() == 6 => {
            ws.tm = nums6(&op.operands);
            ws.tlm = ws.tm;
        }
        "Td" if op.operands.len() == 2 => {
            let (tx, ty) = (num(&op.operands[0]), num(&op.operands[1]));
            ws.tlm = mat_mul([1.0, 0.0, 0.0, 1.0, tx, ty], ws.tlm);
            ws.tm = ws.tlm;
        }
        "TD" if op.operands.len() == 2 => {
            let (tx, ty) = (num(&op.operands[0]), num(&op.operands[1]));
            if let Some(top) = ws.top_mut() {
                top.leading = -ty;
            }
            ws.tlm = mat_mul([1.0, 0.0, 0.0, 1.0, tx, ty], ws.tlm);
            ws.tm = ws.tlm;
        }
        "T*" => {
            let lead = ws.top().leading;
            ws.tlm = mat_mul([1.0, 0.0, 0.0, 1.0, 0.0, -lead], ws.tlm);
            ws.tm = ws.tlm;
        }
        "TL" if !op.operands.is_empty() => {
            if let Some(top) = ws.top_mut() {
                top.leading = num(&op.operands[0]);
            }
        }
        "Tc" if !op.operands.is_empty() => {
            if let Some(top) = ws.top_mut() {
                top.char_space = num(&op.operands[0]);
            }
        }
        "Tw" if !op.operands.is_empty() => {
            if let Some(top) = ws.top_mut() {
                top.word_space = num(&op.operands[0]);
            }
        }
        "Ts" if !op.operands.is_empty() => {
            if let Some(top) = ws.top_mut() {
                top.text_rise = num(&op.operands[0]);
            }
        }
        "Tf" if op.operands.len() >= 2 => {
            if let Some(top) = ws.top_mut() {
                if let Object::Name(name) = &op.operands[0] {
                    top.font_name = name.clone();
                }
                let raw_fs = num(&op.operands[1]);
                top.font_size = if raw_fs.abs() < 1e-6 { 1e-6 } else { raw_fs };
            }
        }
        "Tz" if !op.operands.is_empty() => {
            if let Some(top) = ws.top_mut() {
                top.h_scale = (num(&op.operands[0]) / 100.0).clamp(0.01, 100.0);
            }
        }
        _ => {}
    }
    out.push(op.clone());
}

fn rewrite_show_text_op(
    op: &Operation,
    ws: &mut StreamWalkerState,
    fonts: &BTreeMap<Vec<u8>, FontMetricsInfo>,
    strip_text_rects: &[PdfRect],
    stats: &mut StripStats,
    out: &mut Vec<Operation>,
) {
    if op.operator == "\"" && op.operands.len() >= 3 {
        let tw = num(&op.operands[0]);
        let tc = num(&op.operands[1]);
        if let Some(top) = ws.top_mut() {
            top.word_space = tw;
            top.char_space = tc;
        }
    }
    if op.operator == "'" || op.operator == "\"" {
        let lead = ws.top().leading;
        ws.tlm = mat_mul([1.0, 0.0, 0.0, 1.0, 0.0, -lead], ws.tlm);
        ws.tm = ws.tlm;
    }
    if strip_text_rects.is_empty() {
        out.push(op.clone());
        return;
    }
    let Some(Object::String(bytes, fmt)) = op.operands.last() else {
        out.push(op.clone());
        return;
    };
    let cur = ws.top();
    let (fs, hs) = (cur.font_size, cur.h_scale);
    let finfo = fonts.get(&cur.font_name);
    let (kept, stripped, adv_x) =
        strip_string_run(bytes, *fmt, cur, finfo, ws.tm, strip_text_rects);
    ws.tm = mat_mul([1.0, 0.0, 0.0, 1.0, adv_x, 0.0], ws.tm);
    if !stripped {
        out.push(op.clone());
        return;
    }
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
        let denom = (fs * hs).abs().max(1e-6).copysign(fs);
        out.push(Operation::new(
            "TJ",
            vec![Object::Array(vec![Object::Real(
                (-adv_x / denom * 1000.0) as f32,
            )])],
        ));
    }
}

fn rewrite_tj_array_op(
    op: &Operation,
    ws: &mut StreamWalkerState,
    fonts: &BTreeMap<Vec<u8>, FontMetricsInfo>,
    strip_text_rects: &[PdfRect],
    stats: &mut StripStats,
    out: &mut Vec<Operation>,
) {
    if strip_text_rects.is_empty() {
        out.push(op.clone());
        return;
    }
    let Some(Object::Array(items)) = op.operands.first() else {
        out.push(op.clone());
        return;
    };
    let cur = ws.top();
    let (fs, hs) = (cur.font_size, cur.h_scale);
    let finfo = fonts.get(&cur.font_name);
    let mut new_items = Vec::with_capacity(items.len());
    let mut stripped_any = false;
    let mut local_tm = ws.tm;
    let mut total_dx = 0.0f64;

    for item in items {
        match item {
            Object::String(bytes, fmt) => {
                let (kept, hit, adv_x) =
                    strip_string_run(bytes, *fmt, cur, finfo, local_tm, strip_text_rects);
                local_tm = mat_mul([1.0, 0.0, 0.0, 1.0, adv_x, 0.0], local_tm);
                total_dx += adv_x;
                if hit {
                    stripped_any = true;
                    new_items.extend(kept);
                } else {
                    new_items.push(item.clone());
                }
            }
            Object::Integer(_) | Object::Real(_) => {
                let dx = -(num(item) / 1000.0) * fs * hs;
                local_tm = mat_mul([1.0, 0.0, 0.0, 1.0, dx, 0.0], local_tm);
                total_dx += dx;
                new_items.push(item.clone());
            }
            _ => new_items.push(item.clone()),
        }
    }
    ws.tm = local_tm;
    if !stripped_any {
        out.push(op.clone());
        return;
    }
    stats.text_ops_stripped += 1;
    if new_items.iter().any(|o| matches!(o, Object::String(_, _))) {
        out.push(Operation::new("TJ", vec![Object::Array(new_items)]));
    } else if total_dx.abs() > 1e-4 {
        let denom = (fs * hs).abs().max(1e-6).copysign(fs);
        out.push(Operation::new(
            "TJ",
            vec![Object::Array(vec![Object::Real(
                (-total_dx / denom * 1000.0) as f32,
            )])],
        ));
    }
}

/// Strip replaced/deleted text & image draws from a page stream, recursing copy-on-write
/// into `/Subtype /Form` XObjects when present. Also balances `q`/`Q` and `BT`/`ET`.
pub(crate) fn strip_page_stream_with_forms(
    ldoc: &mut LopdfDoc,
    page_id: ObjectId,
    raw_content: &[u8],
    strip_text_rects: &[PdfRect],
    strip_images: &[ImageStripTarget],
) -> Result<StripStreamOutcome, crate::error::PdfError> {
    if raw_content.len() > MAX_CONTENT_STREAM_BYTES {
        return Err(crate::error::PdfError::Invalid(
            "page content stream exceeds 64 MiB safety limit".into(),
        ));
    }
    let content = Content::decode(raw_content).map_err(|e| {
        crate::error::PdfError::Invalid(format!("failed to decode page content stream: {e}"))
    })?;
    let fonts = resolve_page_fonts(ldoc, page_id);
    let page_res = resolve_effective_page_resources(ldoc, page_id);
    let expanded_text_rects: Vec<PdfRect> = strip_text_rects
        .iter()
        .map(|r| PdfRect::new(r.x0 - 1.5, r.y0 - 1.5, r.x1 + 1.5, r.y1 + 1.5))
        .collect();

    let mut stats = StripStats::default();
    let mut do_events: Vec<(Vec<u8>, Option<ObjectId>, [f64; 6])> = Vec::new();
    let mut ops = rewrite_stream_operations(
        &content.operations,
        &fonts,
        &expanded_text_rects,
        &mut stats,
        |name, ctm| {
            if should_strip_image(name, ctm, strip_images) {
                return DoAction::Strip;
            }
            let form_id = resolve_page_resource_id(ldoc, page_id, b"XObject", name)
                .filter(|&id| is_form_xobject(ldoc, id));
            do_events.push((name.to_vec(), form_id, ctm));
            DoAction::Keep
        },
    );

    let mut budget = FormVisitBudget::new();
    if !strip_text_rects.is_empty() || !strip_images.is_empty() {
        let mut existing_xobjs = collect_page_resource_keys(ldoc, page_id, b"XObject");
        let fctx = FormStripCtx {
            parent_fonts: &fonts,
            parent_res: page_res.as_ref(),
            strip_text_rects: &expanded_text_rects,
            strip_images,
        };
        let mut kept_do_cursor = 0usize;
        for op in &mut ops {
            if op.operator != "Do" || !matches!(op.operands.first(), Some(Object::Name(_))) {
                continue;
            }
            let Some((orig_name, form_opt, ctm)) = do_events.get(kept_do_cursor) else {
                break;
            };
            kept_do_cursor += 1;
            let Some(form_id) = *form_opt else {
                continue;
            };
            if let Some(new_form_id) =
                strip_form_xobject_cow(ldoc, form_id, *ctm, &fctx, &mut stats, &mut budget, 0)
            {
                let prefix = format!("RpgFm_{}", new_form_id.0);
                let new_name = alloc_unique_resource_name(&mut existing_xobjs, &prefix);
                attach_page_resource(ldoc, page_id, b"XObject", new_name.as_bytes(), new_form_id);
                if matches!(op.operands.first(), Some(Object::Name(n)) if n == orig_name) {
                    op.operands[0] = Object::Name(new_name.into_bytes());
                }
            }
        }
    }

    let encoded = Content { operations: ops }.encode().map_err(|e| {
        crate::error::PdfError::Invalid(format!("failed to encode page content stream: {e}"))
    })?;
    Ok(StripStreamOutcome {
        bytes: encoded,
        stats,
        promoted_images: budget.promoted_images,
    })
}

pub(crate) fn is_form_xobject(ldoc: &LopdfDoc, id: ObjectId) -> bool {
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
