//! ISO 32000 `/AP /N` Form XObject appearance stream builders for PDF annotations.

use crate::incremental::{IncrementalWriter, PdfObj};
use crate::pdf_util::{append_ellipse_ops, emit_form_xobject, pdf_ascii_literal};
use rpg_model::{Annotation, AnnotationKind, PageTransform, PdfRect};
use std::fmt::Write as _;

/// Build a visual `/AP /N` Form XObject stream for `annot` in annotation-local PDF coordinates.
pub(crate) fn build_appearance_xobject(
    writer: &mut IncrementalWriter,
    annot: &Annotation,
    bbox_pdf: PdfRect,
    w: f32,
    h: f32,
    tf: &PageTransform,
    helv_font_id: u32,
) -> u32 {
    let rgb = annot.color.rgb_f32();
    let alpha = annot.color.alpha_f32().clamp(0.1, 1.0);
    let mut ops = String::from("q\n");
    let (use_gs, use_font) = write_annot_ops(&mut ops, &annot.kind, rgb, bbox_pdf, w, h, tf);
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
    if use_font {
        res_entries.push((
            b"Font".to_vec(),
            PdfObj::dict(vec![("Helv", PdfObj::Ref(helv_font_id, 0))]),
        ));
    }

    emit_form_xobject(
        writer,
        w,
        h,
        PdfObj::Dict(res_entries),
        ops.into_bytes(),
        true,
    )
}

fn write_annot_ops(
    ops: &mut String,
    kind: &AnnotationKind,
    [r, g, b]: [f32; 3],
    bbox_pdf: PdfRect,
    w: f32,
    h: f32,
    tf: &PageTransform,
) -> (bool, bool) {
    let mut use_gs = false;
    let mut use_font = false;
    match kind {
        AnnotationKind::Highlight { quads } => {
            use_gs = true;
            write_highlight_ops(ops, quads, [r, g, b], bbox_pdf, w, h, tf);
        }
        AnnotationKind::Underline { quads } => {
            write_line_markup_ops(ops, quads, [r, g, b], bbox_pdf, tf, false);
        }
        AnnotationKind::StrikeOut { quads } => {
            write_line_markup_ops(ops, quads, [r, g, b], bbox_pdf, tf, true);
        }
        AnnotationKind::StickyNote => write_note_ops(ops, [r, g, b], w, h),
        AnnotationKind::FreeText { text, font_size_pt } => {
            use_font = true;
            let fs = font_size_pt.clamp(6.0, 72.0);
            let _ = writeln!(
                ops,
                "1 1 0.96 rg {r:.3} {g:.3} {b:.3} RG 0.8 w 0.5 0.5 {:.2} {:.2} re B",
                (w - 1.0).max(2.0),
                (h - 1.0).max(2.0)
            );
            let safe = pdf_ascii_literal(text);
            let _ = writeln!(
                ops,
                "BT /Helv {fs:.1} Tf {r:.3} {g:.3} {b:.3} rg 4 {:.2} Td ({safe}) Tj ET",
                (h - fs - 2.0).max(2.0)
            );
        }
        AnnotationKind::Ink {
            strokes,
            stroke_width,
        } => {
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
        AnnotationKind::Rectangle { stroke_width, fill } => {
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
        AnnotationKind::Ellipse { stroke_width, fill } => {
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
        AnnotationKind::Arrow {
            start,
            end,
            stroke_width,
        } => {
            let ps = tf.page_to_pdf(*start);
            let pe = tf.page_to_pdf(*end);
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
        AnnotationKind::Stamp { kind } => {
            use_font = true;
            let fs = (h * 0.45).clamp(10.0, 28.0);
            let safe = pdf_ascii_literal(kind.label());
            let _ = writeln!(
                ops,
                "{r:.3} {g:.3} {b:.3} RG 2.0 w 1.5 1.5 {:.2} {:.2} re S",
                (w - 3.0).max(4.0),
                (h - 3.0).max(4.0)
            );
            let _ = writeln!(
                ops,
                "BT /Helv {fs:.1} Tf {r:.3} {g:.3} {b:.3} rg 8 {:.2} Td ({safe}) Tj ET",
                ((h - fs) * 0.5 + 2.0).max(3.0)
            );
        }
        AnnotationKind::Redaction { .. } => {
            use_gs = true;
            let _ = writeln!(
                ops,
                "/GSa gs 0.86 0.16 0.14 rg 0 0 {w:.2} {h:.2} re f 0.86 0.16 0.14 RG 1.2 w [4 2] 0 d 0.6 0.6 {:.2} {:.2} re S",
                (w - 1.2).max(2.0),
                (h - 1.2).max(2.0)
            );
        }
    }
    (use_gs, use_font)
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
    quads: &[rpg_model::PageRect],
    [r, g, b]: [f32; 3],
    bbox_pdf: PdfRect,
    tf: &PageTransform,
    center_y: bool,
) {
    let _ = writeln!(ops, "{r:.3} {g:.3} {b:.3} RG 1.4 w");
    for &q in quads {
        let qr = tf.page_rect_to_pdf(q);
        let lx0 = qr.x0 - bbox_pdf.x0;
        let lx1 = qr.x1 - bbox_pdf.x0;
        let ly = if center_y {
            (qr.y0 + qr.y1) * 0.5 - bbox_pdf.y0
        } else {
            (qr.y0 - bbox_pdf.y0) + 1.0
        };
        let _ = writeln!(ops, "{lx0:.2} {ly:.2} m {lx1:.2} {ly:.2} l S");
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
