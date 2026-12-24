//! Line wrapping, styled face-run splitting, and bordered table pagination helpers.

use crate::error::ConvertError;
use crate::ir::{ColumnAlign, IrInline, IrTable, inlines_plain_text};
use crate::pdf_out::fonts::{FaceId, PdfFontBank, is_cjk_or_fullwidth};
use crate::pdf_out::layout::{BG_THEAD, BORDER_LIGHT, INK_BODY, INK_LINK, PageOp, Paginator};
use crate::writers::is_safe_external_uri;
use rpg_model::JobToken;

#[derive(Clone, Copy)]
struct TableRowSpec<'a> {
    col_widths: &'a [f32],
    alignments: &'a [ColumnAlign],
    x: f32,
    size_pt: f32,
    lead: f32,
    pad_x: f32,
    pad_y: f32,
}

#[derive(Clone)]
pub(crate) struct LineSeg {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub strike: bool,
    pub link: Option<String>,
    pub rgb: [u8; 3],
    pub width: f32,
}

impl Paginator<'_> {
    pub(crate) fn place_table(
        &mut self,
        table: &IrTable,
        x: f32,
        width: f32,
        token: &JobToken,
    ) -> Result<(), ConvertError> {
        let cols = table.col_count();
        if cols == 0 {
            return Ok(());
        }
        let size_pt = (self.spec.body_pt * 0.88).clamp(7.5, 10.5);
        let lead = size_pt * 1.35;
        let pad_x = (width / cols as f32 * 0.12).clamp(1.5, 5.0);
        let pad_y = 4.5;
        let col_widths = compute_col_widths(table, cols, width);
        let page_content_h = (self.spec.page_h - self.spec.margin_pt * 2.0).max(lead * 2.0);

        let header_row = (!table.headers.is_empty()).then_some(&table.headers);
        let row_spec = TableRowSpec {
            col_widths: &col_widths,
            alignments: &table.alignments,
            x,
            size_pt,
            lead,
            pad_x,
            pad_y,
        };

        let header_wrapped = header_row.map(|hdr| self.wrap_row_cells(hdr, &row_spec, true));
        let header_h = header_wrapped
            .as_ref()
            .map_or(0.0, |w| row_height_from_wrapped(w, &row_spec));

        if let Some(hdr_w) = &header_wrapped {
            let first_h = table
                .rows
                .first()
                .map(|r| {
                    row_height_from_wrapped(&self.wrap_row_cells(r, &row_spec, false), &row_spec)
                })
                .unwrap_or(0.0)
                .min(page_content_h - header_h);
            // Keep initial header together with at least its first row.
            if self.cursor_y + header_h + first_h > self.bottom_y()
                && self.cursor_y > self.spec.margin_pt + 2.0
            {
                self.new_page();
            }
            self.emit_wrapped_row_slice(hdr_w, 0, max_cell_lines(hdr_w), &row_spec, true);
        }

        for row in &table.rows {
            token.check()?;
            let wrapped = self.wrap_row_cells(row, &row_spec, false);
            let total_lines = max_cell_lines(&wrapped);
            let row_h = total_lines as f32 * row_spec.lead + row_spec.pad_y * 2.0;

            if row_h <= page_content_h {
                if self.cursor_y + row_h > self.bottom_y()
                    && self.cursor_y > self.spec.margin_pt + 2.0
                {
                    self.new_page();
                    if let Some(hdr_w) = &header_wrapped
                        && header_h + row_h <= page_content_h
                    {
                        self.emit_wrapped_row_slice(
                            hdr_w,
                            0,
                            max_cell_lines(hdr_w),
                            &row_spec,
                            true,
                        );
                    }
                }
                self.emit_wrapped_row_slice(&wrapped, 0, total_lines, &row_spec, false);
            } else {
                // Split super-tall rows across pages by line slices so no text clips off-page.
                let mut start_line = 0usize;
                while start_line < total_lines {
                    let avail = self.bottom_y() - self.cursor_y - row_spec.pad_y * 2.0;
                    let raw = (avail / row_spec.lead).floor().max(0.0) as usize;
                    if raw == 0 && self.cursor_y > self.spec.margin_pt + 2.0 {
                        self.new_page();
                        continue;
                    }
                    let take = raw.max(1);
                    let end_line = (start_line + take).min(total_lines);
                    self.emit_wrapped_row_slice(&wrapped, start_line, end_line, &row_spec, false);
                    start_line = end_line;
                    if start_line < total_lines {
                        self.new_page();
                    }
                }
            }
        }
        self.cursor_y += 8.0;
        Ok(())
    }

    fn wrap_row_cells(
        &self,
        cells: &[Vec<IrInline>],
        spec: &TableRowSpec<'_>,
        is_header: bool,
    ) -> Vec<Vec<Vec<LineSeg>>> {
        let mut wrapped_cells = Vec::with_capacity(spec.col_widths.len());
        for (c, &cw) in spec.col_widths.iter().enumerate() {
            let mut runs = cells.get(c).cloned().unwrap_or_default();
            if is_header {
                for r in &mut runs {
                    r.bold = true;
                }
            }
            let inner_w = (cw - spec.pad_x * 2.0).max(4.0);
            wrapped_cells.push(wrap_inlines(self.fonts, &runs, inner_w, spec.size_pt));
        }
        wrapped_cells
    }

    fn emit_wrapped_row_slice(
        &mut self,
        wrapped_cells: &[Vec<Vec<LineSeg>>],
        start_line: usize,
        end_line: usize,
        spec: &TableRowSpec<'_>,
        is_header: bool,
    ) {
        let slice_lines = end_line.saturating_sub(start_line).max(1);
        let row_h = slice_lines as f32 * spec.lead + spec.pad_y * 2.0;
        let row_y = self.cursor_y;

        let mut cx = spec.x;
        for (c, &cw) in spec.col_widths.iter().enumerate() {
            if is_header {
                self.current_ops().push(PageOp::FillRect {
                    x: cx,
                    y: row_y,
                    w: cw,
                    h: row_h,
                    rgb: BG_THEAD,
                });
            }
            self.current_ops().push(PageOp::StrokeRect {
                x: cx,
                y: row_y,
                w: cw,
                h: row_h,
                rgb: BORDER_LIGHT,
                line_w: 0.45,
            });
            let align = spec.alignments.get(c).copied().unwrap_or_default();
            let inner_w = (cw - spec.pad_x * 2.0).max(4.0);
            let mut ly = row_y + spec.pad_y;
            let cell_lines = &wrapped_cells[c];
            let slice_end = end_line.min(cell_lines.len());
            for line in cell_lines.get(start_line..slice_end).unwrap_or(&[]) {
                let line_w: f32 = line.iter().map(|s| s.width).sum();
                let lx = match align {
                    ColumnAlign::Left => cx + spec.pad_x,
                    ColumnAlign::Center => cx + spec.pad_x + (inner_w - line_w).max(0.0) * 0.5,
                    ColumnAlign::Right => cx + spec.pad_x + (inner_w - line_w).max(0.0),
                };
                self.emit_styled_line(line, lx, ly + spec.size_pt * 0.84, spec.size_pt);
                ly += spec.lead;
            }
            cx += cw;
        }
        self.cursor_y = row_y + row_h;
    }

    pub(crate) fn draw_wrapped_inlines(
        &mut self,
        inlines: &[IrInline],
        x: f32,
        width: f32,
        size_pt: f32,
        lead: f32,
        align: ColumnAlign,
    ) {
        let lines = wrap_inlines(self.fonts, inlines, width, size_pt);
        for line in lines {
            self.ensure_space(lead);
            let line_w: f32 = line.iter().map(|s| s.width).sum();
            let lx = match align {
                ColumnAlign::Left => x,
                ColumnAlign::Center => x + (width - line_w).max(0.0) * 0.5,
                ColumnAlign::Right => x + (width - line_w).max(0.0),
            };
            self.emit_styled_line(&line, lx, self.cursor_y + size_pt * 0.85, size_pt);
            self.cursor_y += lead;
        }
    }

    pub(crate) fn emit_styled_line(
        &mut self,
        segs: &[LineSeg],
        start_x: f32,
        baseline_y: f32,
        size_pt: f32,
    ) {
        let mut x = start_x;
        for seg in segs {
            if seg.text.is_empty() {
                continue;
            }
            let seg_x0 = x;
            let mut cur_face: Option<FaceId> = None;
            let mut cur_str = String::new();
            let mut cur_x = x;
            let mut cur_w = 0.0f32;
            for ch in seg.text.chars() {
                let (face, adv) = self.fonts.resolve_char(ch, seg.bold, seg.code, size_pt);
                if cur_face == Some(face) {
                    cur_str.push(ch);
                    cur_w += adv;
                } else {
                    if let Some(f) = cur_face
                        && !cur_str.is_empty()
                    {
                        self.current_ops().push(PageOp::TextRun {
                            x: cur_x,
                            y: baseline_y,
                            text: std::mem::take(&mut cur_str),
                            face: f,
                            size_pt,
                            italic: seg.italic,
                            rgb: seg.rgb,
                        });
                    }
                    cur_face = Some(face);
                    cur_x = x;
                    cur_w = adv;
                    cur_str.push(ch);
                }
                x += adv;
            }
            if let Some(f) = cur_face
                && !cur_str.is_empty()
            {
                self.current_ops().push(PageOp::TextRun {
                    x: cur_x,
                    y: baseline_y,
                    text: cur_str,
                    face: f,
                    size_pt,
                    italic: seg.italic,
                    rgb: seg.rgb,
                });
            }
            let total_w = (x - seg_x0).max(cur_w);
            if seg.strike && total_w > 0.5 {
                let sy = baseline_y - size_pt * 0.30;
                self.current_ops().push(PageOp::Line {
                    x0: seg_x0,
                    y0: sy,
                    x1: seg_x0 + total_w,
                    y1: sy,
                    rgb: seg.rgb,
                    line_w: 0.6,
                });
            }
            if let Some(url) = &seg.link
                && is_safe_external_uri(url)
                && total_w > 0.5
            {
                let uy = baseline_y + size_pt * 0.14;
                self.current_ops().push(PageOp::Line {
                    x0: seg_x0,
                    y0: uy,
                    x1: seg_x0 + total_w,
                    y1: uy,
                    rgb: INK_LINK,
                    line_w: 0.55,
                });
                self.current_ops().push(PageOp::LinkRect {
                    x: seg_x0,
                    y: baseline_y - size_pt * 0.85,
                    w: total_w,
                    h: size_pt * 1.15,
                    url: url.trim().to_owned(),
                });
            }
        }
    }

    pub(crate) fn wrap_mono_line(&self, line: &str, max_w: f32, size_pt: f32) -> Vec<String> {
        if line.is_empty() {
            return vec![String::new()];
        }
        let mut out = Vec::new();
        let mut cur = String::new();
        let mut w = 0.0f32;
        for ch in line.chars() {
            let cw = self.fonts.resolve_char(ch, false, true, size_pt).1;
            if !cur.is_empty() && w + cw > max_w {
                out.push(std::mem::take(&mut cur));
                w = 0.0;
            }
            cur.push(ch);
            w += cw;
        }
        out.push(cur);
        out
    }
}

fn max_cell_lines(wrapped: &[Vec<Vec<LineSeg>>]) -> usize {
    wrapped.iter().map(Vec::len).max().unwrap_or(1).max(1)
}

fn row_height_from_wrapped(wrapped: &[Vec<Vec<LineSeg>>], spec: &TableRowSpec<'_>) -> f32 {
    max_cell_lines(wrapped) as f32 * spec.lead + spec.pad_y * 2.0
}

pub(crate) fn wrap_inlines(
    fonts: &PdfFontBank,
    inlines: &[IrInline],
    max_w: f32,
    size_pt: f32,
) -> Vec<Vec<LineSeg>> {
    let mut lines: Vec<Vec<LineSeg>> = vec![Vec::new()];
    let mut line_w = 0.0f32;

    for run in inlines {
        let rgb = if run.link.as_deref().is_some_and(is_safe_external_uri) {
            INK_LINK
        } else {
            run.color_rgb.unwrap_or(INK_BODY)
        };
        for tok in tokenize_for_wrap(&run.text) {
            if tok == "\n" {
                lines.push(Vec::new());
                line_w = 0.0;
                continue;
            }
            let tok_w = fonts.measure_str(&tok, run.bold, run.code, size_pt);
            let is_space = tok.chars().all(char::is_whitespace);
            if line_w > 0.0 && line_w + tok_w > max_w {
                lines.push(Vec::new());
                line_w = 0.0;
                if is_space {
                    continue;
                }
            }
            if line_w == 0.0 && is_space {
                continue;
            }
            if tok_w > max_w {
                for ch in tok.chars() {
                    let cw = fonts.resolve_char(ch, run.bold, run.code, size_pt).1;
                    if line_w > 0.0 && line_w + cw > max_w {
                        lines.push(Vec::new());
                        line_w = 0.0;
                    }
                    if let Some(cur) = lines.last_mut() {
                        push_seg(cur, &ch.to_string(), cw, run, rgb);
                    }
                    line_w += cw;
                }
            } else {
                if let Some(cur) = lines.last_mut() {
                    push_seg(cur, &tok, tok_w, run, rgb);
                }
                line_w += tok_w;
            }
        }
    }
    lines
}

fn push_seg(cur: &mut Vec<LineSeg>, text: &str, width: f32, run: &IrInline, rgb: [u8; 3]) {
    if let Some(last) = cur.last_mut()
        && last.bold == run.bold
        && last.italic == run.italic
        && last.code == run.code
        && last.strike == run.strike
        && last.link == run.link
        && last.rgb == rgb
    {
        last.text.push_str(text);
        last.width += width;
        return;
    }
    cur.push(LineSeg {
        text: text.to_owned(),
        bold: run.bold,
        italic: run.italic,
        code: run.code,
        strike: run.strike,
        link: run.link.clone(),
        rgb,
        width,
    });
}

fn tokenize_for_wrap(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut buf = String::new();
    for ch in text.chars() {
        if ch == '\n' {
            if !buf.is_empty() {
                out.push(std::mem::take(&mut buf));
            }
            out.push("\n".into());
        } else if ch.is_whitespace() {
            if !buf.is_empty() {
                out.push(std::mem::take(&mut buf));
            }
            out.push(" ".into());
        } else if is_cjk_or_fullwidth(ch) {
            if !buf.is_empty() {
                out.push(std::mem::take(&mut buf));
            }
            out.push(ch.to_string());
        } else {
            buf.push(ch);
        }
    }
    if !buf.is_empty() {
        out.push(buf);
    }
    out
}

fn compute_col_widths(table: &IrTable, cols: usize, total_w: f32) -> Vec<f32> {
    let mut weights = vec![4.0f32; cols];
    let inspect_row = |cells: &[Vec<IrInline>], weights: &mut [f32]| {
        for (c, cell) in cells.iter().enumerate().take(cols) {
            let len = inlines_plain_text(cell).chars().count().clamp(2, 48) as f32;
            weights[c] = weights[c].max(len.sqrt() * 3.0);
        }
    };
    if !table.headers.is_empty() {
        inspect_row(&table.headers, &mut weights);
    }
    for row in table.rows.iter().take(40) {
        inspect_row(row, &mut weights);
    }
    let sum: f32 = weights.iter().sum::<f32>().max(1.0);
    weights.into_iter().map(|w| total_w * (w / sum)).collect()
}
