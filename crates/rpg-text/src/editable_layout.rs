//! Smart layout segmentation, table/TOC column splitting, inline rich-run preservation,
//! and soft-wrap vs hard-break paragraph reflow restoration for [`crate::editable`].

use crate::structured::{PageRule, SpanStyle, StyledLine, StyledSpan, is_cjk};
use rpg_model::{AnnotColor, PageRect, RichTextRun, RunStyle, normalize_runs};

/// Horizontal slice of a [`StyledLine`] after splitting on column gaps, vertical rules,
/// and TOC dot-leaders, with invisible `3 Tr` OCR spans excluded.
#[derive(Debug, Clone)]
pub(super) struct LineSegment {
    pub rect: PageRect,
    pub baseline_y: f32,
    pub spans: Vec<StyledSpan>,
    pub font_size_pt: f32,
}

impl LineSegment {
    pub(super) fn plain_text(&self) -> String {
        let mut out = String::new();
        for (i, s) in self.spans.iter().enumerate() {
            if i > 0
                && !out.ends_with(char::is_whitespace)
                && !s.text.starts_with(char::is_whitespace)
            {
                let prev_c = out.chars().last();
                let next_c = s.text.chars().next();
                if let (Some(p), Some(n)) = (prev_c, next_c)
                    && !(is_cjk(p) && is_cjk(n))
                {
                    let prev_r = self.spans[i - 1].rect;
                    if s.rect.x0 - prev_r.x1 > self.font_size_pt * 0.16 {
                        out.push(' ');
                    }
                }
            }
            out.push_str(&s.text);
        }
        out
    }

    fn is_all_bold(&self) -> bool {
        let mut non_ws = 0usize;
        let mut bold = 0usize;
        for s in &self.spans {
            let n = s.text.chars().filter(|c| !c.is_whitespace()).count();
            non_ws += n;
            if s.style.bold {
                bold += n;
            }
        }
        non_ws > 0 && bold == non_ws
    }
}

/// Split page lines into independent column/cell segments, dropping vertical & `3 Tr` OCR spans.
pub(super) fn segment_lines(lines: &[StyledLine], rules: &[PageRule]) -> Vec<LineSegment> {
    let mut v_rules: Vec<PageRect> = rules
        .iter()
        .filter(|r| !r.is_horizontal)
        .map(|r| r.rect)
        .collect();
    v_rules.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    let mut out = Vec::new();
    for line in lines {
        if line.is_vertical {
            continue;
        }
        let visible_spans: Vec<&StyledSpan> = line
            .spans
            .iter()
            .filter(|s| !s.style.is_invisible_ocr && !s.text.trim().is_empty())
            .collect();
        if visible_spans.is_empty() {
            continue;
        }
        let mut cur: Vec<StyledSpan> = Vec::new();
        for span in visible_spans {
            let should_split = cur.last().is_some_and(|prev| {
                let fs = prev
                    .style
                    .font_size_pt
                    .max(span.style.font_size_pt)
                    .max(6.0);
                let gap = span.rect.x0 - prev.rect.x1;
                let wide_gap = gap > (fs * 1.45).max(15.0);
                let vr_lo = v_rules.partition_point(|vr| vr.x0 < prev.rect.x1 - 2.0);
                let crossed_vrule = v_rules[vr_lo..]
                    .iter()
                    .take_while(|vr| vr.x0 <= span.rect.x0 + 2.0)
                    .any(|vr| {
                        vr.x1 <= span.rect.x0 + 2.0
                            && vr.y0 <= line.rect.y1 + 2.0
                            && vr.y1 >= line.rect.y0 - 2.0
                    });
                let toc_leader = has_toc_dot_leader(&prev.text) || has_toc_dot_leader(&span.text);
                wide_gap || crossed_vrule || toc_leader
            });
            if should_split && !cur.is_empty() {
                push_segment(&mut out, std::mem::take(&mut cur), line.baseline_y);
            }
            cur.push(span.clone());
        }
        if !cur.is_empty() {
            push_segment(&mut out, cur, line.baseline_y);
        }
    }
    // Sort by column/reading order: top-to-bottom within compatible X bands is handled during grouping.
    out.sort_by(|a, b| {
        a.baseline_y
            .total_cmp(&b.baseline_y)
            .then_with(|| a.rect.x0.total_cmp(&b.rect.x0))
    });
    out
}

fn push_segment(out: &mut Vec<LineSegment>, spans: Vec<StyledSpan>, baseline_y: f32) {
    let Some(first) = spans.first() else {
        return;
    };
    let mut rect = first.rect;
    let mut max_fs = first.style.font_size_pt;
    for s in &spans[1..] {
        rect = rect.union(s.rect);
        max_fs = max_fs.max(s.style.font_size_pt);
    }
    out.push(LineSegment {
        rect,
        baseline_y,
        spans,
        font_size_pt: max_fs,
    });
}

/// Determine whether `next` continues the same logical paragraph below `prev`.
pub(super) fn can_merge_segments(
    prev: &LineSegment,
    next: &LineSegment,
    h_rules: &[PageRect],
) -> bool {
    let fs = prev.font_size_pt.max(next.font_size_pt).max(6.0);
    if (prev.font_size_pt - next.font_size_pt).abs() > (fs * 0.25).max(1.8) {
        return false;
    }
    let dy = next.rect.y0 - prev.rect.y1;
    if dy < -fs * 0.35 || dy > fs * 0.90 {
        return false;
    }
    if (next.baseline_y - prev.baseline_y).abs() < fs * 0.55 {
        return false;
    }
    // Never merge across a horizontal divider rule sitting between the two lines
    // (`h_rules` is pre-sorted by `y0`).
    let hr_lo = h_rules.partition_point(|hr| hr.y0 < prev.rect.y1 - 2.0);
    let crossed_hrule = h_rules[hr_lo..]
        .iter()
        .take_while(|hr| hr.y0 <= next.rect.y0 + 2.0)
        .any(|hr| {
            hr.y1 <= next.rect.y0 + 2.0
                && hr.x1 >= prev.rect.x0.min(next.rect.x0)
                && hr.x0 <= prev.rect.x1.max(next.rect.x1)
        });
    if crossed_hrule {
        return false;
    }
    let left_close = (prev.rect.x0 - next.rect.x0).abs() <= fs * 2.5;
    let center_close = ((prev.rect.x0 + prev.rect.x1) * 0.5 - (next.rect.x0 + next.rect.x1) * 0.5)
        .abs()
        <= fs * 1.6;
    let x_overlap = prev.rect.x1.min(next.rect.x1) - prev.rect.x0.max(next.rect.x0) > 0.0;
    if !(left_close || (center_close && x_overlap)) {
        return false;
    }
    // Keep a short all-bold subheading separate from a regular body paragraph right beneath it,
    // while allowing a paragraph with a bold lead-in word + regular tail to merge smoothly!
    if prev.is_all_bold() && !next.is_all_bold() && prev.rect.width() < next.rect.width() * 0.72 {
        return false;
    }
    if !prev.is_all_bold() && next.is_all_bold() {
        return false;
    }
    true
}

/// Convert a paragraph's grouped [`LineSegment`]s into normalized inline [`RichTextRun`]s,
/// restoring soft-wraps into continuous reflowable text while preserving explicit hard breaks.
pub(super) fn build_rich_runs_with_reflow(
    lines: &[&LineSegment],
    block_rect: PageRect,
    font_size_pt: f32,
) -> Vec<RichTextRun> {
    let mut raw: Vec<RichTextRun> = Vec::new();
    for (line_idx, seg) in lines.iter().enumerate() {
        if line_idx > 0 {
            let prev = lines[line_idx - 1];
            let soft = is_soft_wrap(prev, seg, block_rect, font_size_pt);
            if soft {
                let prev_end = raw.last().and_then(|r| r.text.chars().last());
                let next_start = seg.spans.first().and_then(|s| s.text.chars().next());
                if needs_join_space(prev_end, next_start)
                    && let Some(last) = raw.last_mut()
                {
                    last.text.push(' ');
                }
            } else if let Some(last) = raw.last_mut() {
                last.text.push('\n');
            }
        }
        for (span_idx, span) in seg.spans.iter().enumerate() {
            if span_idx > 0 {
                let prev_span = &seg.spans[span_idx - 1];
                let gap = span.rect.x0 - prev_span.rect.x1;
                let prev_end = raw.last().and_then(|r| r.text.chars().last());
                let next_start = span.text.chars().next();
                if gap > seg.font_size_pt * 0.16
                    && needs_join_space(prev_end, next_start)
                    && let Some(last) = raw.last_mut()
                {
                    last.text.push(' ');
                }
            }
            raw.push(RichTextRun::new(
                span.text.clone(),
                span_style_to_run_style(&span.style),
            ));
        }
    }
    normalize_runs(raw)
}

fn is_soft_wrap(prev: &LineSegment, next: &LineSegment, block_rect: PageRect, fs: f32) -> bool {
    let next_txt = next.plain_text();
    let trimmed_next = next_txt.trim_start();
    if starts_with_list_or_heading(trimmed_next) {
        return false;
    }
    // Strong first-line indent starting a brand-new paragraph inside the same column.
    if next.rect.x0 - block_rect.x0 > fs * 1.25 && prev.rect.x0 - block_rect.x0 <= fs * 0.5 {
        return false;
    }
    let first_word_chars = trimmed_next
        .split_whitespace()
        .next()
        .map_or(1, |w| w.chars().count().min(16));
    let next_word_est = if trimmed_next.chars().next().is_some_and(is_cjk) {
        fs * 1.2
    } else {
        first_word_chars as f32 * fs * 0.55
    };
    let right_slack = (block_rect.x1 - prev.rect.x1).max(0.0);
    let fill_thresh = (next_word_est + fs * 1.1).max(fs * 2.4);
    right_slack <= fill_thresh
}

fn starts_with_list_or_heading(s: &str) -> bool {
    if s.starts_with("• ")
        || s.starts_with("- ")
        || s.starts_with("* ")
        || s.starts_with("– ")
        || s.starts_with("— ")
        || s.starts_with("· ")
    {
        return true;
    }
    let bytes = s.as_bytes();
    if bytes.first().is_some_and(u8::is_ascii_digit) {
        let digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
        if digits <= 3
            && bytes
                .get(digits)
                .is_some_and(|&b| matches!(b, b'.' | b')' | b':'))
            && bytes.get(digits + 1).is_some_and(|&b| b == b' ')
        {
            return true;
        }
    }
    false
}

fn has_toc_dot_leader(s: &str) -> bool {
    s.contains("....") || s.contains("····") || s.contains("……") || s.contains(". . .")
}

fn needs_join_space(prev_end: Option<char>, next_start: Option<char>) -> bool {
    let (Some(p), Some(n)) = (prev_end, next_start) else {
        return false;
    };
    if p.is_whitespace() || n.is_whitespace() {
        return false;
    }
    !(is_cjk(p) && is_cjk(n))
}

pub(super) fn span_style_to_run_style(s: &SpanStyle) -> RunStyle {
    RunStyle {
        source_font_key: s.source_font_key.clone(),
        source_base_font: s.source_base_font.clone(),
        family: s.family,
        weight: if s.bold && s.weight < 600 {
            700
        } else {
            s.weight
        },
        italic: s.italic,
        underline: false,
        font_size_pt: s.font_size_pt.clamp(6.0, 144.0),
        color: AnnotColor::rgba(s.color_rgb[0], s.color_rgb[1], s.color_rgb[2], 255),
        char_spacing_pt: s.char_spacing_pt,
        baseline_shift_pt: s.baseline_shift_pt,
    }
}
