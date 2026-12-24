//! Orientation-aware assembly of [`StyledGlyph`]s into [`StyledLine`]s with
//! column-gap span splitting so table columns remain cleanly separable.

use super::collector::StyledGlyph;
use super::{StyledLine, StyledSpan};
use rpg_model::{PageRect, WritingDirection};

/// Assemble positioned styled glyphs into reading-order [`StyledLine`]s across all 4 orientations.
pub(super) fn assemble_styled_lines(mut glyphs: Vec<StyledGlyph>) -> Vec<StyledLine> {
    if glyphs.is_empty() {
        return Vec::new();
    }

    let mut h0 = Vec::new();
    let mut h180 = Vec::new();
    let mut v90 = Vec::new();
    let mut v270 = Vec::new();
    for g in glyphs.drain(..) {
        match (g.direction, g.rotation_deg) {
            (WritingDirection::Horizontal, 180) => h180.push(g),
            (WritingDirection::Horizontal, _) => h0.push(g),
            (WritingDirection::Vertical, 270) => v270.push(g),
            (WritingDirection::Vertical, _) => v90.push(g),
        }
    }

    let mut lines = assemble_horizontal(h0, false);
    lines.extend(assemble_horizontal(h180, true));
    lines.extend(assemble_vertical(v90, false));
    lines.extend(assemble_vertical(v270, true));
    lines
}

#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
fn assemble_horizontal(mut glyphs: Vec<StyledGlyph>, reversed: bool) -> Vec<StyledLine> {
    if glyphs.is_empty() {
        return Vec::new();
    }
    for g in &mut glyphs {
        // Unshift text-rise (`Ts`) before horizontal line bucketing so superscripts/subscripts
        // sit on their host line's true baseline instead of pulling the line upward.
        if g.style.baseline_shift_pt.is_finite() && g.style.baseline_shift_pt.abs() <= 24.0 {
            g.baseline_y += g.style.baseline_shift_pt;
        }
    }
    glyphs.sort_by(|a, b| {
        a.baseline_y
            .total_cmp(&b.baseline_y)
            .then_with(|| a.rect.x0.total_cmp(&b.rect.x0))
    });

    let mut buckets: Vec<(f32, f32, Vec<StyledGlyph>)> = Vec::new();
    for g in glyphs {
        let matched = buckets.iter_mut().rev().take(6).find(|(by, fs, _)| {
            (g.baseline_y - *by).abs() <= (*fs).max(g.style.font_size_pt) * 0.45
        });
        if let Some((_, fs, list)) = matched {
            *fs = fs.max(g.style.font_size_pt);
            list.push(g);
        } else {
            buckets.push((g.baseline_y, g.style.font_size_pt, vec![g]));
        }
    }

    if reversed {
        buckets.sort_by(|a, b| b.0.total_cmp(&a.0));
    } else {
        buckets.sort_by(|a, b| a.0.total_cmp(&b.0));
    }

    let mut lines = Vec::with_capacity(buckets.len());
    for (baseline_y, max_size, mut row) in buckets {
        if reversed {
            row.sort_by(|a, b| b.rect.x1.total_cmp(&a.rect.x1));
        } else {
            row.sort_by(|a, b| a.rect.x0.total_cmp(&b.rect.x0));
        }

        let mut spans: Vec<StyledSpan> = Vec::new();
        let mut line_rect: Option<PageRect> = None;
        let mut prev_rect: Option<PageRect> = None;
        let mut prev_ch: Option<char> = None;

        for g in row {
            let (needs_space, column_break) = if let (Some(pr), Some(pc)) = (prev_rect, prev_ch) {
                let gap = if reversed {
                    pr.x0 - g.rect.x1
                } else {
                    g.rect.x0 - pr.x1
                };
                let space_thresh = max_size
                    * if is_cjk(pc) && is_cjk(g.ch) {
                        0.55
                    } else {
                        0.24
                    };
                // Split into a fresh span on tabular column gaps (including right+left padded adjacent cells).
                let col_thresh = (max_size * 0.90).max(7.5);
                let col_break = gap > col_thresh && !g.ch.is_whitespace();
                let sp = !col_break
                    && gap > space_thresh
                    && !pc.is_whitespace()
                    && !g.ch.is_whitespace();
                (sp, col_break)
            } else {
                (false, false)
            };

            if !column_break
                && let Some(last) = spans.last_mut()
                && last.style.compatible_with(&g.style)
            {
                if needs_space {
                    last.text.push(' ');
                }
                last.text.push(g.ch);
                last.rect = last.rect.union(g.rect);
            } else {
                if needs_space && let Some(last) = spans.last_mut() {
                    last.text.push(' ');
                }
                spans.push(StyledSpan {
                    text: g.ch.to_string(),
                    rect: g.rect,
                    style: g.style,
                });
            }

            line_rect = Some(match line_rect {
                Some(r) => r.union(g.rect),
                None => g.rect,
            });
            prev_rect = Some(g.rect);
            prev_ch = Some(g.ch);
        }

        if let Some(rect) = line_rect
            && spans.iter().any(|s| !s.text.trim().is_empty())
        {
            lines.push(StyledLine {
                rect,
                baseline_y,
                spans,
                font_size_pt: max_size,
                is_vertical: false,
            });
        }
    }
    lines
}

#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
fn assemble_vertical(mut glyphs: Vec<StyledGlyph>, upward: bool) -> Vec<StyledLine> {
    if glyphs.is_empty() {
        return Vec::new();
    }
    for g in &mut glyphs {
        // Unshift text-rise (`Ts`) before horizontal line bucketing so superscripts/subscripts
        // sit on their host line's true baseline instead of pulling the line upward.
        if g.style.baseline_shift_pt.is_finite() && g.style.baseline_shift_pt.abs() <= 24.0 {
            g.baseline_y += g.style.baseline_shift_pt;
        }
    }
    glyphs.sort_by(|a, b| {
        if upward {
            a.baseline_x
                .total_cmp(&b.baseline_x)
                .then_with(|| b.rect.y1.total_cmp(&a.rect.y1))
        } else {
            b.baseline_x
                .total_cmp(&a.baseline_x)
                .then_with(|| a.rect.y0.total_cmp(&b.rect.y0))
        }
    });

    let mut cols: Vec<(f32, f32, Vec<StyledGlyph>)> = Vec::new();
    for g in glyphs {
        let matched = cols.iter_mut().rev().take(6).find(|(cx, fs, _)| {
            (g.baseline_x - *cx).abs() <= (*fs).max(g.style.font_size_pt) * 0.55
        });
        if let Some((_, fs, list)) = matched {
            *fs = fs.max(g.style.font_size_pt);
            list.push(g);
        } else {
            cols.push((g.baseline_x, g.style.font_size_pt, vec![g]));
        }
    }

    let mut lines = Vec::with_capacity(cols.len());
    for (_, max_size, mut col) in cols {
        if upward {
            col.sort_by(|a, b| b.rect.y1.total_cmp(&a.rect.y1));
        } else {
            col.sort_by(|a, b| a.rect.y0.total_cmp(&b.rect.y0));
        }

        let mut spans: Vec<StyledSpan> = Vec::new();
        let mut line_rect: Option<PageRect> = None;
        let mut prev_rect: Option<PageRect> = None;
        let mut prev_ch: Option<char> = None;

        for g in col {
            let needs_space = if let (Some(pr), Some(pc)) = (prev_rect, prev_ch) {
                let gap = if upward {
                    pr.y0 - g.rect.y1
                } else {
                    g.rect.y0 - pr.y1
                };
                let thresh = max_size
                    * if is_cjk(pc) && is_cjk(g.ch) {
                        0.55
                    } else {
                        0.24
                    };
                gap > thresh && !pc.is_whitespace() && !g.ch.is_whitespace()
            } else {
                false
            };

            if let Some(last) = spans.last_mut()
                && last.style.compatible_with(&g.style)
            {
                if needs_space {
                    last.text.push(' ');
                }
                last.text.push(g.ch);
                last.rect = last.rect.union(g.rect);
            } else {
                if needs_space && let Some(last) = spans.last_mut() {
                    last.text.push(' ');
                }
                spans.push(StyledSpan {
                    text: g.ch.to_string(),
                    rect: g.rect,
                    style: g.style,
                });
            }

            line_rect = Some(match line_rect {
                Some(r) => r.union(g.rect),
                None => g.rect,
            });
            prev_rect = Some(g.rect);
            prev_ch = Some(g.ch);
        }

        if let Some(rect) = line_rect
            && spans.iter().any(|s| !s.text.trim().is_empty())
        {
            lines.push(StyledLine {
                rect,
                baseline_y: rect.y0,
                spans,
                font_size_pt: max_size,
                is_vertical: true,
            });
        }
    }
    lines
}

pub(crate) fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x3000..=0x303F
            | 0x3040..=0x30FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0xFF00..=0xFFEF
    )
}
