//! Pure-Rust headless multi-document PDF comparison engine for RPG (Rust PDF Glyph).
//!
//! Combines smart content-fingerprint LCS page alignment, Myers `O((N+M)D)` word-level
//! semantic text diff (preserving display `PageRect` highlight coordinates), perceptual
//! pixel-level visual diff heatmaps with clustered change boxes, metadata/form/security
//! diffing, and HTML5/JSON/Markdown/Annotated-PDF report export.
#![forbid(unsafe_code)]

mod align;
pub mod error;
mod meta_diff;
mod myers;
pub mod report;
mod report_pdf;
mod text_diff;
pub mod visual_diff;

pub use error::DiffError;
pub use report::{
    ReportRenderContext, write_diff_report_html, write_diff_report_json, write_diff_report_markdown,
};
pub use report_pdf::write_diff_report_pdf;
pub use visual_diff::{VisualHeatmap, diff_raster_bitmaps, render_visual_diff_heatmap};

use crate::align::align_pages;
use crate::meta_diff::diff_document_metadata;
use crate::text_diff::{diff_page_text, layer_plain_text};
use rpg_io::OpenPolicy;
use rpg_model::{
    DiffOptions, DiffReport, DiffSummary, JobToken, MultiDocDiffReport, PageDiff, PageDiffStatus,
    PageIndex, PageTextLayer,
};
use rpg_ocr::OcrEngine;
use rpg_pdf::PdfDocument;
use rpg_render::{RenderTheme, rasterize_page};
use rpg_text::extract_page_text;
use std::path::{Path, PathBuf};

/// Compare two opened PDF documents (`doc_a` as baseline, `doc_b` as target revision).
#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
pub fn compare_pdfs(
    doc_a: &PdfDocument,
    doc_b: &PdfDocument,
    opts: &DiffOptions,
    ocr_engine: Option<&OcrEngine>,
    token: &JobToken,
) -> Result<DiffReport, DiffError> {
    token.check()?;
    let layers_a = extract_all_layers(doc_a, opts, ocr_engine, token)?;
    let layers_b = extract_all_layers(doc_b, opts, ocr_engine, token)?;

    let texts_a: Vec<String> = layers_a.iter().map(layer_plain_text).collect();
    let texts_b: Vec<String> = layers_b.iter().map(layer_plain_text).collect();
    let slots = align_pages(&texts_a, &texts_b, opts.align_mode);

    let metadata_diffs = diff_document_metadata(doc_a, doc_b);
    let mut pages = Vec::with_capacity(slots.len());
    let mut identical_pages = 0usize;
    let mut modified_pages = 0usize;
    let mut added_pages = 0usize;
    let mut removed_pages = 0usize;
    let mut total_text_hunks = 0usize;
    let mut total_visual_regions = 0usize;
    let mut sim_sum = 0.0f64;
    let mut sim_count = 0usize;

    for (pair_index, slot) in slots.iter().enumerate() {
        token.check()?;
        let layer_a = slot.page_a.map(|p| &layers_a[p.as_usize()]);
        let layer_b = slot.page_b.map(|p| &layers_b[p.as_usize()]);
        let text_hunks = diff_page_text(slot.page_a, layer_a, slot.page_b, layer_b, opts);

        let (visual_regions, visual_similarity, changed_pixel_ratio) =
            match (slot.page_a, slot.page_b) {
                (Some(pa), Some(pb)) if opts.visual_diff => {
                    let hm = render_visual_diff_heatmap(
                        doc_a,
                        pa,
                        doc_b,
                        pb,
                        opts.visual_dpi,
                        opts.pixel_threshold,
                        &opts.limits,
                    )?;
                    sim_sum += f64::from(hm.similarity_pct);
                    sim_count += 1;
                    (
                        hm.regions,
                        Some(hm.similarity_pct),
                        Some(hm.changed_pixel_ratio),
                    )
                }
                _ => (Vec::new(), None, None),
            };

        let status = match (slot.page_a, slot.page_b) {
            (Some(_), None) => {
                removed_pages += 1;
                PageDiffStatus::RemovedFromA
            }
            (None, Some(_)) => {
                added_pages += 1;
                PageDiffStatus::AddedInB
            }
            (Some(_), Some(_)) => {
                let visually_changed =
                    !visual_regions.is_empty() || changed_pixel_ratio.is_some_and(|r| r > 0.0005);
                if text_hunks.is_empty() && !visually_changed {
                    identical_pages += 1;
                    PageDiffStatus::Identical
                } else {
                    modified_pages += 1;
                    PageDiffStatus::Modified
                }
            }
            (None, None) => PageDiffStatus::Identical,
        };

        total_text_hunks += text_hunks.len();
        total_visual_regions += visual_regions.len();

        pages.push(PageDiff {
            pair_index,
            page_a: slot.page_a,
            page_b: slot.page_b,
            status,
            text_hunks,
            visual_regions,
            visual_similarity,
            changed_pixel_ratio,
        });
    }

    let overall_visual_similarity = (sim_count > 0).then(|| (sim_sum / sim_count as f64) as f32);
    let has_differences =
        modified_pages > 0 || added_pages > 0 || removed_pages > 0 || !metadata_diffs.is_empty();

    let summary = DiffSummary {
        total_pairs: pages.len(),
        identical_pages,
        modified_pages,
        added_pages,
        removed_pages,
        total_text_hunks,
        total_visual_regions,
        metadata_changes: metadata_diffs.len(),
        overall_visual_similarity,
        has_differences,
    };

    Ok(DiffReport {
        doc_a_label: label_for_doc(doc_a, "Document A"),
        doc_b_label: label_for_doc(doc_b, "Document B"),
        doc_a_pages: doc_a.page_count(),
        doc_b_pages: doc_b.page_count(),
        align_mode: opts.align_mode,
        metadata_diffs,
        pages,
        summary,
    })
}

/// Compare one baseline PDF file against `N` target revision PDFs.
pub fn compare_many(
    base_path: &Path,
    target_paths: &[PathBuf],
    base_password: &str,
    target_password: &str,
    opts: &DiffOptions,
    ocr_engine: Option<&OcrEngine>,
    token: &JobToken,
) -> Result<MultiDocDiffReport, DiffError> {
    token.check()?;
    let base_doc = PdfDocument::open(base_path, base_password, OpenPolicy::Auto, &opts.limits)?;
    let mut comparisons = Vec::with_capacity(target_paths.len());
    for target in target_paths {
        token.check()?;
        let target_doc =
            PdfDocument::open(target, target_password, OpenPolicy::Auto, &opts.limits)?;
        comparisons.push(compare_pdfs(
            &base_doc,
            &target_doc,
            opts,
            ocr_engine,
            token,
        )?);
    }
    Ok(MultiDocDiffReport {
        base_label: label_for_doc(&base_doc, &base_path.display().to_string()),
        comparisons,
    })
}

fn extract_all_layers(
    doc: &PdfDocument,
    opts: &DiffOptions,
    ocr_engine: Option<&OcrEngine>,
    token: &JobToken,
) -> Result<Vec<PageTextLayer>, DiffError> {
    let mut layers = Vec::with_capacity(doc.page_count());
    for i in 0..doc.page_count() {
        token.check()?;
        let page = PageIndex(i as u32);
        let mut layer = extract_page_text(doc, page)?;
        if layer.lines.is_empty()
            && opts.auto_ocr
            && let Some(engine) = ocr_engine
        {
            let metrics = doc.page_metrics(page)?;
            let rast = rasterize_page(
                doc,
                page,
                180.0 / 72.0,
                RenderTheme::Normal,
                true,
                &opts.limits,
            )?;
            let rgb = rgba_to_rgb(&rast.rgba);
            if let Ok(res) = engine.recognize_image_rgb(
                page,
                rast.width,
                rast.height,
                rgb,
                metrics.width_pt,
                metrics.height_pt,
            ) && !res.layer.lines.is_empty()
            {
                layer = res.layer;
            }
        }
        layers.push(layer);
    }
    Ok(layers)
}

fn rgba_to_rgb(rgba: &[u8]) -> Vec<u8> {
    let mut rgb = Vec::with_capacity((rgba.len() / 4).saturating_mul(3));
    for px in rgba.as_chunks::<4>().0 {
        rgb.extend_from_slice(&px[..3]);
    }
    rgb
}

fn label_for_doc(doc: &PdfDocument, fallback: &str) -> String {
    doc.path()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .map(str::to_owned)
        .unwrap_or_else(|| fallback.to_owned())
}
