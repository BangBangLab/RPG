//! Smart page alignment pairing pages across revisions even when pages are inserted or deleted.

use crate::myers::{EditOp, diff_slices};
use rpg_model::{PageAlignMode, PageIndex};
use std::collections::HashSet;

/// One aligned slot in the side-by-side comparison timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PageSlot {
    pub page_a: Option<PageIndex>,
    pub page_b: Option<PageIndex>,
}

/// Pair pages from Document A and Document B using the chosen alignment strategy.
pub(crate) fn align_pages(
    texts_a: &[String],
    texts_b: &[String],
    mode: PageAlignMode,
) -> Vec<PageSlot> {
    if mode == PageAlignMode::Positional {
        let len = texts_a.len().max(texts_b.len());
        return (0..len)
            .map(|i| PageSlot {
                page_a: (i < texts_a.len()).then_some(PageIndex(i as u32)),
                page_b: (i < texts_b.len()).then_some(PageIndex(i as u32)),
            })
            .collect();
    }

    let n = texts_a.len();
    let m = texts_b.len();
    if n == 0 {
        return (0..m)
            .map(|j| PageSlot {
                page_a: None,
                page_b: Some(PageIndex(j as u32)),
            })
            .collect();
    }
    if m == 0 {
        return (0..n)
            .map(|i| PageSlot {
                page_a: Some(PageIndex(i as u32)),
                page_b: None,
            })
            .collect();
    }

    // For typical documents (<= 500x500 pairs), weighted similarity LCS handles both
    // identical shifted pages AND slightly edited pages cleanly!
    if n.saturating_mul(m) <= 250_000 {
        return align_weighted_lcs(texts_a, texts_b);
    }

    // Large document fallback: Myers on exact content hashes, pairing adjacent replace runs.
    let hashes_a: Vec<u64> = texts_a.iter().map(|s| fnv1a_str(s)).collect();
    let hashes_b: Vec<u64> = texts_b.iter().map(|s| fnv1a_str(s)).collect();
    let ops = diff_slices(&hashes_a, &hashes_b, 512);
    collapse_ops_to_slots(&ops)
}

fn align_weighted_lcs(texts_a: &[String], texts_b: &[String]) -> Vec<PageSlot> {
    let n = texts_a.len();
    let m = texts_b.len();
    let fps_a: Vec<PageFingerprint> = texts_a
        .iter()
        .map(|s| PageFingerprint::from_text(s))
        .collect();
    let fps_b: Vec<PageFingerprint> = texts_b
        .iter()
        .map(|s| PageFingerprint::from_text(s))
        .collect();

    // DP table storing maximum total similarity weight (scaled by 1000 for exact integer comparison).
    // Match requires similarity >= 0.35 (350), with tiny positional tie-breaker favoring diagonal.
    let cols = m + 1;
    let mut dp = vec![0u64; (n + 1) * cols];
    let mut choice = vec![0u8; (n + 1) * cols]; // 1 = match, 2 = skip A, 3 = skip B

    for i in (0..n).rev() {
        for j in (0..m).rev() {
            let skip_a = dp[(i + 1) * cols + j];
            let skip_b = dp[i * cols + (j + 1)];
            let mut best = skip_a;
            let mut act = 2u8;
            if skip_b > best {
                best = skip_b;
                act = 3u8;
            }
            let sim = fps_a[i].similarity_milli(&fps_b[j]);
            if sim >= 350 {
                let diag = dp[(i + 1) * cols + (j + 1)] + u64::from(sim);
                if diag >= best {
                    best = diag;
                    act = 1u8;
                }
            }
            dp[i * cols + j] = best;
            choice[i * cols + j] = act;
        }
    }

    let mut ops = Vec::with_capacity(n + m);
    let mut i = 0usize;
    let mut j = 0usize;
    while i < n && j < m {
        match choice[i * cols + j] {
            1 => {
                ops.push(EditOp::Equal(i, j));
                i += 1;
                j += 1;
            }
            2 => {
                ops.push(EditOp::Delete(i));
                i += 1;
            }
            _ => {
                ops.push(EditOp::Insert(j));
                j += 1;
            }
        }
    }
    while i < n {
        ops.push(EditOp::Delete(i));
        i += 1;
    }
    while j < m {
        ops.push(EditOp::Insert(j));
        j += 1;
    }

    collapse_ops_to_slots(&ops)
}

/// Pair consecutive Delete/Insert blocks 1:1 when page counts match inside a local edit window
/// (e.g. a single heavily rewritten page), while keeping pure insertions/deletions distinct.
fn collapse_ops_to_slots(ops: &[EditOp]) -> Vec<PageSlot> {
    let mut slots = Vec::with_capacity(ops.len());
    let mut idx = 0usize;
    while idx < ops.len() {
        match ops[idx] {
            EditOp::Equal(a, b) => {
                slots.push(PageSlot {
                    page_a: Some(PageIndex(a as u32)),
                    page_b: Some(PageIndex(b as u32)),
                });
                idx += 1;
            }
            EditOp::Delete(_) | EditOp::Insert(_) => {
                let mut dels = Vec::new();
                let mut ins = Vec::new();
                while idx < ops.len() {
                    match ops[idx] {
                        EditOp::Delete(a) => {
                            dels.push(PageIndex(a as u32));
                            idx += 1;
                        }
                        EditOp::Insert(b) => {
                            ins.push(PageIndex(b as u32));
                            idx += 1;
                        }
                        EditOp::Equal(_, _) => break,
                    }
                }
                let paired = dels.len().min(ins.len());
                for k in 0..paired {
                    slots.push(PageSlot {
                        page_a: Some(dels[k]),
                        page_b: Some(ins[k]),
                    });
                }
                for &a in &dels[paired..] {
                    slots.push(PageSlot {
                        page_a: Some(a),
                        page_b: None,
                    });
                }
                for &b in &ins[paired..] {
                    slots.push(PageSlot {
                        page_a: None,
                        page_b: Some(b),
                    });
                }
            }
        }
    }
    slots
}

struct PageFingerprint {
    exact_hash: u64,
    empty: bool,
    tokens: HashSet<u64>,
}

impl PageFingerprint {
    fn from_text(text: &str) -> Self {
        let mut tokens = HashSet::new();
        let mut norm = String::new();
        let mut buf = String::new();
        let mut prev_cjk: Option<char> = None;

        for ch in text.chars() {
            if ch.is_whitespace() {
                if !buf.is_empty() {
                    tokens.insert(fnv1a_str(&buf));
                    if !norm.is_empty() {
                        norm.push(' ');
                    }
                    norm.push_str(&buf);
                    buf.clear();
                }
                prev_cjk = None;
            } else if is_cjk(ch) {
                if !buf.is_empty() {
                    tokens.insert(fnv1a_str(&buf));
                    if !norm.is_empty() {
                        norm.push(' ');
                    }
                    norm.push_str(&buf);
                    buf.clear();
                }
                let single = ch.to_string();
                tokens.insert(fnv1a_str(&single));
                if let Some(prev) = prev_cjk {
                    let mut bg = String::with_capacity(8);
                    bg.push(prev);
                    bg.push(ch);
                    tokens.insert(fnv1a_str(&bg));
                }
                norm.push(ch);
                prev_cjk = Some(ch);
            } else {
                for lc in ch.to_lowercase() {
                    buf.push(lc);
                }
                prev_cjk = None;
            }
        }
        if !buf.is_empty() {
            tokens.insert(fnv1a_str(&buf));
            if !norm.is_empty() {
                norm.push(' ');
            }
            norm.push_str(&buf);
        }
        Self {
            exact_hash: fnv1a_str(&norm),
            empty: tokens.is_empty(),
            tokens,
        }
    }

    fn similarity_milli(&self, other: &Self) -> u32 {
        if self.empty && other.empty {
            return 1000;
        }
        if self.exact_hash == other.exact_hash && self.tokens.len() == other.tokens.len() {
            return 1000;
        }
        if self.empty || other.empty {
            return 0;
        }
        let inter = self.tokens.intersection(&other.tokens).count();
        let union = self.tokens.len() + other.tokens.len() - inter;
        if union == 0 {
            return 0;
        }
        ((inter * 1000) / union) as u32
    }
}

fn fnv1a_str(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in s.as_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn is_cjk(c: char) -> bool {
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
