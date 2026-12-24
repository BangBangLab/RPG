//! Reconstruct headings, paragraphs, 2-column reading order, lists, code blocks,
//! horizontal rules, and placed figures from a [`StructuredPage`].

use crate::ir::{IrBlock, IrInline};
use crate::pdf_in::PlacedAsset;
use crate::pdf_in::tables::{DetectedTable, line_center_in_rect};
use rpg_model::{LinkTarget, PageLink, PageRect};
use rpg_text::{StructuredPage, StyledLine};

/// Composite reading-order sort key preserving 2-column bands (`band 0` top span,
/// `band 1` left col then right col, `band 2` bottom span).
#[derive(Debug, Clone, Copy)]
struct FlowKey {
    band: u8,
    col: u8,
    y0: f32,
}

impl FlowKey {
    fn cmp_key(self, other: Self) -> std::cmp::Ordering {
        self.band
            .cmp(&other.band)
            .then_with(|| self.col.cmp(&other.col))
            .then_with(|| self.y0.total_cmp(&other.y0))
    }
}

/// Reconstruct ordered semantic [`IrBlock`]s for a single PDF page.
pub(crate) fn reconstruct_page_blocks(
    page: &StructuredPage,
    tables: &[DetectedTable],
    assets: &[PlacedAsset],
) -> Vec<IrBlock> {
    let body_font_pt = estimate_body_font_size(&page.lines);

    // Filter out lines already captured inside detected tables.
    let free_lines: Vec<&StyledLine> = page
        .lines
        .iter()
        .filter(|l| !tables.iter().any(|t| line_center_in_rect(l, t.rect)))
        .collect();

    let col_layout = detect_two_column_layout(&free_lines, page.width_pt);
    let classify = |rect: PageRect| -> FlowKey {
        if let Some((mid, col_top, col_bot)) = col_layout {
            if rect.y1 <= col_top + 2.0 {
                return FlowKey {
                    band: 0,
                    col: 0,
                    y0: rect.y0,
                };
            }
            if rect.y0 >= col_bot - 2.0 {
                return FlowKey {
                    band: 2,
                    col: 0,
                    y0: rect.y0,
                };
            }
            let cx = (rect.x0 + rect.x1) * 0.5;
            let col = u8::from(cx >= mid);
            return FlowKey {
                band: 1,
                col,
                y0: rect.y0,
            };
        }
        FlowKey {
            band: 1,
            col: 0,
            y0: rect.y0,
        }
    };

    // Group lines by `(band, col)` so reflow never bridges across columns.
    let mut streams: [Vec<&StyledLine>; 4] = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    for l in free_lines {
        let k = classify(l.rect);
        let slot = match (k.band, k.col) {
            (0, _) => 0,
            (1, 0) => 1,
            (1, _) => 2,
            _ => 3,
        };
        streams[slot].push(l);
    }
    for s in &mut streams {
        s.sort_by(|a, b| a.rect.y0.total_cmp(&b.rect.y0));
    }

    let mut positioned: Vec<(FlowKey, IrBlock)> = Vec::new();
    for t in tables {
        positioned.push((classify(t.rect), IrBlock::Table(t.table.clone())));
    }
    for a in assets {
        positioned.push((
            classify(a.rect),
            IrBlock::Image {
                asset_idx: a.asset_idx,
                alt: a.alt.clone(),
                width_pt: Some(a.rect.width().clamp(48.0, page.width_pt)),
            },
        ));
    }
    for rule in &page.rules {
        if rule.is_horizontal
            && rule.rect.width() >= page.width_pt * 0.45
            && !tables.iter().any(|t| rects_overlap(rule.rect, t.rect))
        {
            positioned.push((classify(rule.rect), IrBlock::Rule));
        }
    }

    let slot_meta = [(0u8, 0u8), (1, 0), (1, 1), (2, 0)];
    for (slot, (band, col)) in slot_meta.into_iter().enumerate() {
        for (y0, block) in build_text_blocks(&streams[slot], body_font_pt, &page.links) {
            positioned.push((FlowKey { band, col, y0 }, block));
        }
    }

    positioned.sort_by(|a, b| a.0.cmp_key(b.0));
    positioned.into_iter().map(|(_, b)| b).collect()
}

fn estimate_body_font_size(lines: &[StyledLine]) -> f32 {
    let mut weighted: Vec<f32> = Vec::new();
    for line in lines {
        let chars = line
            .plain_text()
            .chars()
            .filter(|c| !c.is_whitespace())
            .count();
        let reps = chars.min(60);
        for _ in 0..reps {
            weighted.push(line.font_size_pt);
        }
    }
    if weighted.is_empty() {
        return 11.0;
    }
    weighted.sort_by(f32::total_cmp);
    weighted[weighted.len() / 2].clamp(7.0, 24.0)
}

fn detect_two_column_layout(lines: &[&StyledLine], page_w: f32) -> Option<(f32, f32, f32)> {
    if lines.len() < 8 || page_w < 300.0 {
        return None;
    }
    let mid = page_w * 0.5;
    let gutter_half = page_w * 0.04;
    let mut left = Vec::new();
    let mut right = Vec::new();
    let mut spanning = Vec::new();

    for l in lines {
        if l.rect.x1 <= mid + gutter_half {
            left.push(*l);
        } else if l.rect.x0 >= mid - gutter_half {
            right.push(*l);
        } else {
            spanning.push(*l);
        }
    }

    let is_two_col = left.len() >= 4
        && right.len() >= 4
        && spanning.len() * 3 < lines.len()
        && y_ranges_overlap(&left, &right);
    if !is_two_col {
        return None;
    }

    let col_top = left
        .iter()
        .chain(right.iter())
        .map(|l| l.rect.y0)
        .fold(f32::INFINITY, f32::min);
    let col_bot = left
        .iter()
        .chain(right.iter())
        .map(|l| l.rect.y1)
        .fold(f32::NEG_INFINITY, f32::max);
    Some((mid, col_top, col_bot))
}

fn y_ranges_overlap(a: &[&StyledLine], b: &[&StyledLine]) -> bool {
    let a0 = a.iter().map(|l| l.rect.y0).fold(f32::INFINITY, f32::min);
    let a1 = a
        .iter()
        .map(|l| l.rect.y1)
        .fold(f32::NEG_INFINITY, f32::max);
    let b0 = b.iter().map(|l| l.rect.y0).fold(f32::INFINITY, f32::min);
    let b1 = b
        .iter()
        .map(|l| l.rect.y1)
        .fold(f32::NEG_INFINITY, f32::max);
    let inter = a1.min(b1) - a0.max(b0);
    let span = (a1 - a0).min(b1 - b0).max(1.0);
    inter / span >= 0.45
}

#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
fn build_text_blocks(
    lines: &[&StyledLine],
    body_pt: f32,
    links: &[PageLink],
) -> Vec<(f32, IrBlock)> {
    let mut out: Vec<(f32, IrBlock)> = Vec::new();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        let text = line.plain_text();
        let trimmed = text.trim();
        if trimmed.is_empty() {
            i += 1;
            continue;
        }

        // 1. Consecutive monospace lines -> CodeBlock
        if is_monospace_line(line) {
            let start_y = line.rect.y0;
            let mut code = String::new();
            while i < lines.len() && is_monospace_line(lines[i]) {
                if !code.is_empty() {
                    code.push('\n');
                }
                code.push_str(lines[i].plain_text().trim_end());
                i += 1;
            }
            out.push((start_y, IrBlock::CodeBlock { lang: None, code }));
            continue;
        }

        // 2. Heading detection via font-size ratio against body median
        if let Some(level) = detect_heading_level(line, body_pt, trimmed) {
            let inlines = line_to_inlines(line, links);
            out.push((line.rect.y0, IrBlock::Heading { level, inlines }));
            i += 1;
            continue;
        }

        // 3. List item detection (bullet or numbered) preserving inline styles & links
        if let Some((ordered, start_num, prefix_chars)) = parse_list_prefix(trimmed) {
            let start_y = line.rect.y0;
            let mut items: Vec<Vec<IrBlock>> = Vec::new();
            let mut cur_inlines = strip_prefix_inlines(line_to_inlines(line, links), prefix_chars);
            i += 1;
            while i < lines.len() {
                let next = lines[i];
                let next_trim = next.plain_text().trim().to_owned();
                if let Some((next_ord, _, next_prefix)) = parse_list_prefix(&next_trim)
                    && next_ord == ordered
                {
                    items.push(vec![IrBlock::Paragraph(cur_inlines)]);
                    cur_inlines = strip_prefix_inlines(line_to_inlines(next, links), next_prefix);
                    i += 1;
                } else if (next.rect.y0 - lines[i - 1].rect.y1) <= body_pt * 0.9
                    && next.rect.x0 >= line.rect.x0 + 4.0
                    && !is_monospace_line(next)
                    && detect_heading_level(next, body_pt, &next_trim).is_none()
                {
                    append_reflowed_inlines(&mut cur_inlines, line_to_inlines(next, links));
                    i += 1;
                } else {
                    break;
                }
            }
            items.push(vec![IrBlock::Paragraph(cur_inlines)]);
            out.push((
                start_y,
                IrBlock::List {
                    ordered,
                    start: start_num,
                    items,
                },
            ));
            continue;
        }

        // 4. Paragraph reflow: merge consecutive normal lines with small vertical gap
        let start_y = line.rect.y0;
        let mut para = line_to_inlines(line, links);
        let mut prev = line;
        i += 1;
        while i < lines.len() {
            let next = lines[i];
            let next_trim = next.plain_text().trim().to_owned();
            if next_trim.is_empty()
                || is_monospace_line(next)
                || detect_heading_level(next, body_pt, &next_trim).is_some()
                || parse_list_prefix(&next_trim).is_some()
            {
                break;
            }
            let vgap = next.rect.y0 - prev.rect.y1;
            let same_col =
                (next.rect.x0 - prev.rect.x0).abs() <= body_pt * 4.5 || next.rect.x0 < prev.rect.x1;
            // New paragraph on larger gap or strong first-line indent
            let new_indent = next.rect.x0 - prev.rect.x0 > body_pt * 1.4;
            if vgap > body_pt * 0.85 || vgap < -body_pt || !same_col || new_indent {
                break;
            }
            append_reflowed_inlines(&mut para, line_to_inlines(next, links));
            prev = next;
            i += 1;
        }
        out.push((start_y, IrBlock::Paragraph(para)));
    }

    out
}

fn detect_heading_level(line: &StyledLine, body_pt: f32, trimmed: &str) -> Option<u8> {
    if trimmed.chars().count() > 140 {
        return None;
    }
    let ratio = line.font_size_pt / body_pt.max(6.0);
    let all_bold = line
        .spans
        .iter()
        .all(|s| s.style.bold || s.text.trim().is_empty());
    if ratio >= 1.75 {
        Some(1)
    } else if ratio >= 1.40 {
        Some(2)
    } else if ratio >= 1.18 {
        Some(3)
    } else if ratio >= 1.06 && all_bold && trimmed.chars().count() <= 80 {
        Some(4)
    } else {
        None
    }
}

fn is_monospace_line(line: &StyledLine) -> bool {
    let mut mono_chars = 0usize;
    let mut total_chars = 0usize;
    for s in &line.spans {
        let n = s.text.chars().filter(|c| !c.is_whitespace()).count();
        total_chars += n;
        if s.style.monospace {
            mono_chars += n;
        }
    }
    total_chars > 0 && mono_chars * 10 >= total_chars * 8
}

fn parse_list_prefix(s: &str) -> Option<(bool, u64, usize)> {
    for bullet in ["• ", "● ", "◦ ", "▪ ", "- ", "* "] {
        if let Some(rest) = s.strip_prefix(bullet) {
            let trimmed_rest = rest.trim_start();
            let consumed = s.chars().count() - trimmed_rest.chars().count();
            return Some((false, 1, consumed));
        }
    }
    let bytes = s.as_bytes();
    let mut digits = 0usize;
    while digits < bytes.len() && digits < 4 && bytes[digits].is_ascii_digit() {
        digits += 1;
    }
    if digits > 0
        && digits + 1 < bytes.len()
        && matches!(bytes[digits], b'.' | b')')
        && bytes[digits + 1] == b' '
    {
        let start = s[..digits].parse::<u64>().ok()?;
        let rest = s[digits + 2..].trim_start();
        let consumed = s.chars().count() - rest.chars().count();
        return Some((true, start, consumed));
    }
    None
}

fn strip_prefix_inlines(inlines: Vec<IrInline>, mut skip_chars: usize) -> Vec<IrInline> {
    let mut out = Vec::with_capacity(inlines.len());
    let mut leading_ws = true;
    for mut run in inlines {
        if leading_ws {
            let trimmed = run.text.trim_start();
            if trimmed.is_empty() {
                continue;
            }
            run.text = trimmed.to_owned();
            leading_ws = false;
        }
        if skip_chars > 0 {
            let count = run.text.chars().count();
            if count <= skip_chars {
                skip_chars -= count;
                continue;
            }
            let remaining: String = run.text.chars().skip(skip_chars).collect();
            skip_chars = 0;
            run.text = remaining;
        }
        if !run.text.is_empty() {
            out.push(run);
        }
    }
    out
}

fn line_to_inlines(line: &StyledLine, links: &[PageLink]) -> Vec<IrInline> {
    let mut out = Vec::with_capacity(line.spans.len());
    for span in &line.spans {
        if span.text.is_empty() {
            continue;
        }
        let link_url = links.iter().find_map(|lk| {
            if rects_overlap(span.rect, lk.rect)
                && let LinkTarget::Uri(url) = &lk.target
            {
                Some(url.clone())
            } else {
                None
            }
        });
        let color_rgb = (span.style.color_rgb != [0, 0, 0]).then_some(span.style.color_rgb);
        out.push(IrInline {
            text: span.text.clone(),
            bold: span.style.bold,
            italic: span.style.italic,
            code: span.style.monospace,
            strike: false,
            link: link_url,
            color_rgb,
        });
    }
    out
}

fn append_reflowed_inlines(target: &mut Vec<IrInline>, mut next: Vec<IrInline>) {
    if next.is_empty() {
        return;
    }
    if let (Some(prev), Some(first)) = (target.last_mut(), next.first_mut()) {
        // De-hyphenate Latin line-end hyphenation (`inter-` + `national`).
        if prev.text.ends_with('-')
            && !prev.text.ends_with("--")
            && first.text.chars().next().is_some_and(char::is_alphabetic)
        {
            prev.text.pop();
        } else {
            let last_ch = prev.text.chars().last();
            let first_ch = first.text.chars().next();
            let both_cjk = last_ch.is_some_and(is_cjk) && first_ch.is_some_and(is_cjk);
            let already_ws = last_ch.is_some_and(char::is_whitespace)
                || first_ch.is_some_and(char::is_whitespace);
            if !both_cjk && !already_ws {
                prev.text.push(' ');
            }
        }
    }
    for run in next {
        if let Some(last) = target.last_mut()
            && last.bold == run.bold
            && last.italic == run.italic
            && last.code == run.code
            && last.strike == run.strike
            && last.link == run.link
            && last.color_rgb == run.color_rgb
        {
            last.text.push_str(&run.text);
        } else {
            target.push(run);
        }
    }
}

fn rects_overlap(a: PageRect, b: PageRect) -> bool {
    a.x0 < b.x1 && a.x1 > b.x0 && a.y0 < b.y1 && a.y1 > b.y0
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
