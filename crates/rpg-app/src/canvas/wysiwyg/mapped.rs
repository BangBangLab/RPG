//! Rabbit-Markdown-inspired `MappedBlock` wrapping a multi-run `Arc<Galley>` and
//! exact `char -> byte` offset table for Acrobat-grade WYSIWYG editing & preview.
//!
//! Supports true per-run fonts without double-slanting italic faces, baseline-aligned
//! vertical positioning matching saved PDF emission, and rotation-safe layout/painting
//! across all 4 `Rotation` angles without corrupting `block.rect`.

use crate::theme::{
    CanvasPalette, annot_for_render_theme, bounds, wysiwyg_font, wysiwyg_needs_synthetic_italic,
};
use eframe::egui::epaint::TextShape;
use eframe::egui::text::{CCursor, CharIndex, LayoutJob};
use eframe::egui::{
    self, Align, Color32, Galley, Pos2, Rect, Stroke, TextFormat, Vec2, pos2, vec2,
};
use rpg_model::{EditableTextBlock, Rotation, RunStyle, TextAlign};
use rpg_render::RenderTheme;
use std::ops::Range;
use std::sync::Arc;

/// Optional active OS IME preedit splice positioned inline at the caret.
pub(crate) struct ImePreeditSplice<'a> {
    pub at_byte: usize,
    pub text: &'a str,
    pub style: &'a RunStyle,
}

/// Laid-out rich-text paragraph mapping `egui::Galley` glyph indices back to UTF-8
/// byte offsets in [`EditableTextBlock::text`].
#[derive(Clone)]
pub(crate) struct MappedBlock {
    pub galley: Arc<Galley>,
    /// `stops[char_idx]` holds the corresponding UTF-8 byte offset in `block.text`.
    stops: Vec<usize>,
    /// Screen-space anchor origin where `galley` is painted.
    pub origin: Pos2,
    /// Bounding screen rectangle of the text box.
    pub box_rect: Rect,
    /// Active zoom factor (screen pixels per PDF point).
    pub zoom: f32,
    /// Active viewport rotation (`Deg0`..`Deg270`).
    pub rotation: Rotation,
    /// Total byte length of `block.text`.
    text_len: usize,
    /// Caret-side byte index if an inline IME preedit was spliced.
    preedit_char_range: Option<Range<usize>>,
}

impl MappedBlock {
    /// Layout `block` with true per-run WYSIWYG fonts, colors, weights, italics,
    /// underlines, line-height, alignment, baseline offset, rotation, and optional IME preedit.
    pub(crate) fn layout(
        ui: &egui::Ui,
        block: &EditableTextBlock,
        sr: Rect,
        zoom: f32,
        rotation: Rotation,
        render_theme: RenderTheme,
        preedit: Option<ImePreeditSplice<'_>>,
    ) -> Self {
        let dom_px = (block.style.font_size_pt * zoom).clamp(7.0, 96.0);
        let lh_ratio = block.style.line_height_ratio.clamp(1.0, 2.4);
        // ALWAYS wrap against unrotated `block.rect.width() * zoom` so 90°/270° rotated
        // reading views never narrow the paragraph or corrupt `block.rect.y1` on typing!
        let logical_w = (block.rect.width() * zoom).max(dom_px * 2.0);
        let cp = CanvasPalette::for_render_theme(render_theme);

        let mut job = LayoutJob::default();
        job.wrap.max_width = logical_w;
        job.keep_trailing_whitespace = true;
        job.halign = match block.style.align {
            TextAlign::Left | TextAlign::Justify => Align::LEFT,
            TextAlign::Center => Align::Center,
            TextAlign::Right => Align::RIGHT,
        };

        let mut stops: Vec<usize> = Vec::with_capacity(block.text.len() + 4);
        let runs = block.effective_runs();
        let first_indent_px = (block.first_line_indent_pt * zoom).clamp(0.0, logical_w * 0.45);
        let preedit_char_range = append_runs_to_job(
            &mut job,
            &mut stops,
            runs.as_ref(),
            first_indent_px,
            zoom,
            lh_ratio,
            render_theme,
            cp.canvas_accent,
            preedit.as_ref(),
        );

        stops.push(block.text.len());
        if job.text.is_empty() {
            let default_st = RunStyle::from_block_style(block.style);
            job.append(
                "",
                first_indent_px,
                run_text_format(
                    &default_st,
                    zoom,
                    lh_ratio,
                    render_theme,
                    false,
                    cp.canvas_accent,
                ),
            );
        }

        let galley = ui.fonts_mut(|f| f.layout_job(job));
        // Compensate epaint's top half-leading and align row 0 baseline with `first_baseline_y`.
        let top_half_leading = ((lh_ratio - 1.0) * 0.5 * dom_px).max(0.0);
        let baseline_delta = block
            .first_baseline_y
            .filter(|y| y.is_finite())
            .map_or(0.0, |by| (by - block.rect.y0) * zoom - dom_px * 0.82)
            .clamp(-dom_px * 0.4, dom_px * 0.4);
        let local_dy = baseline_delta - top_half_leading;
        let local_dx = match block.style.align {
            TextAlign::Left | TextAlign::Justify => 0.0,
            TextAlign::Center => logical_w * 0.5,
            TextAlign::Right => logical_w,
        };
        let box_top_left = match rotation {
            Rotation::Deg0 => sr.left_top(),
            Rotation::Deg90 => sr.right_top(),
            Rotation::Deg180 => sr.right_bottom(),
            Rotation::Deg270 => sr.left_bottom(),
        };
        let origin = box_top_left + rotate_vec(vec2(local_dx, local_dy), rotation);

        Self {
            galley,
            stops,
            origin,
            box_rect: sr,
            zoom: zoom.max(0.05),
            rotation,
            text_len: block.text.len(),
            preedit_char_range,
        }
    }

    /// Map UTF-8 byte offset in `block.text` to galley [`CCursor`].
    #[must_use]
    pub(crate) fn cursor(&self, byte: usize, prefer_next_row: bool) -> CCursor {
        let clamped = byte.min(self.text_len);
        if let Some(ref pe) = self.preedit_char_range
            && self.stops.get(pe.start).copied() == Some(clamped)
        {
            return CCursor {
                index: CharIndex(pe.end),
                prefer_next_row: true,
            };
        }
        let idx = self.stops.partition_point(|&p| p < clamped);
        CCursor {
            index: CharIndex(idx.min(self.stops.len().saturating_sub(1))),
            prefer_next_row,
        }
    }

    /// Map a galley [`CCursor`] back to a valid UTF-8 byte offset in `block.text`.
    #[must_use]
    pub(crate) fn byte(&self, cursor: CCursor) -> usize {
        self.stops
            .get(cursor.index.0)
            .copied()
            .unwrap_or(self.text_len)
    }

    /// Hit-test a screen point into a valid UTF-8 byte offset in `block.text`.
    #[must_use]
    pub(crate) fn hit_test(&self, screen_pos: Pos2) -> usize {
        let local = unrotate_vec(screen_pos - self.origin, self.rotation);
        self.byte(self.galley.cursor_from_pos(local))
    }

    /// Screen-space vertical/rotated caret rectangle at UTF-8 `byte`.
    #[must_use]
    pub(crate) fn caret_rect(&self, byte: usize, prefer_next_row: bool) -> Rect {
        let local = self
            .galley
            .pos_from_cursor(self.cursor(byte, prefer_next_row));
        let h = local.height().max(12.0 * self.zoom);
        let local_caret = Rect::from_min_size(local.min, vec2(2.0, h));
        rotate_local_rect(self.origin, local_caret, self.rotation)
    }

    /// Move caret one visual line up (`down == false`) or down (`down == true`),
    /// returning `(new_byte, kept_preferred_x)`.
    #[must_use]
    pub(crate) fn move_vertical(
        &self,
        byte: usize,
        down: bool,
        preferred_x: Option<f32>,
    ) -> (usize, f32) {
        let cur = self.cursor(byte, true);
        let rc = self.galley.layout_from_cursor(cur);
        let target_x = preferred_x.unwrap_or_else(|| self.galley.pos_from_cursor(cur).left());
        if !down && rc.row == 0 {
            return (0, target_x);
        }
        if down && rc.row + 1 >= self.galley.rows.len() {
            return (self.text_len, target_x);
        }
        let target_row = if down { rc.row + 1 } else { rc.row - 1 };
        let Some(row) = self.galley.rows.get(target_row) else {
            return (byte, target_x);
        };
        let probe = vec2(target_x, row.rect().center().y);
        (self.byte(self.galley.cursor_from_pos(probe)), target_x)
    }

    /// Visual-line Home (`to_end == false`) or End (`to_end == true`) byte index.
    #[must_use]
    pub(crate) fn line_home_end(&self, byte: usize, to_end: bool, prefer_next_row: bool) -> usize {
        let cur = self.cursor(byte, prefer_next_row);
        let target = if to_end {
            self.galley.cursor_end_of_row(&cur)
        } else {
            self.galley.cursor_begin_of_row(&cur)
        };
        self.byte(target)
    }

    /// Screen-space selection highlight rectangles covering UTF-8 `range`.
    #[must_use]
    pub(crate) fn selection_rects(&self, range: Range<usize>) -> Vec<Rect> {
        if range.is_empty() {
            return Vec::new();
        }
        let c_lo = self.cursor(range.start, true);
        let c_hi = self.cursor(range.end, false);
        let lo_rc = self.galley.layout_from_cursor(c_lo);
        let hi_rc = self.galley.layout_from_cursor(c_hi);
        let lo_pos = self.galley.pos_from_cursor(c_lo);
        let hi_pos = self.galley.pos_from_cursor(c_hi);
        let mut out = Vec::new();
        for row_idx in lo_rc.row..=hi_rc.row {
            let Some(row) = self.galley.rows.get(row_idx) else {
                continue;
            };
            let rr = row.rect();
            let x0 = if row_idx == lo_rc.row {
                lo_pos.left()
            } else {
                rr.left()
            };
            let x1 = if row_idx == hi_rc.row {
                hi_pos.left()
            } else {
                rr.right().max(x0 + 4.0)
            };
            if x1 > x0 {
                let local_r = bounds(x0, rr.top(), x1 - x0, rr.height());
                out.push(rotate_local_rect(self.origin, local_r, self.rotation));
            }
        }
        out
    }

    /// Paint the laid-out rich-text galley onto `painter` respecting `self.rotation`.
    pub(crate) fn paint(&self, painter: &egui::Painter, fallback_color: Color32) {
        if self.rotation == Rotation::Deg0 {
            painter.galley(self.origin, Arc::clone(&self.galley), fallback_color);
        } else {
            let mut shape = TextShape::new(self.origin, Arc::clone(&self.galley), fallback_color);
            shape.angle = (self.rotation.degrees() as f32).to_radians();
            painter.add(shape);
        }
    }

    /// Required paragraph height in PDF points based on laid-out galley rows.
    #[must_use]
    pub(crate) fn required_height_pt(&self) -> f32 {
        (self.galley.size().y / self.zoom).max(12.0)
    }

    /// Screen rectangle expanded to cover the full laid-out galley height cleanly.
    #[must_use]
    pub(crate) fn expanded_screen_rect(&self) -> Rect {
        let need = self.galley.size().y + 4.0;
        match self.rotation {
            Rotation::Deg0 => Rect::from_min_size(
                self.box_rect.min,
                vec2(
                    self.box_rect.width().max(96.0),
                    self.box_rect.height().max(need).max(24.0),
                ),
            ),
            Rotation::Deg90 => {
                let w = self.box_rect.width().max(need).max(24.0);
                Rect::from_min_max(
                    pos2(self.box_rect.max.x - w, self.box_rect.min.y),
                    self.box_rect.max,
                )
            }
            Rotation::Deg180 => {
                let h = self.box_rect.height().max(need).max(24.0);
                Rect::from_min_max(
                    pos2(self.box_rect.min.x, self.box_rect.max.y - h),
                    self.box_rect.max,
                )
            }
            Rotation::Deg270 => Rect::from_min_size(
                self.box_rect.min,
                vec2(
                    self.box_rect.width().max(need).max(24.0),
                    self.box_rect.height().max(96.0),
                ),
            ),
        }
    }
}

fn rotate_vec(v: Vec2, rot: Rotation) -> Vec2 {
    match rot {
        Rotation::Deg0 => v,
        Rotation::Deg90 => vec2(-v.y, v.x),
        Rotation::Deg180 => vec2(-v.x, -v.y),
        Rotation::Deg270 => vec2(v.y, -v.x),
    }
}

fn unrotate_vec(v: Vec2, rot: Rotation) -> Vec2 {
    match rot {
        Rotation::Deg0 => v,
        Rotation::Deg90 => vec2(v.y, -v.x),
        Rotation::Deg180 => vec2(-v.x, -v.y),
        Rotation::Deg270 => vec2(-v.y, v.x),
    }
}

fn rotate_local_rect(origin: Pos2, r: Rect, rot: Rotation) -> Rect {
    if rot == Rotation::Deg0 {
        return r.translate(origin.to_vec2());
    }
    let pts = [
        origin + rotate_vec(r.left_top().to_vec2(), rot),
        origin + rotate_vec(r.right_top().to_vec2(), rot),
        origin + rotate_vec(r.right_bottom().to_vec2(), rot),
        origin + rotate_vec(r.left_bottom().to_vec2(), rot),
    ];
    let mut out = Rect::from_pos(pts[0]);
    for p in &pts[1..] {
        out.extend_with(*p);
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn append_runs_to_job(
    job: &mut LayoutJob,
    stops: &mut Vec<usize>,
    runs: &[rpg_model::RichTextRun],
    first_indent_px: f32,
    zoom: f32,
    lh_ratio: f32,
    render_theme: RenderTheme,
    preedit_accent: Color32,
    preedit: Option<&ImePreeditSplice<'_>>,
) -> Option<Range<usize>> {
    let mut cursor_byte = 0usize;
    let mut preedit_emitted = false;
    let mut preedit_char_range = None;
    let mut is_very_first = true;

    let push_slice = |job: &mut LayoutJob,
                      stops: &mut Vec<usize>,
                      slice: &str,
                      base_byte: usize,
                      st: &RunStyle,
                      indent: f32| {
        if slice.is_empty() {
            return;
        }
        job.append(
            slice,
            indent,
            run_text_format(st, zoom, lh_ratio, render_theme, false, preedit_accent),
        );
        for (off, _) in slice.char_indices() {
            stops.push(base_byte + off);
        }
    };

    let emit_preedit =
        |job: &mut LayoutJob, stops: &mut Vec<usize>, pe: &ImePreeditSplice<'_>, indent: f32| {
            let start_char = stops.len();
            job.append(
                pe.text,
                indent,
                run_text_format(pe.style, zoom, lh_ratio, render_theme, true, preedit_accent),
            );
            for _ in pe.text.chars() {
                stops.push(pe.at_byte);
            }
            start_char..stops.len()
        };

    for run in runs {
        let run_start = cursor_byte;
        let run_end = run_start + run.text.len();
        let indent = if is_very_first { first_indent_px } else { 0.0 };
        is_very_first = false;

        if let Some(pe) = preedit
            && !preedit_emitted
            && !pe.text.is_empty()
            && pe.at_byte >= run_start
            && pe.at_byte <= run_end
        {
            let cut = pe.at_byte - run_start;
            if cut > 0 {
                push_slice(job, stops, &run.text[..cut], run_start, &run.style, indent);
                preedit_char_range = Some(emit_preedit(job, stops, pe, 0.0));
            } else {
                preedit_char_range = Some(emit_preedit(job, stops, pe, indent));
            }
            if cut < run.text.len() {
                push_slice(
                    job,
                    stops,
                    &run.text[cut..],
                    run_start + cut,
                    &run.style,
                    0.0,
                );
            }
            preedit_emitted = true;
        } else {
            push_slice(job, stops, &run.text, run_start, &run.style, indent);
        }
        cursor_byte = run_end;
    }

    if let Some(pe) = preedit
        && !preedit_emitted
        && !pe.text.is_empty()
    {
        let indent = if is_very_first { first_indent_px } else { 0.0 };
        preedit_char_range = Some(emit_preedit(job, stops, pe, indent));
    }
    preedit_char_range
}

fn run_text_format(
    st: &RunStyle,
    zoom: f32,
    lh_ratio: f32,
    render_theme: RenderTheme,
    is_preedit: bool,
    preedit_accent: Color32,
) -> TextFormat {
    let px = (st.font_size_pt * zoom).clamp(7.0, 96.0);
    let color = annot_for_render_theme(st.color, render_theme);
    let underline = if is_preedit {
        Stroke::new(1.6, preedit_accent)
    } else if st.underline {
        Stroke::new((px * 0.065).clamp(0.8, 2.5), color)
    } else {
        Stroke::NONE
    };
    TextFormat {
        font_id: wysiwyg_font(st.family, st.is_bold(), st.italic, px),
        color,
        italics: st.italic && wysiwyg_needs_synthetic_italic(st.family, st.is_bold()),
        underline,
        line_height: Some(px * lh_ratio),
        ..Default::default()
    }
}

/// Paint an inactive modified or newly added rich-text block using [`MappedBlock`].
pub(crate) fn paint_rich_block_preview(
    ui: &egui::Ui,
    painter: &egui::Painter,
    block: &EditableTextBlock,
    sr: Rect,
    zoom: f32,
    rotation: Rotation,
    render_theme: RenderTheme,
) {
    let mapped = MappedBlock::layout(ui, block, sr, zoom, rotation, render_theme, None);
    let fallback = annot_for_render_theme(block.style.color, render_theme);
    mapped.paint(painter, fallback);
}
