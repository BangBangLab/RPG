//! Full-text page search supporting plain substring, case-insensitive,
//! whole-word, and regular expression queries with exact highlight geometry.

use crate::error::TextError;
use regex::RegexBuilder;
use rpg_model::{PageRect, PageTextLayer, SearchHit, SearchOptions};
use std::ops::Range;

/// Search a single [`PageTextLayer`] and return all matching [`SearchHit`]s with highlight rects.
pub fn search_page(
    layer: &PageTextLayer,
    query: &str,
    options: SearchOptions,
) -> Result<Vec<SearchHit>, TextError> {
    if query.is_empty() || layer.lines.is_empty() {
        return Ok(Vec::new());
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

    let pattern = if options.regex {
        query.to_owned()
    } else {
        regex::escape(query)
    };
    let wrapped = if options.whole_word {
        format!(r"\b(?:{pattern})\b")
    } else {
        pattern
    };
    let regex = RegexBuilder::new(&wrapped)
        .case_insensitive(!options.case_sensitive)
        .size_limit(4 * 1024 * 1024)
        .build()?;

    let mut hits = Vec::new();
    for m in regex.find_iter(&flat) {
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
    Ok(hits)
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
