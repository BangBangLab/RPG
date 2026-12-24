//! Word- and line-level semantic text diff preserving exact display `PageRect` highlight boxes.

use crate::myers::{EditOp, diff_slices};
use rpg_model::{DiffOptions, PageIndex, PageRect, PageTextLayer, TextDiffHunk};

const MAX_WORD_DIFF_EDITS: usize = 1500;

#[derive(Debug, Clone)]
struct WordToken {
    display: String,
    key: String,
    rect: PageRect,
    line_idx: usize,
}

/// Extract normalized plain text string for page-level fingerprinting and alignment.
pub(crate) fn layer_plain_text(layer: &PageTextLayer) -> String {
    let mut out = String::new();
    for (idx, line) in layer.lines.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        out.push_str(&line.text);
    }
    out
}

/// Compute semantic word-level text hunks between two aligned pages, preserving highlight rects.
pub(crate) fn diff_page_text(
    page_a: Option<PageIndex>,
    layer_a: Option<&PageTextLayer>,
    page_b: Option<PageIndex>,
    layer_b: Option<&PageTextLayer>,
    opts: &DiffOptions,
) -> Vec<TextDiffHunk> {
    let toks_a = layer_a.map(|l| tokenize_layer(l, opts)).unwrap_or_default();
    let toks_b = layer_b.map(|l| tokenize_layer(l, opts)).unwrap_or_default();

    if toks_a.is_empty() && toks_b.is_empty() {
        return Vec::new();
    }

    // Pure insertion or pure deletion page: single concise summary hunk.
    if layer_a.is_none() && !toks_b.is_empty() {
        return vec![TextDiffHunk {
            page_a: None,
            page_b,
            context_before: String::new(),
            deleted_text: String::new(),
            inserted_text: summarize_tokens(&toks_b, 240),
            rects_a: Vec::new(),
            rects_b: merge_line_rects(&toks_b),
        }];
    }
    if layer_b.is_none() && !toks_a.is_empty() {
        return vec![TextDiffHunk {
            page_a,
            page_b: None,
            context_before: String::new(),
            deleted_text: summarize_tokens(&toks_a, 240),
            inserted_text: String::new(),
            rects_a: merge_line_rects(&toks_a),
            rects_b: Vec::new(),
        }];
    }

    let keys_a: Vec<&str> = toks_a.iter().map(|t| t.key.as_str()).collect();
    let keys_b: Vec<&str> = toks_b.iter().map(|t| t.key.as_str()).collect();
    let ops = diff_slices(&keys_a, &keys_b, MAX_WORD_DIFF_EDITS);

    group_ops_into_hunks(page_a, page_b, &toks_a, &toks_b, &ops)
}

fn tokenize_layer(layer: &PageTextLayer, opts: &DiffOptions) -> Vec<WordToken> {
    let mut tokens = Vec::new();
    for (line_idx, line) in layer.lines.iter().enumerate() {
        let mut cur_text = String::new();
        let mut cur_rect: Option<PageRect> = None;

        let flush = |text: &mut String, rect: &mut Option<PageRect>, out: &mut Vec<WordToken>| {
            if text.is_empty() {
                return;
            }
            let display = std::mem::take(text);
            let key = normalize_token(&display, opts);
            if !key.is_empty()
                && let Some(r) = rect.take()
            {
                out.push(WordToken {
                    display,
                    key,
                    rect: r,
                    line_idx,
                });
            } else {
                *rect = None;
            }
        };

        for cbox in &line.chars {
            let ch = cbox.ch;
            if ch.is_whitespace() {
                flush(&mut cur_text, &mut cur_rect, &mut tokens);
                if !opts.ignore_whitespace {
                    tokens.push(WordToken {
                        display: " ".to_owned(),
                        key: " ".to_owned(),
                        rect: cbox.rect,
                        line_idx,
                    });
                }
            } else if is_cjk_char(ch) {
                // Split CJK characters individually so Chinese/Japanese edits highlight exact characters!
                flush(&mut cur_text, &mut cur_rect, &mut tokens);
                let s = ch.to_string();
                let key = normalize_token(&s, opts);
                if !key.is_empty() {
                    tokens.push(WordToken {
                        display: s,
                        key,
                        rect: cbox.rect,
                        line_idx,
                    });
                }
            } else {
                cur_text.push(ch);
                cur_rect = Some(match cur_rect {
                    Some(prev) => union_rect(prev, cbox.rect),
                    None => cbox.rect,
                });
            }
        }
        flush(&mut cur_text, &mut cur_rect, &mut tokens);
    }
    tokens
}

fn group_ops_into_hunks(
    page_a: Option<PageIndex>,
    page_b: Option<PageIndex>,
    toks_a: &[WordToken],
    toks_b: &[WordToken],
    ops: &[EditOp],
) -> Vec<TextDiffHunk> {
    let mut hunks = Vec::new();
    let mut recent_ctx: Vec<&str> = Vec::new();
    let mut idx = 0usize;

    while idx < ops.len() {
        match ops[idx] {
            EditOp::Equal(ia, _) => {
                recent_ctx.push(toks_a[ia].display.as_str());
                if recent_ctx.len() > 5 {
                    recent_ctx.remove(0);
                }
                idx += 1;
            }
            EditOp::Delete(_) | EditOp::Insert(_) => {
                let mut del_toks: Vec<&WordToken> = Vec::new();
                let mut ins_toks: Vec<&WordToken> = Vec::new();
                while idx < ops.len() {
                    match ops[idx] {
                        EditOp::Delete(ia) => {
                            del_toks.push(&toks_a[ia]);
                            idx += 1;
                        }
                        EditOp::Insert(ib) => {
                            ins_toks.push(&toks_b[ib]);
                            idx += 1;
                        }
                        EditOp::Equal(_, _) => break,
                    }
                }
                hunks.push(TextDiffHunk {
                    page_a,
                    page_b,
                    context_before: join_tokens_smart(&recent_ctx),
                    deleted_text: join_word_refs(&del_toks),
                    inserted_text: join_word_refs(&ins_toks),
                    rects_a: merge_ref_line_rects(&del_toks),
                    rects_b: merge_ref_line_rects(&ins_toks),
                });
            }
        }
    }

    hunks
}

fn normalize_token(s: &str, opts: &DiffOptions) -> String {
    let trimmed = if opts.ignore_whitespace { s.trim() } else { s };
    if opts.ignore_case {
        trimmed.to_lowercase()
    } else {
        trimmed.to_owned()
    }
}

fn join_tokens_smart(parts: &[&str]) -> String {
    let mut out = String::new();
    let mut prev_cjk = false;
    let mut prev_ws = false;
    for part in parts {
        let cur_ws = part.chars().all(char::is_whitespace);
        let cur_cjk = part.chars().next().is_some_and(is_cjk_char);
        if !out.is_empty() && !cur_ws && !prev_ws && !(prev_cjk && cur_cjk) {
            out.push(' ');
        }
        out.push_str(part);
        prev_ws = cur_ws;
        prev_cjk = part.chars().last().is_some_and(is_cjk_char);
    }
    out
}

fn join_word_refs(toks: &[&WordToken]) -> String {
    let parts: Vec<&str> = toks.iter().map(|t| t.display.as_str()).collect();
    join_tokens_smart(&parts)
}

fn summarize_tokens(toks: &[WordToken], max_chars: usize) -> String {
    let refs: Vec<&WordToken> = toks.iter().collect();
    let full = join_word_refs(&refs);
    if full.chars().count() <= max_chars {
        full
    } else {
        let mut s: String = full.chars().take(max_chars).collect();
        s.push('…');
        s
    }
}

fn merge_line_rects(toks: &[WordToken]) -> Vec<PageRect> {
    let refs: Vec<&WordToken> = toks.iter().collect();
    merge_ref_line_rects(&refs)
}

fn merge_ref_line_rects(toks: &[&WordToken]) -> Vec<PageRect> {
    let mut out: Vec<(usize, PageRect)> = Vec::new();
    for tok in toks {
        if let Some((last_line, last_rect)) = out.last_mut()
            && *last_line == tok.line_idx
            && (tok.rect.x0 - last_rect.x1).abs() <= tok.rect.height().max(12.0) * 1.5
        {
            *last_rect = union_rect(*last_rect, tok.rect);
            continue;
        }
        out.push((tok.line_idx, tok.rect));
    }
    out.into_iter().map(|(_, r)| r).collect()
}

fn union_rect(a: PageRect, b: PageRect) -> PageRect {
    PageRect::new(
        a.x0.min(b.x0),
        a.y0.min(b.y0),
        a.x1.max(b.x1),
        a.y1.max(b.y1),
    )
}

fn is_cjk_char(c: char) -> bool {
    matches!(
        c as u32,
        0x2E80..=0x303F
            | 0x3040..=0x30FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
    )
}
