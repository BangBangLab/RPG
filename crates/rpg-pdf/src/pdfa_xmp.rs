//! XMP metadata parsing, `pdfaid` validation, and `/Info` synchronization checks for ISO 19005.

use crate::document::PdfDocument;
use crate::trailer::inspect_trailer;
use hayro_syntax::object::{Dict, Stream};
use rpg_model::{PdfACheckItem, PdfACheckSeverity, PdfALevel};

const XMP_PDFAID_NS: &str = "http://www.aiim.org/pdfa/ns/id/";
const XMP_DC_NS: &str = "http://purl.org/dc/elements/1.1/";
const XMP_PDF_NS: &str = "http://ns.adobe.com/pdf/1.3/";
const XMP_BASIC_NS: &str = "http://ns.adobe.com/xap/1.0/";

#[derive(Debug, Default)]
pub(crate) struct ParsedXmp {
    pub part: Option<u8>,
    pub conformance: Option<String>,
    pub rev: Option<String>,
    pub dc_title: Option<String>,
    pub dc_creator: Option<String>,
    pub dc_description: Option<String>,
    pub pdf_producer: Option<String>,
    pub xmp_creator_tool: Option<String>,
}

pub(crate) fn push_check(
    checks: &mut Vec<PdfACheckItem>,
    rule_id: &str,
    category: &str,
    severity: PdfACheckSeverity,
    message: impl Into<String>,
    location: Option<String>,
) {
    checks.push(PdfACheckItem {
        rule_id: rule_id.to_owned(),
        category: category.to_owned(),
        severity,
        message: message.into(),
        location,
    });
}

pub(crate) fn read_catalog_xmp_stream(doc: &PdfDocument) -> Option<(Vec<u8>, bool)> {
    let xref = doc.syntax().xref();
    let catalog = xref.get::<Dict<'_>>(xref.root_id())?;
    let stream = catalog.get::<Stream<'_>>(b"Metadata")?;
    let is_filtered = stream.dict().contains_key(b"Filter");
    let bytes = stream
        .decoded()
        .ok()
        .map(|cow| cow.into_owned())
        .unwrap_or_else(|| stream.raw_data().into_owned());
    Some((bytes, is_filtered))
}

pub(crate) fn parse_xmp_packet(bytes: &[u8]) -> Result<ParsedXmp, String> {
    let raw_str = std::str::from_utf8(bytes)
        .map_err(|e| format!("XMP metadata is not valid UTF-8: {e}"))?
        .trim_start_matches('\u{FEFF}')
        .trim_matches(|c: char| c.is_whitespace() || c == '\0');
    if raw_str.is_empty() {
        return Err("XMP metadata stream is empty".into());
    }
    // Strip leading <?xpacket ...?> / <?xml ...?> processing instructions that can trip strict XML parsers
    // when an xpacket PI precedes an <?xml?> declaration.
    let xml_slice = strip_leading_xpacket(raw_str);
    let xml =
        roxmltree::Document::parse(xml_slice).map_err(|e| format!("malformed XMP XML: {e}"))?;
    let mut out = ParsedXmp::default();

    for node in xml.descendants().filter(|n| n.is_element()) {
        for attr in node.attributes() {
            let ns = attr.namespace().unwrap_or("");
            let name = attr.name();
            if ns == XMP_PDFAID_NS || (ns.is_empty() && name.starts_with("pdfaid:")) {
                match name.strip_prefix("pdfaid:").unwrap_or(name) {
                    "part" => out.part = attr.value().trim().parse::<u8>().ok(),
                    "conformance" => out.conformance = Some(attr.value().trim().to_owned()),
                    "rev" => out.rev = Some(attr.value().trim().to_owned()),
                    _ => {}
                }
            } else if ns == XMP_PDF_NS && name == "Producer" {
                out.pdf_producer = Some(attr.value().trim().to_owned());
            } else if ns == XMP_BASIC_NS && name == "CreatorTool" {
                out.xmp_creator_tool = Some(attr.value().trim().to_owned());
            }
        }

        let tag = node.tag_name();
        let ns = tag.namespace().unwrap_or("");
        let local = tag.name();
        if ns == XMP_PDFAID_NS {
            let txt = node.text().map(str::trim).unwrap_or("");
            if !txt.is_empty() {
                match local {
                    "part" => out.part = txt.parse::<u8>().ok(),
                    "conformance" => out.conformance = Some(txt.to_owned()),
                    "rev" => out.rev = Some(txt.to_owned()),
                    _ => {}
                }
            }
        } else if ns == XMP_PDF_NS && local == "Producer" {
            if let Some(txt) = node.text().map(str::trim).filter(|s| !s.is_empty()) {
                out.pdf_producer = Some(txt.to_owned());
            }
        } else if ns == XMP_BASIC_NS && local == "CreatorTool" {
            if let Some(txt) = node.text().map(str::trim).filter(|s| !s.is_empty()) {
                out.xmp_creator_tool = Some(txt.to_owned());
            }
        } else if ns == XMP_DC_NS {
            let first_li = || {
                node.descendants()
                    .find(|d| d.is_element() && d.tag_name().name() == "li")
                    .and_then(|d| d.text())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
            };
            match local {
                "title" => out.dc_title = first_li(),
                "creator" => out.dc_creator = first_li(),
                "description" => out.dc_description = first_li(),
                _ => {}
            }
        }
    }
    Ok(out)
}

fn strip_leading_xpacket(raw: &str) -> &str {
    let mut s = raw.trim_start();
    // If <?xpacket ...?> precedes <?xml ...?> or <x:xmpmeta>, skip past the opening xpacket PI.
    if s.starts_with("<?xpacket")
        && let Some(end) = s.find("?>")
    {
        s = s[end + 2..].trim_start();
    }
    if let Some(end_idx) = s.rfind("<?xpacket") {
        s = s[..end_idx].trim_end();
    }
    s
}

/// Audit Catalog `/Metadata`, `pdfaid` declaration, PDF/A-4 `rev`/`conformance`, and `/Info` sync.
#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
pub(crate) fn audit_xmp_and_metadata(
    doc: &PdfDocument,
    target: PdfALevel,
    checks: &mut Vec<PdfACheckItem>,
) -> (Option<PdfALevel>, Option<String>) {
    let Some((xmp_bytes, is_filtered)) = read_catalog_xmp_stream(doc) else {
        push_check(
            checks,
            "ISO 19005 §6.7.2",
            "Metadata",
            PdfACheckSeverity::Fail,
            "Catalog /Metadata XMP stream is missing",
            Some("Catalog".into()),
        );
        return (None, None);
    };
    if is_filtered {
        push_check(
            checks,
            "ISO 19005 §6.7.2",
            "Metadata",
            PdfACheckSeverity::Fail,
            "Catalog /Metadata XMP stream must not be compressed (/Filter is forbidden)",
            Some("Catalog /Metadata".into()),
        );
    }

    let parsed = match parse_xmp_packet(&xmp_bytes) {
        Ok(p) => {
            push_check(
                checks,
                "ISO 19005 §6.7.2",
                "Metadata",
                PdfACheckSeverity::Pass,
                "Catalog /Metadata contains well-formed uncompressed UTF-8 XMP XML",
                Some("Catalog /Metadata".into()),
            );
            p
        }
        Err(err) => {
            push_check(
                checks,
                "ISO 19005 §6.7.2",
                "Metadata",
                PdfACheckSeverity::Fail,
                err,
                Some("Catalog /Metadata".into()),
            );
            return (None, None);
        }
    };

    let declared = parsed
        .part
        .and_then(|part| PdfALevel::from_pdfaid(part, parsed.conformance.as_deref()));

    match declared {
        Some(lvl) if lvl.part() == target.part() => {
            let level_ok = match target {
                PdfALevel::A2u | PdfALevel::A3u => lvl.requires_unicode(),
                _ => true,
            };
            let rev_ok = target != PdfALevel::A4
                || parsed
                    .rev
                    .as_deref()
                    .is_some_and(|r| r.len() == 4 && r.chars().all(|c| c.is_ascii_digit()));
            if level_ok && rev_ok {
                let rev_note = parsed
                    .rev
                    .as_deref()
                    .map(|r| format!(" (rev {r})"))
                    .unwrap_or_default();
                push_check(
                    checks,
                    "ISO 19005 §6.7.11",
                    "Metadata",
                    PdfACheckSeverity::Pass,
                    format!("XMP pdfaid declares {}{rev_note}", lvl.label()),
                    Some("XMP pdfaid".into()),
                );
            } else if !rev_ok {
                push_check(
                    checks,
                    "ISO 19005-4 §6.7.3",
                    "Metadata",
                    PdfACheckSeverity::Fail,
                    "PDF/A-4 XMP packet is missing required 4-digit pdfaid:rev",
                    Some("XMP pdfaid".into()),
                );
            } else {
                push_check(
                    checks,
                    "ISO 19005 §6.7.11",
                    "Metadata",
                    PdfACheckSeverity::Fail,
                    format!(
                        "XMP declares {} which does not satisfy required {}",
                        lvl.label(),
                        target.label()
                    ),
                    Some("XMP pdfaid".into()),
                );
            }
        }
        Some(lvl) => push_check(
            checks,
            "ISO 19005 §6.7.11",
            "Metadata",
            PdfACheckSeverity::Fail,
            format!(
                "XMP declares {} instead of target {}",
                lvl.label(),
                target.label()
            ),
            Some("XMP pdfaid".into()),
        ),
        None => push_check(
            checks,
            "ISO 19005 §6.7.11",
            "Metadata",
            PdfACheckSeverity::Fail,
            "XMP metadata does not declare pdfaid:part / pdfaid:conformance",
            Some("XMP pdfaid".into()),
        ),
    }

    audit_info_sync(doc, target, &parsed, checks);
    (declared, parsed.conformance)
}

fn audit_info_sync(
    doc: &PdfDocument,
    target: PdfALevel,
    parsed: &ParsedXmp,
    checks: &mut Vec<PdfACheckItem>,
) {
    let trailer = inspect_trailer(doc.backing());
    let meta = doc.metadata();
    if target == PdfALevel::A4 {
        if trailer.info_ref.is_some() && (meta.title.is_some() || meta.author.is_some()) {
            push_check(
                checks,
                "ISO 19005-4 §6.1.3",
                "Metadata",
                PdfACheckSeverity::Warning,
                "PDF/A-4 deprecates trailer /Info metadata entries outside /ModDate",
                Some("Trailer /Info".into()),
            );
        }
        return;
    }

    let mut issues = Vec::new();
    let mut check_pair = |label: &str, info_val: Option<&str>, xmp_val: Option<&str>| {
        if let Some(iv) = info_val.map(str::trim).filter(|s| !s.is_empty()) {
            match xmp_val.map(str::trim).filter(|s| !s.is_empty()) {
                Some(xv) if xv == iv => {}
                Some(_) => issues.push(format!("{label} mismatch")),
                None => issues.push(format!("{label} missing from XMP")),
            }
        }
    };
    check_pair("Title", meta.title.as_deref(), parsed.dc_title.as_deref());
    check_pair(
        "Author",
        meta.author.as_deref(),
        parsed.dc_creator.as_deref(),
    );
    check_pair(
        "Subject",
        meta.subject.as_deref(),
        parsed.dc_description.as_deref(),
    );
    check_pair(
        "Producer",
        meta.producer.as_deref(),
        parsed.pdf_producer.as_deref(),
    );
    check_pair(
        "Creator",
        meta.creator.as_deref(),
        parsed.xmp_creator_tool.as_deref(),
    );

    if issues.is_empty() {
        push_check(
            checks,
            "ISO 19005 §6.7.3",
            "Metadata",
            PdfACheckSeverity::Pass,
            "Document /Info and XMP metadata entries are synchronized",
            None,
        );
    } else {
        push_check(
            checks,
            "ISO 19005 §6.7.3",
            "Metadata",
            PdfACheckSeverity::Fail,
            format!("/Info and XMP synchronization error: {}", issues.join(", ")),
            Some("Trailer /Info".into()),
        );
    }
}
