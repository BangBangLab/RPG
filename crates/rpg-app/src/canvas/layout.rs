//! O(log N) virtualized multi-page document canvas geometry supporting
//! 100,000+ pages, Single / Continuous / Facing / Cover-Facing layouts,
//! unified non-destructive `view_rotation`, viewport anchor preservation, and pointer-anchored zoom.

use eframe::egui::{Pos2, Rect, Vec2};
use rpg_model::{PageIndex, PageMetrics, PagePoint, PageRect, Rotation};

pub(crate) use super::coords::{
    page_pt_to_screen_rot, page_rect_to_screen_rot, rotated_page_size, screen_to_page_rot,
};

const PAGE_GAP_Y: f32 = 16.0;
const PAGE_GAP_X: f32 = 16.0;
const OUTER_PAD: f32 = 24.0;

/// Automatic zoom fit mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum FitMode {
    /// Manual user-controlled zoom factor.
    Manual,
    /// Fit page width to viewport width.
    #[default]
    FitWidth,
    /// Fit entire page inside viewport.
    FitPage,
}

/// Page arrangement in the virtual canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ViewMode {
    /// One page per row, vertical continuous scrolling.
    #[default]
    ContinuousSingle,
    /// Single page view (non-continuous; shows current page centered).
    SinglePage,
    /// Two pages side-by-side per row (continuous spread: 1-2, 3-4, ...).
    ContinuousFacing,
    /// Book cover spread (page 1 alone on row 0, then 2-3, 4-5, ...).
    ContinuousFacingCover,
}

impl ViewMode {
    /// Cycle to the next viewing arrangement cleanly.
    #[must_use]
    pub(crate) const fn next(self) -> Self {
        match self {
            Self::ContinuousSingle => Self::ContinuousFacing,
            Self::ContinuousFacing => Self::ContinuousFacingCover,
            Self::ContinuousFacingCover => Self::SinglePage,
            Self::SinglePage => Self::ContinuousSingle,
        }
    }

    /// Returns `true` for two-up facing spreads.
    #[must_use]
    pub(crate) const fn is_facing(self) -> bool {
        matches!(self, Self::ContinuousFacing | Self::ContinuousFacingCover)
    }
}

/// Layout rectangle for one page in document-scroll logical space.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PlacedPage {
    pub page: PageIndex,
    pub rect: Rect,
}

/// Relative scroll anchor preserving reading position across panel/mode/window resizes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ViewportAnchor {
    pub page: PageIndex,
    pub rel_x: f32,
    pub rel_y: f32,
}

/// Precomputed row-indexed virtual page layout for O(log N) visibility queries.
#[derive(Debug, Clone)]
pub(crate) struct VirtualLayout {
    pub zoom: f32,
    pub fit: FitMode,
    pub view_mode: ViewMode,
    pub view_rotation: Rotation,
    row_top: Vec<f32>,
    row_bottom: Vec<f32>,
    row_ranges: Vec<(usize, usize)>,
    page_rects: Vec<Rect>,
    pub content_width: f32,
    pub content_height: f32,
    last_viewport: Vec2,
    dirty: bool,
}

impl VirtualLayout {
    /// Create a layout ready to be computed on first viewport measurement.
    #[must_use]
    pub fn new() -> Self {
        Self {
            zoom: 1.0,
            fit: FitMode::FitWidth,
            view_mode: ViewMode::ContinuousSingle,
            view_rotation: Rotation::Deg0,
            row_top: Vec::new(),
            row_bottom: Vec::new(),
            row_ranges: Vec::new(),
            page_rects: Vec::new(),
            content_width: 0.0,
            content_height: 0.0,
            last_viewport: Vec2::ZERO,
            dirty: true,
        }
    }

    /// Mark layout geometry stale (e.g., after zoom, rotation, or view-mode change).
    pub fn invalidate(&mut self) {
        self.dirty = true;
    }

    /// Returns `true` when `ensure_layout` will recompute geometry for `viewport`.
    #[must_use]
    pub fn needs_recompute(&self, viewport: Vec2) -> bool {
        self.dirty || (viewport - self.last_viewport).length_sq() > 1.0
    }

    /// Last viewport size used to compute `page_rects` (used to capture anchor BEFORE resize).
    #[must_use]
    pub const fn last_viewport(&self) -> Vec2 {
        self.last_viewport
    }

    /// Valid vertical scroll range `(min_y, max_y)` for the active [`ViewMode`].
    /// In `SinglePage` mode, restricts scrolling strictly to `current_page` (centering if smaller).
    #[must_use]
    pub fn vertical_scroll_bounds(&self, current_page: PageIndex, viewport_h: f32) -> (f32, f32) {
        if self.view_mode == ViewMode::SinglePage
            && let Some(r) = self.page_rect(current_page)
        {
            let padded_h = r.height() + OUTER_PAD * 2.0;
            if padded_h <= viewport_h {
                let centered = (r.center().y - viewport_h * 0.5).max(0.0);
                return (centered, centered);
            }
            let min_y = (r.min.y - OUTER_PAD).max(0.0);
            let max_y = (r.max.y + OUTER_PAD - viewport_h).max(min_y);
            return (min_y, max_y);
        }
        (0.0, (self.content_height - viewport_h).max(0.0))
    }

    /// Capture the current normalized reading anchor before layout recomputation.
    #[must_use]
    pub fn capture_anchor(
        &self,
        scroll: Vec2,
        viewport: Vec2,
        current_page: PageIndex,
    ) -> Option<ViewportAnchor> {
        if self.page_rects.is_empty() {
            return None;
        }
        let page = if self.view_mode == ViewMode::SinglePage {
            current_page
        } else {
            self.center_page(scroll.y, viewport.y)
        };
        let r = self.page_rect(page)?;
        let center_doc_x = scroll.x + viewport.x * 0.5;
        let focus_doc_y = scroll.y + viewport.y * 0.35;
        Some(ViewportAnchor {
            page,
            rel_x: ((center_doc_x - r.min.x) / r.width().max(1.0)).clamp(0.0, 1.0),
            rel_y: ((focus_doc_y - r.min.y) / r.height().max(1.0)).clamp(0.0, 1.0),
        })
    }

    /// Restore `scroll` from `anchor` after layout recomputation so the reading line never jumps.
    #[must_use]
    pub fn restore_anchor(&self, anchor: ViewportAnchor, viewport: Vec2) -> Vec2 {
        let Some(r) = self.page_rect(anchor.page) else {
            return Vec2::ZERO;
        };
        let target_x = r.min.x + anchor.rel_x * r.width() - viewport.x * 0.5;
        let target_y = r.min.y + anchor.rel_y * r.height() - viewport.y * 0.35;
        let max_x = (self.content_width - viewport.x).max(0.0);
        let (min_y, max_y) = self.vertical_scroll_bounds(anchor.page, viewport.y);
        Vec2::new(target_x.clamp(0.0, max_x), target_y.clamp(min_y, max_y))
    }

    /// Compute row page ranges `(start, end)` for `total_pages` under the active [`ViewMode`].
    fn build_row_ranges(mode: ViewMode, total: usize) -> Vec<(usize, usize)> {
        if total == 0 {
            return Vec::new();
        }
        match mode {
            ViewMode::ContinuousSingle | ViewMode::SinglePage => {
                (0..total).map(|i| (i, i + 1)).collect()
            }
            ViewMode::ContinuousFacing => (0..total)
                .step_by(2)
                .map(|s| (s, (s + 2).min(total)))
                .collect(),
            ViewMode::ContinuousFacingCover => {
                let mut rows = vec![(0, 1)];
                let mut s = 1;
                while s < total {
                    let e = (s + 2).min(total);
                    rows.push((s, e));
                    s = e;
                }
                rows
            }
        }
    }

    /// Recompute row coordinates if viewport size, zoom, rotation, or mode changed.
    pub fn ensure_layout(&mut self, metrics: &[PageMetrics], viewport: Vec2) {
        if metrics.is_empty() || !self.needs_recompute(viewport) {
            return;
        }
        self.last_viewport = viewport;
        self.dirty = false;

        let (ref_w, ref_h) = rotated_page_size(metrics[0], self.view_rotation);
        let avail_w = (viewport.x - OUTER_PAD * 2.0).max(160.0);
        let avail_h = (viewport.y - OUTER_PAD * 2.0).max(160.0);
        match self.fit {
            FitMode::Manual => {}
            FitMode::FitWidth => {
                let target_w = if self.view_mode.is_facing() {
                    ref_w * 2.0 + PAGE_GAP_X
                } else {
                    ref_w
                };
                self.zoom = (avail_w / target_w.max(1.0)).clamp(0.2, 8.0);
            }
            FitMode::FitPage => {
                let target_w = if self.view_mode.is_facing() {
                    ref_w * 2.0 + PAGE_GAP_X
                } else {
                    ref_w
                };
                let zx = avail_w / target_w.max(1.0);
                let zy = avail_h / ref_h.max(1.0);
                self.zoom = zx.min(zy).clamp(0.2, 8.0);
            }
        }

        self.row_ranges = Self::build_row_ranges(self.view_mode, metrics.len());
        self.row_top.clear();
        self.row_bottom.clear();
        self.row_top.reserve(self.row_ranges.len());
        self.row_bottom.reserve(self.row_ranges.len());
        self.page_rects.clear();
        self.page_rects.resize(metrics.len(), Rect::NOTHING);

        let mut max_row_w = avail_w;
        for &(start, end) in &self.row_ranges {
            let mut row_w = 0.0f32;
            for (k, pm) in metrics[start..end].iter().enumerate() {
                if k > 0 {
                    row_w += PAGE_GAP_X;
                }
                let (pw, _) = rotated_page_size(*pm, self.view_rotation);
                row_w += pw * self.zoom;
            }
            max_row_w = max_row_w.max(row_w);
        }
        self.content_width = max_row_w + OUTER_PAD * 2.0;

        let mut cursor_y = OUTER_PAD;
        for &(start, end) in &self.row_ranges {
            let mut row_w = 0.0f32;
            let mut row_h = 0.0f32;
            for (k, pm) in metrics[start..end].iter().enumerate() {
                if k > 0 {
                    row_w += PAGE_GAP_X;
                }
                let (pw, ph) = rotated_page_size(*pm, self.view_rotation);
                row_w += pw * self.zoom;
                row_h = row_h.max(ph * self.zoom);
            }
            let mut cursor_x = (self.content_width - row_w) * 0.5;
            for (i, pm) in metrics[start..end].iter().enumerate() {
                let (pw, ph) = rotated_page_size(*pm, self.view_rotation);
                let w = pw * self.zoom;
                let h = ph * self.zoom;
                let y = cursor_y + (row_h - h) * 0.5;
                self.page_rects[start + i] =
                    Rect::from_min_size(Pos2::new(cursor_x, y), Vec2::new(w, h));
                cursor_x += w + PAGE_GAP_X;
            }
            self.row_top.push(cursor_y);
            cursor_y += row_h;
            self.row_bottom.push(cursor_y);
            cursor_y += PAGE_GAP_Y;
        }
        self.content_height = cursor_y + OUTER_PAD;
    }

    /// Return all pages intersecting vertical scroll band `[scroll_y, scroll_y + viewport_h]` in O(log N).
    #[must_use]
    pub fn visible_pages(
        &self,
        scroll_y: f32,
        viewport_h: f32,
        single_active: PageIndex,
    ) -> Vec<PlacedPage> {
        if self.row_bottom.is_empty() {
            return Vec::new();
        }
        if self.view_mode == ViewMode::SinglePage {
            return self
                .page_rect(single_active)
                .map(|rect| {
                    vec![PlacedPage {
                        page: single_active,
                        rect,
                    }]
                })
                .unwrap_or_default();
        }
        let first_row = self.row_bottom.partition_point(|&b| b < scroll_y);
        let bottom_edge = scroll_y + viewport_h;
        let last_row = self.row_top.partition_point(|&t| t <= bottom_edge);
        let mut out = Vec::new();
        for &(start, end) in &self.row_ranges[first_row..last_row.min(self.row_ranges.len())] {
            for (i, &rect) in self.page_rects.iter().enumerate().take(end).skip(start) {
                out.push(PlacedPage {
                    page: PageIndex(i as u32),
                    rect,
                });
            }
        }
        out
    }

    /// Determine which page sits closest to the vertical focus line of the viewport.
    #[must_use]
    pub fn center_page(&self, scroll_y: f32, viewport_h: f32) -> PageIndex {
        if self.row_ranges.is_empty() {
            return PageIndex(0);
        }
        let mid_y = scroll_y + viewport_h * 0.35;
        let row = self
            .row_bottom
            .partition_point(|&b| b < mid_y)
            .min(self.row_ranges.len().saturating_sub(1));
        PageIndex(self.row_ranges[row].0 as u32)
    }

    /// Advance or retreat by one logical row/spread (fixes Facing-mode `NextPage` getting stuck).
    #[must_use]
    pub fn step_page(&self, current: PageIndex, delta: isize, total_pages: usize) -> PageIndex {
        if total_pages == 0 {
            return PageIndex(0);
        }
        if self.row_ranges.is_empty() || !self.view_mode.is_facing() {
            let next = (current.as_usize() as isize + delta).clamp(0, total_pages as isize - 1);
            return PageIndex(next as u32);
        }
        let cur_idx = current.as_usize();
        let cur_row = self
            .row_ranges
            .iter()
            .position(|&(s, e)| cur_idx >= s && cur_idx < e)
            .unwrap_or(0);
        let next_row = (cur_row as isize + delta).clamp(0, self.row_ranges.len() as isize - 1);
        PageIndex(self.row_ranges[next_row as usize].0 as u32)
    }

    /// Layout rectangle of a specific page in document-scroll logical space.
    #[must_use]
    pub fn page_rect(&self, page: PageIndex) -> Option<Rect> {
        self.page_rects.get(page.as_usize()).copied()
    }

    /// Scroll Y offset bringing `page` (plus optional page-point `top_y`) near the top of the viewport,
    /// respecting both `ViewMode::SinglePage` bounds and active `view_rotation`.
    #[must_use]
    pub fn scroll_y_for_page(
        &self,
        page: PageIndex,
        top_y: Option<f32>,
        pm: Option<PageMetrics>,
        viewport_h: f32,
    ) -> f32 {
        let Some(r) = self.page_rect(page) else {
            return 0.0;
        };
        let raw_y = if let Some(ty) = top_y.filter(|v| v.is_finite()) {
            if let Some(m) = pm
                && self.view_rotation != Rotation::Deg0
            {
                let p = page_pt_to_screen_rot(
                    PagePoint::new(0.0, ty),
                    m.width_pt,
                    m.height_pt,
                    r,
                    self.zoom,
                    self.view_rotation,
                );
                (p.y - 16.0).max(0.0)
            } else {
                (r.min.y + ty * self.zoom - 16.0).max(0.0)
            }
        } else {
            (r.min.y - 16.0).max(0.0)
        };
        let (min_y, max_y) = self.vertical_scroll_bounds(page, viewport_h);
        raw_y.clamp(min_y, max_y)
    }

    /// Scroll `(x, y)` bringing `rect` on `page` into the visible viewport (both axes).
    #[must_use]
    pub fn scroll_xy_for_rect(
        &self,
        page: PageIndex,
        rect: PageRect,
        pm: PageMetrics,
        cur_scroll: Vec2,
        viewport: Vec2,
    ) -> Vec2 {
        let Some(pr) = self.page_rect(page) else {
            return cur_scroll;
        };
        let doc_r = page_rect_to_screen_rot(
            rect,
            pm.width_pt,
            pm.height_pt,
            pr,
            self.zoom,
            self.view_rotation,
        );
        let mut sx = cur_scroll.x;
        let sy_raw = (doc_r.min.y - 48.0).max(0.0);
        if doc_r.min.x < sx + 24.0 || doc_r.max.x > sx + viewport.x - 24.0 {
            sx = doc_r.center().x - viewport.x * 0.5;
        }
        let max_x = (self.content_width - viewport.x).max(0.0);
        let (min_y, max_y) = self.vertical_scroll_bounds(page, viewport.y);
        Vec2::new(sx.clamp(0.0, max_x), sy_raw.clamp(min_y, max_y))
    }

    /// Convert a screen-space pointer position to `(PageIndex, PagePoint)` under `view_rotation`.
    #[must_use]
    pub fn hit_page(
        &self,
        visible: &[PlacedPage],
        metrics: &[PageMetrics],
        canvas_origin: Pos2,
        scroll: Vec2,
        pointer: Pos2,
    ) -> Option<(PageIndex, PagePoint)> {
        let doc_pos = Pos2::new(
            pointer.x - canvas_origin.x + scroll.x,
            pointer.y - canvas_origin.y + scroll.y,
        );
        for placed in visible {
            if placed.rect.contains(doc_pos) {
                let pm = metrics.get(placed.page.as_usize())?;
                let pt = screen_to_page_rot(
                    doc_pos,
                    pm.width_pt,
                    pm.height_pt,
                    placed.rect,
                    self.zoom,
                    self.view_rotation,
                );
                return Some((placed.page, pt));
            }
        }
        None
    }
}
