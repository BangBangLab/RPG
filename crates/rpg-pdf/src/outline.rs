//! Lazy PDF bookmark / outline tree and Named Destinations (`/Names -> /Dests`
//! and `/Dests` dictionary) extraction with cycle, depth, and node/entry-scan DoS caps.

use crate::pdf_util::decode_pdf_text_string;
use hayro_syntax::Pdf;
use hayro_syntax::object::{
    Array, Dict, MaybeRef, Name, Object, ObjectIdentifier, String as PdfString,
};
use rpg_model::{OutlineNode, PageIndex, PageMetrics, PdfPoint, PdfRect, Rotation};
use std::collections::{HashMap, HashSet};

const MAX_OUTLINE_DEPTH: usize = 64;
const MAX_OUTLINE_NODES: usize = 20_000;
const MAX_DEST_TREE_DEPTH: usize = 64;
const MAX_DEST_NODES_VISITED: usize = 20_000;
const MAX_NAMED_DESTS: usize = 50_000;

/// Resolved internal destination map keyed by raw PDF destination name bytes.
pub(crate) type NamedDestMap = HashMap<Vec<u8>, (PageIndex, Option<f32>)>;

struct NameTreeWalkState<'a> {
    pdf: &'a Pdf,
    page_map: &'a HashMap<ObjectIdentifier, PageIndex>,
    metrics: &'a [PageMetrics],
    visited: HashSet<ObjectIdentifier>,
    nodes_visited: usize,
    entries_scanned: usize,
    out: NamedDestMap,
}

struct OutlineWalkState<'a> {
    pdf: &'a Pdf,
    page_map: &'a HashMap<ObjectIdentifier, PageIndex>,
    named_dests: &'a NamedDestMap,
    metrics: &'a [PageMetrics],
    visited: HashSet<ObjectIdentifier>,
    total_nodes: usize,
}

/// Build a cached map from indirect Page `ObjectIdentifier` to zero-based `PageIndex`.
pub(crate) fn build_page_object_map(pdf: &Pdf) -> HashMap<ObjectIdentifier, PageIndex> {
    let mut map = HashMap::with_capacity(pdf.pages().len());
    for (i, page) in pdf.pages().iter().enumerate() {
        if let Some(id) = page.raw().obj_id() {
            map.insert(id, PageIndex(i as u32));
        }
    }
    map
}

/// Extract all Named Destinations from both Catalog `/Dests` (PDF 1.1 dict)
/// and Catalog `/Names -> /Dests` (PDF 1.2+ name tree).
pub(crate) fn extract_named_dests(
    pdf: &Pdf,
    page_map: &HashMap<ObjectIdentifier, PageIndex>,
    metrics: &[PageMetrics],
) -> NamedDestMap {
    let mut state = NameTreeWalkState {
        pdf,
        page_map,
        metrics,
        visited: HashSet::new(),
        nodes_visited: 0,
        entries_scanned: 0,
        out: NamedDestMap::new(),
    };
    let xref = pdf.xref();
    let Some(catalog) = xref.get::<Dict<'_>>(xref.root_id()) else {
        return state.out;
    };

    // 1. PDF 1.1 Catalog `/Dests` dictionary.
    if let Some(dests_dict) = catalog.get::<Dict<'_>>(b"Dests") {
        for key in dests_dict.keys() {
            if state.entries_scanned >= MAX_NAMED_DESTS || state.out.len() >= MAX_NAMED_DESTS {
                break;
            }
            state.entries_scanned += 1;
            if let Some(resolved) =
                resolve_named_dest_entry_from_dict(&dests_dict, key.as_ref(), page_map, metrics)
            {
                state.out.insert(key.as_ref().to_vec(), resolved);
            }
        }
    }

    // 2. PDF 1.2+ Catalog `/Names -> /Dests` Name Tree.
    // Track cycle visits strictly by explicit indirect ObjRef (never `Dict::obj_id()`, which
    // inherits the parent indirect ID on inline dicts and would silently drop direct `/Kids`).
    if let Some(names_dict) = catalog.get::<Dict<'_>>(b"Names")
        && let Some(dests_tree) = names_dict.get::<Dict<'_>>(b"Dests")
    {
        let root_ref = names_dict.get_ref(b"Dests").map(Into::into);
        walk_name_tree(&dests_tree, root_ref, 0, &mut state);
    }

    state.out
}

fn resolve_named_dest_entry_from_dict(
    dict: &Dict<'_>,
    key: &[u8],
    page_map: &HashMap<ObjectIdentifier, PageIndex>,
    metrics: &[PageMetrics],
) -> Option<(PageIndex, Option<f32>)> {
    if let Some(arr) = dict.get::<Array<'_>>(key) {
        let (p, y) = parse_dest_array(&arr, page_map, metrics);
        return p.map(|page| (page, y));
    }
    if let Some(sub) = dict.get::<Dict<'_>>(key)
        && let Some(arr) = sub.get::<Array<'_>>(b"D")
    {
        let (p, y) = parse_dest_array(&arr, page_map, metrics);
        return p.map(|page| (page, y));
    }
    None
}

fn walk_name_tree(
    node: &Dict<'_>,
    indirect_id: Option<ObjectIdentifier>,
    depth: usize,
    state: &mut NameTreeWalkState<'_>,
) {
    if depth >= MAX_DEST_TREE_DEPTH
        || state.nodes_visited >= MAX_DEST_NODES_VISITED
        || state.entries_scanned >= MAX_NAMED_DESTS
        || state.out.len() >= MAX_NAMED_DESTS
    {
        return;
    }
    if let Some(id) = indirect_id
        && !state.visited.insert(id)
    {
        return;
    }
    state.nodes_visited += 1;

    if let Some(names_arr) = node.get::<Array<'_>>(b"Names") {
        let mut iter = names_arr.raw_iter();
        while let (Some(k_item), Some(v_item)) = (iter.next(), iter.next()) {
            if state.entries_scanned >= MAX_NAMED_DESTS || state.out.len() >= MAX_NAMED_DESTS {
                break;
            }
            state.entries_scanned += 1;
            let key_bytes = match k_item {
                MaybeRef::NotRef(Object::String(s)) => Some(s.as_bytes().to_vec()),
                MaybeRef::Ref(r) => state
                    .pdf
                    .xref()
                    .get::<PdfString<'_>>(r.into())
                    .map(|s| s.as_bytes().to_vec()),
                _ => None,
            };
            let Some(key_bytes) = key_bytes else {
                continue;
            };
            if let Some(target) =
                resolve_dest_object(state.pdf, v_item, state.page_map, state.metrics)
            {
                state.out.insert(key_bytes, target);
            }
        }
    }

    if let Some(kids_arr) = node.get::<Array<'_>>(b"Kids") {
        for kid in kids_arr.raw_iter() {
            if state.nodes_visited >= MAX_DEST_NODES_VISITED
                || state.entries_scanned >= MAX_NAMED_DESTS
                || state.out.len() >= MAX_NAMED_DESTS
            {
                break;
            }
            match kid {
                MaybeRef::Ref(r) => {
                    let id: ObjectIdentifier = r.into();
                    if let Some(kid_dict) = state.pdf.xref().get::<Dict<'_>>(id) {
                        walk_name_tree(&kid_dict, Some(id), depth + 1, state);
                    }
                }
                MaybeRef::NotRef(Object::Dict(kid_dict)) => {
                    walk_name_tree(&kid_dict, None, depth + 1, state);
                }
                _ => {}
            }
        }
    }
}

fn resolve_dest_object(
    pdf: &Pdf,
    item: MaybeRef<Object<'_>>,
    page_map: &HashMap<ObjectIdentifier, PageIndex>,
    metrics: &[PageMetrics],
) -> Option<(PageIndex, Option<f32>)> {
    match item {
        MaybeRef::NotRef(Object::Array(arr)) => {
            let (p, y) = parse_dest_array(&arr, page_map, metrics);
            p.map(|page| (page, y))
        }
        MaybeRef::NotRef(Object::Dict(d)) => d.get::<Array<'_>>(b"D").and_then(|arr| {
            let (p, y) = parse_dest_array(&arr, page_map, metrics);
            p.map(|page| (page, y))
        }),
        MaybeRef::Ref(r) => {
            let id: ObjectIdentifier = r.into();
            if let Some(arr) = pdf.xref().get::<Array<'_>>(id) {
                let (p, y) = parse_dest_array(&arr, page_map, metrics);
                return p.map(|page| (page, y));
            }
            if let Some(d) = pdf.xref().get::<Dict<'_>>(id)
                && let Some(arr) = d.get::<Array<'_>>(b"D")
            {
                let (p, y) = parse_dest_array(&arr, page_map, metrics);
                return p.map(|page| (page, y));
            }
            None
        }
        _ => None,
    }
}

/// Extract the `/Outlines` bookmark tree from `pdf`, resolving direct and named targets.
pub(crate) fn extract_outline(
    pdf: &Pdf,
    page_map: &HashMap<ObjectIdentifier, PageIndex>,
    named_dests: &NamedDestMap,
    metrics: &[PageMetrics],
) -> Vec<OutlineNode> {
    let xref = pdf.xref();
    let Some(catalog) = xref.get::<Dict<'_>>(xref.root_id()) else {
        return Vec::new();
    };
    let Some(outlines) = catalog.get::<Dict<'_>>(b"Outlines") else {
        return Vec::new();
    };
    let Some(first_ref) = outlines.get_ref(b"First") else {
        return Vec::new();
    };

    let mut state = OutlineWalkState {
        pdf,
        page_map,
        named_dests,
        metrics,
        visited: HashSet::new(),
        total_nodes: 0,
    };
    walk_siblings(first_ref.into(), 0, &mut state)
}

fn walk_siblings(
    start: ObjectIdentifier,
    depth: usize,
    state: &mut OutlineWalkState<'_>,
) -> Vec<OutlineNode> {
    if depth >= MAX_OUTLINE_DEPTH || state.total_nodes >= MAX_OUTLINE_NODES {
        return Vec::new();
    }

    let mut nodes = Vec::new();
    let mut current = Some(start);
    while let Some(id) = current {
        if state.total_nodes >= MAX_OUTLINE_NODES || !state.visited.insert(id) {
            break;
        }
        let Some(dict) = state.pdf.xref().get::<Dict<'_>>(id) else {
            break;
        };
        state.total_nodes += 1;

        let title = dict
            .get::<PdfString<'_>>(b"Title")
            .map(|s| decode_pdf_text_string(s.as_bytes()))
            .unwrap_or_default();

        let (target_page, target_y) = resolve_destination_lazy(
            &dict,
            || state.page_map,
            || state.named_dests,
            state.metrics,
        );

        let children = dict
            .get_ref(b"First")
            .map(|child_ref| walk_siblings(child_ref.into(), depth + 1, state))
            .unwrap_or_default();

        nodes.push(OutlineNode {
            title,
            target_page,
            target_y,
            children,
        });

        current = dict.get_ref(b"Next").map(Into::into);
    }
    nodes
}

fn lookup_dest_field_lazy<'a>(
    dict: &Dict<'_>,
    key: &[u8],
    get_page_map: &impl Fn() -> &'a HashMap<ObjectIdentifier, PageIndex>,
    get_named_dests: &impl Fn() -> &'a NamedDestMap,
    metrics: &[PageMetrics],
) -> (Option<PageIndex>, Option<f32>) {
    if let Some(dest_arr) = dict.get::<Array<'_>>(key) {
        return parse_dest_array(&dest_arr, get_page_map(), metrics);
    }
    if let Some(dest_str) = dict.get::<PdfString<'_>>(key)
        && let Some(&(page, top)) = get_named_dests().get(dest_str.as_bytes())
    {
        return (Some(page), top);
    }
    if let Some(dest_name) = dict.get::<Name<'_>>(key)
        && let Some(&(page, top)) = get_named_dests().get(dest_name.as_ref())
    {
        return (Some(page), top);
    }
    (None, None)
}

/// Resolve `/Dest` or `/A /GoTo /D`, invoking `get_page_map` / `get_named_dests` only when needed.
pub(crate) fn resolve_destination_lazy<'a>(
    dict: &Dict<'_>,
    get_page_map: impl Fn() -> &'a HashMap<ObjectIdentifier, PageIndex>,
    get_named_dests: impl Fn() -> &'a NamedDestMap,
    metrics: &[PageMetrics],
) -> (Option<PageIndex>, Option<f32>) {
    let direct = lookup_dest_field_lazy(dict, b"Dest", &get_page_map, &get_named_dests, metrics);
    if direct.0.is_some() {
        return direct;
    }
    if let Some(action) = dict.get::<Dict<'_>>(b"A")
        && action
            .get::<Name<'_>>(b"S")
            .is_some_and(|n| n.as_str() == "GoTo")
    {
        return lookup_dest_field_lazy(&action, b"D", &get_page_map, &get_named_dests, metrics);
    }
    (None, None)
}

fn object_as_f32(obj: Option<Object<'_>>) -> Option<f32> {
    match obj {
        Some(Object::Number(n)) => {
            let v = n.as_f32();
            v.is_finite().then_some(v)
        }
        _ => None,
    }
}

pub(crate) fn parse_dest_array(
    arr: &Array<'_>,
    page_map: &HashMap<ObjectIdentifier, PageIndex>,
    metrics: &[PageMetrics],
) -> (Option<PageIndex>, Option<f32>) {
    let mut raw = arr.raw_iter();
    let page_idx = match raw.next() {
        Some(MaybeRef::Ref(r)) => page_map.get(&r.into()).copied(),
        Some(MaybeRef::NotRef(Object::Number(n))) => {
            let v = n.as_f64();
            if v.is_finite() {
                let idx = v.round() as i64;
                if idx >= 0 && (idx as usize) < metrics.len() {
                    Some(PageIndex(idx as u32))
                } else {
                    None
                }
            } else {
                None
            }
        }
        _ => None,
    };

    let Some(page) = page_idx else {
        return (None, None);
    };
    let Some(pm) = metrics.get(page.as_usize()) else {
        return (Some(page), None);
    };

    let mut flex = arr.flex_iter();
    let _ = flex.next::<Object<'_>>();
    let kind = flex.next::<Name<'_>>();
    let target_y = match kind.as_ref().map(|n| n.as_str()) {
        Some("XYZ") => {
            let x = object_as_f32(flex.next::<Object<'_>>());
            let y = object_as_f32(flex.next::<Object<'_>>());
            project_dest_axis_y(*pm, x, y)
        }
        Some("FitH" | "FitBH") => {
            let y = object_as_f32(flex.next::<Object<'_>>());
            project_dest_axis_y(*pm, None, y)
        }
        Some("FitV" | "FitBV") => {
            let x = object_as_f32(flex.next::<Object<'_>>());
            project_dest_axis_y(*pm, x, None)
        }
        Some("FitR") => {
            let left = object_as_f32(flex.next::<Object<'_>>());
            let bottom = object_as_f32(flex.next::<Object<'_>>());
            let right = object_as_f32(flex.next::<Object<'_>>());
            let top = object_as_f32(flex.next::<Object<'_>>());
            if let (Some(l), Some(b), Some(r), Some(t)) = (left, bottom, right, top) {
                let pr = pm.transform().pdf_rect_to_page(PdfRect::new(l, b, r, t));
                pr.y0.is_finite().then(|| pr.y0.clamp(0.0, pm.height_pt))
            } else {
                None
            }
        }
        _ => None,
    };

    (Some(page), target_y)
}

/// Project PDF destination `(opt_x, opt_y)` to display `target_y` ONLY when the PDF axis
/// corresponding to display-Y is specified (`opt_y` for 0°/180°, `opt_x` for 90°/270°).
fn project_dest_axis_y(pm: PageMetrics, opt_x: Option<f32>, opt_y: Option<f32>) -> Option<f32> {
    let has_display_y_axis = match pm.rotation {
        Rotation::Deg0 | Rotation::Deg180 => opt_y.is_some(),
        Rotation::Deg90 | Rotation::Deg270 => opt_x.is_some(),
    };
    if !has_display_y_axis {
        return None;
    }
    let pdf_pt = PdfPoint::new(
        opt_x.unwrap_or(pm.crop_box.x0),
        opt_y.unwrap_or(pm.crop_box.y1),
    );
    let pt = pm.transform().pdf_to_page(pdf_pt);
    pt.y.is_finite().then(|| pt.y.clamp(0.0, pm.height_pt))
}
