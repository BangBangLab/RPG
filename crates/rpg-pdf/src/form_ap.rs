//! ISO 32000 `/AP /N` Form XObject appearance stream builders and shared AcroForm
//! field-flag bitmasks used by both [`crate::forms`] and [`crate::form_design`].

use crate::incremental::{IncrementalWriter, PdfObj};
use crate::pdf_util::{append_ellipse_ops, pdf_ascii_literal};
use rpg_model::Rotation;
use std::fmt::Write as _;

pub(crate) const FLAG_READ_ONLY: u32 = 1 << 0;
pub(crate) const FLAG_REQUIRED: u32 = 1 << 1;
pub(crate) const FLAG_MULTILINE: u32 = 1 << 12;
pub(crate) const FLAG_RADIO: u32 = 1 << 15;
pub(crate) const FLAG_PUSHBUTTON: u32 = 1 << 16;
pub(crate) const FLAG_COMBO: u32 = 1 << 17;
pub(crate) const FLAG_EDITABLE_CHOICE: u32 = 1 << 18;

/// Emit a Form XObject whose internal drawing space `(disp_w, disp_h)` is upright
/// in display orientation and rotated cleanly via `/Matrix` when the page has `/Rotate`.
fn emit_oriented_ap(
    writer: &mut IncrementalWriter,
    disp_w: f32,
    disp_h: f32,
    rotation: Rotation,
    resources: PdfObj,
    data: Vec<u8>,
    compress: bool,
) -> u32 {
    let matrix = match rotation {
        Rotation::Deg0 => None,
        Rotation::Deg90 => Some([0.0_f64, 1.0, -1.0, 0.0, f64::from(disp_h), 0.0]),
        Rotation::Deg180 => Some([-1.0, 0.0, 0.0, -1.0, f64::from(disp_w), f64::from(disp_h)]),
        Rotation::Deg270 => Some([0.0, -1.0, 1.0, 0.0, 0.0, f64::from(disp_w)]),
    };
    let mut dict = vec![
        (b"Type".to_vec(), PdfObj::name("XObject")),
        (b"Subtype".to_vec(), PdfObj::name("Form")),
        (
            b"BBox".to_vec(),
            PdfObj::Array(vec![
                PdfObj::Int(0),
                PdfObj::Int(0),
                PdfObj::Real(f64::from(disp_w)),
                PdfObj::Real(f64::from(disp_h)),
            ]),
        ),
        (b"Resources".to_vec(), resources),
    ];
    if let Some(m) = matrix {
        dict.push((
            b"Matrix".to_vec(),
            PdfObj::Array(m.into_iter().map(PdfObj::Real).collect()),
        ));
    }
    writer.add_object(PdfObj::Stream {
        dict,
        data,
        compress,
    })
}

pub(crate) fn emit_text_widget_ap(
    writer: &mut IncrementalWriter,
    value: &str,
    multiline: bool,
    w: f32,
    h: f32,
    rotation: Rotation,
    helv_font_id: u32,
) -> u32 {
    let fs = if multiline {
        11.0_f32.min((h * 0.45).max(7.0))
    } else {
        (h * 0.62).clamp(8.0, 16.0)
    };
    let mut ops = String::new();
    let _ = writeln!(
        ops,
        "q 0.98 0.99 1 rg 0.55 0.62 0.75 RG 0.8 w 0.5 0.5 {:.2} {:.2} re B Q",
        (w - 1.0).max(2.0),
        (h - 1.0).max(2.0)
    );
    let clip_w = (w - 4.0).max(1.0);
    let clip_h = (h - 3.0).max(1.0);
    let _ = writeln!(
        ops,
        "/Tx BMC q 2 1.5 {clip_w:.2} {clip_h:.2} re W n BT /Helv {fs:.1} Tf 0.1 0.12 0.18 rg"
    );
    if multiline {
        let leading = fs * 1.25;
        let mut y = (h - fs - 3.0).max(2.0);
        for line in value.lines() {
            if y < 1.0 {
                break;
            }
            let safe = pdf_ascii_literal(line);
            let _ = writeln!(ops, "1 0 0 1 4 {y:.2} Tm ({safe}) Tj");
            y -= leading;
        }
    } else {
        let safe = pdf_ascii_literal(&value.replace(['\r', '\n'], " "));
        let baseline = ((h - fs) * 0.5 + 1.5).max(2.0);
        let _ = writeln!(ops, "4 {baseline:.2} Td ({safe}) Tj");
    }
    ops.push_str("ET Q EMC\n");
    let res = PdfObj::dict(vec![(
        "Font",
        PdfObj::dict(vec![("Helv", PdfObj::Ref(helv_font_id, 0))]),
    )]);
    emit_oriented_ap(writer, w, h, rotation, res, ops.into_bytes(), true)
}

pub(crate) fn emit_checkbox_ap(
    writer: &mut IncrementalWriter,
    checked: bool,
    w: f32,
    h: f32,
    rotation: Rotation,
) -> u32 {
    let mut ops = String::new();
    if checked {
        let _ = writeln!(
            ops,
            "q 0.18 0.40 0.88 rg 0.5 0.5 {:.2} {:.2} re f 1 1 1 RG {:.2} w 1 J 1 j {:.2} {:.2} m {:.2} {:.2} l {:.2} {:.2} l S Q",
            (w - 1.0).max(2.0),
            (h - 1.0).max(2.0),
            (w.min(h) * 0.14).clamp(1.2, 3.0),
            w * 0.22,
            h * 0.50,
            w * 0.44,
            h * 0.26,
            w * 0.80,
            h * 0.74
        );
    } else {
        let _ = writeln!(
            ops,
            "q 1 1 1 rg 0.45 0.50 0.60 RG 1 w 0.5 0.5 {:.2} {:.2} re B Q",
            (w - 1.0).max(2.0),
            (h - 1.0).max(2.0)
        );
    }
    emit_oriented_ap(
        writer,
        w,
        h,
        rotation,
        PdfObj::Dict(Vec::new()),
        ops.into_bytes(),
        false,
    )
}

pub(crate) fn emit_radio_ap(
    writer: &mut IncrementalWriter,
    selected: bool,
    w: f32,
    h: f32,
    rotation: Rotation,
) -> u32 {
    let r = (w.min(h) * 0.45).max(2.0);
    let cx = w * 0.5;
    let cy = h * 0.5;
    let mut ops = String::from("q 1 1 1 rg 0.35 0.42 0.56 RG 1.1 w\n");
    append_ellipse_ops(&mut ops, cx, cy, r, r, "B");
    if selected {
        let ir = r * 0.52;
        ops.push_str("0.18 0.40 0.88 rg ");
        append_ellipse_ops(&mut ops, cx, cy, ir, ir, "f");
    }
    ops.push_str("Q\n");
    emit_oriented_ap(
        writer,
        w,
        h,
        rotation,
        PdfObj::Dict(Vec::new()),
        ops.into_bytes(),
        false,
    )
}

pub(crate) fn emit_signature_placeholder_ap(
    writer: &mut IncrementalWriter,
    label: &str,
    w: f32,
    h: f32,
    rotation: Rotation,
    helv_font_id: u32,
) -> u32 {
    let fs = (h * 0.30).clamp(8.0, 12.0);
    let safe = pdf_ascii_literal(if label.trim().is_empty() {
        "Digital Signature"
    } else {
        label
    });
    let mut ops = String::new();
    let _ = writeln!(
        ops,
        "q 0.94 0.97 1 rg 0.16 0.42 0.86 RG 1.1 w [4 2] 0 d 0.8 0.8 {:.2} {:.2} re B",
        (w - 1.6).max(2.0),
        (h - 1.6).max(2.0)
    );
    let _ = writeln!(
        ops,
        "[] 0 d 0.16 0.42 0.86 rg 0.8 0.8 4.0 {:.2} re f",
        (h - 1.6).max(2.0)
    );
    let _ = writeln!(
        ops,
        "BT /Helv {fs:.1} Tf 0.14 0.30 0.62 rg 10 {:.2} Td ({safe}) Tj ET Q",
        ((h - fs) * 0.5 + 1.5).max(3.0)
    );
    let res = PdfObj::dict(vec![(
        "Font",
        PdfObj::dict(vec![("Helv", PdfObj::Ref(helv_font_id, 0))]),
    )]);
    emit_oriented_ap(writer, w, h, rotation, res, ops.into_bytes(), true)
}
