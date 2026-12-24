//! Full-text page search supporting plain substring, cross-line phrases,
//! case-insensitive, CJK-safe whole-word, and regular expression queries with exact highlight rects.

use crate::error::TextError;
use regex::RegexBuilder;
use rpg_model::{PageRect, PageTextLayer, SearchHit, SearchOptions};
use std::ops::Range;

/// Returns `true` for CJK ideographs, Hiragana, Katakana, Hangul, and CJK compatibility blocks.
pub(crate) fn is_cjk_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3040..=0x30FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0x20000..=0x2CEAF
    )
}

/// Build a regex pattern that handles cross-line literal phrases (`\s+`) and CJK-safe whole-word.
fn build_search_pattern(query: &str, options: SearchOptions) -> String {
    let core = if options.regex {
        query.to_owned()
    } else {
        // Turn runs of whitespace in literal queries into `\s+` so multi-word phrases
        // match seamlessly across soft line breaks (`\n`).
        let mut out = String::with_capacity(query.len() + 16);
        let mut in_ws = false;
        for ch in query.chars() {
            if ch.is_whitespace() {
                if !in_ws {
                    out.push_str(r"\s+");
                    in_ws = true;
                }
            } else {
                in_ws = false;
                let mut buf = [0u8; 4];
                out.push_str(&regex::escape(ch.encode_utf8(&mut buf)));
            }
        }
        out
    };
    if !options.whole_word {
        return core;
    }
    // Only apply `\b` on non-CJK alphanumeric boundaries so CJK terms match cleanly inside sentences.
    let first = query.chars().next();
    let last = query.chars().last();
    let need_left = first.is_some_and(|c| (c.is_alphanumeric() || c == '_') && !is_cjk_char(c));
    let need_right = last.is_some_and(|c| (c.is_alphanumeric() || c == '_') && !is_cjk_char(c));
    match (need_left, need_right) {
        (true, true) => format!(r"\b(?:{core})\b"),
        (true, false) => format!(r"\b(?:{core})"),
        (false, true) => format!(r"(?:{core})\b"),
        (false, false) => core,
    }
}

/// Compile a single reusable `Regex` for full-document search (avoids per-page recompilation).
pub(crate) fn compile_search_regex(
    query: &str,
    options: SearchOptions,
) -> Result<regex::Regex, TextError> {
    let wrapped = build_search_pattern(query, options);
    Ok(RegexBuilder::new(&wrapped)
        .case_insensitive(!options.case_sensitive)
        .size_limit(4 * 1024 * 1024)
        .build()?)
}

/// Search a single [`PageTextLayer`] and return all matching [`SearchHit`]s with highlight rects.
pub fn search_page(
    layer: &PageTextLayer,
    query: &str,
    options: SearchOptions,
) -> Result<Vec<SearchHit>, TextError> {
    if query.is_empty() || layer.lines.is_empty() {
        return Ok(Vec::new());
    }
    let regex = compile_search_regex(query, options)?;
    Ok(search_page_compiled(layer, &regex, usize::MAX))
}

/// Search a single [`PageTextLayer`] using a precompiled `regex`, stopping at `max_hits`.
pub(crate) fn search_page_compiled(
    layer: &PageTextLayer,
    regex: &regex::Regex,
    max_hits: usize,
) -> Vec<SearchHit> {
    if layer.lines.is_empty() || max_hits == 0 {
        return Vec::new();
    }

    // Build flat plain text and parallel per-char mapping `(line_idx, Option<char_idx>)`.
    let mut flat = String::new();
    let mut char_map: Vec<(usize, Option<usize>)> = Vec::new();
    let mut byte_to_char_idx: Vec<(usize, usize)> = Vec::new();

    for (line_idx, line) in layer.lines.iter().enumerate() {
        if line_idx > 0 {
            let byte_pos = flat.len();
            flat.push('\n');
            byte_to_char_idx.push((byte_pos, char_map.len()));
            char_map.push((line_idx, None));
        }
        for (char_idx, cbox) in line.chars.iter().enumerate() {
            let byte_pos = flat.len();
            flat.push(cbox.ch);
            byte_to_char_idx.push((byte_pos, char_map.len()));
            char_map.push((line_idx, Some(char_idx)));
        }
    }

    let mut hits = Vec::new();
    for m in regex.find_iter(&flat) {
        if hits.len() >= max_hits {
            break;
        }
        let range = m.start()..m.end();
        if range.is_empty() {
            continue;
        }
        let rects = match_rects(layer, &byte_to_char_idx, &char_map, &range);
        let snippet = build_snippet(&flat, &range);
        hits.push(SearchHit {
            page: layer.page,
            byte_range: range,
            rects,
            snippet,
        });
    }
    hits
}

fn match_rects(
    layer: &PageTextLayer,
    byte_to_char: &[(usize, usize)],
    char_map: &[(usize, Option<usize>)],
    range: &Range<usize>,
) -> Vec<PageRect> {
    let start_pos = byte_to_char.partition_point(|&(b, _)| b < range.start);
    let end_pos = byte_to_char.partition_point(|&(b, _)| b < range.end);

    let mut per_line: Vec<(usize, PageRect)> = Vec::new();
    for &(_, map_idx) in &byte_to_char[start_pos..end_pos] {
        let Some(&(line_idx, Some(char_idx))) = char_map.get(map_idx) else {
            continue;
        };
        let Some(cbox) = layer
            .lines
            .get(line_idx)
            .and_then(|l| l.chars.get(char_idx))
        else {
            continue;
        };
        if let Some((prev_line, rect)) = per_line.last_mut()
            && *prev_line == line_idx
        {
            *rect = rect.union(cbox.rect);
        } else {
            per_line.push((line_idx, cbox.rect));
        }
    }

    per_line.into_iter().map(|(_, r)| r).collect()
}

fn build_snippet(flat: &str, range: &Range<usize>) -> String {
    let mut start = range.start.saturating_sub(28);
    while start > 0 && !flat.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = (range.end + 36).min(flat.len());
    while end < flat.len() && !flat.is_char_boundary(end) {
        end += 1;
    }
    let mut snippet = flat[start..end].replace('\n', " ");
    if start > 0 {
        snippet.insert(0, '…');
    }
    if end < flat.len() {
        snippet.push('…');
    }
    snippet
}

#[cfg(test)]
mod tests {
    use super::*;
    use rpg_model::{CharBox, PageIndex, TextLine, TextSource, WritingDirection};

    fn make_layer(lines: &[&str]) -> PageTextLayer {
        let built = lines
            .iter()
            .enumerate()
            .map(|(li, &s)| {
                let y = 20.0 + li as f32 * 18.0;
                let chars: Vec<CharBox> = s
                    .chars()
                    .enumerate()
                    .map(|(ci, ch)| CharBox {
                        ch,
                        rect: PageRect::new(
                            10.0 + ci as f32 * 8.0,
                            y,
                            18.0 + ci as f32 * 8.0,
                            y + 12.0,
                        ),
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
            })
            .collect();
        PageTextLayer {
            page: PageIndex(0),
            source: TextSource::Native,
            lines: built,
            has_images: false,
            image_coverage: 0.0,
        }
    }

    #[test]
    fn search_supports_cross_line_phrases_and_cjk_whole_word() {
        let layer = make_layer(&["Hello Rust", "PDF engine 测试中文文本 cat category"]);

        // Cross-line phrase "Rust PDF" matches across '\n' with 2 per-line rects.
        let hits = search_page(&layer, "Rust PDF", SearchOptions::default()).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].rects.len(), 2);

        // CJK whole-word matches cleanly inside continuous Chinese text.
        let ww = SearchOptions {
            whole_word: true,
            ..SearchOptions::default()
        };
        let cjk_hits = search_page(&layer, "中文", ww).unwrap();
        assert_eq!(cjk_hits.len(), 1);

        // Latin whole-word still rejects substring "cat" inside "category".
        let lat_hits = search_page(&layer, "cat", ww).unwrap();
        assert_eq!(lat_hits.len(), 1);
    }
}
