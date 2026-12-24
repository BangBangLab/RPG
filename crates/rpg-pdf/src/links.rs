//! Per-page interactive link annotation extraction with lazy destination map evaluation.

use crate::outline::{NamedDestMap, resolve_destination_lazy};
use crate::pdf_util::{decode_pdf_text_string, hayro_rect_to_pdf};
use hayro_syntax::Pdf;
use hayro_syntax::object::{
    Array, Dict, Name, ObjectIdentifier, Rect as HayroRect, String as PdfString,
};
use rpg_model::{LinkTarget, PageIndex, PageLink, PageMetrics};
use std::collections::HashMap;

/// Extract internal (`/GoTo`, `/Dest`, named destinations) and external (`/URI`) links on `page`.
///
/// Bails out immediately when the page has no `/Annots` and evaluates `get_page_map` /
/// `get_named_dests` lazily only when an internal or named link destination is present.
pub(crate) fn extract_page_links<'a>(
    pdf: &Pdf,
    page: PageIndex,
    get_page_map: impl Fn() -> &'a HashMap<ObjectIdentifier, PageIndex>,
    get_named_dests: impl Fn() -> &'a NamedDestMap,
    all_metrics: &[PageMetrics],
) -> Vec<PageLink> {
    let Some(metrics) = all_metrics.get(page.as_usize()) else {
        return Vec::new();
    };
    let Some(raw_page) = pdf.pages().get(page.as_usize()) else {
        return Vec::new();
    };
    let Some(annots) = raw_page.raw().get::<Array<'_>>(b"Annots") else {
        return Vec::new();
    };

    let transform = metrics.transform();
    let mut links = Vec::new();

    for annot in annots.filter_iter::<Dict<'_>>() {
        if !annot
            .get::<Name<'_>>(b"Subtype")
            .is_some_and(|n| n.as_str() == "Link")
        {
            continue;
        }
        let Some(rect) = annot.get::<HayroRect>(b"Rect") else {
            continue;
        };
        let page_rect = transform.pdf_rect_to_page(hayro_rect_to_pdf(rect));

        if let Some(action) = annot.get::<Dict<'_>>(b"A")
            && action
                .get::<Name<'_>>(b"S")
                .is_some_and(|n| n.as_str() == "URI")
            && let Some(uri) = action.get::<PdfString<'_>>(b"URI")
        {
            let uri_str = decode_pdf_text_string(uri.as_bytes());
            if !uri_str.trim().is_empty() {
                links.push(PageLink {
                    rect: page_rect,
                    target: LinkTarget::Uri(uri_str),
                });
                continue;
            }
        }

        let (target_page, top) =
            resolve_destination_lazy(&annot, &get_page_map, &get_named_dests, all_metrics);
        if let Some(target_page) = target_page {
            links.push(PageLink {
                rect: page_rect,
                target: LinkTarget::Page {
                    page: target_page,
                    top,
                },
            });
        }
    }

    links
}
