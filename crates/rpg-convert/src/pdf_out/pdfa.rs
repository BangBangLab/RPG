//! ISO 19005 (PDF/A-1b/2b/2u/3b/3u/4) archival export pipeline (`export_pdf_to_pdfa`).

use crate::error::ConvertError;
use crate::pdf_in::{PdfToIrOptions, pdf_to_ir};
use crate::pdf_out::fonts::{FaceId, PdfFontBank};
use crate::pdf_out::pdfa_doc::{
    build_krilla_pdfa_document, encode_opaque_rgb_png, is_forbidden_pdfa_char, rgba_to_opaque_rgb,
};
use crate::pdf_out::{CreateOptions, PageSizePreset, ir_to_pdf};
use krilla::color::rgb;
use krilla::destination::XyzDestination;
use krilla::geom::{Point, Size, Transform};
use krilla::image::Image;
use krilla::outline::{Outline, OutlineNode as KrillaOutlineNode};
use krilla::page::PageSettings;
use krilla::paint::Fill;
use krilla::surface::Surface;
use krilla::text::TextDirection;
use rpg_io::atomic_write;
use rpg_model::{
    JobToken, OutlineNode, PageIndex, PageTextLayer, PdfAAttachment, PdfAAuditReport,
    PdfAConversionMode, PdfALevel, ResourceLimits, WritingDirection,
};
use rpg_ocr::OcrEngine;
use rpg_pdf::{PdfDocument, audit_pdfa};
use rpg_render::{RenderTheme, rasterize_page};
use rpg_text::extract_page_text;
use std::path::{Path, PathBuf};

/// Configuration for exporting an existing [`PdfDocument`] to an ISO 19005 PDF/A archive.
#[derive(Debug, Clone)]
pub struct PdfAExportOptions {
    /// Target ISO 19005 conformance level (`PDF/A-2u` default).
    pub level: PdfALevel,
    /// Archival conversion strategy (`ArchivalRasterText` default).
    pub mode: PdfAConversionMode,
    /// Rasterization DPI for `ArchivalRasterText` mode (`96.0..=300.0`, default `200.0`).
    pub dpi: f32,
    /// Automatically run offline OCR on scanned pages lacking native Unicode text.
    pub auto_ocr: bool,
    /// Associated files embedded when targeting PDF/A-3 or PDF/A-4.
    pub attachments: Vec<PdfAAttachment>,
    /// Optional document title override.
    pub title: Option<String>,
    /// Optional document author override.
    pub author: Option<String>,
    /// Safety limits applied during rendering and post-export audit.
    pub limits: ResourceLimits,
}

impl Default for PdfAExportOptions {
    fn default() -> Self {
        Self {
            level: PdfALevel::A2u,
            mode: PdfAConversionMode::ArchivalRasterText,
            dpi: 200.0,
            auto_ocr: true,
            attachments: Vec::new(),
            title: None,
            author: None,
            limits: ResourceLimits::default(),
        }
    }
}

/// Summary report returned after exporting a PDF to PDF/A.
#[derive(Debug, Clone)]
pub struct PdfAExportReport {
    /// Written PDF/A file path.
    pub output_path: PathBuf,
    /// Target PDF/A conformance level.
    pub level: PdfALevel,
    /// Number of archived pages.
    pub page_count: usize,
    /// Number of pages that used offline OCR for Unicode text preservation.
    pub ocr_pages: usize,
    /// Written file size in bytes.
    pub output_bytes: u64,
    /// Post-export preflight audit verifying compliance on the written PDF/A file.
    pub audit: PdfAAuditReport,
}

/// Draw sanitized Unicode text behind an opaque archival page raster (zero transparency).
/// Anchors every word/vertical glyph directly at its display `CharBox` position to prevent drift.
#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
pub(crate) fn draw_searchable_text_underlay(
    surface: &mut Surface<'_>,
    layer: &PageTextLayer,
    fonts: &PdfFontBank,
) {
    surface.set_stroke(None);
    surface.set_fill(Some(Fill {
        paint: rgb::Color::new(0, 0, 0).into(),
        ..Default::default()
    }));

    for line in &layer.lines {
        if line.chars.is_empty() {
            continue;
        }
        let is_vertical = line.direction == WritingDirection::Vertical;
        let mut run_text = String::new();
        let mut run_face: Option<FaceId> = None;
        let mut run_x0 = 0.0f32;
        let mut run_x1 = 0.0f32;
        let mut run_y = 0.0f32;
        let mut run_size = 10.0f32;
        let mut prev_x1 = 0.0f32;

        let flush_run = |surf: &mut Surface<'_>,
                         txt: &mut String,
                         face_opt: &mut Option<FaceId>,
                         x0: f32,
                         x1: f32,
                         y: f32,
                         sz: f32| {
            if let Some(face) = *face_opt
                && !txt.is_empty()
            {
                let eff_sz = sz.clamp(4.0, 96.0);
                let nat_w = fonts.measure_str(txt, false, false, eff_sz).max(0.5);
                let target_w = (x1 - x0).max(1.0);
                let h_scale = (target_w / nat_w).clamp(0.45, 1.8);
                surf.push_transform(&Transform::from_row(h_scale, 0.0, 0.0, 1.0, x0, y));
                surf.draw_text(
                    Point::from_xy(0.0, 0.0),
                    fonts.krilla_font(face),
                    eff_sz,
                    txt,
                    false,
                    TextDirection::Auto,
                );
                surf.pop();
            }
            txt.clear();
            *face_opt = None;
        };

        for cbox in &line.chars {
            let ch = cbox.ch;
            if is_forbidden_pdfa_char(ch) || ch.is_control() {
                continue;
            }
            if ch.is_whitespace() {
                // Split runs on whitespace so every word re-anchors precisely to its exact `x0`!
                flush_run(
                    surface,
                    &mut run_text,
                    &mut run_face,
                    run_x0,
                    run_x1,
                    run_y,
                    run_size,
                );
                continue;
            }
            let sz = if is_vertical {
                cbox.rect.width().max(cbox.rect.height()).clamp(5.0, 72.0)
            } else {
                cbox.rect.height().clamp(5.0, 72.0)
            };
            let (face, _) = fonts.resolve_char(ch, false, false, sz);
            if !fonts.has_glyph(face, ch) {
                continue;
            }
            let baseline_y = (cbox.rect.y0 + cbox.rect.height() * 0.85).max(sz);

            if is_vertical {
                // Draw each vertical glyph at its exact (x0, baseline_y) box instead of flattening horizontally.
                flush_run(
                    surface,
                    &mut run_text,
                    &mut run_face,
                    run_x0,
                    run_x1,
                    run_y,
                    run_size,
                );
                let s = ch.to_string();
                surface.draw_text(
                    Point::from_xy(cbox.rect.x0, baseline_y),
                    fonts.krilla_font(face),
                    sz,
                    &s,
                    false,
                    TextDirection::Auto,
                );
                continue;
            }

            let gap = if run_face.is_some() {
                cbox.rect.x0 - prev_x1
            } else {
                0.0
            };
            let need_split =
                run_face.is_some_and(|f| f != face) || gap > sz * 0.35 || gap < -sz * 0.5;
            if need_split {
                flush_run(
                    surface,
                    &mut run_text,
                    &mut run_face,
                    run_x0,
                    run_x1,
                    run_y,
                    run_size,
                );
            }
            if run_face.is_none() {
                run_face = Some(face);
                run_x0 = cbox.rect.x0;
                run_x1 = cbox.rect.x1;
                run_y = baseline_y;
                run_size = sz;
            } else {
                run_x1 = run_x1.max(cbox.rect.x1);
            }
            run_text.push(ch);
            prev_x1 = cbox.rect.x1;
        }
        flush_run(
            surface,
            &mut run_text,
            &mut run_face,
            run_x0,
            run_x1,
            run_y,
            run_size,
        );
    }
}

/// Export an existing [`PdfDocument`] to a verified ISO 19005 PDF/A file at `output`.
#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
pub fn export_pdf_to_pdfa(
    doc: &PdfDocument,
    opts: &PdfAExportOptions,
    ocr_engine: Option<&OcrEngine>,
    output: &Path,
    token: &JobToken,
) -> Result<PdfAExportReport, ConvertError> {
    token.check()?;
    let page_count = doc.page_count();

    if opts.mode == PdfAConversionMode::VectorRebuild {
        let ir_opts = PdfToIrOptions {
            pages: String::new(),
            extract_images: true,
            auto_ocr: opts.auto_ocr,
            insert_page_breaks: true,
            limits: opts.limits,
        };
        let mut ir = pdf_to_ir(doc, &ir_opts, ocr_engine, token)?;
        if let Some(t) = &opts.title {
            ir.meta.title = Some(t.clone());
        }
        if let Some(a) = &opts.author {
            ir.meta.author = Some(a.clone());
        }
        let create_opts = CreateOptions {
            page_size: PageSizePreset::A4,
            pdfa_level: Some(opts.level),
            pdfa_attachments: opts.attachments.clone(),
            title: opts.title.clone().or_else(|| doc.metadata().title.clone()),
            ..CreateOptions::default()
        };
        let report = ir_to_pdf(&ir, &create_opts, output, token)?;
        let audit = verify_written_pdfa(output, opts.level, &opts.limits)?;
        return Ok(PdfAExportReport {
            output_path: report.output_path,
            level: opts.level,
            page_count: report.page_count,
            ocr_pages: 0,
            output_bytes: report.output_bytes,
            audit,
        });
    }

    let fonts = PdfFontBank::load()?;
    let title = opts.title.as_deref().or(doc.metadata().title.as_deref());
    let author = opts.author.as_deref().or(doc.metadata().author.as_deref());
    let mut kdoc = build_krilla_pdfa_document(Some(opts.level), title, author, &opts.attachments)?;

    if !doc.outline().is_empty() {
        kdoc.set_outline(convert_doc_outline(doc.outline()));
    }

    let dpi = if opts.dpi.is_finite() {
        opts.dpi.clamp(96.0, 300.0)
    } else {
        200.0
    };
    let mut ocr_pages = 0usize;

    for idx in 0..page_count {
        token.check()?;
        let page_idx = PageIndex(idx as u32);
        let metrics = doc.page_metrics(page_idx)?;
        let settings = PageSettings::from_wh(metrics.width_pt, metrics.height_pt)
            .ok_or_else(|| ConvertError::Format("invalid source page dimensions".into()))?;

        let mut layer = extract_page_text(doc, page_idx)
            .ok()
            .filter(|l| !l.lines.is_empty());
        let raster = rasterize_page(
            doc,
            page_idx,
            dpi / 72.0,
            RenderTheme::Normal,
            true,
            &opts.limits,
        )?;
        if layer.is_none()
            && opts.auto_ocr
            && let Some(engine) = ocr_engine
        {
            let rgb = rgba_to_opaque_rgb(&raster.rgba);
            if let Ok(res) = engine.recognize_image_rgb(
                page_idx,
                raster.width,
                raster.height,
                rgb,
                metrics.width_pt,
                metrics.height_pt,
            ) && !res.layer.lines.is_empty()
            {
                layer = Some(res.layer);
                ocr_pages += 1;
            }
        }

        let png_bytes = encode_opaque_rgb_png(&raster.rgba, raster.width, raster.height)?;
        let kimg = Image::from_png(png_bytes.into(), false)
            .map_err(|e| ConvertError::Format(format!("PDF/A image encoding failed: {e}")))?;

        let mut page = kdoc.start_page_with(settings);
        let mut surface = page.surface();
        if let Some(ref text_layer) = layer {
            draw_searchable_text_underlay(&mut surface, text_layer, &fonts);
        }
        if let Some(size) = Size::from_wh(metrics.width_pt, metrics.height_pt) {
            surface.draw_image(kimg, size);
        }
        surface.finish();
        page.finish();
    }

    let bytes = kdoc.finish().map_err(|e| {
        ConvertError::Format(format!("PDF/A validation/serialization failed: {e:?}"))
    })?;
    atomic_write(output, None, |w| {
        w.write_all(&bytes)?;
        Ok(())
    })?;

    let audit = verify_written_pdfa(output, opts.level, &opts.limits)?;
    Ok(PdfAExportReport {
        output_path: output.to_path_buf(),
        level: opts.level,
        page_count,
        ocr_pages,
        output_bytes: bytes.len() as u64,
        audit,
    })
}

fn verify_written_pdfa(
    path: &Path,
    level: PdfALevel,
    limits: &ResourceLimits,
) -> Result<PdfAAuditReport, ConvertError> {
    let opened = PdfDocument::open(path, "", rpg_io::OpenPolicy::Auto, limits)?;
    Ok(audit_pdfa(&opened, level))
}

fn convert_doc_outline(nodes: &[OutlineNode]) -> Outline {
    fn to_krilla(node: &OutlineNode) -> KrillaOutlineNode {
        let page = node.target_page.map_or(0, |p| p.as_usize());
        let y = node.target_y.unwrap_or(0.0);
        let mut kn = KrillaOutlineNode::new(
            node.title.clone(),
            XyzDestination::new(page, Point::from_xy(0.0, y)),
        );
        for child in &node.children {
            kn.push_child(to_krilla(child));
        }
        kn
    }
    let mut outline = Outline::new();
    for node in nodes {
        outline.push_child(to_krilla(node));
    }
    outline
}
