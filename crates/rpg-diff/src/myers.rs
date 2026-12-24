//! Pure-Rust Myers `O((N+M)D)` shortest-edit-script diff with bounded worst-case fallback.

/// Index-based edit operation avoiding unnecessary cloning of compared elements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EditOp {
    /// Element `a[ia]` matches `b[ib]`.
    Equal(usize, usize),
    /// Element `a[ia]` was removed.
    Delete(usize),
    /// Element `b[ib]` was inserted.
    Insert(usize),
}

/// Compute a shortest edit script between `a` and `b`, capped at edit distance `max_d`.
///
/// Identical prefixes and suffixes are stripped in O(N) before running Myers. If the
/// sequences diverge by more than `max_d` edits, falls back deterministically to a
/// single delete+insert block for the differing middle span so latency stays bounded.
pub(crate) fn diff_slices<T: PartialEq>(a: &[T], b: &[T], max_d: usize) -> Vec<EditOp> {
    let mut prefix = 0usize;
    let min_len = a.len().min(b.len());
    while prefix < min_len && a[prefix] == b[prefix] {
        prefix += 1;
    }

    let mut suffix = 0usize;
    while suffix < (a.len() - prefix).min(b.len() - prefix)
        && a[a.len() - 1 - suffix] == b[b.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let mut out = Vec::with_capacity(a.len().max(b.len()));
    for i in 0..prefix {
        out.push(EditOp::Equal(i, i));
    }

    let mid_a = &a[prefix..a.len() - suffix];
    let mid_b = &b[prefix..b.len() - suffix];

    if mid_a.is_empty() {
        for j in 0..mid_b.len() {
            out.push(EditOp::Insert(prefix + j));
        }
    } else if mid_b.is_empty() {
        for i in 0..mid_a.len() {
            out.push(EditOp::Delete(prefix + i));
        }
    } else {
        let mid_ops = myers_core(mid_a, mid_b, max_d);
        for op in mid_ops {
            match op {
                EditOp::Equal(i, j) => out.push(EditOp::Equal(prefix + i, prefix + j)),
                EditOp::Delete(i) => out.push(EditOp::Delete(prefix + i)),
                EditOp::Insert(j) => out.push(EditOp::Insert(prefix + j)),
            }
        }
    }

    let a_suf_start = a.len() - suffix;
    let b_suf_start = b.len() - suffix;
    for k in 0..suffix {
        out.push(EditOp::Equal(a_suf_start + k, b_suf_start + k));
    }

    out
}

fn myers_core<T: PartialEq>(a: &[T], b: &[T], max_d: usize) -> Vec<EditOp> {
    let n = a.len();
    let m = b.len();
    if max_d == 0 {
        let mut fallback = Vec::with_capacity(n + m);
        for i in 0..n {
            fallback.push(EditOp::Delete(i));
        }
        for j in 0..m {
            fallback.push(EditOp::Insert(j));
        }
        return fallback;
    }
    let limit = max_d.min(n + m);
    let offset = limit as isize;
    let width = 2 * limit + 1;
    let mut v = vec![0isize; width];
    let mut trace: Vec<Vec<isize>> = Vec::new();

    let mut found_d: Option<usize> = None;
    'outer: for d in 0..=limit {
        trace.push(v.clone());
        let d_i = d as isize;
        let mut k = -d_i;
        while k <= d_i {
            let idx = (k + offset) as usize;
            let mut x = if k == -d_i || (k != d_i && v[idx - 1] < v[idx + 1]) {
                v[idx + 1]
            } else {
                v[idx - 1] + 1
            };
            let mut y = x - k;
            while (x as usize) < n && (y as usize) < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[idx] = x;
            if (x as usize) >= n && (y as usize) >= m {
                found_d = Some(d);
                break 'outer;
            }
            k += 2;
        }
    }

    let Some(final_d) = found_d else {
        // Edit distance exceeded budget `max_d`: emit bounded block replacement.
        let mut fallback = Vec::with_capacity(n + m);
        for i in 0..n {
            fallback.push(EditOp::Delete(i));
        }
        for j in 0..m {
            fallback.push(EditOp::Insert(j));
        }
        return fallback;
    };

    // Backtrack shortest edit path from (n, m) down to (0, 0).
    let mut x = n as isize;
    let mut y = m as isize;
    let mut rev_ops = Vec::with_capacity(n + m);

    for d in (1..=final_d).rev() {
        let prev_v = &trace[d];
        let k = x - y;
        let d_i = d as isize;
        let idx = (k + offset) as usize;
        let prev_k = if k == -d_i || (k != d_i && prev_v[idx - 1] < prev_v[idx + 1]) {
            k + 1
        } else {
            k - 1
        };
        let prev_x = prev_v[(prev_k + offset) as usize];
        let prev_y = prev_x - prev_k;

        while x > prev_x && y > prev_y {
            x -= 1;
            y -= 1;
            rev_ops.push(EditOp::Equal(x as usize, y as usize));
        }
        if x == prev_x {
            y -= 1;
            rev_ops.push(EditOp::Insert(y as usize));
        } else {
            x -= 1;
            rev_ops.push(EditOp::Delete(x as usize));
        }
    }

    while x > 0 && y > 0 {
        x -= 1;
        y -= 1;
        rev_ops.push(EditOp::Equal(x as usize, y as usize));
    }

    rev_ops.reverse();
    rev_ops
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn myers_handles_insert_delete_and_replace() {
        let a = ["alpha", "beta", "gamma", "delta"];
        let b = ["alpha", "BETA", "gamma", "epsilon", "delta"];
        let ops = diff_slices(&a, &b, 64);
        assert!(ops.contains(&EditOp::Equal(0, 0)));
        assert!(ops.contains(&EditOp::Delete(1)));
        assert!(ops.contains(&EditOp::Insert(1)));
        assert!(ops.contains(&EditOp::Equal(2, 2)));
        assert!(ops.contains(&EditOp::Insert(3)));
        assert!(ops.contains(&EditOp::Equal(3, 4)));
    }
}
