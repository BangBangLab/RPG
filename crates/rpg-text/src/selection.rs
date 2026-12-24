//! Spatial hit-testing and logical text selection (Latin/CJK word selection,
//! paragraph selection, page select-all, and cross-page selection) over [`PageTextLayer`].

use crate::search::is_cjk_char;
use rpg_model::{PageIndex, PagePoint, PageRect, PageTextLayer};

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

/// Compute selection spanning one or more contiguous pages, returning `(full_text, per_page_rects)`.
#[must_use]
pub fn select_multi_page(
    layers: &[(PageIndex, &PageTextLayer)],
    start_page: PageIndex,
    start_anchor: TextAnchor,
    end_page: PageIndex,
    end_anchor: TextAnchor,
) -> (String, Vec<(PageIndex, Vec<PageRect>)>) {
    let ((sp, sa), (ep, ea)) = if (start_page, start_anchor) <= (end_page, end_anchor) {
        ((start_page, start_anchor), (end_page, end_anchor))
    } else {
        ((end_page, end_anchor), (start_page, start_anchor))
    };

    let mut full_text = String::new();
    let mut per_page = Vec::new();
    for &(page, layer) in layers {
        if page < sp || page > ep || layer.lines.is_empty() {
            continue;
        }
        let Some((first_a, last_a)) = page_bounds_anchors(layer) else {
            continue;
        };
        let a = if page == sp { sa } else { first_a };
        let b = if page == ep { ea } else { last_a };
        let res = select_range(layer, a, b);
        if !res.text.is_empty() {
            if !full_text.is_empty() {
                full_text.push('\n');
            }
            full_text.push_str(&res.text);
        }
        if !res.rects.is_empty() {
            per_page.push((page, res.rects));
        }
    }
    (full_text, per_page)
}

/// Return first and last valid [`TextAnchor`] covering all text on `layer` (`Ctrl+A`).
#[must_use]
pub fn page_bounds_anchors(layer: &PageTextLayer) -> Option<(TextAnchor, TextAnchor)> {
    let first_line = layer.lines.iter().position(|l| !l.chars.is_empty())?;
    let last_line = layer.lines.iter().rposition(|l| !l.chars.is_empty())?;
    let last_ch = layer.lines[last_line].chars.len().checked_sub(1)?;
    Some((
        TextAnchor {
            line: first_line,
            char_idx: 0,
        },
        TextAnchor {
            line: last_line,
            char_idx: last_ch,
        },
    ))
}

fn is_cjk_stop_particle(ch: char) -> bool {
    matches!(
        ch,
        '的' | '了'
            | '在'
            | '是'
            | '和'
            | '与'
            | '或'
            | '对'
            | '为'
            | '于'
            | '将'
            | '把'
            | '被'
            | '从'
            | '向'
            | '到'
            | '及'
            | '并'
            | '且'
            | '但'
            | '而'
    )
}

/// Select the word/phrase token containing `point` (double-click), with smart CJK segmentation
/// so double-clicking Chinese does not swallow an entire 30-character sentence.
#[must_use]
pub fn select_word_at(layer: &PageTextLayer, point: PagePoint) -> Option<(TextAnchor, TextAnchor)> {
    let anchor = hit_test(layer, point)?;
    let line = layer.lines.get(anchor.line)?;
    let target_ch = line.chars.get(anchor.char_idx)?.ch;

    if is_cjk_char(target_ch) {
        if is_cjk_stop_particle(target_ch) {
            return Some((anchor, anchor));
        }
        let mut left = anchor.char_idx;
        let mut right = anchor.char_idx;
        // Expand within contiguous non-particle CJK characters, capping overly long clauses cleanly.
        while left > 0
            && is_cjk_char(line.chars[left - 1].ch)
            && !is_cjk_stop_particle(line.chars[left - 1].ch)
        {
            left -= 1;
        }
        while right + 1 < line.chars.len()
            && is_cjk_char(line.chars[right + 1].ch)
            && !is_cjk_stop_particle(line.chars[right + 1].ch)
        {
            right += 1;
        }
        if right - left + 1 > 6 {
            left = anchor.char_idx.saturating_sub(1).max(left);
            right = (anchor.char_idx + 1).min(right);
        }
        return Some((
            TextAnchor {
                line: anchor.line,
                char_idx: left,
            },
            TextAnchor {
                line: anchor.line,
                char_idx: right,
            },
        ));
    }

    let is_latin_word = |c: char| (c.is_alphanumeric() || c == '_') && !is_cjk_char(c);
    if !is_latin_word(target_ch) {
        return Some((anchor, anchor));
    }
    let mut left = anchor.char_idx;
    while left > 0 && is_latin_word(line.chars[left - 1].ch) {
        left -= 1;
    }
    let mut right = anchor.char_idx;
    while right + 1 < line.chars.len() && is_latin_word(line.chars[right + 1].ch) {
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

/// Select the full line containing `point`.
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

/// Select the full contiguous paragraph containing `point` (triple-click),
/// grouping vertically adjacent lines within `1.7x` line height and horizontal overlap.
#[must_use]
pub fn select_paragraph_at(
    layer: &PageTextLayer,
    point: PagePoint,
) -> Option<(TextAnchor, TextAnchor)> {
    let anchor = hit_test(layer, point)?;
    let seed = layer.lines.get(anchor.line)?;
    let line_h = seed.rect.height().max(seed.font_size_pt).max(10.0);
    let max_gap = line_h * 1.15;

    let mut top = anchor.line;
    while top > 0 {
        let prev = &layer.lines[top - 1];
        let curr = &layer.lines[top];
        let gap = curr.rect.y0 - prev.rect.y1;
        let same_size = (prev.font_size_pt - curr.font_size_pt).abs() <= curr.font_size_pt * 0.25;
        let x_overlaps = prev.rect.x0 < curr.rect.x1 && curr.rect.x0 < prev.rect.x1;
        if gap >= -line_h * 0.4 && gap <= max_gap && same_size && x_overlaps {
            top -= 1;
        } else {
            break;
        }
    }

    let mut bot = anchor.line;
    while bot + 1 < layer.lines.len() {
        let curr = &layer.lines[bot];
        let next = &layer.lines[bot + 1];
        let gap = next.rect.y0 - curr.rect.y1;
        let same_size = (next.font_size_pt - curr.font_size_pt).abs() <= curr.font_size_pt * 0.25;
        let x_overlaps = next.rect.x0 < curr.rect.x1 && curr.rect.x0 < next.rect.x1;
        if gap >= -line_h * 0.4 && gap <= max_gap && same_size && x_overlaps {
            bot += 1;
        } else {
            break;
        }
    }

    let last_ch = layer.lines[bot].chars.len().checked_sub(1)?;
    Some((
        TextAnchor {
            line: top,
            char_idx: 0,
        },
        TextAnchor {
            line: bot,
            char_idx: last_ch,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rpg_model::{CharBox, TextLine, TextSource, WritingDirection};

    fn make_line(s: &str, y: f32) -> TextLine {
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
            rect: PageRect::new(10.0, y, 10.0 + chars.len() as f32 * 8.0, y + 12.0),
            chars,
            font_size_pt: 12.0,
            direction: WritingDirection::Horizontal,
            rotation_deg: 0,
            confidence: None,
        }
    }

    fn sample_layer() -> PageTextLayer {
        PageTextLayer {
            page: PageIndex(0),
            source: TextSource::Native,
            lines: vec![
                make_line("Hello Rust", 20.0),
                make_line("PDF Glyph", 36.0),
                make_line("新段落架构设计的验证测试", 80.0),
            ],
            has_images: false,
            image_coverage: 0.0,
        }
    }

    #[test]
    fn selection_supports_reverse_drag_word_cjk_paragraph_and_multi_page() {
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

        // Latin word selection.
        let (ws, we) = select_word_at(&layer, PagePoint::new(62.0, 26.0)).unwrap();
        assert_eq!(select_range(&layer, ws, we).text, "Rust");

        // CJK double-click stops at particle '的' instead of swallowing entire line.
        let (cs, ce) = select_word_at(&layer, PagePoint::new(42.0, 86.0)).unwrap();
        let cjk_sel = select_range(&layer, cs, ce).text;
        assert!(
            !cjk_sel.contains('的') && cjk_sel.chars().count() <= 6,
            "CJK double-click should segment cleanly (got {cjk_sel:?})"
        );

        // Triple-click paragraph groups lines 0+1 (gap 4pt) without pulling line 2 (gap 32pt).
        let (ps, pe) = select_paragraph_at(&layer, PagePoint::new(20.0, 26.0)).unwrap();
        assert_eq!(select_range(&layer, ps, pe).text, "Hello Rust\nPDF Glyph");

        // Multi-page selection spans across two layers.
        let mut p2 = sample_layer();
        p2.page = PageIndex(1);
        let (txt, pages) = select_multi_page(
            &[(PageIndex(0), &layer), (PageIndex(1), &p2)],
            PageIndex(0),
            TextAnchor {
                line: 1,
                char_idx: 4,
            },
            PageIndex(1),
            TextAnchor {
                line: 0,
                char_idx: 4,
            },
        );
        assert!(txt.contains("Glyph") && txt.contains("Hello"));
        assert_eq!(pages.len(), 2);
    }
}
