//! O(log N) virtualized multi-page document canvas geometry supporting
//! 100,000+ pages, continuous single or facing two-page layouts, and exact zoom math.

use eframe::egui::{Pos2, Rect, Vec2};
use rpg_model::{PageIndex, PageMetrics, PagePoint, PageRect};

/// Project one display-space page point into screen space over `page_screen`.
#[must_use]
pub(crate) fn page_pt_to_screen(p: PagePoint, page_screen: Rect, zoom: f32) -> Pos2 {
    Pos2::new(
        page_screen.min.x + p.x * zoom,
        page_screen.min.y + p.y * zoom,
    )
}

/// Project one display-space page rectangle into screen space over `page_screen`.
#[must_use]
pub(crate) fn page_rect_to_screen(r: PageRect, page_screen: Rect, zoom: f32) -> Rect {
    Rect::from_min_max(
        Pos2::new(
            page_screen.min.x + r.x0 * zoom,
            page_screen.min.y + r.y0 * zoom,
        ),
        Pos2::new(
            page_screen.min.x + r.x1 * zoom,
            page_screen.min.y + r.y1 * zoom,
        ),
    )
}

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
    /// Two pages side-by-side per row (book spread).
    ContinuousFacing,
}

/// Layout rectangle for one page in document-scroll logical space.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PlacedPage {
    pub page: PageIndex,
    pub rect: Rect,
}

/// Precomputed row-indexed virtual page layout for O(log N) visibility queries.
#[derive(Debug, Clone)]
pub(crate) struct VirtualLayout {
    pub zoom: f32,
    pub fit: FitMode,
    pub view_mode: ViewMode,
    row_top: Vec<f32>,
    row_bottom: Vec<f32>,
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
            row_top: Vec::new(),
            row_bottom: Vec::new(),
            page_rects: Vec::new(),
            content_width: 0.0,
            content_height: 0.0,
            last_viewport: Vec2::ZERO,
            dirty: true,
        }
    }

    /// Mark layout geometry stale (e.g., after zoom or view-mode change).
    pub fn invalidate(&mut self) {
        self.dirty = true;
    }

    /// Recompute row coordinates if viewport size, zoom, or mode changed.
    pub fn ensure_layout(&mut self, metrics: &[PageMetrics], viewport: Vec2) {
        if metrics.is_empty() {
            return;
        }
        let vp_changed = (viewport - self.last_viewport).length_sq() > 1.0;
        if !self.dirty && !vp_changed {
            return;
        }
        self.last_viewport = viewport;
        self.dirty = false;

        let ref_page = metrics[0];
        let avail_w = (viewport.x - OUTER_PAD * 2.0).max(160.0);
        let avail_h = (viewport.y - OUTER_PAD * 2.0).max(160.0);
        match self.fit {
            FitMode::Manual => {}
            FitMode::FitWidth => {
                let target_w = match self.view_mode {
                    ViewMode::ContinuousSingle => ref_page.width_pt,
                    ViewMode::ContinuousFacing => ref_page.width_pt * 2.0 + PAGE_GAP_X,
                };
                self.zoom = (avail_w / target_w.max(1.0)).clamp(0.2, 8.0);
            }
            FitMode::FitPage => {
                let target_w = match self.view_mode {
                    ViewMode::ContinuousSingle => ref_page.width_pt,
                    ViewMode::ContinuousFacing => ref_page.width_pt * 2.0 + PAGE_GAP_X,
                };
                let zx = avail_w / target_w.max(1.0);
                let zy = avail_h / ref_page.height_pt.max(1.0);
                self.zoom = zx.min(zy).clamp(0.2, 8.0);
            }
        }

        let per_row = match self.view_mode {
            ViewMode::ContinuousSingle => 1usize,
            ViewMode::ContinuousFacing => 2usize,
        };
        let num_rows = metrics.len().div_ceil(per_row);
        self.row_top.clear();
        self.row_bottom.clear();
        self.row_top.reserve(num_rows);
        self.row_bottom.reserve(num_rows);
        self.page_rects.clear();
        self.page_rects.resize(metrics.len(), Rect::NOTHING);

        let mut max_row_w = avail_w;
        for row in 0..num_rows {
            let start = row * per_row;
            let end = (start + per_row).min(metrics.len());
            let mut row_w = 0.0f32;
            for (k, pm) in metrics[start..end].iter().enumerate() {
                if k > 0 {
                    row_w += PAGE_GAP_X;
                }
                row_w += pm.width_pt * self.zoom;
            }
            max_row_w = max_row_w.max(row_w);
        }
        self.content_width = max_row_w + OUTER_PAD * 2.0;

        let mut cursor_y = OUTER_PAD;
        for row in 0..num_rows {
            let start = row * per_row;
            let end = (start + per_row).min(metrics.len());
            let mut row_w = 0.0f32;
            let mut row_h = 0.0f32;
            for (k, pm) in metrics[start..end].iter().enumerate() {
                if k > 0 {
                    row_w += PAGE_GAP_X;
                }
                row_w += pm.width_pt * self.zoom;
                row_h = row_h.max(pm.height_pt * self.zoom);
            }
            let mut cursor_x = (self.content_width - row_w) * 0.5;
            for (i, pm) in metrics[start..end].iter().enumerate() {
                let w = pm.width_pt * self.zoom;
                let h = pm.height_pt * self.zoom;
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
    pub fn visible_pages(&self, scroll_y: f32, viewport_h: f32) -> Vec<PlacedPage> {
        if self.row_bottom.is_empty() {
            return Vec::new();
        }
        let first_row = self.row_bottom.partition_point(|&b| b < scroll_y);
        let bottom_edge = scroll_y + viewport_h;
        let last_row = self.row_top.partition_point(|&t| t <= bottom_edge);
        let per_row = match self.view_mode {
            ViewMode::ContinuousSingle => 1usize,
            ViewMode::ContinuousFacing => 2usize,
        };
        let mut out = Vec::new();
        for row in first_row..last_row.min(self.row_top.len()) {
            let start = row * per_row;
            let end = (start + per_row).min(self.page_rects.len());
            for (i, &rect) in self.page_rects.iter().enumerate().take(end).skip(start) {
                out.push(PlacedPage {
                    page: PageIndex(i as u32),
                    rect,
                });
            }
        }
        out
    }

    /// Determine which page sits closest to the vertical center of the viewport.
    #[must_use]
    pub fn center_page(&self, scroll_y: f32, viewport_h: f32) -> PageIndex {
        let mid_y = scroll_y + viewport_h * 0.35;
        let row = self
            .row_bottom
            .partition_point(|&b| b < mid_y)
            .min(self.row_top.len().saturating_sub(1));
        let per_row = match self.view_mode {
            ViewMode::ContinuousSingle => 1usize,
            ViewMode::ContinuousFacing => 2usize,
        };
        let idx = (row * per_row).min(self.page_rects.len().saturating_sub(1));
        PageIndex(idx as u32)
    }

    /// Layout rectangle of a specific page in document-scroll logical space.
    #[must_use]
    pub fn page_rect(&self, page: PageIndex) -> Option<Rect> {
        self.page_rects.get(page.as_usize()).copied()
    }

    /// Scroll Y offset bringing `page` (plus optional page-point `top_y`) near the top of the viewport.
    #[must_use]
    pub fn scroll_y_for_page(&self, page: PageIndex, top_y: Option<f32>) -> f32 {
        let Some(r) = self.page_rect(page) else {
            return 0.0;
        };
        let extra = top_y.unwrap_or(0.0) * self.zoom;
        (r.min.y + extra - 16.0).max(0.0)
    }

    /// Convert a screen-space pointer position to `(PageIndex, PagePoint)` if over a visible page.
    #[must_use]
    pub fn hit_page(
        &self,
        visible: &[PlacedPage],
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
                let inv = if self.zoom > 0.0 {
                    1.0 / self.zoom
                } else {
                    1.0
                };
                return Some((
                    placed.page,
                    PagePoint::new(
                        (doc_pos.x - placed.rect.min.x) * inv,
                        (doc_pos.y - placed.rect.min.y) * inv,
                    ),
                ));
            }
        }
        None
    }
}

/// Convert a screen-space position to display page points relative to `page_screen`.
#[must_use]
pub(crate) fn screen_to_page(pos: Pos2, page_screen: Rect, zoom: f32) -> PagePoint {
    let inv = if zoom > 0.0 { 1.0 / zoom } else { 1.0 };
    PagePoint::new(
        (pos.x - page_screen.min.x) * inv,
        (pos.y - page_screen.min.y) * inv,
    )
}
