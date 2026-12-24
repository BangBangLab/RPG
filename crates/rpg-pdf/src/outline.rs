//! Lazy PDF bookmark / outline tree extraction with cycle and depth protection.

use crate::pdf_util::decode_pdf_text_string;
use hayro_syntax::Pdf;
use hayro_syntax::object::{Array, Dict, Name, Object, ObjectIdentifier, String as PdfString};
use rpg_model::{OutlineNode, PageIndex, PageMetrics, PdfPoint};
use std::collections::{HashMap, HashSet};

const MAX_OUTLINE_DEPTH: usize = 64;
const MAX_OUTLINE_NODES: usize = 20_000;

/// Extract the `/Outlines` bookmark tree from `pdf`, resolving internal page targets.
pub(crate) fn extract_outline(pdf: &Pdf, metrics: &[PageMetrics]) -> Vec<OutlineNode> {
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

    let page_map = build_page_object_map(pdf);
    let mut visited = HashSet::new();
    let mut total_nodes = 0usize;
    walk_siblings(
        pdf,
        &page_map,
        metrics,
        first_ref.into(),
        0,
        &mut visited,
        &mut total_nodes,
    )
}

pub(crate) fn build_page_object_map(pdf: &Pdf) -> HashMap<ObjectIdentifier, PageIndex> {
    let mut map = HashMap::with_capacity(pdf.pages().len());
    for (i, page) in pdf.pages().iter().enumerate() {
        if let Some(id) = page.raw().obj_id() {
            map.insert(id, PageIndex(i as u32));
        }
    }
    map
}

fn walk_siblings(
    pdf: &Pdf,
    page_map: &HashMap<ObjectIdentifier, PageIndex>,
    metrics: &[PageMetrics],
    start: ObjectIdentifier,
    depth: usize,
    visited: &mut HashSet<ObjectIdentifier>,
    total_nodes: &mut usize,
) -> Vec<OutlineNode> {
    if depth >= MAX_OUTLINE_DEPTH || *total_nodes >= MAX_OUTLINE_NODES {
        return Vec::new();
    }

    let mut nodes = Vec::new();
    let mut current = Some(start);
    while let Some(id) = current {
        if *total_nodes >= MAX_OUTLINE_NODES || !visited.insert(id) {
            break;
        }
        let Some(dict) = pdf.xref().get::<Dict<'_>>(id) else {
            break;
        };
        *total_nodes += 1;

        let title = dict
            .get::<PdfString<'_>>(b"Title")
            .map(|s| decode_pdf_text_string(s.as_bytes()))
            .unwrap_or_default();

        let (target_page, target_y) = resolve_destination(&dict, page_map, metrics);

        let children = dict
            .get_ref(b"First")
            .map(|child_ref| {
                walk_siblings(
                    pdf,
                    page_map,
                    metrics,
                    child_ref.into(),
                    depth + 1,
                    visited,
                    total_nodes,
                )
            })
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

pub(crate) fn resolve_destination(
    dict: &Dict<'_>,
    page_map: &HashMap<ObjectIdentifier, PageIndex>,
    metrics: &[PageMetrics],
) -> (Option<PageIndex>, Option<f32>) {
    if let Some(dest_arr) = dict.get::<Array<'_>>(b"Dest") {
        return parse_dest_array(&dest_arr, page_map, metrics);
    }
    if let Some(action) = dict.get::<Dict<'_>>(b"A")
        && action
            .get::<Name<'_>>(b"S")
            .is_some_and(|n| n.as_str() == "GoTo")
        && let Some(dest_arr) = action.get::<Array<'_>>(b"D")
    {
        return parse_dest_array(&dest_arr, page_map, metrics);
    }
    (None, None)
}

pub(crate) fn parse_dest_array(
    arr: &Array<'_>,
    page_map: &HashMap<ObjectIdentifier, PageIndex>,
    metrics: &[PageMetrics],
) -> (Option<PageIndex>, Option<f32>) {
    let mut raw = arr.raw_iter();
    let first = raw.next();
    let page_idx = match first {
        Some(hayro_syntax::object::MaybeRef::Ref(r)) => page_map.get(&r.into()).copied(),
        Some(hayro_syntax::object::MaybeRef::NotRef(Object::Number(n))) => {
            let idx = n.as_f64().round() as i32;
            if idx >= 0 && (idx as usize) < metrics.len() {
                Some(PageIndex(idx as u32))
            } else {
                None
            }
        }
        _ => None,
    };

    let Some(page) = page_idx else {
        return (None, None);
    };

    let mut flex = arr.flex_iter();
    let _ = flex.next::<Object<'_>>();
    let kind = flex.next::<Name<'_>>();
    let top_pdf_y = match kind.as_ref().map(|n| n.as_str()) {
        Some("XYZ") => {
            let _x = flex.next::<Object<'_>>();
            flex.next::<f32>()
        }
        Some("FitH" | "FitBH") => flex.next::<f32>(),
        _ => None,
    };

    let target_y = top_pdf_y.and_then(|pdf_y| {
        let pm = metrics.get(page.as_usize())?;
        let pt = pm
            .transform()
            .pdf_to_page(PdfPoint::new(pm.crop_box.x0, pdf_y));
        Some(pt.y.clamp(0.0, pm.height_pt))
    });

    (Some(page), target_y)
}
