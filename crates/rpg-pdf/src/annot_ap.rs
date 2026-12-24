//! ISO 32000 `/AP /N` Form XObject appearance stream builders for PDF annotations
//! with full CJK/Unicode subset font support and `/Rotate`-aware upright orientation.

use crate::ap_font::{ApFontSet, ApUsedFonts};
use crate::incremental::{IncrementalWriter, PdfObj};
use crate::pdf_util::{append_ellipse_ops, emit_form_xobject, emit_oriented_ap};
use rpg_model::{
    Annotation, AnnotationKind, PagePoint, PageRect, PageTransform, PdfRect, Rotation,
};
use std::fmt::Write as _;

/// Geometry & orientation context for building one annotation's `/AP /N` stream.
pub(crate) struct AnnotApGeom<'a> {
    pub disp_rect: PageRect,
    pub bbox_pdf: PdfRect,
    pub pdf_w: f32,
    pub pdf_h: f32,
    pub disp_w: f32,
    pub disp_h: f32,
    pub rotation: Rotation,
    pub tf: &'a PageTransform,
}

/// Build a visual `/AP /N` Form XObject stream for `annot`.
pub(crate) fn build_appearance_xobject(
    writer: &mut IncrementalWriter,
    annot: &Annotation,
    geom: &AnnotApGeom<'_>,
    fonts: &ApFontSet,
) -> u32 {
    let rgb = annot.color.rgb_f32();
    let alpha = annot.color.alpha_f32().clamp(0.1, 1.0);
    let mut ops = String::from("q\n");
    let mut used_fonts = ApUsedFonts::default();
    let (use_gs, oriented) =
        write_annot_ops(&mut ops, &annot.kind, rgb, geom, fonts, &mut used_fonts);
    ops.push_str("Q\n");

    let mut res_entries: Vec<(Vec<u8>, PdfObj)> = Vec::new();
    if use_gs {
        let gs_id = writer.add_object(PdfObj::dict(vec![
            ("Type", PdfObj::name("ExtGState")),
            ("ca", PdfObj::Real(f64::from(alpha))),
            ("CA", PdfObj::Real(f64::from(alpha))),
            ("BM", PdfObj::name("Multiply")),
        ]));
        res_entries.push((
            b"ExtGState".to_vec(),
            PdfObj::dict(vec![("GSa", PdfObj::Ref(gs_id, 0))]),
        ));
    }
    let font_entries = used_fonts.font_dict_entries(fonts);
    if !font_entries.is_empty() {
        res_entries.push((b"Font".to_vec(), PdfObj::Dict(font_entries)));
    }

    if oriented {
        emit_oriented_ap(
            writer,
            geom.disp_w,
            geom.disp_h,
            geom.rotation,
            PdfObj::Dict(res_entries),
            ops.into_bytes(),
            true,
        )
    } else {
        emit_form_xobject(
            writer,
            geom.pdf_w,
            geom.pdf_h,
            PdfObj::Dict(res_entries),
            ops.into_bytes(),
            true,
        )
    }
}

fn write_annot_ops(
    ops: &mut String,
    kind: &AnnotationKind,
    rgb: [f32; 3],
    g: &AnnotApGeom<'_>,
    fonts: &ApFontSet,
    used: &mut ApUsedFonts,
) -> (bool, bool) {
    match kind {
        AnnotationKind::Highlight { quads } => {
            write_highlight_ops(ops, quads, rgb, g.bbox_pdf, g.pdf_w, g.pdf_h, g.tf);
            (true, false)
        }
        AnnotationKind::Underline { quads } => {
            write_line_markup_ops(ops, quads, rgb, g, false);
            (false, false)
        }
        AnnotationKind::StrikeOut { quads } => {
            write_line_markup_ops(ops, quads, rgb, g, true);
            (false, false)
        }
        AnnotationKind::StickyNote => {
            // ISO 32000-1 §12.5.6.4: /Subtype /Text behaves as NoZoom | NoRotate;
            // keep /AP unrotated so Acrobat/PDFium/Poppler/MuPDF never double-rotate it.
            write_note_ops(ops, rgb, g.pdf_w, g.pdf_h);
            (false, false)
        }
        AnnotationKind::FreeText { text, font_size_pt } => {
            write_freetext_ops(ops, text, *font_size_pt, rgb, g, fonts, used);
            (false, true)
        }
        AnnotationKind::Ink {
            strokes,
            stroke_width,
        } => {
            write_ink_ops(ops, strokes, *stroke_width, rgb, g.bbox_pdf, g.tf);
            (false, false)
        }
        AnnotationKind::Rectangle { stroke_width, fill } => {
            write_rect_ops(ops, *stroke_width, *fill, rgb, g.pdf_w, g.pdf_h);
            (false, false)
        }
        AnnotationKind::Ellipse { stroke_width, fill } => {
            write_ellipse_ops(ops, *stroke_width, *fill, rgb, g.pdf_w, g.pdf_h);
            (false, false)
        }
        AnnotationKind::Arrow {
            start,
            end,
            stroke_width,
        } => {
            write_arrow_ops(ops, *start, *end, *stroke_width, rgb, g.bbox_pdf, g.tf);
            (false, false)
        }
        AnnotationKind::Stamp { kind } => {
            write_stamp_ops(ops, kind.label(), rgb, g.disp_w, g.disp_h, fonts, used);
            (false, true)
        }
        AnnotationKind::Redaction { .. } => {
            let _ = writeln!(
                ops,
                "/GSa gs 0.86 0.16 0.14 rg 0 0 {:.2} {:.2} re f 0.86 0.16 0.14 RG 1.2 w [4 2] 0 d 0.6 0.6 {:.2} {:.2} re S",
                g.disp_w,
                g.disp_h,
                (g.disp_w - 1.2).max(2.0),
                (g.disp_h - 1.2).max(2.0)
            );
            (true, true)
        }
    }
}

fn write_freetext_ops(
    ops: &mut String,
    text: &str,
    font_size_pt: f32,
    [r, g, b]: [f32; 3],
    geom: &AnnotApGeom<'_>,
    fonts: &ApFontSet,
    used: &mut ApUsedFonts,
) {
    let w = if geom.disp_w.is_finite() {
        geom.disp_w.max(2.0)
    } else {
        80.0
    };
    let h = if geom.disp_h.is_finite() {
        geom.disp_h.max(2.0)
    } else {
        24.0
    };
    let raw_fs = if font_size_pt.is_finite() {
        font_size_pt
    } else {
        12.0
    };
    let fs = raw_fs.clamp(6.0, 72.0);
    let _ = writeln!(
        ops,
        "1 1 0.96 rg {r:.3} {g:.3} {b:.3} RG 0.8 w 0.5 0.5 {:.2} {:.2} re B",
        (w - 1.0).max(2.0),
        (h - 1.0).max(2.0)
    );
    let clip_w = (w - 4.0).max(1.0);
    let clip_h = (h - 3.0).max(1.0);
    let _ = writeln!(ops, "q 2 1.5 {clip_w:.2} {clip_h:.2} re W n");
    let _ = writeln!(ops, "BT {r:.3} {g:.3} {b:.3} rg");
    let leading = fs * 1.25;
    let max_lines = ((h / leading).ceil() as usize).clamp(1, 256);
    let lines = fonts.wrap_text(text, fs, (w - 8.0).max(fs), max_lines);
    let mut y = (h - fs - 2.5).max(2.0);
    for line in &lines {
        if y < 1.0 {
            break;
        }
        let _ = writeln!(ops, "1 0 0 1 4 {y:.2} Tm");
        fonts.emit_text_line(ops, line, fs, None, used);
        y -= leading;
    }
    ops.push_str("ET Q\n");
}

fn write_stamp_ops(
    ops: &mut String,
    label: &str,
    [r, g, b]: [f32; 3],
    w: f32,
    h: f32,
    fonts: &ApFontSet,
    used: &mut ApUsedFonts,
) {
    let w = if w.is_finite() { w.max(8.0) } else { 120.0 };
    let h = if h.is_finite() { h.max(8.0) } else { 36.0 };
    let fs = (h * 0.45).clamp(10.0, 28.0);
    let _ = writeln!(
        ops,
        "{r:.3} {g:.3} {b:.3} RG 2.0 w 1.5 1.5 {:.2} {:.2} re S",
        (w - 3.0).max(4.0),
        (h - 3.0).max(4.0)
    );
    let clip_w = (w - 6.0).max(2.0);
    let clip_h = (h - 6.0).max(2.0);
    let baseline = ((h - fs) * 0.5 + 2.0).max(3.0);
    let _ = writeln!(
        ops,
        "q 3 3 {clip_w:.2} {clip_h:.2} re W n BT {r:.3} {g:.3} {b:.3} rg 1 0 0 1 8 {baseline:.2} Tm"
    );
    fonts.emit_text_line(ops, label, fs, Some((w - 12.0).max(fs)), used);
    ops.push_str("ET Q\n");
}

fn write_ink_ops(
    ops: &mut String,
    strokes: &[Vec<PagePoint>],
    stroke_width: f32,
    [r, g, b]: [f32; 3],
    bbox_pdf: PdfRect,
    tf: &PageTransform,
) {
    let _ = writeln!(ops, "{r:.3} {g:.3} {b:.3} RG {stroke_width:.2} w 1 J 1 j");
    for stroke in strokes {
        for (idx, &pt) in stroke.iter().enumerate() {
            let p = tf.page_to_pdf(pt);
            let op = if idx == 0 { "m" } else { "l" };
            let _ = writeln!(
                ops,
                "{:.2} {:.2} {op}",
                p.x - bbox_pdf.x0,
                p.y - bbox_pdf.y0
            );
        }
        if !stroke.is_empty() {
            ops.push_str("S\n");
        }
    }
}

fn write_rect_ops(
    ops: &mut String,
    stroke_width: f32,
    fill: Option<rpg_model::AnnotColor>,
    [r, g, b]: [f32; 3],
    w: f32,
    h: f32,
) {
    let sw = stroke_width.max(0.5);
    let _ = writeln!(ops, "{r:.3} {g:.3} {b:.3} RG {sw:.2} w");
    let half = sw * 0.5;
    if let Some(fc) = fill {
        let [fr, fg, fb] = fc.rgb_f32();
        let _ = writeln!(ops, "{fr:.3} {fg:.3} {fb:.3} rg");
    }
    let op = if fill.is_some() { "B" } else { "S" };
    let _ = writeln!(
        ops,
        "{half:.2} {half:.2} {:.2} {:.2} re {op}",
        (w - sw).max(1.0),
        (h - sw).max(1.0)
    );
}

fn write_ellipse_ops(
    ops: &mut String,
    stroke_width: f32,
    fill: Option<rpg_model::AnnotColor>,
    [r, g, b]: [f32; 3],
    w: f32,
    h: f32,
) {
    let sw = stroke_width.max(0.5);
    let _ = writeln!(ops, "{r:.3} {g:.3} {b:.3} RG {sw:.2} w");
    if let Some(fc) = fill {
        let [fr, fg, fb] = fc.rgb_f32();
        let _ = writeln!(ops, "{fr:.3} {fg:.3} {fb:.3} rg");
    }
    append_ellipse_ops(
        ops,
        w * 0.5,
        h * 0.5,
        ((w - sw) * 0.5).max(1.0),
        ((h - sw) * 0.5).max(1.0),
        if fill.is_some() { "B" } else { "S" },
    );
}

fn write_arrow_ops(
    ops: &mut String,
    start: PagePoint,
    end: PagePoint,
    stroke_width: f32,
    [r, g, b]: [f32; 3],
    bbox_pdf: PdfRect,
    tf: &PageTransform,
) {
    let ps = tf.page_to_pdf(start);
    let pe = tf.page_to_pdf(end);
    let (x0, y0) = (ps.x - bbox_pdf.x0, ps.y - bbox_pdf.y0);
    let (x1, y1) = (pe.x - bbox_pdf.x0, pe.y - bbox_pdf.y0);
    let angle = (y1 - y0).atan2(x1 - x0);
    let head = (stroke_width * 4.5).clamp(7.0, 18.0);
    let (a1, a2) = (angle + 2.6, angle - 2.6);
    let _ = writeln!(
        ops,
        "{r:.3} {g:.3} {b:.3} RG {stroke_width:.2} w 1 J {x0:.2} {y0:.2} m {x1:.2} {y1:.2} l {:.2} {:.2} m {x1:.2} {y1:.2} l {:.2} {:.2} l S",
        x1 + head * a1.cos(),
        y1 + head * a1.sin(),
        x1 + head * a2.cos(),
        y1 + head * a2.sin()
    );
}

fn write_highlight_ops(
    ops: &mut String,
    quads: &[rpg_model::PageRect],
    [r, g, b]: [f32; 3],
    bbox_pdf: PdfRect,
    w: f32,
    h: f32,
    tf: &PageTransform,
) {
    let _ = writeln!(ops, "/GSa gs {r:.3} {g:.3} {b:.3} rg");
    if quads.is_empty() {
        let _ = writeln!(ops, "0 0 {w:.2} {h:.2} re f");
        return;
    }
    for &q in quads {
        let qr = tf.page_rect_to_pdf(q);
        let lx = (qr.x0 - bbox_pdf.x0).clamp(0.0, w);
        let ly = (qr.y0 - bbox_pdf.y0).clamp(0.0, h);
        let _ = writeln!(
            ops,
            "{lx:.2} {ly:.2} {:.2} {:.2} re f",
            qr.width().max(1.0),
            qr.height().max(1.0)
        );
    }
}

fn write_line_markup_ops(
    ops: &mut String,
    quads: &[PageRect],
    [r, g, b]: [f32; 3],
    geom: &AnnotApGeom<'_>,
    center_y: bool,
) {
    let _ = writeln!(ops, "{r:.3} {g:.3} {b:.3} RG 1.4 w");
    let fallback = [geom.disp_rect];
    let rects: &[PageRect] = if quads.is_empty() { &fallback } else { quads };
    for &q in rects {
        // Project endpoints directly from display space so Underline & StrikeOut follow text
        // direction accurately across 0/90/180/270° rotated pages.
        let disp_y = if center_y {
            (q.y0 + q.y1) * 0.5
        } else {
            (q.y1 - 1.0).max(q.y0)
        };
        let p0 = geom.tf.page_to_pdf(PagePoint::new(q.x0, disp_y));
        let p1 = geom.tf.page_to_pdf(PagePoint::new(q.x1, disp_y));
        let _ = writeln!(
            ops,
            "{:.2} {:.2} m {:.2} {:.2} l S",
            p0.x - geom.bbox_pdf.x0,
            p0.y - geom.bbox_pdf.y0,
            p1.x - geom.bbox_pdf.x0,
            p1.y - geom.bbox_pdf.y0
        );
    }
}

fn write_note_ops(ops: &mut String, [r, g, b]: [f32; 3], w: f32, h: f32) {
    let _ = writeln!(
        ops,
        "{r:.3} {g:.3} {b:.3} rg 0.45 0.30 0.05 RG 1.0 w 1 1 {:.2} {:.2} re B",
        (w - 2.0).max(4.0),
        (h - 2.0).max(4.0)
    );
    let _ = writeln!(
        ops,
        "0.45 0.30 0.05 RG 0.9 w {:.2} {:.2} m {:.2} {:.2} l {:.2} {:.2} m {:.2} {:.2} l S",
        w * 0.22,
        h * 0.65,
        w * 0.78,
        h * 0.65,
        w * 0.22,
        h * 0.40,
        w * 0.65,
        h * 0.40
    );
}
