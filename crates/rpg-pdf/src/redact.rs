//! True irreversible PDF content-stream and embedded raster-image redaction engine.
//!
//! Shares the unified [`crate::stream_ops`] graphics-state/font-metric walker with
//! [`crate::content_edit`], scrubs intersecting pixel regions inside embedded image
//! XObjects, removes overlapping annotations, burns opaque redaction rectangles, and
//! rewrites a clean single-revision PDF with zero `/Prev` history.

use crate::document::PdfDocument;
use crate::error::PdfError;
use crate::pdf_util::{load_lopdf_guarded, pdf_ascii_literal};
use crate::redact_ops::{scrub_page_annotations, scrub_page_image_xobject};
use crate::stream_geom::{
    alloc_unique_resource_name, attach_page_resource, collect_page_resource_keys, ctm_unit_bbox,
};
use crate::stream_ops::{
    DoAction, MAX_CONTENT_STREAM_BYTES, StripStats, resolve_page_fonts, rewrite_stream_operations,
};
use lopdf::content::Content;
use lopdf::{Object, Stream, dictionary};
use rpg_io::{FileStamp, atomic_write};
use rpg_model::{AnnotColor, PageIndex, PageRect, PdfRect};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

/// Specification of one permanent redaction area on a page.
#[derive(Debug, Clone, PartialEq)]
pub struct RedactionSpec {
    /// Zero-based page index.
    pub page: PageIndex,
    /// Redaction area in display page space.
    pub rect: PageRect,
    /// Optional overlay text drawn in white over the burned box (e.g. `"REDACTED"`).
    pub overlay_text: Option<String>,
    /// Solid opaque fill color (typically black).
    pub fill_color: AnnotColor,
}

/// Summary metrics reported after applying permanent redactions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RedactionReport {
    /// Number of pages modified.
    pub pages_touched: usize,
    /// Number of text-showing operators stripped or partially scrubbed.
    pub text_ops_redacted: usize,
    /// Number of embedded image XObjects whose pixels were scrubbed.
    pub images_scrubbed: usize,
    /// Number of overlapping or `/Redact` annotations removed.
    pub annots_removed: usize,
}

type ImageHit = (PdfRect, AnnotColor, [f64; 6]);
type PageImageHits = (Vec<u8>, Vec<ImageHit>);

/// Permanently scrub redacted text, image pixels, and annotations, writing a clean
/// single-revision PDF (no `/Prev` incremental history) atomically to `dst`.
#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
pub fn apply_redactions(
    doc: &PdfDocument,
    redactions: &[RedactionSpec],
    dst: &Path,
    expected_stamp: Option<FileStamp>,
) -> Result<(RedactionReport, FileStamp), PdfError> {
    if redactions.is_empty() {
        return Err(PdfError::Invalid("no redaction regions provided".into()));
    }
    if doc.is_encrypted() {
        return Err(PdfError::Unsupported(
            "permanent redaction is not yet supported on encrypted PDFs".into(),
        ));
    }
    if !doc.security_info().can_modify() {
        return Err(PdfError::Unsupported(
            "document permissions disallow content redaction".into(),
        ));
    }

    let mut by_page: BTreeMap<PageIndex, Vec<(&RedactionSpec, PdfRect)>> = BTreeMap::new();
    for spec in redactions {
        let metrics = doc.page_metrics(spec.page)?;
        let pdf_rect = metrics.transform().page_rect_to_pdf(spec.rect);
        by_page.entry(spec.page).or_default().push((spec, pdf_rect));
    }

    let shared = doc.backing().to_shared_bytes()?;
    let mut ldoc = load_lopdf_guarded(shared.as_bytes(), "redaction")?;
    let pages_map = ldoc.get_pages();

    let helv_font_id = ldoc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica-Bold",
        "Encoding" => "WinAnsiEncoding",
    });

    let mut report = RedactionReport::default();

    for (page_idx, specs) in by_page {
        let page_num = page_idx.to_number().get();
        let Some(&page_id) = pages_map.get(&page_num) else {
            return Err(PdfError::PageOutOfRange {
                page: page_idx,
                total: pages_map.len(),
            });
        };
        report.pages_touched += 1;
        let pdf_rects: Vec<PdfRect> = specs.iter().map(|&(_, r)| r).collect();

        // 1. Scrub page content stream text operators via shared stream_ops engine.
        let raw_content = ldoc.get_page_content(page_id).unwrap_or_default();
        if raw_content.len() > MAX_CONTENT_STREAM_BYTES {
            return Err(PdfError::Invalid(
                "page content stream exceeds safety limit during redaction".into(),
            ));
        }
        let fonts = resolve_page_fonts(&ldoc, page_id);
        let mut hit_images: Vec<PageImageHits> = Vec::new();
        let mut strip_stats = StripStats::default();
        let rewritten_ops = if let Ok(content) = Content::decode(&raw_content) {
            rewrite_stream_operations(
                &content.operations,
                &fonts,
                &pdf_rects,
                &mut strip_stats,
                |name, ctm| {
                    let img_rect = ctm_unit_bbox(ctm);
                    let overlaps: Vec<ImageHit> = specs
                        .iter()
                        .filter(|&&(_, pr)| img_rect.intersects(pr))
                        .map(|&(spec, pr)| (pr, spec.fill_color, ctm))
                        .collect();
                    if !overlaps.is_empty() {
                        hit_images.push((name.to_vec(), overlaps));
                    }
                    DoAction::Keep
                },
            )
        } else {
            Vec::new()
        };
        report.text_ops_redacted += strip_stats.text_ops_stripped;

        // 2. Scrub intersecting pixel regions inside embedded Image XObjects (for scanned PDFs!).
        for (xobj_name, hits) in hit_images {
            if scrub_page_image_xobject(&mut ldoc, page_id, &xobj_name, &hits) {
                report.images_scrubbed += 1;
            }
        }

        // 3. Remove overlapping annotations and all `/Redact` marker annotations on this page.
        report.annots_removed += scrub_page_annotations(&mut ldoc, page_id, &pdf_rects);

        // 4. Re-encode scrubbed content stream + burn opaque redaction rectangles & overlay text.
        let mut final_stream = Content {
            operations: rewritten_ops,
        }
        .encode()
        .unwrap_or_default();

        let mut font_keys = collect_page_resource_keys(&ldoc, page_id, b"Font");
        let helv_name = alloc_unique_resource_name(&mut font_keys, "RpgRedactHelv");

        let mut burn = String::from("\nq\n");
        let mut needs_helv = false;
        for (spec, pr) in &specs {
            let [r, g, b] = spec.fill_color.rgb_f32();
            let _ = writeln!(
                burn,
                "{r:.3} {g:.3} {b:.3} rg {:.2} {:.2} {:.2} {:.2} re f",
                pr.x0,
                pr.y0,
                pr.width().max(1.0),
                pr.height().max(1.0)
            );
            if let Some(label) = &spec.overlay_text
                && !label.trim().is_empty()
            {
                needs_helv = true;
                let fs = (pr.height() * 0.52).clamp(6.0, 14.0);
                let safe = pdf_ascii_literal(label);
                let _ = writeln!(
                    burn,
                    "BT /{helv_name} {fs:.1} Tf 1 1 1 rg {:.2} {:.2} Td ({safe}) Tj ET",
                    pr.x0 + 3.0,
                    pr.y0 + ((pr.height() - fs) * 0.5).max(1.5)
                );
            }
        }
        burn.push_str("Q\n");
        final_stream.extend_from_slice(burn.as_bytes());

        let mut new_stream = Stream::new(dictionary! {}, final_stream);
        let _ = new_stream.compress();
        let new_content_id = ldoc.add_object(new_stream);

        if let Ok(page_dict) = ldoc.get_dictionary_mut(page_id) {
            page_dict.set("Contents", Object::Reference(new_content_id));
        }
        if needs_helv {
            attach_page_resource(
                &mut ldoc,
                page_id,
                b"Font",
                helv_name.as_bytes(),
                helv_font_id,
            );
        }
    }

    let _ = ldoc.prune_objects();
    ldoc.renumber_objects();

    let mut out_bytes = Vec::new();
    ldoc.save_to(&mut out_bytes)
        .map_err(|e| PdfError::Invalid(format!("failed to serialize redacted PDF: {e}")))?;
    let stamp = atomic_write(dst, expected_stamp, |w| {
        w.write_all(&out_bytes)?;
        Ok(())
    })?;
    Ok((report, stamp))
}
