//! Shared PDF content-stream graphics state, affine matrix geometry, O(1)
//! per-page image placement discovery, and copy-on-write page resource helpers
//! reused across `redact` and `content_edit` with zero duplication.

use crate::document::PdfDocument;
use crate::error::PdfError;
use crate::pdf_util::find_inherited_lopdf;
use hayro_syntax::content::TypedIter;
use hayro_syntax::content::ops::TypedInstruction;
use hayro_syntax::object::{Array, Dict, Name, Number};
use hayro_syntax::page::Resources;
use lopdf::{Document as LopdfDoc, Object, ObjectId, Stream as LopdfStream, dictionary};
use rpg_model::{PageIndex, PageRect, PageTransform, PdfRect};
use std::collections::{BTreeSet, HashSet};
use std::io::Read as _;

/// Hard resource ceilings protecting content-stream walkers against malformed PDF DoS.
pub(crate) const MAX_FORM_VISITS: usize = 512;
pub(crate) const MAX_GFX_STACK_DEPTH: usize = 128;
pub(crate) const MAX_STREAM_OPS: usize = 500_000;
const MAX_PAGE_IMAGES: usize = 2048;
const MAX_FORM_DECODED_BYTES: usize = 64 * 1024 * 1024;

/// Graphics state tracked while walking PDF page content-stream operators.
#[derive(Debug, Clone)]
pub(crate) struct GfxState {
    /// Current Transformation Matrix `[a, b, c, d, e, f]`.
    pub ctm: [f64; 6],
    /// Active font size from `Tf`.
    pub font_size: f64,
    /// Horizontal scaling factor from `Tz` (`1.0` = 100%).
    pub h_scale: f64,
    /// Line leading from `TL` / `TD` (ISO 32000-1 Table 105 default: `0.0`).
    pub leading: f64,
    /// Character spacing from `Tc`.
    pub char_space: f64,
    /// Word spacing from `Tw`.
    pub word_space: f64,
    /// Text rise from `Ts`.
    pub text_rise: f64,
    /// Active font resource name from `Tf`.
    pub font_name: Vec<u8>,
}

impl Default for GfxState {
    fn default() -> Self {
        Self {
            ctm: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            font_size: 12.0,
            h_scale: 1.0,
            leading: 0.0,
            char_space: 0.0,
            word_space: 0.0,
            text_rise: 0.0,
            font_name: Vec::new(),
        }
    }
}

/// One `Do` invocation of an Image XObject located inside a page content stream.
#[derive(Debug, Clone)]
pub struct PageImagePlacement {
    /// PDF resource name (without leading `/`, e.g. `b"Im0"`).
    pub xobj_name: Vec<u8>,
    /// Placement bounding box in display page space.
    pub rect: PageRect,
    /// Placement bounding box in unrotated PDF user space.
    pub pdf_rect: PdfRect,
}

/// O(1) per-page inspection using `hayro-syntax` to list embedded Image XObject `Do` placements
/// across both page streams and nested `/Subtype /Form` XObjects (handles inline, indirect,
/// and inherited `/Resources`).
pub fn list_page_image_placements(
    doc: &PdfDocument,
    page: PageIndex,
) -> Result<Vec<PageImagePlacement>, PdfError> {
    if doc.is_encrypted() {
        return Ok(Vec::new());
    }
    let metrics = doc.page_metrics(page)?;
    let tf = metrics.transform();
    let Some(raw_page) = doc.syntax().pages().get(page.as_usize()) else {
        return Err(PdfError::PageOutOfRange {
            page,
            total: doc.page_count(),
        });
    };

    let mut collector = ImagePlacementCollector {
        tf,
        visited: HashSet::new(),
        form_visits: 0,
        ops_seen: 0,
        out: Vec::new(),
    };
    collector.walk(
        raw_page.typed_operations(),
        raw_page.resources(),
        None,
        [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        0,
    );
    Ok(collector.out)
}

struct ImagePlacementCollector {
    tf: PageTransform,
    visited: HashSet<u32>,
    form_visits: usize,
    ops_seen: usize,
    out: Vec<PageImagePlacement>,
}

impl ImagePlacementCollector {
    fn walk<'a>(
        &mut self,
        mut iter: TypedIter<'a>,
        resources: &Resources<'a>,
        parent_resources: Option<&Resources<'a>>,
        init_ctm: [f64; 6],
        depth: usize,
    ) {
        let mut stack: Vec<[f64; 6]> = vec![init_ctm];
        while let Some(instr) = iter.next() {
            self.ops_seen += 1;
            if self.ops_seen > MAX_STREAM_OPS || self.out.len() >= MAX_PAGE_IMAGES {
                break;
            }
            match instr {
                TypedInstruction::SaveState(_) => {
                    if stack.len() < MAX_GFX_STACK_DEPTH {
                        stack.push(stack.last().copied().unwrap_or(init_ctm));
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
                    if m.iter().all(|v| v.is_finite())
                        && let Some(top) = stack.last_mut()
                    {
                        *top = mat_mul(m, *top);
                    }
                }
                TypedInstruction::XObject(xobj) => {
                    let ctm = stack.last().copied().unwrap_or(init_ctm);
                    self.visit_xobject(xobj.0, resources, parent_resources, ctm, depth);
                }
                _ => {}
            }
        }
    }

    fn visit_xobject<'a>(
        &mut self,
        name: &Name<'_>,
        resources: &Resources<'a>,
        parent_resources: Option<&Resources<'a>>,
        ctm: [f64; 6],
        depth: usize,
    ) {
        let Some(stream) = resources
            .get_x_object(name)
            .or_else(|| parent_resources.and_then(|p| p.get_x_object(name)))
        else {
            return;
        };
        let subtype = stream.dict().get::<Name<'_>>(b"Subtype");
        if subtype.as_ref().is_some_and(|n| n.as_str() == "Image") {
            let pdf_rect = ctm_unit_bbox(ctm);
            if pdf_rect.width() >= 2.0 && pdf_rect.height() >= 2.0 {
                self.out.push(PageImagePlacement {
                    xobj_name: name.as_ref().to_vec(),
                    rect: self.tf.pdf_rect_to_page(pdf_rect),
                    pdf_rect,
                });
            }
        } else if depth < 6
            && self.form_visits < MAX_FORM_VISITS
            && subtype.as_ref().is_some_and(|n| n.as_str() == "Form")
        {
            self.form_visits += 1;
            let obj_num = stream.dict().obj_id().map(|id| id.obj_number);
            if let Some(num) = obj_num
                && !self.visited.insert(num)
            {
                return;
            }
            if let Ok(decoded) = stream.decoded()
                && decoded.len() <= MAX_FORM_DECODED_BYTES
            {
                let combined = mat_mul(form_stream_matrix(&stream), ctm);
                let local_res = stream
                    .dict()
                    .get::<Dict<'a>>(b"Resources")
                    .map(Resources::new);
                self.walk(
                    TypedIter::new(decoded.as_ref()),
                    local_res.as_ref().unwrap_or(resources),
                    if local_res.is_some() {
                        Some(resources)
                    } else {
                        parent_resources
                    },
                    combined,
                    depth + 1,
                );
            }
            if let Some(num) = obj_num {
                self.visited.remove(&num);
            }
        }
    }
}

pub(crate) fn form_stream_matrix(stream: &hayro_syntax::object::Stream<'_>) -> [f64; 6] {
    let Some(arr) = stream.dict().get::<Array<'_>>(b"Matrix") else {
        return [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    };
    let nums: Vec<f64> = arr
        .iter::<Number>()
        .map(|n| f64::from(n.as_f32()))
        .collect();
    if nums.len() == 6 && nums.iter().all(|v| v.is_finite()) {
        [nums[0], nums[1], nums[2], nums[3], nums[4], nums[5]]
    } else {
        [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]
    }
}

/// Resolve the single ISO 32000-1 §7.7.3.4 effective `/Resources` dictionary for `page_id`
/// (supporting inline, indirect, and inherited `/Pages /Resources` without ancestor-overwrites-page).
pub(crate) fn resolve_effective_page_resources(
    ldoc: &LopdfDoc,
    page_id: ObjectId,
) -> Option<lopdf::Dictionary> {
    let raw = find_inherited_lopdf(ldoc, page_id, b"Resources")?;
    let (_, obj) = ldoc.dereference(&raw).ok()?;
    obj.as_dict().ok().cloned()
}

/// Bounded decompression of a `lopdf::Stream` preventing Flate zip-bomb OOM and never
/// silently passing raw compressed bytes when decoding fails.
pub(crate) fn decompress_stream_bounded(stream: &LopdfStream, max_bytes: usize) -> Option<Vec<u8>> {
    let filters = stream.filters().ok().unwrap_or_default();
    if filters.is_empty() {
        return (stream.content.len() <= max_bytes).then(|| stream.content.clone());
    }
    if filters.len() == 1
        && filters[0] == b"FlateDecode"
        && stream.dict.get(b"DecodeParms").is_err()
    {
        let mut dec = flate2::read::ZlibDecoder::new(stream.content.as_slice());
        let mut out = Vec::new();
        let mut limited = dec.by_ref().take(max_bytes as u64 + 1);
        if limited.read_to_end(&mut out).is_ok() && out.len() <= max_bytes {
            return Some(out);
        }
        return None;
    }
    if stream.content.len() > max_bytes {
        return None;
    }
    let decoded = stream.decompressed_content().ok()?;
    (decoded.len() <= max_bytes).then_some(decoded)
}

/// Read and concatenate `page_id`'s `/Contents` streams with a strict decoded byte ceiling.
pub(crate) fn get_page_content_bounded(
    ldoc: &LopdfDoc,
    page_id: ObjectId,
    max_bytes: usize,
) -> Result<Vec<u8>, PdfError> {
    let Ok(page_dict) = ldoc.get_dictionary(page_id) else {
        return Ok(Vec::new());
    };
    let Ok(contents_obj) = page_dict.get(b"Contents") else {
        return Ok(Vec::new());
    };
    let Ok((_, resolved)) = ldoc.dereference(contents_obj) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    match resolved {
        Object::Stream(s) => {
            let chunk = decompress_stream_bounded(s, max_bytes).ok_or_else(|| {
                PdfError::Invalid("page content stream exceeds safety limit or is corrupt".into())
            })?;
            out.extend_from_slice(&chunk);
        }
        Object::Array(arr) => {
            for item in arr {
                if let Ok((_, Object::Stream(s))) = ldoc.dereference(item) {
                    let rem = max_bytes.saturating_sub(out.len());
                    let chunk = decompress_stream_bounded(s, rem).ok_or_else(|| {
                        PdfError::Invalid(
                            "page content stream exceeds safety limit or is corrupt".into(),
                        )
                    })?;
                    if !out.is_empty() {
                        out.push(b'\n');
                    }
                    out.extend_from_slice(&chunk);
                    if out.len() > max_bytes {
                        return Err(PdfError::Invalid(
                            "page content stream exceeds safety limit".into(),
                        ));
                    }
                }
            }
        }
        _ => {}
    }
    Ok(out)
}

/// Resolve an XObject (or any resource category) name on `page_id` to its indirect [`ObjectId`],
/// supporting inline, indirect, and inherited `/Resources` dictionaries.
pub(crate) fn resolve_page_resource_id(
    ldoc: &LopdfDoc,
    page_id: ObjectId,
    category: &[u8],
    entry_name: &[u8],
) -> Option<ObjectId> {
    let res = resolve_effective_page_resources(ldoc, page_id)?;
    lookup_category_ref(ldoc, &res, category, entry_name)
}

/// Convenience wrapper resolving a page `/XObject` resource name to its indirect [`ObjectId`].
pub(crate) fn resolve_page_xobject_id(
    ldoc: &LopdfDoc,
    page_id: ObjectId,
    xobj_name: &[u8],
) -> Option<ObjectId> {
    resolve_page_resource_id(ldoc, page_id, b"XObject", xobj_name)
}

pub(crate) fn lookup_category_ref(
    ldoc: &LopdfDoc,
    res_dict: &lopdf::Dictionary,
    category: &[u8],
    entry_name: &[u8],
) -> Option<ObjectId> {
    let sub = res_dict.get(category).ok()?;
    let sub_dict = ldoc.dereference(sub).ok()?.1.as_dict().ok()?;
    sub_dict.get(entry_name).and_then(Object::as_reference).ok()
}

/// Collect all existing resource entry names inside `page_id`'s effective `/Resources/<category>`.
pub(crate) fn collect_page_resource_keys(
    ldoc: &LopdfDoc,
    page_id: ObjectId,
    category: &[u8],
) -> BTreeSet<Vec<u8>> {
    let mut keys = BTreeSet::new();
    let Some(res) = resolve_effective_page_resources(ldoc, page_id) else {
        return keys;
    };
    if let Ok(sub) = res.get(category)
        && let Ok((_, obj)) = ldoc.dereference(sub)
        && let Ok(sub_dict) = obj.as_dict()
    {
        for (k, _) in sub_dict.iter() {
            keys.insert(k.clone());
        }
    }
    keys
}

/// Allocate a collision-free PDF resource key starting with `prefix` and absent from `existing`.
pub(crate) fn alloc_unique_resource_name(existing: &mut BTreeSet<Vec<u8>>, prefix: &str) -> String {
    let mut n = 0usize;
    loop {
        let candidate = if n == 0 {
            prefix.to_owned()
        } else {
            format!("{prefix}_{n}")
        };
        if existing.insert(candidate.as_bytes().to_vec()) {
            return candidate;
        }
        n += 1;
    }
}

/// Copy-on-write attachment of a named entry inside `page_id`'s `/Resources/<category>`.
///
/// Resolves inherited `/Resources` first so installing a page-local `/Resources` NEVER
/// shadows or destroys existing fonts/XObjects, and clones indirect/shared `/Resources`
/// and category subdictionaries so sibling pages are never mutated unintentionally.
pub(crate) fn attach_page_resource(
    ldoc: &mut LopdfDoc,
    page_id: ObjectId,
    category: &[u8],
    entry_name: &[u8],
    target_id: ObjectId,
) {
    // 1. Resolve current effective /Resources (inline, indirect, or inherited from /Pages).
    let mut cloned_res = find_inherited_lopdf(ldoc, page_id, b"Resources")
        .and_then(|r| ldoc.dereference(&r).ok().map(|(_, o)| o.clone()))
        .and_then(|o| o.as_dict().ok().cloned())
        .unwrap_or_else(|| dictionary! {});

    // 2. Clone the target category subdictionary copy-on-write (resolving indirect subdicts).
    let mut cloned_sub = cloned_res
        .get(category)
        .ok()
        .and_then(|s| ldoc.dereference(s).ok().map(|(_, o)| o.clone()))
        .and_then(|o| o.as_dict().ok().cloned())
        .unwrap_or_default();

    cloned_sub.set(entry_name, Object::Reference(target_id));
    cloned_res.set(category, Object::Dictionary(cloned_sub));

    // 3. Store cloned /Resources on this page dictionary only (never mutating shared indirect dicts).
    if let Ok(page_dict) = ldoc.get_dictionary_mut(page_id) {
        page_dict.set("Resources", Object::Dictionary(cloned_res));
    }
}

/// Multiply two PDF 2D affine matrices (`a * b`).
pub(crate) fn mat_mul(a: [f64; 6], b: [f64; 6]) -> [f64; 6] {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}

/// Transform a 2D point `(x, y)` by affine matrix `m`.
pub(crate) fn mat_pt(m: [f64; 6], x: f64, y: f64) -> (f64, f64) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

/// Compute the axis-aligned [`PdfRect`] of the unit square `[0,1]^2` under matrix `m`.
pub(crate) fn ctm_unit_bbox(m: [f64; 6]) -> PdfRect {
    rect_from_corners(m, 0.0, 0.0, 1.0, 1.0)
}

/// Compute the axis-aligned [`PdfRect`] of `[x0, x1] x [y0, y1]` under affine matrix `m`.
pub(crate) fn rect_from_corners(m: [f64; 6], x0: f64, y0: f64, x1: f64, y1: f64) -> PdfRect {
    let pts = [
        mat_pt(m, x0, y0),
        mat_pt(m, x1, y0),
        mat_pt(m, x1, y1),
        mat_pt(m, x0, y1),
    ];
    let rx0 = pts.iter().map(|p| p.0).fold(f64::INFINITY, f64::min) as f32;
    let ry0 = pts.iter().map(|p| p.1).fold(f64::INFINITY, f64::min) as f32;
    let rx1 = pts.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max) as f32;
    let ry1 = pts.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max) as f32;
    PdfRect::new(rx0, ry0, rx1, ry1)
}

/// Extract a finite numeric PDF operand as `f64` (sanitizing `NaN`/`Inf` to `0.0`).
pub(crate) fn num(obj: &Object) -> f64 {
    match obj {
        Object::Integer(i) => *i as f64,
        Object::Real(f) if f.is_finite() => f64::from(*f),
        _ => 0.0,
    }
}

/// Extract 6 numeric PDF operands as an affine matrix `[a, b, c, d, e, f]`.
pub(crate) fn nums6(ops: &[Object]) -> [f64; 6] {
    [
        num(&ops[0]),
        num(&ops[1]),
        num(&ops[2]),
        num(&ops[3]),
        num(&ops[4]),
        num(&ops[5]),
    ]
}
