//! Multi-run rich paragraph PDF stream emission supporting Left/Center/Right/Justify
//! alignment, exact first-baseline placement, underline strokes, Tier-1 original font
//! reuse, and rotation-exact (`0°/90°/180°/270°`) upright text matrices.

use super::font_embed::{EmbeddedFont, FontRegistry, FontSlot};
use super::orig_font::{OriginalFontEncoder, OriginalFontPool};
use super::text_wrap::{
    ResolvedFont, WrapCfg, WrappedLine, sanitize_fs, split_runs_by_newline, wrap_rich_paragraph,
};
use rpg_model::{AnnotColor, EditableTextBlock, PageMetrics, PagePoint, PageTransform, TextAlign};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// Emit PDF content-stream operators drawing rich `block` inside `block.rect`.
pub(crate) fn emit_text_block_ops(
    out: &mut String,
    block: &EditableTextBlock,
    metrics: &PageMetrics,
    registry: &mut FontRegistry,
    fonts: &BTreeMap<FontSlot, EmbeddedFont>,
    orig_fonts: &OriginalFontPool,
    used_slots: &mut BTreeSet<FontSlot>,
) {
    if block.deleted
        || !block.rect.x0.is_finite()
        || !block.rect.y0.is_finite()
        || !block.rect.x1.is_finite()
        || !block.rect.y1.is_finite()
    {
        return;
    }
    let rich_runs = block.effective_runs();
    if rich_runs.is_empty() {
        return;
    }
    let dom_fs = sanitize_fs(block.style.font_size_pt);
    let max_w = block.rect.width().max(dom_fs * 2.0);
    let lh_ratio = if block.style.line_height_ratio.is_finite() {
        block.style.line_height_ratio.clamp(1.0, 2.5)
    } else {
        1.25
    };
    let first_indent = if block.first_line_indent_pt.is_finite() {
        block.first_line_indent_pt.clamp(0.0, max_w * 0.45)
    } else {
        0.0
    };

    let paragraphs = split_runs_by_newline(&rich_runs);
    let mut lines: Vec<WrappedLine> = Vec::new();
    for (p_idx, p_runs) in paragraphs.iter().enumerate() {
        let cfg = WrapCfg {
            max_w,
            dom_fs,
            first_indent: if p_idx == 0 { first_indent } else { 0.0 },
            align: block.style.align,
        };
        wrap_rich_paragraph(p_runs, &cfg, registry, orig_fonts, &mut lines);
    }
    if lines.is_empty() {
        return;
    }

    let first_baseline = block
        .first_baseline_y
        .filter(|y| y.is_finite())
        .unwrap_or(block.rect.y0 + lines[0].max_fs * 0.85);

    let mut cur_y = first_baseline;
    let mut underlines: Vec<(f32, f32, f32, f32, AnnotColor)> = Vec::new();
    let tf = metrics.transform();

    out.push_str("q\nBT\n");
    for (line_idx, line) in lines.iter().enumerate() {
        if line_idx > 0 {
            cur_y += line.max_fs * lh_ratio;
        }
        let avail_w = (max_w - line.indent_pt).max(1.0);
        let x_base = match block.style.align {
            TextAlign::Left | TextAlign::Justify => block.rect.x0 + line.indent_pt,
            TextAlign::Center => block.rect.x0 + ((max_w - line.width_pt) * 0.5).max(0.0),
            TextAlign::Right => block.rect.x0 + (max_w - line.width_pt).max(0.0),
        };
        let extra_per_space = compute_justify_extra(line, block.style.align, avail_w);
        emit_single_line(
            out,
            line,
            (x_base, cur_y, extra_per_space),
            &tf,
            fonts,
            used_slots,
            &mut underlines,
        );
    }
    out.push_str("ET\n");

    for (x0, x1, y, thickness, color) in underlines {
        emit_underline_stroke(out, &tf, x0, x1, y, thickness, color);
    }
    out.push_str("Q\n");
}

fn emit_single_line(
    out: &mut String,
    line: &WrappedLine,
    (x_base, baseline_y, extra_per_space): (f32, f32, f32),
    tf: &PageTransform,
    fonts: &BTreeMap<FontSlot, EmbeddedFont>,
    used_slots: &mut BTreeSet<FontSlot>,
    underlines: &mut Vec<(f32, f32, f32, f32, AnnotColor)>,
) {
    let mut justify_shift = 0.0f32;
    for run in &line.runs {
        if run.text.is_empty() {
            continue;
        }
        let run_x = x_base + run.x_offset_pt + justify_shift;
        let is_justified_space = extra_per_space > 0.0 && run.text == " ";
        let fs = sanitize_fs(run.style.font_size_pt);
        let (res_name, operand, face_is_italic) = match &run.font {
            ResolvedFont::Original {
                escaped_key,
                is_italic,
            } => (
                escaped_key.as_str(),
                OriginalFontEncoder::encode_text_operand(&run.text),
                *is_italic,
            ),
            ResolvedFont::Embedded(slot) => {
                let Some(emb) = fonts.get(slot) else {
                    if is_justified_space {
                        justify_shift += extra_per_space;
                    }
                    continue;
                };
                used_slots.insert(*slot);
                (
                    emb.resource_name(),
                    emb.encode_text_operand(&run.text),
                    emb.face_is_italic(),
                )
            }
        };
        let [r, g, b] = run.style.color.rgb_f32();
        let _ = writeln!(out, "{r:.4} {g:.4} {b:.4} rg");
        let tc = if run.style.char_spacing_pt.is_finite() {
            run.style.char_spacing_pt.clamp(-2.0, 20.0)
        } else {
            0.0
        };
        let ts = if run.style.baseline_shift_pt.is_finite() {
            run.style.baseline_shift_pt.clamp(-24.0, 24.0)
        } else {
            0.0
        };
        let _ = writeln!(out, "{tc:.3} Tc {ts:.3} Ts");
        let _ = writeln!(out, "/{res_name} {fs:.2} Tf");

        let skew = if run.style.italic && !face_is_italic {
            0.2125_f64
        } else {
            0.0
        };
        let o = tf.page_to_pdf(PagePoint::new(run_x, baseline_y));
        let p_rx = tf.page_to_pdf(PagePoint::new(run_x + 1.0, baseline_y));
        let p_up = tf.page_to_pdf(PagePoint::new(run_x, baseline_y - 1.0));
        let ux = (f64::from(p_rx.x - o.x), f64::from(p_rx.y - o.y));
        let uy = (f64::from(p_up.x - o.x), f64::from(p_up.y - o.y));
        let uy_skew = (uy.0 + skew * ux.0, uy.1 + skew * ux.1);
        let _ = writeln!(
            out,
            "{:.5} {:.5} {:.5} {:.5} {:.3} {:.3} Tm",
            ux.0, ux.1, uy_skew.0, uy_skew.1, o.x, o.y
        );
        let _ = writeln!(out, "{operand} Tj");

        if run.style.underline {
            let ul_y = baseline_y + fs * 0.12 - ts;
            let thick = (fs * 0.065).clamp(0.5, 2.5);
            let ul_w = run.width_pt
                + if is_justified_space {
                    extra_per_space
                } else {
                    0.0
                };
            underlines.push((run_x, run_x + ul_w, ul_y, thick, run.style.color));
        }
        if is_justified_space {
            justify_shift += extra_per_space;
        }
    }
}

fn emit_underline_stroke(
    out: &mut String,
    tf: &PageTransform,
    x0: f32,
    x1: f32,
    y: f32,
    thickness: f32,
    color: AnnotColor,
) {
    let p0 = tf.page_to_pdf(PagePoint::new(x0, y));
    let p1 = tf.page_to_pdf(PagePoint::new(x1, y));
    let [r, g, b] = color.rgb_f32();
    let _ = writeln!(
        out,
        "{r:.4} {g:.4} {b:.4} RG {thickness:.2} w {:.3} {:.3} m {:.3} {:.3} l S",
        p0.x, p0.y, p1.x, p1.y
    );
}

fn compute_justify_extra(line: &WrappedLine, align: TextAlign, avail_w: f32) -> f32 {
    if align != TextAlign::Justify || !line.soft_wrapped {
        return 0.0;
    }
    let spaces = line.runs.iter().filter(|r| r.text == " ").count();
    if spaces == 0 {
        return 0.0;
    }
    let slack = (avail_w - line.width_pt).max(0.0);
    (slack / spaces as f32).min(line.max_fs * 0.85)
}
