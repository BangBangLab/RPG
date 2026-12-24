//! Two-phase minimalist floating overlay vertical & horizontal scrollbars.
//!
//! Phase 1 (`interact_canvas_scrollbars`) runs immediately after `ui.allocate_rect(area, ...)`
//! so tracks sit ON TOP in `egui`'s hit-test z-order. Phase 2 (`paint_canvas_scrollbars`)
//! paints high-contrast thumbs (>= 3.0:1 across all UI x Paper combinations) and drag page badge.

use crate::canvas::layout::ViewMode;
use crate::i18n::Locale;
use crate::tab::DocumentTab;
use crate::theme::{Palette, bounds, mono, text_width};
use eframe::egui::{Align2, CursorIcon, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

pub(crate) const TRACK_HIT_W: f32 = 14.0;
const THUMB_IDLE_W: f32 = 6.0;
const THUMB_ACTIVE_W: f32 = 9.0;
const MIN_THUMB_LEN: f32 = 34.0;
const EDGE_INSET: f32 = 4.0;

#[derive(Clone, Copy)]
struct AxisVisual {
    visible: bool,
    track: Rect,
    thumb_len: f32,
    travel: f32,
    min_scroll: f32,
    max_scroll: f32,
    hovered: bool,
    dragged: bool,
}

impl Default for AxisVisual {
    fn default() -> Self {
        Self {
            visible: false,
            track: Rect::NOTHING,
            thumb_len: 0.0,
            travel: 1.0,
            min_scroll: 0.0,
            max_scroll: 0.0,
            hovered: false,
            dragged: false,
        }
    }
}

struct AxisTrackSpec {
    track: Rect,
    salt: (&'static str, u64),
    vertical: bool,
    viewport_len: f32,
    content_len: f32,
    min_scroll: f32,
    max_scroll: f32,
}

/// Interaction snapshot returned by Phase 1 and consumed by Phase 2 painting & overlay clipping.
#[derive(Clone, Copy, Default)]
pub(crate) struct ScrollbarFrameState {
    pub consumed_pointer: bool,
    pub scroll_changed: bool,
    v: AxisVisual,
    h: AxisVisual,
}

impl ScrollbarFrameState {
    /// Returns `area` shrunk clear of any active overlay scrollbar strips so page overlays
    /// (Edit / Form Designer / Form Inputs) never hijack scrollbar clicks or drags.
    #[must_use]
    pub(crate) fn usable_content_rect(self, area: Rect) -> Rect {
        let right = if self.v.visible {
            area.right() - TRACK_HIT_W - 2.0
        } else {
            area.right()
        };
        let bottom = if self.h.visible {
            area.bottom() - TRACK_HIT_W - 2.0
        } else {
            area.bottom()
        };
        Rect::from_min_max(
            area.min,
            pos2(right.max(area.left()), bottom.max(area.top())),
        )
    }

    /// Whether the horizontal scrollbar is currently visible (used to lift link preview capsules).
    #[must_use]
    pub(crate) const fn has_horizontal(self) -> bool {
        self.h.visible
    }
}

/// Phase 1: interact with vertical & horizontal overlay scrollbar tracks.
pub(crate) fn interact_canvas_scrollbars(
    ui: &Ui,
    area: Rect,
    tab: &mut DocumentTab,
) -> ScrollbarFrameState {
    let (min_y, max_y) = tab
        .layout
        .vertical_scroll_bounds(tab.current_page, area.height());
    let span_y = (max_y - min_y).max(0.0);
    let max_x = (tab.layout.content_width - area.width()).max(0.0);
    let show_v = span_y > 2.0 && area.height() > 64.0;
    let show_h = max_x > 2.0 && area.width() > 64.0;
    let corner_pad = if show_v && show_h {
        TRACK_HIT_W + EDGE_INSET
    } else {
        EDGE_INSET
    };
    let doc_id = tab.doc.doc_id();
    let mut state = ScrollbarFrameState::default();

    if show_v {
        let track = bounds(
            area.right() - TRACK_HIT_W - 2.0,
            area.top() + EDGE_INSET,
            TRACK_HIT_W,
            (area.height() - EDGE_INSET - corner_pad).max(16.0),
        );
        let (vis, consumed, changed) = interact_axis_track(
            ui,
            AxisTrackSpec {
                track,
                salt: ("rpg_vscroll", doc_id),
                vertical: true,
                viewport_len: area.height(),
                content_len: area.height() + span_y,
                min_scroll: min_y,
                max_scroll: max_y,
            },
            &mut tab.scroll.y,
        );
        state.v = vis;
        state.consumed_pointer |= consumed;
        state.scroll_changed |= changed;
    }

    if show_h {
        let track = bounds(
            area.left() + EDGE_INSET,
            area.bottom() - TRACK_HIT_W - 2.0,
            (area.width() - EDGE_INSET - corner_pad).max(16.0),
            TRACK_HIT_W,
        );
        let (vis, consumed, changed) = interact_axis_track(
            ui,
            AxisTrackSpec {
                track,
                salt: ("rpg_hscroll", doc_id),
                vertical: false,
                viewport_len: area.width(),
                content_len: tab.layout.content_width,
                min_scroll: 0.0,
                max_scroll: max_x,
            },
            &mut tab.scroll.x,
        );
        state.h = vis;
        state.consumed_pointer |= consumed;
        state.scroll_changed |= changed;
    }
    state
}

fn interact_axis_track(
    ui: &Ui,
    spec: AxisTrackSpec,
    scroll_val: &mut f32,
) -> (AxisVisual, bool, bool) {
    let track_len = if spec.vertical {
        spec.track.height()
    } else {
        spec.track.width()
    };
    let span = (spec.max_scroll - spec.min_scroll).max(1.0);
    let ratio = (spec.viewport_len / spec.content_len.max(spec.viewport_len)).clamp(0.0, 1.0);
    let thumb_len = (track_len * ratio).clamp(MIN_THUMB_LEN, track_len);
    let travel = (track_len - thumb_len).max(1.0);
    let resp = ui
        .interact(
            spec.track,
            ui.scope_id().with(spec.salt),
            Sense::click_and_drag(),
        )
        .on_hover_cursor(CursorIcon::Default);

    let mut changed = false;
    if resp.dragged() {
        let d = if spec.vertical {
            resp.drag_delta().y
        } else {
            resp.drag_delta().x
        };
        *scroll_val = (*scroll_val + (d / travel) * span).clamp(spec.min_scroll, spec.max_scroll);
        changed = true;
    } else if resp.clicked()
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let origin = if spec.vertical {
            spec.track.top()
        } else {
            spec.track.left()
        };
        let coord = if spec.vertical { pos.y } else { pos.x };
        let target_frac = ((coord - origin - thumb_len * 0.5) / travel).clamp(0.0, 1.0);
        *scroll_val = spec.min_scroll + target_frac * span;
        changed = true;
    }
    let consumed = resp.hovered() || resp.dragged() || resp.clicked();
    let vis = AxisVisual {
        visible: true,
        track: spec.track,
        thumb_len,
        travel,
        min_scroll: spec.min_scroll,
        max_scroll: spec.max_scroll,
        hovered: resp.hovered(),
        dragged: resp.dragged(),
    };
    (vis, consumed, changed)
}

/// Phase 2: paint floating scrollbar thumbs and drag page badge cleanly on top of pages.
pub(crate) fn paint_canvas_scrollbars(
    ui: &Ui,
    area: Rect,
    tab: &DocumentTab,
    state: ScrollbarFrameState,
    locale: Locale,
    t: Palette,
) {
    let p = ui.painter().with_clip_rect(area);
    let halo = Stroke::new(1.0, t.paper);
    if state.v.visible {
        let span = (state.v.max_scroll - state.v.min_scroll).max(1.0);
        let frac = ((tab.scroll.y - state.v.min_scroll) / span).clamp(0.0, 1.0);
        let thumb_top = state.v.track.top() + frac * state.v.travel;
        let active = state.v.hovered || state.v.dragged;
        let w = if active { THUMB_ACTIVE_W } else { THUMB_IDLE_W };
        let thumb_r = bounds(
            state.v.track.right() - w - 2.0,
            thumb_top,
            w,
            state.v.thumb_len,
        );
        let fill = thumb_fill(state.v.dragged, active, t);
        let radius = (w * 0.5).ceil() as u8;
        p.rect_filled(thumb_r, radius, fill);
        p.rect_stroke(thumb_r, radius, halo, StrokeKind::Outside);

        if state.v.dragged {
            let cur = if tab.layout.view_mode == ViewMode::SinglePage {
                tab.current_page.to_number()
            } else {
                tab.layout
                    .center_page(tab.scroll.y, area.height())
                    .to_number()
            };
            let total = tab.doc.page_count();
            let badge_txt = match locale {
                Locale::ZhCn => format!("第 {cur} / {total} 页"),
                Locale::En => format!("Page {cur} / {total}"),
            };
            let bw = text_width(&p, &badge_txt, mono(11.5)) + 16.0;
            let bh = 24.0;
            let cy = thumb_r
                .center()
                .y
                .clamp(area.top() + 18.0, area.bottom() - 18.0);
            let badge_r =
                Rect::from_center_size(pos2(thumb_r.left() - bw * 0.5 - 8.0, cy), vec2(bw, bh));
            p.rect_filled(badge_r.translate(Vec2::new(0.0, 1.5)), 6u8, t.page_shadow);
            p.rect_filled(badge_r, 6u8, t.ink);
            p.text(
                badge_r.center(),
                Align2::CENTER_CENTER,
                &badge_txt,
                mono(11.5),
                t.paper,
            );
        }
    }

    if state.h.visible {
        let span = (state.h.max_scroll - state.h.min_scroll).max(1.0);
        let frac = ((tab.scroll.x - state.h.min_scroll) / span).clamp(0.0, 1.0);
        let thumb_left = state.h.track.left() + frac * state.h.travel;
        let active = state.h.hovered || state.h.dragged;
        let h = if active { THUMB_ACTIVE_W } else { THUMB_IDLE_W };
        let thumb_r = bounds(
            thumb_left,
            state.h.track.bottom() - h - 2.0,
            state.h.thumb_len,
            h,
        );
        let fill = thumb_fill(state.h.dragged, active, t);
        let radius = (h * 0.5).ceil() as u8;
        p.rect_filled(thumb_r, radius, fill);
        p.rect_stroke(thumb_r, radius, halo, StrokeKind::Outside);
    }
}

/// Cross-theme accessible thumb color (>= 3.0:1 across Light/Dark canvas + Normal/Sepia/DarkInvert).
fn thumb_fill(dragged: bool, _hovered: bool, t: Palette) -> eframe::egui::Color32 {
    if dragged { t.marker } else { t.control_border }
}
