//! ISO 32000 `/AP /N` Form XObject appearance stream builders and shared AcroForm
//! field-flag bitmasks used by both [`crate::forms`] and [`crate::form_design`],
//! supporting full CJK/Unicode text subsets and 0°/90°/180°/270° rotated pages.

use crate::ap_font::{ApFontSet, ApUsedFonts};
use crate::incremental::{IncrementalWriter, PdfObj};
use crate::pdf_util::{append_ellipse_ops, emit_oriented_ap};
use rpg_model::Rotation;
use std::fmt::Write as _;

pub(crate) const FLAG_READ_ONLY: u32 = 1 << 0;
pub(crate) const FLAG_REQUIRED: u32 = 1 << 1;
pub(crate) const FLAG_MULTILINE: u32 = 1 << 12;
pub(crate) const FLAG_RADIO: u32 = 1 << 15;
pub(crate) const FLAG_PUSHBUTTON: u32 = 1 << 16;
pub(crate) const FLAG_COMBO: u32 = 1 << 17;
pub(crate) const FLAG_EDITABLE_CHOICE: u32 = 1 << 18;

pub(crate) fn emit_text_widget_ap(
    writer: &mut IncrementalWriter,
    value: &str,
    multiline: bool,
    w: f32,
    h: f32,
    rotation: Rotation,
    fonts: &ApFontSet,
) -> u32 {
    let w = if w.is_finite() { w.max(8.0) } else { 120.0 };
    let h = if h.is_finite() { h.max(8.0) } else { 22.0 };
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
        "/Tx BMC q 2 1.5 {clip_w:.2} {clip_h:.2} re W n BT 0.1 0.12 0.18 rg"
    );
    let mut used = ApUsedFonts::default();
    if multiline {
        let leading = fs * 1.25;
        let max_lines = ((h / leading).ceil() as usize).clamp(1, 256);
        let mut y = (h - fs - 3.0).max(2.0);
        for line in fonts.wrap_text(value, fs, (w - 8.0).max(fs), max_lines) {
            if y < 1.0 {
                break;
            }
            let _ = writeln!(ops, "1 0 0 1 4 {y:.2} Tm");
            fonts.emit_text_line(&mut ops, &line, fs, None, &mut used);
            y -= leading;
        }
    } else {
        let single: String = value
            .chars()
            .take(1024)
            .map(|c| if matches!(c, '\r' | '\n') { ' ' } else { c })
            .collect();
        let baseline = ((h - fs) * 0.5 + 1.5).max(2.0);
        let _ = writeln!(ops, "1 0 0 1 4 {baseline:.2} Tm");
        fonts.emit_text_line(&mut ops, &single, fs, Some((w - 8.0).max(fs)), &mut used);
    }
    ops.push_str("ET Q EMC\n");
    let mut font_entries = used.font_dict_entries(fonts);
    if font_entries.is_empty() && fonts.helv_font_id != 0 {
        font_entries.push((b"Helv".to_vec(), PdfObj::Ref(fonts.helv_font_id, 0)));
    }
    let res = PdfObj::dict(vec![("Font", PdfObj::Dict(font_entries))]);
    emit_oriented_ap(writer, w, h, rotation, res, ops.into_bytes(), true)
}

pub(crate) fn emit_checkbox_ap(
    writer: &mut IncrementalWriter,
    checked: bool,
    w: f32,
    h: f32,
    rotation: Rotation,
) -> u32 {
    let w = if w.is_finite() { w.max(8.0) } else { 14.0 };
    let h = if h.is_finite() { h.max(8.0) } else { 14.0 };
    let mut ops = String::new();
    if checked {
        let _ = writeln!(
            ops,
            "q 0.776 0.133 0.169 rg 0.5 0.5 {:.2} {:.2} re f 1 1 1 RG {:.2} w 1 J 1 j {:.2} {:.2} m {:.2} {:.2} l {:.2} {:.2} l S Q",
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
    let w = if w.is_finite() { w.max(8.0) } else { 14.0 };
    let h = if h.is_finite() { h.max(8.0) } else { 14.0 };
    let r = (w.min(h) * 0.45).max(2.0);
    let cx = w * 0.5;
    let cy = h * 0.5;
    let mut ops = String::from("q 1 1 1 rg 0.35 0.42 0.56 RG 1.1 w\n");
    append_ellipse_ops(&mut ops, cx, cy, r, r, "B");
    if selected {
        let ir = r * 0.52;
        ops.push_str("0.776 0.133 0.169 rg ");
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
    fonts: &ApFontSet,
) -> u32 {
    let w = if w.is_finite() { w.max(12.0) } else { 160.0 };
    let h = if h.is_finite() { h.max(12.0) } else { 44.0 };
    let fs = (h * 0.30).clamp(8.0, 12.0);
    let caption = if label.trim().is_empty() {
        "Digital Signature"
    } else {
        label
    };
    let mut ops = String::new();
    let _ = writeln!(
        ops,
        "q 0.99 0.96 0.96 rg 0.776 0.133 0.169 RG 1.1 w [4 2] 0 d 0.8 0.8 {:.2} {:.2} re B",
        (w - 1.6).max(2.0),
        (h - 1.6).max(2.0)
    );
    let _ = writeln!(
        ops,
        "[] 0 d 0.776 0.133 0.169 rg 0.8 0.8 4.0 {:.2} re f",
        (h - 1.6).max(2.0)
    );
    let clip_w = (w - 8.0).max(2.0);
    let clip_h = (h - 4.0).max(2.0);
    let baseline = ((h - fs) * 0.5 + 1.5).max(3.0);
    let _ = writeln!(
        ops,
        "q 6 2 {clip_w:.2} {clip_h:.2} re W n BT 0.55 0.10 0.14 rg 1 0 0 1 10 {baseline:.2} Tm"
    );
    let mut used = ApUsedFonts::default();
    fonts.emit_text_line(&mut ops, caption, fs, Some((w - 14.0).max(fs)), &mut used);
    ops.push_str("ET Q Q\n");
    let mut font_entries = used.font_dict_entries(fonts);
    if font_entries.is_empty() && fonts.helv_font_id != 0 {
        font_entries.push((b"Helv".to_vec(), PdfObj::Ref(fonts.helv_font_id, 0)));
    }
    let res = PdfObj::dict(vec![("Font", PdfObj::Dict(font_entries))]);
    emit_oriented_ap(writer, w, h, rotation, res, ops.into_bytes(), true)
}
