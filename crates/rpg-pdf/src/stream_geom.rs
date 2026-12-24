//! Shared PDF content-stream graphics state, affine matrix geometry, O(1)
//! per-page image placement discovery, and copy-on-write page resource helpers
//! reused across `redact` and `content_edit` with zero duplication.

use crate::document::PdfDocument;
use crate::error::PdfError;
use crate::pdf_util::find_inherited_lopdf;
use hayro_syntax::content::ops::TypedInstruction;
use hayro_syntax::object::Name;
use lopdf::{Document as LopdfDoc, Object, ObjectId, dictionary};
use rpg_model::{PageIndex, PageRect, PdfRect};
use std::collections::BTreeSet;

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
/// without parsing the rest of the PDF (handles inline, indirect, and inherited `/Resources`).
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

    let resources = raw_page.resources();
    let mut stack: Vec<[f64; 6]> = vec![[1.0, 0.0, 0.0, 1.0, 0.0, 0.0]];
    let mut out = Vec::new();

    let mut iter = raw_page.typed_operations();
    while let Some(instr) = iter.next() {
        match instr {
            TypedInstruction::SaveState(_) => {
                let top = stack
                    .last()
                    .copied()
                    .unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
                stack.push(top);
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
                    *top = mat_mul(m, *top);
                }
            }
            TypedInstruction::XObject(xobj) => {
                if let Some(stream) = resources.get_x_object(xobj.0) {
                    let is_img = stream
                        .dict()
                        .get::<Name<'_>>(b"Subtype")
                        .is_some_and(|n| n.as_str() == "Image");
                    if is_img {
                        let ctm = stack
                            .last()
                            .copied()
                            .unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
                        let pdf_rect = ctm_unit_bbox(ctm);
                        if pdf_rect.width() >= 2.0 && pdf_rect.height() >= 2.0 {
                            out.push(PageImagePlacement {
                                xobj_name: xobj.0.as_ref().to_vec(),
                                rect: tf.pdf_rect_to_page(pdf_rect),
                                pdf_rect,
                            });
                        }
                    }
                }
            }
            _ => {}
        }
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
    let (inline_res, res_ids) = ldoc.get_page_resources(page_id).ok()?;
    if let Some(res) = inline_res
        && let Some(id) = lookup_category_ref(ldoc, res, category, entry_name)
    {
        return Some(id);
    }
    for rid in res_ids {
        if let Ok(res) = ldoc.get_dictionary(rid)
            && let Some(id) = lookup_category_ref(ldoc, res, category, entry_name)
        {
            return Some(id);
        }
    }
    None
}

/// Convenience wrapper resolving a page `/XObject` resource name to its indirect [`ObjectId`].
pub(crate) fn resolve_page_xobject_id(
    ldoc: &LopdfDoc,
    page_id: ObjectId,
    xobj_name: &[u8],
) -> Option<ObjectId> {
    resolve_page_resource_id(ldoc, page_id, b"XObject", xobj_name)
}

fn lookup_category_ref(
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
    let Ok((inline_res, res_ids)) = ldoc.get_page_resources(page_id) else {
        return keys;
    };
    let mut visit = |res: &lopdf::Dictionary| {
        if let Ok(sub) = res.get(category)
            && let Ok((_, obj)) = ldoc.dereference(sub)
            && let Ok(sub_dict) = obj.as_dict()
        {
            for (k, _) in sub_dict.iter() {
                keys.insert(k.clone());
            }
        }
    };
    if let Some(res) = inline_res {
        visit(res);
    }
    for rid in res_ids {
        if let Ok(res) = ldoc.get_dictionary(rid) {
            visit(res);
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

/// Extract a numeric PDF operand as `f64`.
pub(crate) fn num(obj: &Object) -> f64 {
    match obj {
        Object::Integer(i) => *i as f64,
        Object::Real(f) => f64::from(*f),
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
