//! Prohibited features, Form XObject recursion, actions, LZW, transparency, and attachments
//! checks for the ISO 19005 PDF/A preflight auditor.

use crate::document::PdfDocument;
use crate::pdfa_xmp::push_check;
use hayro_syntax::object::{Array, Dict, Name, Object, Stream};
use rpg_model::{PdfACheckItem, PdfACheckSeverity, PdfALevel};
use std::collections::HashSet;

pub(crate) const MAX_AUDIT_PAGES: usize = 500;
const MAX_FORM_DEPTH: usize = 8;

#[derive(Default)]
struct ProhibitedCounts {
    bad_actions: Vec<String>,
    lzw_hits: usize,
    interpolate_hits: usize,
    transparency_hits: usize,
    missing_ap_annots: usize,
    banned_annots: Vec<String>,
    file_attach_annots: usize,
}

/// Audit prohibited actions, embedded files, streams, images, transparency, and annotations
/// recursively through Page resources and nested Form XObjects.
#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
pub(crate) fn audit_prohibited_features(
    doc: &PdfDocument,
    target: PdfALevel,
    xmp_conformance: Option<&str>,
    checks: &mut Vec<PdfACheckItem>,
) {
    let xref = doc.syntax().xref();
    let Some(catalog) = xref.get::<Dict<'_>>(xref.root_id()) else {
        return;
    };

    let mut counts = ProhibitedCounts::default();
    if let Some(action) = catalog.get::<Dict<'_>>(b"OpenAction") {
        check_action_chain(&action, "Catalog /OpenAction", &mut counts.bad_actions, 0);
    }
    if catalog.contains_key(b"AA") {
        counts.bad_actions.push("Catalog /AA".into());
    }
    if let Some(names) = catalog.get::<Dict<'_>>(b"Names")
        && names.contains_key(b"JavaScript")
    {
        counts.bad_actions.push("Catalog /Names /JavaScript".into());
    }

    let has_embedded = catalog
        .get::<Dict<'_>>(b"Names")
        .is_some_and(|n| n.contains_key(b"EmbeddedFiles"))
        || catalog.contains_key(b"AF");

    if has_embedded {
        if !target.allows_embedded_files() {
            push_check(
                checks,
                "ISO 19005 §6.8",
                "Attachments",
                PdfACheckSeverity::Fail,
                format!("Embedded files are prohibited in {}", target.label()),
                Some("Catalog".into()),
            );
        } else if target == PdfALevel::A4
            && !xmp_conformance.is_some_and(|c| c.eq_ignore_ascii_case("F"))
        {
            push_check(
                checks,
                "ISO 19005-4 §6.9",
                "Attachments",
                PdfACheckSeverity::Fail,
                "PDF/A-4 with arbitrary embedded files requires pdfaid:conformance=\"F\" (PDF/A-4f)",
                Some("Catalog /AF".into()),
            );
        } else {
            push_check(
                checks,
                "ISO 19005 §6.8",
                "Attachments",
                PdfACheckSeverity::Pass,
                format!(
                    "Associated embedded files permitted under {}",
                    target.label()
                ),
                Some("Catalog /AF".into()),
            );
        }
    }

    let mut visited_forms: HashSet<u32> = HashSet::new();
    let total_pages = doc.syntax().pages().len();
    for (page_idx, page) in doc
        .syntax()
        .pages()
        .iter()
        .take(MAX_AUDIT_PAGES)
        .enumerate()
    {
        let raw = page.raw();
        if raw.contains_key(b"AA") {
            counts
                .bad_actions
                .push(format!("Page {} /AA", page_idx + 1));
        }
        // Check page /Contents streams for LZWDecode.
        check_page_contents_lzw(raw, &mut counts);

        // Check page-level transparency /Group << /S /Transparency >> for PDF/A-1.
        if !target.allows_transparency()
            && let Some(group) = raw.get::<Dict<'_>>(b"Group")
            && group
                .get::<Name<'_>>(b"S")
                .is_some_and(|n| n.as_ref() == b"Transparency")
        {
            counts.transparency_hits += 1;
        }

        scan_resources_dict(
            &page.resources().x_objects,
            &page.resources().ext_g_states,
            target,
            &mut visited_forms,
            &mut counts,
            0,
        );

        if let Some(annots) = raw.get::<Array<'_>>(b"Annots") {
            for annot in annots.iter::<Dict<'_>>() {
                scan_annotation(page_idx, &annot, target, &mut counts);
            }
        }
    }

    if total_pages > MAX_AUDIT_PAGES {
        push_check(
            checks,
            "ISO 19005 Audit Scope",
            "Structure",
            PdfACheckSeverity::Warning,
            format!(
                "Preflight inspected first {MAX_AUDIT_PAGES} of {total_pages} pages (remaining pages unaudited)"
            ),
            None,
        );
    }

    emit_summary(checks, target, &counts);
}

fn scan_resources_dict(
    xobjs: &Dict<'_>,
    gstates: &Dict<'_>,
    target: PdfALevel,
    visited_forms: &mut HashSet<u32>,
    counts: &mut ProhibitedCounts,
    depth: usize,
) {
    if depth > MAX_FORM_DEPTH {
        return;
    }
    for (name, _) in xobjs.entries() {
        let Some(stream) = xobjs.get::<Stream<'_>>(name.as_ref()) else {
            continue;
        };
        let d = stream.dict();
        if uses_lzw_filter(d) {
            counts.lzw_hits += 1;
        }
        match d.get::<Name<'_>>(b"Subtype").as_ref().map(|n| n.as_ref()) {
            Some(b"Image") => {
                if d.get::<bool>(b"Interpolate") == Some(true) {
                    counts.interpolate_hits += 1;
                }
                if !target.allows_transparency() && d.contains_key(b"SMask") {
                    counts.transparency_hits += 1;
                }
            }
            Some(b"Form") => {
                let oid = stream.obj_id().obj_number;
                if !visited_forms.insert(oid) {
                    continue;
                }
                if !target.allows_transparency()
                    && let Some(group) = d.get::<Dict<'_>>(b"Group")
                    && group
                        .get::<Name<'_>>(b"S")
                        .is_some_and(|n| n.as_ref() == b"Transparency")
                {
                    counts.transparency_hits += 1;
                }
                if let Some(res) = d.get::<Dict<'_>>(b"Resources") {
                    let sub_x = res.get::<Dict<'_>>(b"XObject").unwrap_or_default();
                    let sub_g = res.get::<Dict<'_>>(b"ExtGState").unwrap_or_default();
                    scan_resources_dict(&sub_x, &sub_g, target, visited_forms, counts, depth + 1);
                }
            }
            _ => {}
        }
    }

    if !target.allows_transparency() {
        for (name, _) in gstates.entries() {
            let Some(gs) = gstates.get::<Dict<'_>>(name.as_ref()) else {
                continue;
            };
            if gs.get::<f32>(b"CA").is_some_and(|a| a < 0.999)
                || gs.get::<f32>(b"ca").is_some_and(|a| a < 0.999)
                || gs
                    .get::<Name<'_>>(b"BM")
                    .is_some_and(|bm| bm.as_ref() != b"Normal" && bm.as_ref() != b"Compatible")
                || (gs.contains_key(b"SMask")
                    && !gs
                        .get::<Name<'_>>(b"SMask")
                        .is_some_and(|n| n.as_ref() == b"None"))
            {
                counts.transparency_hits += 1;
            }
        }
    }
}

fn scan_annotation(
    page_idx: usize,
    annot: &Dict<'_>,
    target: PdfALevel,
    counts: &mut ProhibitedCounts,
) {
    let subtype = annot
        .get::<Name<'_>>(b"Subtype")
        .map(|n| String::from_utf8_lossy(n.as_ref()).into_owned())
        .unwrap_or_default();
    if matches!(
        subtype.as_str(),
        "Sound" | "Movie" | "Screen" | "3D" | "RichMedia"
    ) {
        counts
            .banned_annots
            .push(format!("Page {}: /{subtype}", page_idx + 1));
    }
    if subtype == "FileAttachment" && !target.allows_embedded_files() {
        counts.file_attach_annots += 1;
    }
    if !matches!(subtype.as_str(), "Link" | "Popup" | "") && !annot.contains_key(b"AP") {
        counts.missing_ap_annots += 1;
    }
    if annot.contains_key(b"AA") {
        counts
            .bad_actions
            .push(format!("Page {} Annot /AA", page_idx + 1));
    }
    if let Some(action) = annot.get::<Dict<'_>>(b"A") {
        check_action_chain(
            &action,
            &format!("Page {} Annot /A", page_idx + 1),
            &mut counts.bad_actions,
            0,
        );
    }
}

fn check_page_contents_lzw(raw_page: &Dict<'_>, counts: &mut ProhibitedCounts) {
    if let Some(stream) = raw_page.get::<Stream<'_>>(b"Contents")
        && uses_lzw_filter(stream.dict())
    {
        counts.lzw_hits += 1;
    } else if let Some(arr) = raw_page.get::<Array<'_>>(b"Contents") {
        for stream in arr.iter::<Stream<'_>>() {
            if uses_lzw_filter(stream.dict()) {
                counts.lzw_hits += 1;
            }
        }
    }
}

fn check_action_chain(action: &Dict<'_>, loc: &str, out: &mut Vec<String>, depth: usize) {
    if depth > 8 {
        return;
    }
    if let Some(sub) = action.get::<Name<'_>>(b"S") {
        let name = String::from_utf8_lossy(sub.as_ref());
        if matches!(
            name.as_ref(),
            "JavaScript" | "Launch" | "Sound" | "Movie" | "ResetForm" | "ImportData" | "Hide"
        ) {
            out.push(format!("{loc} (/{name})"));
        }
    }
    if action.contains_key(b"JS") {
        out.push(format!("{loc} (/JS)"));
    }
    if let Some(next_dict) = action.get::<Dict<'_>>(b"Next") {
        check_action_chain(&next_dict, loc, out, depth + 1);
    } else if let Some(next_arr) = action.get::<Array<'_>>(b"Next") {
        for next_dict in next_arr.iter::<Dict<'_>>() {
            check_action_chain(&next_dict, loc, out, depth + 1);
        }
    }
}

fn uses_lzw_filter(dict: &Dict<'_>) -> bool {
    if let Some(name) = dict.get::<Name<'_>>(b"Filter")
        && name.as_ref() == b"LZWDecode"
    {
        return true;
    }
    if let Some(arr) = dict.get::<Array<'_>>(b"Filter") {
        for item in arr.iter::<Object<'_>>() {
            if let Object::Name(name) = item
                && name.as_ref() == b"LZWDecode"
            {
                return true;
            }
        }
    }
    false
}

#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
fn emit_summary(checks: &mut Vec<PdfACheckItem>, target: PdfALevel, c: &ProhibitedCounts) {
    if c.bad_actions.is_empty() {
        push_check(
            checks,
            "ISO 19005 §6.6.1",
            "Actions",
            PdfACheckSeverity::Pass,
            "No JavaScript or prohibited interactive actions detected",
            None,
        );
    } else {
        let sample = c
            .bad_actions
            .iter()
            .take(4)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        push_check(
            checks,
            "ISO 19005 §6.6.1",
            "Actions",
            PdfACheckSeverity::Fail,
            format!("Prohibited action(s): {sample}"),
            Some(c.bad_actions[0].clone()),
        );
    }

    let (lzw_sev, lzw_msg, lzw_loc) = if c.lzw_hits == 0 {
        (
            PdfACheckSeverity::Pass,
            "No LZWDecode compressed streams detected".to_owned(),
            None,
        )
    } else {
        (
            PdfACheckSeverity::Fail,
            format!(
                "{} stream(s) use prohibited LZWDecode compression",
                c.lzw_hits
            ),
            Some("Page Streams".into()),
        )
    };
    push_check(
        checks,
        "ISO 19005 §6.1.4",
        "Streams",
        lzw_sev,
        lzw_msg,
        lzw_loc,
    );

    let (interp_sev, interp_msg, interp_loc) = if c.interpolate_hits == 0 {
        (
            PdfACheckSeverity::Pass,
            "No images declare prohibited /Interpolate true".to_owned(),
            None,
        )
    } else {
        (
            PdfACheckSeverity::Fail,
            format!("{} image(s) declare /Interpolate true", c.interpolate_hits),
            Some("Page /XObject".into()),
        )
    };
    push_check(
        checks,
        "ISO 19005 §6.2.8",
        "Images",
        interp_sev,
        interp_msg,
        interp_loc,
    );

    if !target.allows_transparency() {
        let (tr_sev, tr_msg, tr_loc) = if c.transparency_hits == 0 {
            (
                PdfACheckSeverity::Pass,
                "No transparency or soft masks detected (required for PDF/A-1)".to_owned(),
                None,
            )
        } else {
            (
                PdfACheckSeverity::Fail,
                format!(
                    "{} transparency/SMask/Group construct(s) prohibited in PDF/A-1",
                    c.transparency_hits
                ),
                Some("Page /Resources".into()),
            )
        };
        push_check(
            checks,
            "ISO 19005-1 §6.4",
            "Transparency",
            tr_sev,
            tr_msg,
            tr_loc,
        );
    }

    if !c.banned_annots.is_empty() {
        let sample = c
            .banned_annots
            .iter()
            .take(4)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        push_check(
            checks,
            "ISO 19005 §6.5.3",
            "Annotations",
            PdfACheckSeverity::Fail,
            format!("Prohibited multimedia/3D annotations: {sample}"),
            Some(c.banned_annots[0].clone()),
        );
    }
    if c.file_attach_annots > 0 {
        push_check(
            checks,
            "ISO 19005 §6.8",
            "Attachments",
            PdfACheckSeverity::Fail,
            format!(
                "{} /FileAttachment annotation(s) prohibited in {}",
                c.file_attach_annots,
                target.label()
            ),
            Some("Page /Annots".into()),
        );
    }
    if c.missing_ap_annots > 0 {
        push_check(
            checks,
            "ISO 19005 §6.5.3",
            "Annotations",
            PdfACheckSeverity::Fail,
            format!(
                "{} annotation(s) missing required /AP appearance stream",
                c.missing_ap_annots
            ),
            Some("Page /Annots".into()),
        );
    }
}
