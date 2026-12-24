//! Table region and cell-grid reconstruction from PDF vector rules and columnar text geometry.

use crate::ir::{ColumnAlign, IrInline, IrTable};
use rpg_model::PageRect;
use rpg_text::{StructuredPage, StyledLine};

/// A detected table anchored to its bounding box on a PDF page.
#[derive(Debug, Clone)]
pub(crate) struct DetectedTable {
    pub rect: PageRect,
    pub table: IrTable,
}

/// Detect bordered (rule-guided) and borderless (column-aligned) tables on `page`.
pub(crate) fn detect_page_tables(page: &StructuredPage) -> Vec<DetectedTable> {
    let mut tables = detect_ruled_tables(page);
    let borderless = detect_columnar_tables(page, &tables);
    tables.extend(borderless);
    tables.sort_by(|a, b| a.rect.y0.total_cmp(&b.rect.y0));
    tables
}

/// Detect tables bounded by intersecting horizontal and vertical vector rules.
#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
fn detect_ruled_tables(page: &StructuredPage) -> Vec<DetectedTable> {
    // Merge collinear touching/overlapping per-cell segments into full table rules BEFORE filtering.
    let raw_h: Vec<PageRect> = page
        .rules
        .iter()
        .filter(|r| r.is_horizontal && r.rect.width() >= 10.0)
        .map(|r| r.rect)
        .collect();
    let raw_v: Vec<PageRect> = page
        .rules
        .iter()
        .filter(|r| !r.is_horizontal && r.rect.height() >= 8.0)
        .map(|r| r.rect)
        .collect();

    let h_rules: Vec<PageRect> = merge_collinear_horizontal(raw_h)
        .into_iter()
        .filter(|r| r.width() >= 48.0)
        .collect();
    let v_rules: Vec<PageRect> = merge_collinear_vertical(raw_v)
        .into_iter()
        .filter(|r| r.height() >= 16.0)
        .collect();

    if h_rules.len() < 2 {
        return Vec::new();
    }

    let touches_vertical = |hr: PageRect| -> bool {
        let hy = (hr.y0 + hr.y1) * 0.5;
        v_rules.iter().any(|vr| {
            let vx = (vr.x0 + vr.x1) * 0.5;
            vx >= hr.x0 - 4.0 && vx <= hr.x1 + 4.0 && hy >= vr.y0 - 4.0 && hy <= vr.y1 + 4.0
        })
    };

    // Cluster horizontal rules that share significant X overlap (and consistent vertical-grid membership).
    let mut h_sorted = h_rules;
    h_sorted.sort_by(|a, b| a.y0.total_cmp(&b.y0));

    let mut groups: Vec<(bool, Vec<PageRect>)> = Vec::new();
    for hr in h_sorted {
        let has_v = touches_vertical(hr);
        if let Some((_, group)) = groups.iter_mut().rev().find(|(g_has_v, g)| {
            let last = &g[g.len() - 1];
            let x_overlap = last.x1.min(hr.x1) - last.x0.max(hr.x0);
            let min_w = last.width().min(hr.width()).max(1.0);
            *g_has_v == has_v && x_overlap / min_w >= 0.6 && (hr.y0 - last.y0) <= 120.0
        }) {
            group.push(hr);
        } else {
            groups.push((has_v, vec![hr]));
        }
    }

    let mut out = Vec::new();
    for (_, group) in groups {
        if group.len() < 2 {
            continue;
        }
        let x0 = group.iter().map(|r| r.x0).fold(f32::INFINITY, f32::min);
        let x1 = group.iter().map(|r| r.x1).fold(f32::NEG_INFINITY, f32::max);
        let y0 = group.iter().map(|r| r.y0).fold(f32::INFINITY, f32::min);
        let y1 = group.iter().map(|r| r.y1).fold(f32::NEG_INFINITY, f32::max);
        let table_rect = PageRect::new(x0 - 2.0, y0 - 2.0, x1 + 2.0, y1 + 2.0);

        let row_ys = dedup_coords(
            &group
                .iter()
                .map(|r| (r.y0 + r.y1) * 0.5)
                .collect::<Vec<_>>(),
            4.0,
        );
        if row_ys.len() < 2 {
            continue;
        }

        // Gather vertical rules intersecting this candidate region.
        let mut col_xs: Vec<f32> = v_rules
            .iter()
            .filter(|vr| {
                vr.x0 >= table_rect.x0 - 4.0
                    && vr.x1 <= table_rect.x1 + 4.0
                    && vr.y1 >= table_rect.y0 + 4.0
                    && vr.y0 <= table_rect.y1 - 4.0
            })
            .map(|vr| (vr.x0 + vr.x1) * 0.5)
            .collect();
        col_xs.push(x0);
        col_xs.push(x1);
        let col_xs = dedup_coords(&col_xs, 4.0);

        let inside_lines: Vec<&StyledLine> = page
            .lines
            .iter()
            .filter(|l| !l.is_vertical && line_center_in_rect(l, table_rect))
            .collect();
        if inside_lines.is_empty() {
            continue;
        }

        // If no interior vertical rules exist (booktabs style), infer column splits from spans.
        let effective_cols = if col_xs.len() >= 3 {
            col_xs
        } else {
            let inferred = infer_columns_from_lines(&inside_lines, x0, x1);
            if inferred.len() < 3 {
                continue;
            }
            inferred
        };

        let refined_row_ys = refine_row_bands(&row_ys, &inside_lines);
        let table = populate_grid_table(
            &inside_lines,
            &refined_row_ys,
            &effective_cols,
            page.page.to_number().get(),
            out.len() + 1,
        );
        if table.col_count() >= 2
            && (table.rows.len() + usize::from(!table.headers.is_empty())) >= 2
        {
            out.push(DetectedTable {
                rect: table_rect,
                table,
            });
        }
    }
    out
}

/// Fallback detector for borderless multi-column tables with aligned horizontal gaps.
fn detect_columnar_tables(page: &StructuredPage, existing: &[DetectedTable]) -> Vec<DetectedTable> {
    let mut candidates: Vec<&StyledLine> = page
        .lines
        .iter()
        .filter(|l| {
            !l.is_vertical
                && !existing.iter().any(|t| line_center_in_rect(l, t.rect))
                && split_line_into_cells(l).len() >= 2
        })
        .collect();
    candidates.sort_by(|a, b| a.rect.y0.total_cmp(&b.rect.y0));

    let mut runs: Vec<Vec<&StyledLine>> = Vec::new();
    for line in candidates {
        if let Some(run) = runs.last_mut()
            && let Some(prev) = run.last()
        {
            let vgap = line.rect.y0 - prev.rect.y1;
            let max_gap = prev.font_size_pt.max(line.font_size_pt) * 2.2;
            if vgap >= -4.0 && vgap <= max_gap {
                run.push(line);
                continue;
            }
        }
        runs.push(vec![line]);
    }

    let mut out = Vec::new();
    for run in runs {
        if run.len() < 3 {
            continue;
        }
        let cell_rows: Vec<Vec<(f32, f32, String)>> =
            run.iter().map(|l| split_line_into_cells(l)).collect();
        let col_counts: Vec<usize> = cell_rows.iter().map(Vec::len).collect();
        let target_cols = *col_counts.iter().max().unwrap_or(&0);
        if !(2..=12).contains(&target_cols) {
            continue;
        }
        // Guard against misclassifying 2-column prose paragraphs as a borderless table.
        if target_cols == 2 {
            let total_cells: usize = cell_rows.iter().map(Vec::len).sum();
            let total_chars: usize = cell_rows
                .iter()
                .flat_map(|r| r.iter())
                .map(|(_, _, t)| t.chars().count())
                .sum();
            if total_cells > 0 && total_chars / total_cells > 42 {
                continue;
            }
        }
        // Require at least 70% of rows to match >= 2 columns consistently.
        let matching = col_counts
            .iter()
            .filter(|&&c| c == target_cols || c + 1 == target_cols)
            .count();
        if matching * 10 < run.len() * 7 {
            continue;
        }

        let x0 = run.iter().map(|l| l.rect.x0).fold(f32::INFINITY, f32::min);
        let x1 = run
            .iter()
            .map(|l| l.rect.x1)
            .fold(f32::NEG_INFINITY, f32::max);
        let y0 = run.iter().map(|l| l.rect.y0).fold(f32::INFINITY, f32::min);
        let y1 = run
            .iter()
            .map(|l| l.rect.y1)
            .fold(f32::NEG_INFINITY, f32::max);
        let cols = infer_columns_from_lines(&run, x0, x1);
        if cols.len() < 3 {
            continue;
        }
        let mut row_ys = Vec::with_capacity(run.len() + 1);
        row_ys.push(y0 - 1.0);
        for pair in run.windows(2) {
            row_ys.push((pair[0].rect.y1 + pair[1].rect.y0) * 0.5);
        }
        row_ys.push(y1 + 1.0);

        let table = populate_grid_table(
            &run,
            &row_ys,
            &cols,
            page.page.to_number().get(),
            existing.len() + out.len() + 1,
        );
        if table.col_count() >= 2 && table.rows.len() >= 2 {
            out.push(DetectedTable {
                rect: PageRect::new(x0 - 2.0, y0 - 2.0, x1 + 2.0, y1 + 2.0),
                table,
            });
        }
    }
    out
}

/// Merge collinear touching/overlapping horizontal segments (e.g., per-cell borders) into full rules.
fn merge_collinear_horizontal(mut segs: Vec<PageRect>) -> Vec<PageRect> {
    segs.sort_by(|a, b| {
        let ay = (a.y0 + a.y1) * 0.5;
        let by = (b.y0 + b.y1) * 0.5;
        ay.total_cmp(&by).then_with(|| a.x0.total_cmp(&b.x0))
    });
    let mut bands: Vec<(f32, Vec<PageRect>)> = Vec::new();
    for r in segs {
        let ry = (r.y0 + r.y1) * 0.5;
        if let Some((by, list)) = bands.last_mut()
            && (ry - *by).abs() <= 2.5
        {
            list.push(r);
        } else {
            bands.push((ry, vec![r]));
        }
    }
    let mut merged: Vec<PageRect> = Vec::new();
    for (_, mut list) in bands {
        list.sort_by(|a, b| a.x0.total_cmp(&b.x0));
        for r in list {
            if let Some(last) = merged.last_mut()
                && ((last.y0 + last.y1) * 0.5 - (r.y0 + r.y1) * 0.5).abs() <= 2.5
                && r.x0 <= last.x1 + 3.5
            {
                *last = last.union(r);
            } else {
                merged.push(r);
            }
        }
    }
    merged
}

/// Merge collinear touching/overlapping vertical segments into continuous column borders.
fn merge_collinear_vertical(mut segs: Vec<PageRect>) -> Vec<PageRect> {
    segs.sort_by(|a, b| {
        let ax = (a.x0 + a.x1) * 0.5;
        let bx = (b.x0 + b.x1) * 0.5;
        ax.total_cmp(&bx).then_with(|| a.y0.total_cmp(&b.y0))
    });
    let mut cols: Vec<(f32, Vec<PageRect>)> = Vec::new();
    for r in segs {
        let rx = (r.x0 + r.x1) * 0.5;
        if let Some((cx, list)) = cols.last_mut()
            && (rx - *cx).abs() <= 2.5
        {
            list.push(r);
        } else {
            cols.push((rx, vec![r]));
        }
    }
    let mut merged: Vec<PageRect> = Vec::new();
    for (_, mut list) in cols {
        list.sort_by(|a, b| a.y0.total_cmp(&b.y0));
        for r in list {
            if let Some(last) = merged.last_mut()
                && ((last.x0 + last.x1) * 0.5 - (r.x0 + r.x1) * 0.5).abs() <= 2.5
                && r.y0 <= last.y1 + 3.5
            {
                *last = last.union(r);
            } else {
                merged.push(r);
            }
        }
    }
    merged
}

/// Subdivide sparse horizontal rule bands (e.g., booktabs top/mid/bottom rules) when
/// multiple distinct text rows live inside a single vertical band.
fn refine_row_bands(rule_ys: &[f32], lines: &[&StyledLine]) -> Vec<f32> {
    let mut out = Vec::new();
    for pair in rule_ys.windows(2) {
        let top = pair[0];
        let bot = pair[1];
        out.push(top);
        let mut band_lines: Vec<&StyledLine> = lines
            .iter()
            .copied()
            .filter(|l| {
                let cy = (l.rect.y0 + l.rect.y1) * 0.5;
                cy >= top - 1.5 && cy <= bot + 1.5
            })
            .collect();
        band_lines.sort_by(|a, b| a.rect.y0.total_cmp(&b.rect.y0));
        // Cluster lines sharing the same baseline into logical rows.
        let mut row_bounds: Vec<(f32, f32)> = Vec::new();
        for l in band_lines {
            let tol = l.font_size_pt * 0.55;
            if let Some(last) = row_bounds.last_mut()
                && (l.rect.y0 - last.0).abs() <= tol
            {
                last.1 = last.1.max(l.rect.y1);
            } else {
                row_bounds.push((l.rect.y0, l.rect.y1));
            }
        }
        if row_bounds.len() >= 2 {
            for rpair in row_bounds.windows(2) {
                let split_y = (rpair[0].1 + rpair[1].0) * 0.5;
                if split_y > top + 2.0 && split_y < bot - 2.0 {
                    out.push(split_y);
                }
            }
        }
    }
    if let Some(&last) = rule_ys.last() {
        out.push(last);
    }
    dedup_coords(&out, 3.0)
}

fn populate_grid_table(
    lines: &[&StyledLine],
    row_ys: &[f32],
    col_xs: &[f32],
    page_num: u32,
    table_seq: usize,
) -> IrTable {
    let nrows = row_ys.len().saturating_sub(1);
    let ncols = col_xs.len().saturating_sub(1);
    let mut grid: Vec<Vec<String>> = vec![vec![String::new(); ncols]; nrows];

    for line in lines {
        let cy = (line.rect.y0 + line.rect.y1) * 0.5;
        let Some(r_idx) = (0..nrows).find(|&r| cy >= row_ys[r] - 2.0 && cy <= row_ys[r + 1] + 2.0)
        else {
            continue;
        };
        for span in &line.spans {
            let trimmed = span.text.trim();
            if trimmed.is_empty() {
                continue;
            }
            // Assign each span directly to its `col_xs` column so padded right/left neighbors never fuse across a border.
            let mid_x = (span.rect.x0 + span.rect.x1) * 0.5;
            if let Some(c_idx) =
                (0..ncols).find(|&c| mid_x >= col_xs[c] - 3.0 && mid_x <= col_xs[c + 1] + 3.0)
            {
                let cell = &mut grid[r_idx][c_idx];
                if !cell.is_empty() {
                    cell.push(' ');
                }
                cell.push_str(trimmed);
            }
        }
    }

    // Drop completely empty rows.
    grid.retain(|row| row.iter().any(|c| !c.trim().is_empty()));
    if grid.is_empty() {
        return IrTable::default();
    }

    let header_raw = grid.remove(0);
    let headers: Vec<Vec<IrInline>> = header_raw
        .into_iter()
        .map(|s| vec![IrInline::plain(s)])
        .collect();
    let rows: Vec<Vec<Vec<IrInline>>> = grid
        .into_iter()
        .map(|row| row.into_iter().map(|s| vec![IrInline::plain(s)]).collect())
        .collect();

    IrTable {
        name: Some(format!("Page{page_num}_Table{table_seq}")),
        headers,
        rows,
        alignments: vec![ColumnAlign::Left; ncols],
    }
}

/// Split a single line into distinct horizontal cell segments wherever a large gap separates spans.
fn split_line_into_cells(line: &StyledLine) -> Vec<(f32, f32, String)> {
    let mut cells: Vec<(f32, f32, String)> = Vec::new();
    let gap_thresh = (line.font_size_pt * 1.45).max(12.0);
    for span in &line.spans {
        let trimmed = span.text.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Also split runs separated by 3+ consecutive spaces inside one styled span.
        if trimmed.contains("   ") {
            let total_chars = span.text.chars().count().max(1) as f32;
            let mut cursor_chars = 0usize;
            for part in span.text.split("   ") {
                let p_chars = part.chars().count();
                let pt = part.trim();
                if !pt.is_empty() {
                    let t0 = cursor_chars as f32 / total_chars;
                    let t1 = (cursor_chars + p_chars) as f32 / total_chars;
                    let sx0 = span.rect.x0 + span.rect.width() * t0;
                    let sx1 = span.rect.x0 + span.rect.width() * t1;
                    push_cell(&mut cells, sx0, sx1, pt, gap_thresh);
                }
                cursor_chars += p_chars + 3;
            }
        } else {
            push_cell(&mut cells, span.rect.x0, span.rect.x1, trimmed, gap_thresh);
        }
    }
    cells
}

fn push_cell(cells: &mut Vec<(f32, f32, String)>, x0: f32, x1: f32, text: &str, gap_thresh: f32) {
    if let Some(last) = cells.last_mut()
        && x0 - last.1 <= gap_thresh
    {
        last.1 = last.1.max(x1);
        last.2.push(' ');
        last.2.push_str(text);
        return;
    }
    cells.push((x0, x1, text.to_owned()));
}

fn infer_columns_from_lines(lines: &[&StyledLine], x0: f32, x1: f32) -> Vec<f32> {
    let mut starts = Vec::new();
    for line in lines {
        for (cx0, _, _) in split_line_into_cells(line) {
            starts.push(cx0);
        }
    }
    let clustered = dedup_coords(&starts, 18.0);
    if clustered.len() < 2 {
        return vec![x0, x1];
    }
    let mut boundaries = Vec::with_capacity(clustered.len() + 1);
    boundaries.push(x0.min(clustered[0]) - 2.0);
    for pair in clustered.windows(2) {
        boundaries.push((pair[0] + pair[1]) * 0.5);
    }
    boundaries.push(x1 + 2.0);
    boundaries
}

fn dedup_coords(raw: &[f32], tol: f32) -> Vec<f32> {
    let mut sorted = raw.to_vec();
    sorted.sort_by(f32::total_cmp);
    let mut out: Vec<f32> = Vec::new();
    for v in sorted {
        if let Some(last) = out.last_mut()
            && (v - *last).abs() <= tol
        {
            *last = (*last + v) * 0.5;
        } else {
            out.push(v);
        }
    }
    out
}

pub(crate) fn line_center_in_rect(line: &StyledLine, rect: PageRect) -> bool {
    let cx = (line.rect.x0 + line.rect.x1) * 0.5;
    let cy = (line.rect.y0 + line.rect.y1) * 0.5;
    cx >= rect.x0 && cx <= rect.x1 && cy >= rect.y0 && cy <= rect.y1
}
