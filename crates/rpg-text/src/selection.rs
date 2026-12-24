//! Spatial hit-testing and logical text selection across a unified [`PageTextLayer`].

use rpg_model::{PagePoint, PageRect, PageTextLayer};

/// Character position inside a [`PageTextLayer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TextAnchor {
    /// Line index in `PageTextLayer::lines`.
    pub line: usize,
    /// Character index in `TextLine::chars`.
    pub char_idx: usize,
}

/// Extracted plain text and merged per-line highlight rectangles for a selection.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SelectionResult {
    /// Plain UTF-8 text ready for clipboard copy.
    pub text: String,
    /// Per-line merged highlight rectangles in display page space.
    pub rects: Vec<PageRect>,
}

/// Find the closest character anchor to `point` within a reasonable hit radius.
#[must_use]
pub fn hit_test(layer: &PageTextLayer, point: PagePoint) -> Option<TextAnchor> {
    let mut best: Option<(f32, TextAnchor)> = None;
    for (line_idx, line) in layer.lines.iter().enumerate() {
        let pad = (line.font_size_pt * 0.85).max(10.0);
        if point.y < line.rect.y0 - pad || point.y > line.rect.y1 + pad {
            continue;
        }
        for (char_idx, cbox) in line.chars.iter().enumerate() {
            let c = cbox.rect.center();
            let dist = (point.x - c.x).hypot((point.y - c.y) * 1.6);
            if best.is_none_or(|(best_d, _)| dist < best_d) {
                best = Some((
                    dist,
                    TextAnchor {
                        line: line_idx,
                        char_idx,
                    },
                ));
            }
        }
    }
    best.and_then(|(dist, anchor)| (dist <= 48.0).then_some(anchor))
}

/// Compute logical selection text and merged highlight rectangles between two anchors.
#[must_use]
pub fn select_range(layer: &PageTextLayer, a: TextAnchor, b: TextAnchor) -> SelectionResult {
    let (start, end) = if a <= b { (a, b) } else { (b, a) };
    let mut text = String::new();
    let mut rects = Vec::new();

    let last_line = end.line.min(layer.lines.len().saturating_sub(1));
    for (line_idx, line) in layer
        .lines
        .iter()
        .enumerate()
        .take(last_line.saturating_add(1))
        .skip(start.line)
    {
        if line.chars.is_empty() {
            continue;
        }
        let from = if line_idx == start.line {
            start.char_idx.min(line.chars.len() - 1)
        } else {
            0
        };
        let to = if line_idx == end.line {
            end.char_idx.min(line.chars.len() - 1)
        } else {
            line.chars.len() - 1
        };
        if from > to {
            continue;
        }

        if !text.is_empty() {
            text.push('\n');
        }
        let mut line_rect: Option<PageRect> = None;
        for cbox in &line.chars[from..=to] {
            text.push(cbox.ch);
            line_rect = Some(match line_rect {
                Some(r) => r.union(cbox.rect),
                None => cbox.rect,
            });
        }
        if let Some(r) = line_rect {
            rects.push(r);
        }
    }

    SelectionResult { text, rects }
}

/// Select the word containing `point` (for double-click selection).
#[must_use]
pub fn select_word_at(layer: &PageTextLayer, point: PagePoint) -> Option<(TextAnchor, TextAnchor)> {
    let anchor = hit_test(layer, point)?;
    let line = layer.lines.get(anchor.line)?;
    let target_ch = line.chars.get(anchor.char_idx)?.ch;
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    if !is_word(target_ch) {
        return Some((anchor, anchor));
    }

    let mut left = anchor.char_idx;
    while left > 0 && is_word(line.chars[left - 1].ch) {
        left -= 1;
    }
    let mut right = anchor.char_idx;
    while right + 1 < line.chars.len() && is_word(line.chars[right + 1].ch) {
        right += 1;
    }
    Some((
        TextAnchor {
            line: anchor.line,
            char_idx: left,
        },
        TextAnchor {
            line: anchor.line,
            char_idx: right,
        },
    ))
}

/// Select the full line containing `point` (for triple-click selection).
#[must_use]
pub fn select_line_at(layer: &PageTextLayer, point: PagePoint) -> Option<(TextAnchor, TextAnchor)> {
    let anchor = hit_test(layer, point)?;
    let line = layer.lines.get(anchor.line)?;
    let last = line.chars.len().checked_sub(1)?;
    Some((
        TextAnchor {
            line: anchor.line,
            char_idx: 0,
        },
        TextAnchor {
            line: anchor.line,
            char_idx: last,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rpg_model::{CharBox, PageIndex, TextLine, TextSource, WritingDirection};

    fn sample_layer() -> PageTextLayer {
        let make_line = |s: &str, y: f32| {
            let chars: Vec<CharBox> = s
                .chars()
                .enumerate()
                .map(|(i, ch)| CharBox {
                    ch,
                    rect: PageRect::new(10.0 + i as f32 * 8.0, y, 18.0 + i as f32 * 8.0, y + 12.0),
                    confidence: None,
                })
                .collect();
            TextLine {
                text: s.to_owned(),
                rect: PageRect::new(10.0, y, 10.0 + s.len() as f32 * 8.0, y + 12.0),
                chars,
                font_size_pt: 12.0,
                direction: WritingDirection::Horizontal,
                rotation_deg: 0,
                confidence: None,
            }
        };
        PageTextLayer {
            page: PageIndex(0),
            source: TextSource::Native,
            lines: vec![make_line("Hello Rust", 20.0), make_line("PDF Glyph", 40.0)],
            has_images: false,
            image_coverage: 0.0,
        }
    }

    #[test]
    fn selection_supports_reverse_drag_and_word_selection() {
        let layer = sample_layer();
        let a = TextAnchor {
            line: 1,
            char_idx: 2,
        };
        let b = TextAnchor {
            line: 0,
            char_idx: 6,
        };
        let res = select_range(&layer, a, b);
        assert_eq!(res.text, "Rust\nPDF");
        assert_eq!(res.rects.len(), 2);

        let (ws, we) = select_word_at(&layer, PagePoint::new(62.0, 26.0)).unwrap();
        assert_eq!(select_range(&layer, ws, we).text, "Rust");
    }
}
