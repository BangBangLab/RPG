//! Pure-Rust ISO 19005 (PDF/A-1/2/3/4) preflight compliance auditor and O(1) XMP detector.

use crate::document::PdfDocument;
use crate::pdfa_prohibited::{MAX_AUDIT_PAGES, audit_prohibited_features};
use crate::pdfa_xmp::{
    audit_xmp_and_metadata, parse_xmp_packet, push_check, read_catalog_xmp_stream,
};
use crate::trailer::inspect_trailer;
use hayro_syntax::PdfVersion;
use hayro_syntax::object::{Array, Dict, Name, Stream};
use rpg_model::{PdfAAuditReport, PdfACheckItem, PdfACheckSeverity, PdfALevel};
use std::collections::HashSet;

const MAX_AUDIT_FONTS: usize = 256;

/// Fast O(1) check inspecting only Catalog `/Metadata` to detect any declared PDF/A level.
#[must_use]
pub fn detect_declared_pdfa(doc: &PdfDocument) -> Option<PdfALevel> {
    let (xmp_bytes, _) = read_catalog_xmp_stream(doc)?;
    let parsed = parse_xmp_packet(&xmp_bytes).ok()?;
    let part = parsed.part?;
    PdfALevel::from_pdfaid(part, parsed.conformance.as_deref())
}

/// Audit a [`PdfDocument`] against ISO 19005 rules for `target_level`.
#[must_use]
pub fn audit_pdfa(doc: &PdfDocument, target_level: PdfALevel) -> PdfAAuditReport {
    let mut checks = Vec::new();
    let (declared_level, xmp_conf) = audit_xmp_and_metadata(doc, target_level, &mut checks);
    audit_file_structure_and_security(doc, target_level, &mut checks);
    audit_output_intents(doc, &mut checks);
    audit_fonts(doc, target_level, &mut checks);
    audit_prohibited_features(doc, target_level, xmp_conf.as_deref(), &mut checks);
    PdfAAuditReport::from_checks(declared_level, target_level, checks)
}

fn audit_file_structure_and_security(
    doc: &PdfDocument,
    target: PdfALevel,
    checks: &mut Vec<PdfACheckItem>,
) {
    if doc.is_encrypted() {
        push_check(
            checks,
            "ISO 19005 §6.1.3",
            "Security",
            PdfACheckSeverity::Fail,
            "PDF encryption (/Encrypt) is strictly prohibited in PDF/A",
            Some("Trailer /Encrypt".into()),
        );
    } else {
        push_check(
            checks,
            "ISO 19005 §6.1.3",
            "Security",
            PdfACheckSeverity::Pass,
            "Document is unencrypted",
            None,
        );
    }

    let ver = doc.syntax().version();
    let ver_ok = match target {
        PdfALevel::A1b => matches!(
            ver,
            PdfVersion::Pdf10
                | PdfVersion::Pdf11
                | PdfVersion::Pdf12
                | PdfVersion::Pdf13
                | PdfVersion::Pdf14
        ),
        PdfALevel::A2b | PdfALevel::A2u | PdfALevel::A3b | PdfALevel::A3u => {
            !matches!(ver, PdfVersion::Pdf20)
        }
        PdfALevel::A4 => matches!(ver, PdfVersion::Pdf20),
    };
    let (v_sev, v_msg, v_loc) = if ver_ok {
        (
            PdfACheckSeverity::Pass,
            format!(
                "PDF header version {} is valid for {}",
                doc.metadata().pdf_version,
                target.label()
            ),
            None,
        )
    } else {
        (
            PdfACheckSeverity::Fail,
            format!(
                "PDF version {} is incompatible with {}",
                doc.metadata().pdf_version,
                target.label()
            ),
            Some("Header".into()),
        )
    };
    push_check(checks, "ISO 19005 §6.1.2", "Structure", v_sev, v_msg, v_loc);

    let trailer = inspect_trailer(doc.backing());
    let (id_sev, id_msg, id_loc) = if trailer.has_id {
        (
            PdfACheckSeverity::Pass,
            "Trailer contains document /ID entry".to_owned(),
            None,
        )
    } else {
        (
            PdfACheckSeverity::Fail,
            "Trailer is missing mandatory /ID array".to_owned(),
            Some("Trailer".into()),
        )
    };
    push_check(
        checks,
        "ISO 19005 §6.1.3",
        "Structure",
        id_sev,
        id_msg,
        id_loc,
    );
}

fn audit_output_intents(doc: &PdfDocument, checks: &mut Vec<PdfACheckItem>) {
    let xref = doc.syntax().xref();
    let Some(catalog) = xref.get::<Dict<'_>>(xref.root_id()) else {
        return;
    };
    let Some(intents) = catalog.get::<Array<'_>>(b"OutputIntents") else {
        push_check(
            checks,
            "ISO 19005 §6.2.2",
            "Color",
            PdfACheckSeverity::Fail,
            "Catalog is missing /OutputIntents with GTS_PDFA1 ICC color profile",
            Some("Catalog".into()),
        );
        return;
    };

    let mut found_pdfa_intent = false;
    let mut has_icc_profile = false;
    for item in intents.iter::<Dict<'_>>() {
        if item
            .get::<Name<'_>>(b"S")
            .is_some_and(|n| n.as_ref() == b"GTS_PDFA1")
        {
            found_pdfa_intent = true;
            if item.get::<Stream<'_>>(b"DestOutputProfile").is_some() {
                has_icc_profile = true;
                break;
            }
        }
    }

    let (sev, msg) = match (found_pdfa_intent, has_icc_profile) {
        (true, true) => (
            PdfACheckSeverity::Pass,
            "Catalog contains /GTS_PDFA1 OutputIntent with embedded ICC DestOutputProfile",
        ),
        (true, false) => (
            PdfACheckSeverity::Fail,
            "/GTS_PDFA1 OutputIntent is missing its embedded /DestOutputProfile ICC stream",
        ),
        (false, _) => (
            PdfACheckSeverity::Fail,
            "/OutputIntents does not contain a /S /GTS_PDFA1 entry",
        ),
    };
    push_check(
        checks,
        "ISO 19005 §6.2.2",
        "Color",
        sev,
        msg,
        Some("Catalog /OutputIntents".into()),
    );
}

struct FontScanState {
    seen_ids: HashSet<u32>,
    seen_forms: HashSet<u32>,
    inspected: usize,
    truncated: bool,
    unembedded: Vec<String>,
    missing_unicode: Vec<String>,
}

fn audit_fonts(doc: &PdfDocument, target: PdfALevel, checks: &mut Vec<PdfACheckItem>) {
    let mut st = FontScanState {
        seen_ids: HashSet::new(),
        seen_forms: HashSet::new(),
        inspected: 0,
        truncated: false,
        unembedded: Vec::new(),
        missing_unicode: Vec::new(),
    };

    for (page_idx, page) in doc
        .syntax()
        .pages()
        .iter()
        .take(MAX_AUDIT_PAGES)
        .enumerate()
    {
        scan_font_dict(&page.resources().fonts, page_idx, target, &mut st);
        scan_form_fonts(&page.resources().x_objects, page_idx, target, &mut st, 0);
    }

    if st.truncated {
        push_check(
            checks,
            "ISO 19005 Audit Scope",
            "Fonts",
            PdfACheckSeverity::Warning,
            format!("Inspected first {MAX_AUDIT_FONTS} unique fonts (additional fonts unaudited)"),
            None,
        );
    }

    if st.unembedded.is_empty() {
        push_check(
            checks,
            "ISO 19005 §6.3.4",
            "Fonts",
            PdfACheckSeverity::Pass,
            format!("All inspected fonts ({}) are embedded", st.inspected),
            None,
        );
    } else {
        let sample = st
            .unembedded
            .iter()
            .take(4)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        push_check(
            checks,
            "ISO 19005 §6.3.4",
            "Fonts",
            PdfACheckSeverity::Fail,
            format!("{} unembedded font(s) found: {sample}", st.unembedded.len()),
            Some("Page /Resources /Font".into()),
        );
    }

    if target.requires_unicode() {
        if st.missing_unicode.is_empty() {
            push_check(
                checks,
                "ISO 19005 §6.3.8",
                "Fonts",
                PdfACheckSeverity::Pass,
                format!(
                    "All inspected fonts provide Unicode mappings required by {}",
                    target.label()
                ),
                None,
            );
        } else {
            let sample = st
                .missing_unicode
                .iter()
                .take(4)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            push_check(
                checks,
                "ISO 19005 §6.3.8",
                "Fonts",
                PdfACheckSeverity::Fail,
                format!(
                    "{} font(s) lack /ToUnicode CMap required for {}: {sample}",
                    st.missing_unicode.len(),
                    target.label()
                ),
                Some("Page /Resources /Font".into()),
            );
        }
    }
}

fn scan_form_fonts(
    xobjs: &Dict<'_>,
    page_idx: usize,
    target: PdfALevel,
    st: &mut FontScanState,
    depth: usize,
) {
    if depth > 6 || st.truncated {
        return;
    }
    for (name, _) in xobjs.entries() {
        let Some(stream) = xobjs.get::<Stream<'_>>(name.as_ref()) else {
            continue;
        };
        let d = stream.dict();
        if !d
            .get::<Name<'_>>(b"Subtype")
            .is_some_and(|n| n.as_ref() == b"Form")
        {
            continue;
        }
        if !st.seen_forms.insert(stream.obj_id().obj_number) {
            continue;
        }
        if let Some(res) = d.get::<Dict<'_>>(b"Resources") {
            if let Some(fonts) = res.get::<Dict<'_>>(b"Font") {
                scan_font_dict(&fonts, page_idx, target, st);
            }
            if let Some(sub_x) = res.get::<Dict<'_>>(b"XObject") {
                scan_form_fonts(&sub_x, page_idx, target, st, depth + 1);
            }
        }
    }
}

fn scan_font_dict(fonts: &Dict<'_>, page_idx: usize, target: PdfALevel, st: &mut FontScanState) {
    for (name, _) in fonts.entries() {
        let Some(font_dict) = fonts.get::<Dict<'_>>(name.as_ref()) else {
            continue;
        };
        if let Some(oid) = font_dict.obj_id()
            && !st.seen_ids.insert(oid.obj_number)
        {
            continue;
        }
        if st.inspected >= MAX_AUDIT_FONTS {
            st.truncated = true;
            return;
        }
        st.inspected += 1;

        let subtype = font_dict
            .get::<Name<'_>>(b"Subtype")
            .map(|n| String::from_utf8_lossy(n.as_ref()).into_owned())
            .unwrap_or_default();
        let base_font = font_dict
            .get::<Name<'_>>(b"BaseFont")
            .map(|n| String::from_utf8_lossy(n.as_ref()).into_owned())
            .unwrap_or_else(|| {
                format!(
                    "Page{}:/{}",
                    page_idx + 1,
                    String::from_utf8_lossy(name.as_ref())
                )
            });

        if subtype == "Type3" {
            if target.requires_unicode() && font_dict.get::<Stream<'_>>(b"ToUnicode").is_none() {
                st.missing_unicode.push(base_font);
            }
            continue;
        }

        let embedded = if subtype == "Type0" {
            font_dict
                .get::<Array<'_>>(b"DescendantFonts")
                .and_then(|arr| arr.iter::<Dict<'_>>().next())
                .and_then(|cid| cid.get::<Dict<'_>>(b"FontDescriptor"))
                .is_some_and(|desc| has_embedded_font_stream(&desc))
        } else {
            font_dict
                .get::<Dict<'_>>(b"FontDescriptor")
                .is_some_and(|desc| has_embedded_font_stream(&desc))
        };
        if !embedded {
            st.unembedded.push(base_font.clone());
        }
        if target.requires_unicode() && !has_unicode_mapping(&font_dict, &subtype) {
            st.missing_unicode.push(base_font);
        }
    }
}

fn has_embedded_font_stream(desc: &Dict<'_>) -> bool {
    desc.get::<Stream<'_>>(b"FontFile").is_some()
        || desc.get::<Stream<'_>>(b"FontFile2").is_some()
        || desc.get::<Stream<'_>>(b"FontFile3").is_some()
}

fn has_unicode_mapping(font_dict: &Dict<'_>, subtype: &str) -> bool {
    if font_dict.get::<Stream<'_>>(b"ToUnicode").is_some() {
        return true;
    }
    if subtype != "Type0" {
        let is_std = |n: &Name<'_>| {
            matches!(
                n.as_ref(),
                b"WinAnsiEncoding" | b"MacRomanEncoding" | b"MacExpertEncoding"
            )
        };
        if font_dict
            .get::<Name<'_>>(b"Encoding")
            .as_ref()
            .is_some_and(is_std)
        {
            return true;
        }
        if let Some(enc_dict) = font_dict.get::<Dict<'_>>(b"Encoding")
            && enc_dict
                .get::<Name<'_>>(b"BaseEncoding")
                .as_ref()
                .is_some_and(is_std)
        {
            return true;
        }
    }
    false
}
