//! Unicode/CJK word-wrapping, paragraph alignment, and rotation-exact PDF text
//! stream emission for direct content editing.

use crate::content_edit::font_embed::{EmbeddedFont, FontRegistry, FontSlot};
use rpg_model::{EditableTextBlock, PageMetrics, PagePoint, TextAlign};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// One laid-out visual line composed of contiguous single-font runs.
struct WrappedLine {
    runs: Vec<(FontSlot, String)>,
    width_pt: f32,
}

/// Emit PDF content-stream operators drawing `block` inside `block.rect` with full
/// support for Latin + CJK wrapping, alignment, synthetic italic slant, and page `/Rotate`.
pub(crate) fn emit_text_block_ops(
    out: &mut String,
    block: &EditableTextBlock,
    metrics: &PageMetrics,
    registry: &mut FontRegistry,
    fonts: &BTreeMap<FontSlot, EmbeddedFont>,
    used_slots: &mut BTreeSet<FontSlot>,
) {
    if block.deleted
        || block.text.is_empty()
        || !block.rect.x0.is_finite()
        || !block.rect.y0.is_finite()
        || !block.rect.x1.is_finite()
        || !block.rect.y1.is_finite()
    {
        return;
    }
    let style = block.style;
    let raw_fs = if style.font_size_pt.is_finite() {
        style.font_size_pt
    } else {
        12.0
    };
    let fs = raw_fs.clamp(6.0, 144.0);
    let max_w = block.rect.width().max(fs * 2.0);
    let raw_lh = if style.line_height_ratio.is_finite() {
        style.line_height_ratio
    } else {
        1.25
    };
    let line_step = fs * raw_lh.clamp(1.0, 2.5);
    let lines = wrap_paragraph(&block.text, max_w, fs, style.family, style.bold, registry);
    if lines.is_empty() {
        return;
    }

    let tf = metrics.transform();
    let [r, g, b] = style.color.rgb_f32();
    let skew = if style.italic { 0.2125_f64 } else { 0.0 };

    out.push_str("q\n");
    let _ = writeln!(out, "{r:.4} {g:.4} {b:.4} rg");
    out.push_str("BT\n");

    let mut cur_font_slot: Option<FontSlot> = None;

    for (line_idx, line) in lines.iter().enumerate() {
        let baseline_y = block.rect.y0 + fs * 0.85 + line_idx as f32 * line_step;
        let x_start = match style.align {
            TextAlign::Left => block.rect.x0,
            TextAlign::Center => block.rect.x0 + ((max_w - line.width_pt) * 0.5).max(0.0),
            TextAlign::Right => block.rect.x0 + (max_w - line.width_pt).max(0.0),
        };

        // Compute exact affine basis in PDF user space so 0/90/180/270° rotated pages render upright.
        let o = tf.page_to_pdf(PagePoint::new(x_start, baseline_y));
        let p_rx = tf.page_to_pdf(PagePoint::new(x_start + 1.0, baseline_y));
        let p_up = tf.page_to_pdf(PagePoint::new(x_start, baseline_y - 1.0));
        let ux = (f64::from(p_rx.x - o.x), f64::from(p_rx.y - o.y));
        let uy = (f64::from(p_up.x - o.x), f64::from(p_up.y - o.y));
        let uy_skew = (uy.0 + skew * ux.0, uy.1 + skew * ux.1);

        let _ = writeln!(
            out,
            "{:.5} {:.5} {:.5} {:.5} {:.3} {:.3} Tm",
            ux.0, ux.1, uy_skew.0, uy_skew.1, o.x, o.y
        );

        for (slot, run_text) in &line.runs {
            if run_text.is_empty() {
                continue;
            }
            let Some(emb) = fonts.get(slot) else {
                continue;
            };
            used_slots.insert(*slot);
            if cur_font_slot != Some(*slot) {
                let _ = writeln!(out, "/{} {:.2} Tf", emb.resource_name(), fs);
                cur_font_slot = Some(*slot);
            }
            let operand = emb.encode_text_operand(run_text);
            let _ = writeln!(out, "{operand} Tj");
        }
    }

    out.push_str("ET\nQ\n");
}

fn wrap_paragraph(
    text: &str,
    max_w: f32,
    fs: f32,
    family: rpg_model::TextFontFamily,
    bold: bool,
    registry: &mut FontRegistry,
) -> Vec<WrappedLine> {
    let mut lines = Vec::new();
    for raw_para in text.split('\n') {
        let para = raw_para.trim_end_matches('\r');
        if para.is_empty() {
            lines.push(WrappedLine {
                runs: Vec::new(),
                width_pt: 0.0,
            });
            continue;
        }
        let tokens = tokenize_breakable(para);
        let mut cur_line = String::new();
        let mut cur_w = 0.0f32;

        for tok in tokens {
            let tok_w: f32 = tok
                .chars()
                .map(|c| registry.char_advance_pt(family, bold, c, fs))
                .sum();
            let trimmed_start = cur_line.is_empty() && tok.chars().all(char::is_whitespace);
            if trimmed_start {
                continue;
            }
            if !cur_line.is_empty() && cur_w + tok_w > max_w + 1.0 {
                let flushed = cur_line.trim_end().to_owned();
                let flushed_w = measure_str(&flushed, family, bold, fs, registry);
                lines.push(build_wrapped_line(
                    &flushed, flushed_w, family, bold, registry,
                ));
                cur_line.clear();
                cur_w = 0.0;
                if tok.chars().all(char::is_whitespace) {
                    continue;
                }
            }
            // If a single long word exceeds max_w, break at character boundary cleanly.
            if cur_line.is_empty() && tok_w > max_w + 1.0 && tok.chars().count() > 1 {
                for ch in tok.chars() {
                    let cw = registry.char_advance_pt(family, bold, ch, fs);
                    if !cur_line.is_empty() && cur_w + cw > max_w + 1.0 {
                        lines.push(build_wrapped_line(&cur_line, cur_w, family, bold, registry));
                        cur_line.clear();
                        cur_w = 0.0;
                    }
                    cur_line.push(ch);
                    cur_w += cw;
                }
            } else {
                cur_line.push_str(&tok);
                cur_w += tok_w;
            }
        }
        if !cur_line.is_empty() {
            let flushed = cur_line.trim_end().to_owned();
            let flushed_w = measure_str(&flushed, family, bold, fs, registry);
            lines.push(build_wrapped_line(
                &flushed, flushed_w, family, bold, registry,
            ));
        }
    }
    lines
}

fn tokenize_breakable(para: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut word = String::new();
    for ch in para.chars() {
        if ch.is_whitespace() || is_cjk_breakable(ch) {
            if !word.is_empty() {
                tokens.push(std::mem::take(&mut word));
            }
            tokens.push(ch.to_string());
        } else {
            word.push(ch);
        }
    }
    if !word.is_empty() {
        tokens.push(word);
    }
    tokens
}

fn is_cjk_breakable(ch: char) -> bool {
    let u = ch as u32;
    matches!(
        u,
        0x2E80..=0x9FFF | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFFEF | 0x20000..=0x2FA1F
    )
}

fn measure_str(
    s: &str,
    family: rpg_model::TextFontFamily,
    bold: bool,
    fs: f32,
    registry: &mut FontRegistry,
) -> f32 {
    s.chars()
        .map(|c| registry.char_advance_pt(family, bold, c, fs))
        .sum()
}

fn build_wrapped_line(
    line: &str,
    width_pt: f32,
    family: rpg_model::TextFontFamily,
    bold: bool,
    registry: &mut FontRegistry,
) -> WrappedLine {
    let mut runs: Vec<(FontSlot, String)> = Vec::new();
    for ch in line.chars() {
        let slot = registry.choose_slot(family, bold, ch);
        if let Some((last_slot, buf)) = runs.last_mut()
            && *last_slot == slot
        {
            buf.push(ch);
        } else {
            runs.push((slot, ch.to_string()));
        }
    }
    WrappedLine { runs, width_pt }
}
