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

        if let Some(rect) = bounds
            && !text.trim().is_empty()
        {
            lines.push(TextLine {
                text,
                rect,
                chars,
                font_size_pt: max_size,
                direction: WritingDirection::Horizontal,
                rotation_deg: if reversed { 180 } else { 0 },
                confidence: None,
            });
        }
    }

    lines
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

    let mut lines = Vec::with_capacity(cols.len());
    for (_, max_size, mut col) in cols {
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
        if let Some(rect) = bounds
            && !text.trim().is_empty()
        {
            lines.push(TextLine {
                text,
                rect,
                chars,
                font_size_pt: max_size,
                direction: WritingDirection::Vertical,
                rotation_deg: if upward { 270 } else { 90 },
                confidence: None,
            });
        }
    }
    lines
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
