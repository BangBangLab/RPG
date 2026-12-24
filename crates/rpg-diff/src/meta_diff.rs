//! Document-level metadata, page-geometry, outline, AcroForm, annotation, and security diffing.

use rpg_model::{MetadataDiffEntry, OutlineNode, PageIndex};
use rpg_pdf::{PdfDocument, extract_raw_signatures};
use std::collections::BTreeMap;

/// Compare document-level metadata, structure, AcroForm values, annotations, and security state.
#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
pub(crate) fn diff_document_metadata(
    doc_a: &PdfDocument,
    doc_b: &PdfDocument,
) -> Vec<MetadataDiffEntry> {
    let mut diffs = Vec::new();
    let ma = doc_a.metadata();
    let mb = doc_b.metadata();

    push_if_diff(&mut diffs, "PDF Version", &ma.pdf_version, &mb.pdf_version);
    push_if_diff(
        &mut diffs,
        "Page Count",
        &ma.page_count.to_string(),
        &mb.page_count.to_string(),
    );
    push_if_diff(
        &mut diffs,
        "Title",
        ma.title.as_deref().unwrap_or("(none)"),
        mb.title.as_deref().unwrap_or("(none)"),
    );
    push_if_diff(
        &mut diffs,
        "Author",
        ma.author.as_deref().unwrap_or("(none)"),
        mb.author.as_deref().unwrap_or("(none)"),
    );
    push_if_diff(
        &mut diffs,
        "Subject",
        ma.subject.as_deref().unwrap_or("(none)"),
        mb.subject.as_deref().unwrap_or("(none)"),
    );
    push_if_diff(
        &mut diffs,
        "Producer",
        ma.producer.as_deref().unwrap_or("(none)"),
        mb.producer.as_deref().unwrap_or("(none)"),
    );

    let pdfa_a = doc_a.declared_pdfa_level().map_or("None", |l| l.label());
    let pdfa_b = doc_b.declared_pdfa_level().map_or("None", |l| l.label());
    push_if_diff(&mut diffs, "PDF/A Compliance", pdfa_a, pdfa_b);

    // Page geometry summary (unique page sizes & rotations).
    push_if_diff(
        &mut diffs,
        "Page Geometry",
        &summarize_page_sizes(doc_a),
        &summarize_page_sizes(doc_b),
    );

    // Outlines / bookmarks (report exact first differing entry so changes past #3 are never dropped).
    let out_a = flatten_outline(doc_a.outline());
    let out_b = flatten_outline(doc_b.outline());
    if out_a != out_b {
        let first_diff = (0..out_a.len().max(out_b.len()))
            .find(|&i| out_a.get(i) != out_b.get(i))
            .unwrap_or(0);
        let sample_a = out_a.get(first_diff).map(String::as_str).unwrap_or("(end)");
        let sample_b = out_b.get(first_diff).map(String::as_str).unwrap_or("(end)");
        diffs.push(MetadataDiffEntry {
            field: "Bookmarks / Outline".to_owned(),
            value_a: format!(
                "{} entries (first diff #{}: {sample_a})",
                out_a.len(),
                first_diff + 1
            ),
            value_b: format!(
                "{} entries (first diff #{}: {sample_b})",
                out_b.len(),
                first_diff + 1
            ),
        });
    }

    // Encryption & permissions.
    let sec_a = doc_a.security_info();
    let sec_b = doc_b.security_info();
    let enc_a = if sec_a.encrypted {
        sec_a.algorithm.map_or("Encrypted", |a| a.label())
    } else {
        "Unencrypted"
    };
    let enc_b = if sec_b.encrypted {
        sec_b.algorithm.map_or("Encrypted", |a| a.label())
    } else {
        "Unencrypted"
    };
    push_if_diff(&mut diffs, "Encryption", enc_a, enc_b);

    // Digital signatures count.
    let sig_a = extract_raw_signatures(doc_a).map_or(0, |v| v.len());
    let sig_b = extract_raw_signatures(doc_b).map_or(0, |v| v.len());
    push_if_diff(
        &mut diffs,
        "Digital Signatures",
        &sig_a.to_string(),
        &sig_b.to_string(),
    );

    // AcroForm field values.
    diff_forms(doc_a, doc_b, &mut diffs);

    // Annotation counts (capped to first 200 pages for speed).
    let ann_a = count_annotations(doc_a);
    let ann_b = count_annotations(doc_b);
    push_if_diff(
        &mut diffs,
        "Annotations",
        &ann_a.to_string(),
        &ann_b.to_string(),
    );

    diffs
}

fn push_if_diff(diffs: &mut Vec<MetadataDiffEntry>, field: &str, a: &str, b: &str) {
    if a != b {
        diffs.push(MetadataDiffEntry {
            field: field.to_owned(),
            value_a: a.to_owned(),
            value_b: b.to_owned(),
        });
    }
}

fn summarize_page_sizes(doc: &PdfDocument) -> String {
    let mut counts: BTreeMap<(i32, i32, u16), usize> = BTreeMap::new();
    for m in doc.all_page_metrics() {
        let key = (
            m.width_pt.round() as i32,
            m.height_pt.round() as i32,
            m.rotation.degrees(),
        );
        *counts.entry(key).or_insert(0) += 1;
    }
    counts
        .into_iter()
        .map(|((w, h, r), n)| format!("{w}x{h}pt@{r}° ×{n}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn flatten_outline(nodes: &[OutlineNode]) -> Vec<String> {
    fn walk(nodes: &[OutlineNode], out: &mut Vec<String>) {
        for n in nodes {
            out.push(n.title.clone());
            walk(&n.children, out);
        }
    }
    let mut out = Vec::new();
    walk(nodes, &mut out);
    out
}

fn diff_forms(doc_a: &PdfDocument, doc_b: &PdfDocument, diffs: &mut Vec<MetadataDiffEntry>) {
    let map_a: BTreeMap<String, String> = doc_a
        .form_widgets()
        .into_iter()
        .map(|w| {
            let val = w.display_value();
            (w.field_id.0, val)
        })
        .collect();
    let map_b: BTreeMap<String, String> = doc_b
        .form_widgets()
        .into_iter()
        .map(|w| {
            let val = w.display_value();
            (w.field_id.0, val)
        })
        .collect();

    for (name, va) in &map_a {
        let vb = map_b.get(name).map(String::as_str).unwrap_or("(removed)");
        if va != vb {
            diffs.push(MetadataDiffEntry {
                field: format!("Form: {name}"),
                value_a: va.clone(),
                value_b: vb.to_owned(),
            });
        }
    }
    for (name, vb) in &map_b {
        if !map_a.contains_key(name) {
            diffs.push(MetadataDiffEntry {
                field: format!("Form: {name}"),
                value_a: "(added)".to_owned(),
                value_b: vb.clone(),
            });
        }
    }
}

fn count_annotations(doc: &PdfDocument) -> usize {
    (0..doc.page_count().min(200))
        .map(|i| {
            doc.page_annotations(PageIndex(i as u32))
                .map(|v| v.len())
                .unwrap_or(0)
        })
        .sum()
}
