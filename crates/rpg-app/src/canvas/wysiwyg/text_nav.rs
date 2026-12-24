//! Grapheme-cluster, Unicode word-boundary, and paragraph range navigation helpers
//! for [`super::input`].

use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

pub(super) fn prev_grapheme(text: &str, byte: usize) -> usize {
    let b = text.floor_char_boundary(byte.min(text.len()));
    text[..b]
        .grapheme_indices(true)
        .next_back()
        .map_or(0, |(i, _)| i)
}

pub(super) fn next_grapheme(text: &str, byte: usize) -> usize {
    let b = text.floor_char_boundary(byte.min(text.len()));
    text[b..]
        .grapheme_indices(true)
        .nth(1)
        .map_or(text.len(), |(i, _)| b + i)
}

pub(super) fn prev_word_boundary(text: &str, byte: usize) -> usize {
    let b = text.floor_char_boundary(byte.min(text.len()));
    text[..b]
        .split_word_bound_indices()
        .rev()
        .find(|(_, w)| !w.trim().is_empty())
        .map_or(0, |(i, _)| i)
}

pub(super) fn next_word_boundary(text: &str, byte: usize) -> usize {
    let b = text.floor_char_boundary(byte.min(text.len()));
    let mut seen_word = false;
    for (rel, w) in text[b..].split_word_bound_indices() {
        let ws = w.trim().is_empty();
        if !ws {
            seen_word = true;
            if rel + w.len() > 0 {
                return b + rel + w.len();
            }
        } else if seen_word {
            return b + rel;
        }
    }
    text.len()
}

pub(super) fn word_range(text: &str, byte: usize) -> Range<usize> {
    if text.is_empty() {
        return 0..0;
    }
    let b = text.floor_char_boundary(byte.min(text.len()));
    let mut last_range = 0..0;
    for (start, w) in text.split_word_bound_indices() {
        let end = start + w.len();
        last_range = start..end;
        if b >= start && b < end {
            return start..end;
        }
    }
    last_range
}

pub(super) fn paragraph_range(text: &str, byte: usize) -> Range<usize> {
    let b = text.floor_char_boundary(byte.min(text.len()));
    let start = text[..b].rfind('\n').map_or(0, |i| i + 1);
    let end = text[b..].find('\n').map_or(text.len(), |i| b + i);
    start..end
}

pub(super) fn step_chars_left(text: &str, byte: usize, n: usize) -> usize {
    let mut pos = text.floor_char_boundary(byte.min(text.len()));
    for _ in 0..n {
        if pos == 0 {
            break;
        }
        pos = prev_grapheme(text, pos);
    }
    pos
}

pub(super) fn step_chars_right(text: &str, byte: usize, n: usize) -> usize {
    let mut pos = text.floor_char_boundary(byte.min(text.len()));
    for _ in 0..n {
        if pos >= text.len() {
            break;
        }
        pos = next_grapheme(text, pos);
    }
    pos
}
