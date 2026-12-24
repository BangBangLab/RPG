//! Rich inline text run manipulation, normalization, and dominant-style sync
//! methods for [`EditableTextBlock`].

use crate::content_edit::{EditableTextBlock, RichTextRun, RunStyle, TextFontFamily};
use std::borrow::Cow;
use std::ops::Range;

impl EditableTextBlock {
    /// Return coherent inline runs synchronized with `self.text` without cloning when synced.
    ///
    /// If `self.runs` matches `self.text` byte-for-byte, borrows `&self.runs` zero-copy;
    /// otherwise synthesizes a single owned run from `self.text` and `self.style` (protecting
    /// callers that directly mutate `block.text` or `block.style`).
    #[must_use]
    pub fn effective_runs(&self) -> Cow<'_, [RichTextRun]> {
        if !self.runs.is_empty() && self.runs_match_plain_text() {
            return Cow::Borrowed(&self.runs);
        }
        if self.text.is_empty() {
            return Cow::Borrowed(&[]);
        }
        Cow::Owned(vec![RichTextRun::new(
            self.text.clone(),
            RunStyle::from_block_style(self.style),
        )])
    }

    /// Ensure `self.runs` is populated and matches `self.text` before inline edits.
    pub fn ensure_runs_synced(&mut self) {
        if self.runs.is_empty() || !self.runs_match_plain_text() {
            self.runs = if self.text.is_empty() {
                Vec::new()
            } else {
                vec![RichTextRun::new(
                    self.text.clone(),
                    RunStyle::from_block_style(self.style),
                )]
            };
        }
    }

    /// Returns `true` when concatenating `self.runs` equals `self.text`.
    #[must_use]
    pub fn runs_match_plain_text(&self) -> bool {
        let total_len: usize = self.runs.iter().map(|r| r.text.len()).sum();
        if total_len != self.text.len() {
            return false;
        }
        let mut cursor = 0usize;
        for run in &self.runs {
            let end = cursor + run.text.len();
            if self.text.as_bytes().get(cursor..end) != Some(run.text.as_bytes()) {
                return false;
            }
            cursor = end;
        }
        true
    }

    /// Resolve the active [`RunStyle`] at byte offset `byte_idx` inside `self.text`.
    ///
    /// Prefers the preceding character's run (standard word-processor caret inheritance)
    /// when `byte_idx > 0`, falling back to the first run or paragraph default style.
    #[must_use]
    pub fn style_at_byte(&self, byte_idx: usize) -> RunStyle {
        let runs = self.effective_runs();
        if runs.is_empty() {
            return RunStyle::from_block_style(self.style);
        }
        let target = byte_idx.min(self.text.len());
        let mut pos = 0usize;
        for run in runs.iter() {
            let next = pos + run.text.len();
            if target > pos && target <= next {
                return run.style.clone();
            }
            if target == 0 && pos == 0 {
                return run.style.clone();
            }
            pos = next;
        }
        runs.last().map_or_else(
            || RunStyle::from_block_style(self.style),
            |r| r.style.clone(),
        )
    }

    /// Replace UTF-8 byte `range` with `replacement` styled by `insert_style`, preserving
    /// all surrounding runs' typography and coalescing adjacent identical runs.
    pub fn replace_range(
        &mut self,
        range: Range<usize>,
        replacement: &str,
        insert_style: RunStyle,
    ) {
        self.ensure_runs_synced();
        let len = self.text.len();
        let start = self.text.floor_char_boundary(range.start.min(len));
        let end = self.text.floor_char_boundary(range.end.min(len).max(start));

        let mut next_runs: Vec<RichTextRun> = Vec::with_capacity(self.runs.len() + 2);
        let mut inserted = false;
        let mut pos = 0usize;

        for run in self.runs.drain(..) {
            let r_start = pos;
            let r_end = pos + run.text.len();
            pos = r_end;

            if r_end <= start {
                next_runs.push(run);
                continue;
            }
            if r_start >= end {
                if !inserted {
                    if !replacement.is_empty() {
                        next_runs.push(RichTextRun::new(replacement, insert_style.clone()));
                    }
                    inserted = true;
                }
                next_runs.push(run);
                continue;
            }
            // Partial overlap with [start, end).
            if start > r_start {
                let prefix_len = start - r_start;
                next_runs.push(RichTextRun::new(&run.text[..prefix_len], run.style.clone()));
            }
            if !inserted {
                if !replacement.is_empty() {
                    next_runs.push(RichTextRun::new(replacement, insert_style.clone()));
                }
                inserted = true;
            }
            if end < r_end {
                let suffix_start = end - r_start;
                next_runs.push(RichTextRun::new(&run.text[suffix_start..], run.style));
            }
        }
        if !inserted && !replacement.is_empty() {
            next_runs.push(RichTextRun::new(replacement, insert_style));
        }
        self.runs = normalize_runs(next_runs);
        self.sync_from_runs();
    }

    /// Apply an inline style mutation to UTF-8 byte `range` (or all runs if `range.is_empty()`).
    pub fn apply_style_range<F>(&mut self, range: Range<usize>, mut f: F)
    where
        F: FnMut(&mut RunStyle),
    {
        self.ensure_runs_synced();
        if self.runs.is_empty() {
            let mut st = RunStyle::from_block_style(self.style);
            f(&mut st);
            self.style.family = st.family;
            self.style.bold = st.is_bold();
            self.style.italic = st.italic;
            self.style.font_size_pt = st.font_size_pt.clamp(6.0, 144.0);
            self.style.color = st.color;
            return;
        }
        let len = self.text.len();
        let (start, end) = if range.is_empty() {
            (0, len)
        } else {
            let s = self.text.floor_char_boundary(range.start.min(len));
            let e = self.text.floor_char_boundary(range.end.min(len).max(s));
            (s, e)
        };
        if start == end {
            return;
        }

        let mut next_runs: Vec<RichTextRun> = Vec::with_capacity(self.runs.len() + 2);
        let mut pos = 0usize;
        for run in self.runs.drain(..) {
            let r_start = pos;
            let r_end = pos + run.text.len();
            pos = r_end;

            if r_end <= start || r_start >= end {
                next_runs.push(run);
                continue;
            }
            let cut_lo = start.saturating_sub(r_start);
            let cut_hi = (end - r_start).min(run.text.len());
            if cut_lo > 0 {
                next_runs.push(RichTextRun::new(&run.text[..cut_lo], run.style.clone()));
            }
            if cut_hi > cut_lo {
                let mut mid_style = run.style.clone();
                f(&mut mid_style);
                next_runs.push(RichTextRun::new(&run.text[cut_lo..cut_hi], mid_style));
            }
            if cut_hi < run.text.len() {
                next_runs.push(RichTextRun::new(&run.text[cut_hi..], run.style));
            }
        }
        self.runs = normalize_runs(next_runs);
        self.sync_from_runs();
    }

    /// Recompute `self.text` and dominant `self.style` metrics from `self.runs`.
    pub fn sync_from_runs(&mut self) {
        self.runs = normalize_runs(std::mem::take(&mut self.runs));
        let mut plain = String::new();
        let mut total_w = 0usize;
        let mut bold_w = 0usize;
        let mut italic_w = 0usize;
        let mut serif_w = 0usize;
        let mut mono_w = 0usize;
        let mut weighted_size = 0.0f32;
        let mut max_run_chars = 0usize;
        let mut dominant_color = self.style.color;

        for run in &self.runs {
            plain.push_str(&run.text);
            let n = run.text.chars().filter(|c| !c.is_whitespace()).count();
            if n == 0 {
                continue;
            }
            total_w += n;
            weighted_size += run.style.font_size_pt * n as f32;
            if run.style.is_bold() {
                bold_w += n;
            }
            if run.style.italic {
                italic_w += n;
            }
            match run.style.family {
                TextFontFamily::Serif => serif_w += n,
                TextFontFamily::Mono => mono_w += n,
                TextFontFamily::Sans => {}
            }
            if n > max_run_chars {
                max_run_chars = n;
                dominant_color = run.style.color;
            }
        }
        self.text = plain;
        if total_w > 0 {
            self.style.font_size_pt = (weighted_size / total_w as f32).clamp(6.0, 144.0);
            self.style.bold = bold_w * 2 >= total_w;
            self.style.italic = italic_w * 2 >= total_w;
            self.style.family = if mono_w * 2 >= total_w {
                TextFontFamily::Mono
            } else if serif_w * 2 >= total_w {
                TextFontFamily::Serif
            } else {
                TextFontFamily::Sans
            };
            self.style.color = dominant_color;
        }
    }
}

/// Remove empty runs and coalesce adjacent runs that share identical formatting.
#[must_use]
pub fn normalize_runs(runs: Vec<RichTextRun>) -> Vec<RichTextRun> {
    let mut out: Vec<RichTextRun> = Vec::with_capacity(runs.len());
    for run in runs {
        if run.text.is_empty() {
            continue;
        }
        if let Some(last) = out.last_mut()
            && last.style.same_visual_style(&run.style)
        {
            last.text.push_str(&run.text);
        } else {
            out.push(run);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AnnotColor, ContentEditId, PageIndex, PageRect, TextBlockStyle};

    #[test]
    fn rich_text_replace_and_inline_style_preserve_neighbors() {
        let mut block = EditableTextBlock::new_plain(
            ContentEditId(1),
            PageIndex(0),
            PageRect::new(0.0, 0.0, 200.0, 40.0),
            None,
            "你好 World 测试",
            TextBlockStyle {
                family: TextFontFamily::Serif,
                font_size_pt: 12.0,
                ..TextBlockStyle::default()
            },
        );
        // Make "World" bold crimson while keeping "你好 " and " 测试" regular Serif black.
        let world_start = "你好 ".len();
        let world_end = world_start + "World".len();
        block.apply_style_range(world_start..world_end, |st| {
            st.set_bold(true);
            st.color = AnnotColor::RED;
        });
        assert_eq!(block.runs.len(), 3);
        assert!(!block.runs[0].style.is_bold());
        assert_eq!(block.runs[0].style.family, TextFontFamily::Serif);
        assert!(block.runs[1].style.is_bold());
        assert_eq!(block.runs[1].style.color, AnnotColor::RED);
        assert_eq!(block.runs[1].text, "World");
        assert!(!block.runs[2].style.is_bold());

        // Type inside "World" inheriting its bold crimson style!
        let caret = world_start + 2;
        let st = block.style_at_byte(caret);
        assert!(st.is_bold());
        assert_eq!(st.color, AnnotColor::RED);
        block.replace_range(caret..caret, "中文", st);
        assert_eq!(block.text, "你好 Wo中文rld 测试");
        assert_eq!(block.runs.len(), 3);
        assert_eq!(block.runs[1].text, "Wo中文rld");
        assert!(block.runs[1].style.is_bold());

        // Delete across boundary and verify adjacent identical runs coalesce cleanly.
        let del_end = block.text.len() - " 测试".len();
        block.replace_range(world_start..del_end, "", RunStyle::default());
        assert_eq!(block.text, "你好  测试");
        assert_eq!(block.runs.len(), 1);
        assert_eq!(block.runs[0].style.family, TextFontFamily::Serif);
    }
}
