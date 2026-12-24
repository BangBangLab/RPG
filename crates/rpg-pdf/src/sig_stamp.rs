//! Vector `/AP /N` appearance stream generator for visible PDF digital signature seals.

use crate::incremental::{IncrementalWriter, PdfObj};
use crate::pdf_util::{emit_form_xobject, pdf_ascii_literal};
use crate::sig_io::SignatureEmitSpec;
use rpg_model::PdfRect;
use std::fmt::Write as _;

/// Emit a crisp vector appearance Form XObject (`/AP /N`) for a visible signature widget.
pub(crate) fn emit_signature_stamp_ap(
    writer: &mut IncrementalWriter,
    rect: PdfRect,
    spec: &SignatureEmitSpec,
    helv_font_id: u32,
) -> u32 {
    let w = rect.width().max(120.0);
    let h = rect.height().max(48.0);
    let mut ops = String::new();

    // Soft light-blue card background + crisp cobalt border + left accent bar.
    let _ = writeln!(
        ops,
        "q 0.96 0.98 1.00 rg 0.14 0.39 0.85 RG 1.2 w 1 1 {:.2} {:.2} re B",
        w - 2.0,
        h - 2.0
    );
    let _ = writeln!(ops, "0.14 0.39 0.85 rg 1 1 5 {:.2} re f", h - 2.0);

    // Vertically center the 3-line seal typography around `cy` for any stamp height.
    let cy = h * 0.5;
    let _ = writeln!(
        ops,
        "0.11 0.62 0.36 RG 2.0 w 14 {:.2} m 19.5 {:.2} l 30 {:.2} l S",
        cy,
        cy - 5.5,
        cy + 7.5
    );

    // Truncate raw strings BEFORE `pdf_ascii_literal` so we never slice inside an escape sequence.
    let raw_title: String = format!("Digitally signed by {}", spec.signer_name)
        .chars()
        .take(40)
        .collect();
    let _ = writeln!(
        ops,
        "BT 0.08 0.14 0.24 rg /F1 9.0 Tf 37 {:.2} Td ({}) Tj ET",
        (cy + 10.5).min(h - 13.0),
        pdf_ascii_literal(&raw_title)
    );

    let raw_date: String = format!("Date: {}", spec.display_date)
        .chars()
        .take(44)
        .collect();
    let _ = writeln!(
        ops,
        "BT 0.24 0.31 0.42 rg /F1 7.6 Tf 37 {:.2} Td ({}) Tj ET",
        cy - 2.0,
        pdf_ascii_literal(&raw_date)
    );

    let mut sub_parts = Vec::new();
    if let Some(r) = &spec.appearance.reason
        && !r.is_empty()
    {
        sub_parts.push(format!("Reason: {r}"));
    }
    if let Some(l) = &spec.appearance.location
        && !l.is_empty()
    {
        sub_parts.push(format!("Loc: {l}"));
    }
    let raw_sub = if sub_parts.is_empty() {
        format!("Profile: {}", spec.sub_filter.as_pdf_name())
    } else {
        sub_parts.join(" | ")
    };
    let sub_trunc: String = raw_sub.chars().take(48).collect();
    let _ = writeln!(
        ops,
        "BT 0.32 0.40 0.50 rg /F1 7.2 Tf 37 {:.2} Td ({}) Tj ET Q",
        (cy - 14.0).max(7.0),
        pdf_ascii_literal(&sub_trunc)
    );

    let resources = PdfObj::dict(vec![(
        "Font",
        PdfObj::dict(vec![("F1", PdfObj::Ref(helv_font_id, 0))]),
    )]);
    emit_form_xobject(writer, w, h, resources, ops.into_bytes(), false)
}
