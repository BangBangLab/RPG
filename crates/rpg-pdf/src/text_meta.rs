//! Lightweight `hayro-syntax` `TypedIter` content-stream text-state walker
//! pairing each PDF text-showing operator (`Tj`/`TJ`/`'`/`"`) with its active
//! [`PdfFontMeta`], font size, `Tc`, `Ts`, and `3 Tr` invisible OCR flag.

use crate::document::PdfDocument;
use crate::error::PdfError;
pub use crate::font_meta::PdfFontMeta;
use crate::font_meta::{
    clamp_same_baseline_overlaps, estimate_string_em_units, estimate_tj_em_units,
    parse_font_dict_meta,
};
use crate::stream_geom::{
    GfxState, MAX_FORM_VISITS, MAX_GFX_STACK_DEPTH, MAX_STREAM_OPS, form_stream_matrix, mat_mul,
    mat_pt, rect_from_corners,
};
use crate::stream_ops::MAX_CONTENT_STREAM_BYTES;
use hayro_syntax::content::TypedIter;
use hayro_syntax::content::ops::TypedInstruction;
use hayro_syntax::object::{Dict, Name};
use hayro_syntax::page::Resources;
use rpg_model::{PageIndex, PagePoint, PageRect, PageTransform, PdfPoint};
use std::collections::{HashMap, HashSet};

const MAX_FORM_DEPTH: usize = 6;
const MAX_TEXT_META_OPS: usize = 50_000;

/// Text-state snapshot emitted for one PDF text-showing operator (`Tj`/`TJ`/`'`/`"`).
#[derive(Debug, Clone)]
pub struct StreamTextOpMeta {
    /// Start baseline position in display page coordinates.
    pub baseline_pt: PagePoint,
    /// Approximate display-space bounding box covering this operator's text span.
    pub rect: PageRect,
    /// Resolved font dictionary metadata active during this operator.
    pub font: PdfFontMeta,
    /// Effective display font size in PDF points.
    pub font_size_pt: f32,
    /// Character spacing (`Tc`) scaled into page points.
    pub char_spacing_pt: f32,
    /// Text rise (`Ts`) scaled into page points.
    pub baseline_shift_pt: f32,
    /// `true` when PDF text rendering mode is `3 Tr` (invisible OCR text layer).
    pub is_invisible_ocr: bool,
}

/// Extract per-operator font & typography metadata for `page` using zero-copy `hayro-syntax`.
pub fn extract_page_text_op_meta(
    doc: &PdfDocument,
    page: PageIndex,
) -> Result<Vec<StreamTextOpMeta>, PdfError> {
    let metrics = doc.page_metrics(page)?;
    let tf = metrics.transform();
    let Some(raw_page) = doc.syntax().pages().get(page.as_usize()) else {
        return Err(PdfError::PageOutOfRange {
            page,
            total: doc.page_count(),
        });
    };

    let mut out = Vec::new();
    let mut visited_forms = HashSet::new();
    let mut walker = StreamMetaWalker {
        tf,
        out: &mut out,
        visited_forms: &mut visited_forms,
        form_visits: 0,
        ops_seen: 0,
    };
    let page_res = raw_page.resources();
    let scope = ScopeResources {
        res: page_res,
        parent: None,
        depth: 0,
    };
    let mut page_cache = HashMap::new();
    walker.walk_stream(
        raw_page.typed_operations(),
        &scope,
        &mut page_cache,
        [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
    );
    clamp_same_baseline_overlaps(&mut out);
    Ok(out)
}

struct StreamMetaWalker<'o> {
    tf: PageTransform,
    out: &'o mut Vec<StreamTextOpMeta>,
    visited_forms: &'o mut HashSet<u32>,
    form_visits: usize,
    ops_seen: usize,
}

struct ScopeResources<'a> {
    res: &'a Resources<'a>,
    parent: Option<&'a Resources<'a>>,
    depth: usize,
}

#[derive(Clone, Default)]
struct WalkerState {
    gfx: GfxState,
    render_mode: i32,
}

struct TextCursor {
    tm: [f64; 6],
    tlm: [f64; 6],
}

impl Default for TextCursor {
    fn default() -> Self {
        let id = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        Self { tm: id, tlm: id }
    }
}

impl StreamMetaWalker<'_> {
    fn walk_stream<'a>(
        &mut self,
        mut iter: TypedIter<'a>,
        scope: &ScopeResources<'a>,
        font_cache: &mut HashMap<Vec<u8>, PdfFontMeta>,
        initial_ctm: [f64; 6],
    ) {
        let mut init = WalkerState::default();
        init.gfx.ctm = initial_ctm;
        let mut stack = vec![init];
        let mut cursor = TextCursor::default();

        while let Some(instr) = iter.next() {
            self.ops_seen += 1;
            if self.out.len() >= MAX_TEXT_META_OPS || self.ops_seen > MAX_STREAM_OPS {
                break;
            }
            self.step_instruction(instr, &mut stack, &mut cursor, scope, font_cache);
        }
    }

    fn step_instruction<'b, 'a>(
        &mut self,
        instr: TypedInstruction<'b, 'a>,
        stack: &mut Vec<WalkerState>,
        cursor: &mut TextCursor,
        scope: &ScopeResources<'a>,
        font_cache: &mut HashMap<Vec<u8>, PdfFontMeta>,
    ) {
        match instr {
            TypedInstruction::SaveState(_) => {
                if stack.len() < MAX_GFX_STACK_DEPTH {
                    stack.push(stack.last().cloned().unwrap_or_default());
                }
            }
            TypedInstruction::RestoreState(_) => {
                if stack.len() > 1 {
                    stack.pop();
                }
            }
            TypedInstruction::Transform(t) => {
                let m = [
                    f64::from(t.0.as_f32()),
                    f64::from(t.1.as_f32()),
                    f64::from(t.2.as_f32()),
                    f64::from(t.3.as_f32()),
                    f64::from(t.4.as_f32()),
                    f64::from(t.5.as_f32()),
                ];
                if let Some(top) = stack.last_mut() {
                    top.gfx.ctm = mat_mul(m, top.gfx.ctm);
                }
            }
            TypedInstruction::ShowText(s) => {
                let raw = s.0.as_ref();
                if !raw.is_empty() {
                    let units = estimate_string_em_units(raw);
                    self.emit_show(stack, cursor, units, false, true, scope, font_cache);
                }
            }
            TypedInstruction::NextLineAndShowText(s) => {
                let raw = s.0.as_ref();
                self.emit_show(
                    stack,
                    cursor,
                    estimate_string_em_units(raw),
                    true,
                    !raw.is_empty(),
                    scope,
                    font_cache,
                );
            }
            TypedInstruction::ShowTextWithParameters(p) => {
                if let Some(top) = stack.last_mut() {
                    top.gfx.word_space = f64::from(p.0.as_f32());
                    top.gfx.char_space = f64::from(p.1.as_f32());
                }
                let raw = p.2.as_ref();
                self.emit_show(
                    stack,
                    cursor,
                    estimate_string_em_units(raw),
                    true,
                    !raw.is_empty(),
                    scope,
                    font_cache,
                );
            }
            TypedInstruction::ShowTexts(arr) => {
                let (units, has_glyphs) = estimate_tj_em_units(arr.0);
                self.emit_show(stack, cursor, units, false, has_glyphs, scope, font_cache);
            }
            TypedInstruction::XObject(xobj)
                if scope.depth < MAX_FORM_DEPTH && self.form_visits < MAX_FORM_VISITS =>
            {
                let ctm = stack
                    .last()
                    .map_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0], |s| s.gfx.ctm);
                self.try_walk_form(xobj.0, scope, font_cache, ctm);
            }
            other => apply_text_state_op(other, stack, cursor),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_show<'a>(
        &mut self,
        stack: &[WalkerState],
        cursor: &mut TextCursor,
        approx_units: f64,
        advance_line: bool,
        has_glyphs: bool,
        scope: &ScopeResources<'a>,
        font_cache: &mut HashMap<Vec<u8>, PdfFontMeta>,
    ) {
        let state = stack.last().cloned().unwrap_or_default();
        if advance_line {
            cursor.tlm = mat_mul([1.0, 0.0, 0.0, 1.0, 0.0, -state.gfx.leading], cursor.tlm);
            cursor.tm = cursor.tlm;
        }
        if has_glyphs {
            self.record_op(&state, cursor.tm, approx_units, scope, font_cache);
        }
        let dx = approx_units * state.gfx.font_size * state.gfx.h_scale;
        cursor.tm = mat_mul([1.0, 0.0, 0.0, 1.0, dx, 0.0], cursor.tm);
    }

    fn try_walk_form<'a>(
        &mut self,
        name: &Name<'_>,
        scope: &ScopeResources<'a>,
        parent_cache: &mut HashMap<Vec<u8>, PdfFontMeta>,
        parent_ctm: [f64; 6],
    ) {
        let Some(stream) = scope
            .res
            .get_x_object(name)
            .or_else(|| scope.parent.and_then(|p| p.get_x_object(name)))
        else {
            return;
        };
        if !stream
            .dict()
            .get::<Name<'_>>(b"Subtype")
            .is_some_and(|n| n.as_str() == "Form")
        {
            return;
        }
        self.form_visits += 1;
        let obj_num = stream.dict().obj_id().map(|id| id.obj_number);
        if let Some(num) = obj_num
            && !self.visited_forms.insert(num)
        {
            return;
        }
        if let Ok(decoded) = stream.decoded()
            && decoded.len() <= MAX_CONTENT_STREAM_BYTES
        {
            let combined = mat_mul(form_stream_matrix(&stream), parent_ctm);
            let form_res = stream
                .dict()
                .get::<Dict<'a>>(b"Resources")
                .map(Resources::new);
            if let Some(local) = form_res {
                let mut child_cache = HashMap::new();
                let child_scope = ScopeResources {
                    res: &local,
                    parent: Some(scope.res),
                    depth: scope.depth + 1,
                };
                self.walk_stream(
                    TypedIter::new(decoded.as_ref()),
                    &child_scope,
                    &mut child_cache,
                    combined,
                );
            } else {
                let child_scope = ScopeResources {
                    res: scope.res,
                    parent: scope.parent,
                    depth: scope.depth + 1,
                };
                self.walk_stream(
                    TypedIter::new(decoded.as_ref()),
                    &child_scope,
                    parent_cache,
                    combined,
                );
            }
        }
        if let Some(num) = obj_num {
            self.visited_forms.remove(&num);
        }
    }

    fn record_op<'a>(
        &mut self,
        state: &WalkerState,
        tm: [f64; 6],
        approx_em_units: f64,
        scope: &ScopeResources<'a>,
        font_cache: &mut HashMap<Vec<u8>, PdfFontMeta>,
    ) {
        let font = resolve_cached_font(&state.gfx.font_name, scope, font_cache);
        let trm = mat_mul(tm, state.gfx.ctm);
        let fs = state.gfx.font_size;
        let p0 = mat_pt(trm, 0.0, state.gfx.text_rise);
        let p_up = mat_pt(trm, 0.0, state.gfx.text_rise + fs);
        let eff_fs = ((p_up.0 - p0.0).hypot(p_up.1 - p0.1) as f32).clamp(2.0, 512.0);
        if !eff_fs.is_finite() || !p0.0.is_finite() || !p0.1.is_finite() {
            return;
        }
        let scale_factor = (eff_fs as f64 / fs.max(1e-4)).clamp(0.01, 100.0);
        let span_w = (approx_em_units.max(0.5) * fs * state.gfx.h_scale).max(fs * 0.4);
        let asc = (f64::from(font.ascent_1000) / 1000.0).clamp(0.65, 1.25);
        let desc = (f64::from(font.descent_1000) / 1000.0).clamp(-0.5, -0.15);
        let pdf_rect = rect_from_corners(
            trm,
            0.0,
            state.gfx.text_rise + fs * desc,
            span_w,
            state.gfx.text_rise + fs * asc,
        );
        self.out.push(StreamTextOpMeta {
            baseline_pt: self.tf.pdf_to_page(PdfPoint::new(p0.0 as f32, p0.1 as f32)),
            rect: self.tf.pdf_rect_to_page(pdf_rect),
            font,
            font_size_pt: eff_fs,
            char_spacing_pt: (state.gfx.char_space * scale_factor) as f32,
            baseline_shift_pt: (state.gfx.text_rise * scale_factor) as f32,
            is_invisible_ocr: state.render_mode == 3,
        });
    }
}

fn apply_text_state_op(
    instr: TypedInstruction<'_, '_>,
    stack: &mut [WalkerState],
    cursor: &mut TextCursor,
) {
    match instr {
        TypedInstruction::BeginText(_) => *cursor = TextCursor::default(),
        TypedInstruction::SetTextMatrix(m) => {
            cursor.tm = [
                f64::from(m.0.as_f32()),
                f64::from(m.1.as_f32()),
                f64::from(m.2.as_f32()),
                f64::from(m.3.as_f32()),
                f64::from(m.4.as_f32()),
                f64::from(m.5.as_f32()),
            ];
            cursor.tlm = cursor.tm;
        }
        TypedInstruction::NextLine(d) => {
            cursor.tlm = mat_mul(
                [
                    1.0,
                    0.0,
                    0.0,
                    1.0,
                    f64::from(d.0.as_f32()),
                    f64::from(d.1.as_f32()),
                ],
                cursor.tlm,
            );
            cursor.tm = cursor.tlm;
        }
        TypedInstruction::NextLineAndSetLeading(d) => {
            let ty = f64::from(d.1.as_f32());
            if let Some(top) = stack.last_mut() {
                top.gfx.leading = -ty;
            }
            cursor.tlm = mat_mul(
                [1.0, 0.0, 0.0, 1.0, f64::from(d.0.as_f32()), ty],
                cursor.tlm,
            );
            cursor.tm = cursor.tlm;
        }
        TypedInstruction::NextLineUsingLeading(_) => {
            let lead = stack.last().map_or(0.0, |s| s.gfx.leading);
            cursor.tlm = mat_mul([1.0, 0.0, 0.0, 1.0, 0.0, -lead], cursor.tlm);
            cursor.tm = cursor.tlm;
        }
        TypedInstruction::TextLeading(l) => {
            if let Some(top) = stack.last_mut() {
                top.gfx.leading = f64::from(l.0.as_f32());
            }
        }
        TypedInstruction::CharacterSpacing(c) => {
            if let Some(top) = stack.last_mut() {
                top.gfx.char_space = f64::from(c.0.as_f32());
            }
        }
        TypedInstruction::WordSpacing(w) => {
            if let Some(top) = stack.last_mut() {
                top.gfx.word_space = f64::from(w.0.as_f32());
            }
        }
        TypedInstruction::HorizontalScaling(z) => {
            if let Some(top) = stack.last_mut() {
                top.gfx.h_scale = (f64::from(z.0.as_f32()) / 100.0).clamp(0.01, 100.0);
            }
        }
        TypedInstruction::TextRise(ts) => {
            if let Some(top) = stack.last_mut() {
                top.gfx.text_rise = f64::from(ts.0.as_f32());
            }
        }
        TypedInstruction::TextRenderingMode(tr) => {
            if let Some(top) = stack.last_mut() {
                top.render_mode = tr.0.as_i64() as i32;
            }
        }
        TypedInstruction::TextFont(tf_op) => {
            if let Some(top) = stack.last_mut() {
                top.gfx.font_name = tf_op.0.as_ref().to_vec();
                top.gfx.font_size = f64::from(tf_op.1.as_f32()).abs().max(1e-4);
            }
        }
        _ => {}
    }
}

fn resolve_cached_font<'a>(
    key_bytes: &[u8],
    scope: &ScopeResources<'a>,
    cache: &mut HashMap<Vec<u8>, PdfFontMeta>,
) -> PdfFontMeta {
    if let Some(hit) = cache.get(key_bytes) {
        return hit.clone();
    }
    let key_name = Name::new_unescaped(key_bytes);
    let (fdict_opt, from_form) = if let Some(d) = scope.res.get_font(&key_name) {
        (Some(d), scope.depth > 0)
    } else if let Some(d) = scope.parent.and_then(|p| p.get_font(&key_name)) {
        (Some(d), false)
    } else {
        (None, scope.depth > 0)
    };
    let meta = fdict_opt.map_or_else(PdfFontMeta::default, |d| {
        parse_font_dict_meta(&String::from_utf8_lossy(key_bytes), &d, from_form)
    });
    cache.insert(key_bytes.to_vec(), meta.clone());
    meta
}
