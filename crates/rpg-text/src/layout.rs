//! Assemble raw positioned PDF glyphs into logical lines in reading order
//! across all four cardinal text orientations (`0°`, `90°`, `180°`, `270°`) and vertical CJK.

use rpg_model::{CharBox, PageRect, TextLine, WritingDirection};

/// Intermediate glyph collected by `TextCollectorDevice`.
#[derive(Debug, Clone)]
pub(crate) struct RawGlyph {
    pub ch: char,
    pub rect: PageRect,
    pub baseline_x: f32,
    pub baseline_y: f32,
    pub font_size_pt: f32,
    pub direction: WritingDirection,
    pub rotation_deg: u16,
}

/// Group positioned glyphs into reading-order [`TextLine`]s with smart word spacing.
pub(crate) fn assemble_lines(mut glyphs: Vec<RawGlyph>) -> Vec<TextLine> {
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

fn assemble_horizontal(mut glyphs: Vec<RawGlyph>, reversed: bool) -> Vec<TextLine> {
    if glyphs.is_empty() {
        return Vec::new();
    }
    glyphs.sort_by(|a, b| {
        a.baseline_y
            .total_cmp(&b.baseline_y)
            .then_with(|| a.rect.x0.total_cmp(&b.rect.x0))
    });

    let mut buckets: Vec<(f32, f32, Vec<RawGlyph>)> = Vec::new();
    for g in glyphs {
        let matched = buckets.iter_mut().rev().take(6).find(|(by, fs, _)| {
            let tol = (*fs).max(g.font_size_pt) * 0.45;
            (g.baseline_y - *by).abs() <= tol
        });
        if let Some((_, fs, list)) = matched {
            *fs = fs.max(g.font_size_pt);
            list.push(g);
        } else {
            buckets.push((g.baseline_y, g.font_size_pt, vec![g]));
        }
    }

    if reversed {
        buckets.sort_by(|a, b| b.0.total_cmp(&a.0));
    } else {
        buckets.sort_by(|a, b| a.0.total_cmp(&b.0));
    }

    let mut lines = Vec::with_capacity(buckets.len());
    for (_, max_size, mut row) in buckets {
        if reversed {
            row.sort_by(|a, b| b.rect.x1.total_cmp(&a.rect.x1));
        } else {
            row.sort_by(|a, b| a.rect.x0.total_cmp(&b.rect.x0));
        }
        split_horizontal_row_segments(row, max_size, reversed, &mut lines);
    }

    if !reversed {
        order_two_column_bands(lines)
    } else {
        lines
    }
}

/// Split a horizontal baseline row at wide column gutters (`>= max(2.4 * fs, 22pt)`)
/// so multi-column pages never merge Left and Right columns into a single line.
fn split_horizontal_row_segments(
    row: Vec<RawGlyph>,
    max_size: f32,
    reversed: bool,
    out: &mut Vec<TextLine>,
) {
    let col_gutter = (max_size * 2.4).max(22.0);
    let mut seg: Vec<RawGlyph> = Vec::with_capacity(row.len());
    for g in row {
        let should_split = seg.last().is_some_and(|prev| {
            let gap = if reversed {
                prev.rect.x0 - g.rect.x1
            } else {
                g.rect.x0 - prev.rect.x1
            };
            gap > col_gutter
        });
        if should_split
            && let Some(line) = build_horizontal_line(std::mem::take(&mut seg), max_size, reversed)
        {
            out.push(line);
        }
        seg.push(g);
    }
    if let Some(line) = build_horizontal_line(seg, max_size, reversed) {
        out.push(line);
    }
}

fn build_horizontal_line(row: Vec<RawGlyph>, max_size: f32, reversed: bool) -> Option<TextLine> {
    let mut text = String::with_capacity(row.len());
    let mut chars: Vec<CharBox> = Vec::with_capacity(row.len());
    let mut bounds: Option<PageRect> = None;

    for g in row {
        if let Some(prev) = chars.last().copied() {
            let gap = if reversed {
                prev.rect.x0 - g.rect.x1
            } else {
                g.rect.x0 - prev.rect.x1
            };
            let threshold = max_size
                * if is_cjk(prev.ch) && is_cjk(g.ch) {
                    0.55
                } else {
                    0.24
                };
            if gap > threshold && !prev.ch.is_whitespace() && !g.ch.is_whitespace() {
                let space_rect = PageRect::new(
                    prev.rect.x1.min(g.rect.x0),
                    prev.rect.y0.min(g.rect.y0),
                    prev.rect.x1.max(g.rect.x0),
                    prev.rect.y1.max(g.rect.y1),
                );
                text.push(' ');
                chars.push(CharBox {
                    ch: ' ',
                    rect: space_rect,
                    confidence: None,
                });
            }
        }
        text.push(g.ch);
        chars.push(CharBox {
            ch: g.ch,
            rect: g.rect,
            confidence: None,
        });
        bounds = Some(match bounds {
            Some(b) => b.union(g.rect),
            None => g.rect,
        });
    }

    let rect = bounds?;
    (!text.trim().is_empty()).then_some(TextLine {
        text,
        rect,
        chars,
        font_size_pt: max_size,
        direction: WritingDirection::Horizontal,
        rotation_deg: if reversed { 180 } else { 0 },
        confidence: None,
    })
}

/// Detect clean two-column regions separated by full-width headings/footers and emit
/// left-column lines top-to-bottom before right-column lines for natural text selection.
fn order_two_column_bands(lines: Vec<TextLine>) -> Vec<TextLine> {
    if lines.len() < 6 {
        return lines;
    }
    let min_x = lines
        .iter()
        .map(|l| l.rect.x0)
        .fold(f32::INFINITY, f32::min);
    let max_x = lines
        .iter()
        .map(|l| l.rect.x1)
        .fold(f32::NEG_INFINITY, f32::max);
    let span = max_x - min_x;
    if span < 220.0 {
        return lines;
    }
    let mid = min_x + span * 0.5;
    let gutter_half = 4.0;
    let left_cnt = lines
        .iter()
        .filter(|l| l.rect.x1 <= mid - gutter_half)
        .count();
    let right_cnt = lines
        .iter()
        .filter(|l| l.rect.x0 >= mid + gutter_half)
        .count();
    if left_cnt < 3 || right_cnt < 3 {
        return lines;
    }

    let mut out = Vec::with_capacity(lines.len());
    let mut left_band = Vec::new();
    let mut right_band = Vec::new();
    let flush_band =
        |left: &mut Vec<TextLine>, right: &mut Vec<TextLine>, dst: &mut Vec<TextLine>| {
            if left.len() >= 2 && right.len() >= 2 {
                dst.append(left);
                dst.append(right);
            } else {
                let mut merged = Vec::with_capacity(left.len() + right.len());
                merged.append(left);
                merged.append(right);
                merged.sort_by(|a, b| {
                    a.rect
                        .y0
                        .total_cmp(&b.rect.y0)
                        .then_with(|| a.rect.x0.total_cmp(&b.rect.x0))
                });
                dst.extend(merged);
            }
        };

    for line in lines {
        if line.rect.x1 <= mid - gutter_half {
            left_band.push(line);
        } else if line.rect.x0 >= mid + gutter_half {
            right_band.push(line);
        } else {
            flush_band(&mut left_band, &mut right_band, &mut out);
            out.push(line);
        }
    }
    flush_band(&mut left_band, &mut right_band, &mut out);
    out
}

fn assemble_vertical(mut glyphs: Vec<RawGlyph>, upward: bool) -> Vec<TextLine> {
    if glyphs.is_empty() {
        return Vec::new();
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

    let mut cols: Vec<(f32, f32, Vec<RawGlyph>)> = Vec::new();
    for g in glyphs {
        let bx = g.baseline_x;
        let matched = cols
            .iter_mut()
            .rev()
            .take(6)
            .find(|(col_x, fs, _)| (bx - *col_x).abs() <= (*fs).max(g.font_size_pt) * 0.55);
        if let Some((_, fs, list)) = matched {
            *fs = fs.max(g.font_size_pt);
            list.push(g);
        } else {
            cols.push((bx, g.font_size_pt, vec![g]));
        }
    }

    cols.into_iter()
        .filter_map(|(_, max_size, col)| build_vertical_line(col, max_size, upward))
        .collect()
}

fn build_vertical_line(mut col: Vec<RawGlyph>, max_size: f32, upward: bool) -> Option<TextLine> {
    if upward {
        col.sort_by(|a, b| b.rect.y1.total_cmp(&a.rect.y1));
    } else {
        col.sort_by(|a, b| a.rect.y0.total_cmp(&b.rect.y0));
    }
    let mut text = String::with_capacity(col.len());
    let mut chars: Vec<CharBox> = Vec::with_capacity(col.len());
    let mut bounds: Option<PageRect> = None;
    for g in col {
        if let Some(prev) = chars.last().copied() {
            let gap = if upward {
                prev.rect.y0 - g.rect.y1
            } else {
                g.rect.y0 - prev.rect.y1
            };
            let threshold = max_size
                * if is_cjk(prev.ch) && is_cjk(g.ch) {
                    0.55
                } else {
                    0.24
                };
            if gap > threshold && !prev.ch.is_whitespace() && !g.ch.is_whitespace() {
                let space_rect = PageRect::new(
                    prev.rect.x0.min(g.rect.x0),
                    prev.rect.y1.min(g.rect.y0),
                    prev.rect.x1.max(g.rect.x1),
                    prev.rect.y1.max(g.rect.y0),
                );
                text.push(' ');
                chars.push(CharBox {
                    ch: ' ',
                    rect: space_rect,
                    confidence: None,
                });
            }
        }
        text.push(g.ch);
        chars.push(CharBox {
            ch: g.ch,
            rect: g.rect,
            confidence: None,
        });
        bounds = Some(match bounds {
            Some(b) => b.union(g.rect),
            None => g.rect,
        });
    }
    let rect = bounds?;
    (!text.trim().is_empty()).then_some(TextLine {
        text,
        rect,
        chars,
        font_size_pt: max_size,
        direction: WritingDirection::Vertical,
        rotation_deg: if upward { 270 } else { 90 },
        confidence: None,
    })
}

fn is_cjk(c: char) -> bool {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_glyphs(s: &str, x0: f32, y: f32) -> Vec<RawGlyph> {
        s.chars()
            .enumerate()
            .map(|(i, ch)| RawGlyph {
                ch,
                rect: PageRect::new(x0 + i as f32 * 6.0, y, x0 + (i + 1) as f32 * 6.0, y + 10.0),
                baseline_x: x0 + i as f32 * 6.0,
                baseline_y: y + 9.0,
                font_size_pt: 10.0,
                direction: WritingDirection::Horizontal,
                rotation_deg: 0,
            })
            .collect()
    }

    #[test]
    fn two_column_layout_keeps_left_column_before_right_column() {
        let mut glyphs = Vec::new();
        glyphs.extend(mk_glyphs(
            "Full Width Paper Title Spanning Across Both Columns Here",
            40.0,
            20.0,
        ));
        for row in 0..4 {
            let y = 50.0 + row as f32 * 16.0;
            glyphs.extend(mk_glyphs(&format!("LeftColLine{row}"), 40.0, y));
            glyphs.extend(mk_glyphs(&format!("RightColLine{row}"), 320.0, y));
        }
        let lines = assemble_lines(glyphs);
        assert_eq!(lines.len(), 9);
        assert!(lines[0].text.starts_with("Full Width"));
        assert_eq!(lines[1].text, "LeftColLine0");
        assert_eq!(lines[4].text, "LeftColLine3");
        assert_eq!(lines[5].text, "RightColLine0");
        assert_eq!(lines[8].text, "RightColLine3");
    }
}
