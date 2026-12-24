//! Full-text search options and hit representation.

use crate::coords::PageRect;
use crate::page::PageIndex;
use serde::{Deserialize, Serialize};
use std::ops::Range;

/// Query behavior modifiers for full-text search.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SearchOptions {
    /// Distinguish uppercase vs lowercase characters.
    pub case_sensitive: bool,
    /// Interpret query string as a regular expression.
    pub regex: bool,
    /// Require word boundaries around matches.
    pub whole_word: bool,
}

/// A single full-text search match on a page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchHit {
    /// Zero-based page containing the match.
    pub page: PageIndex,
    /// Byte offset range in the page's plain text string.
    pub byte_range: Range<usize>,
    /// Display-space highlight rectangles covering the matched characters.
    pub rects: Vec<PageRect>,
    /// Short surrounding text preview for the search sidebar.
    pub snippet: String,
}
