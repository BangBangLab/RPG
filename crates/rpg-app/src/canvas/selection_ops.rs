//! Interactive text selection (cross-page drag, Shift+Click extend, smart CJK/Latin
//! double-click word, triple-click paragraph, gap-resilient edge auto-scroll) and
//! hardened external/internal link interaction with bottom-left hover preview capsule.

use crate::commands::Cmd;
use crate::i18n::Locale;
use crate::tab::{ActiveSelection, DocumentTab};
use crate::theme::{Palette, bounds, font, short};
use eframe::egui::{self, CursorIcon, Rect, Response, pos2, vec2};
use rpg_model::{LinkTarget, PageIndex, PagePoint, PageTextLayer};
use rpg_text::{
    TextAnchor, hit_test, select_multi_page, select_paragraph_at, select_range, select_word_at,
};
use std::sync::Arc;

/// Returns `true` only for safe, well-formed external URIs (`http://`, `https://`, `mailto:`).
/// Rejects control chars, embedded whitespace, and empty authorities/recipients.
#[must_use]
pub(crate) fn is_safe_external_uri(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(rest) = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
    {
        return !rest.is_empty() && !rest.starts_with('/') && !rest.starts_with('\\');
    }
    if let Some(rest) = lower.strip_prefix("mailto:") {
        return !rest.is_empty() && !rest.starts_with('?');
    }
    false
}

/// Paint a subtle bottom-left link destination preview capsule lifted clear of any horizontal scrollbar.
pub(crate) fn paint_link_preview_capsule(
    painter: &egui::Painter,
    area: Rect,
    has_hscroll: bool,
    target: &LinkTarget,
    locale: Locale,
    t: Palette,
) {
    let label = match target {
        LinkTarget::Page { page, .. } => match locale {
            Locale::ZhCn => format!("跳转到第 {} 页", page.to_number()),
            Locale::En => format!("Go to page {}", page.to_number()),
        },
        LinkTarget::Uri(url) => url.trim().to_owned(),
    };
    let max_w = (area.width() * 0.65).clamp(120.0, 480.0);
    let tw = crate::theme::text_width(painter, &label, font(11.5)).min(max_w);
    let bottom_off = if has_hscroll { 44.0 } else { 32.0 };
    let pill = bounds(
        area.left() + 10.0,
        area.bottom() - bottom_off,
        tw + 20.0,
        24.0,
    );
    painter.rect_filled(pill.translate(vec2(0.0, 1.5)), 6u8, t.page_shadow);
    painter.rect_filled(pill, 6u8, t.panel);
    crate::theme::stroke(painter, pill, 6, t.border);
    short(
        painter,
        pos2(pill.left() + 10.0, pill.center().y),
        &label,
        font(11.5),
        t.text,
        tw + 2.0,
    );
}

/// Pointer hit location and viewport bounds for selection & link interaction.
#[derive(Clone, Copy)]
pub(crate) struct SelectHit {
    pub area: Rect,
    pub has_hscroll: bool,
    pub page: PageIndex,
    pub pt: PagePoint,
}

/// Smoothly auto-scroll when dragging an active text selection near the top/bottom 36px edges,
/// even while the cursor crosses inter-page gaps or outer canvas margins.
pub(crate) fn tick_selection_edge_autoscroll(
    ui: &egui::Ui,
    area: Rect,
    tab: &mut DocumentTab,
) -> bool {
    let Some(pos) = ui.input(|i| i.pointer.interact_pos()) else {
        return false;
    };
    let edge = 36.0;
    let (min_y, max_y) = tab
        .layout
        .vertical_scroll_bounds(tab.current_page, area.height());
    let before = tab.scroll.y;
    if pos.y < area.top() + edge {
        let speed = ((area.top() + edge - pos.y) / edge).clamp(0.2, 1.0) * 14.0;
        tab.scroll.y = (tab.scroll.y - speed).clamp(min_y, max_y);
    } else if pos.y > area.bottom() - edge {
        let speed = ((pos.y - (area.bottom() - edge)) / edge).clamp(0.2, 1.0) * 14.0;
        tab.scroll.y = (tab.scroll.y + speed).clamp(min_y, max_y);
    }
    if (tab.scroll.y - before).abs() > 0.05 {
        ui.ctx().request_repaint();
        true
    } else {
        false
    }
}

/// Process link clicks/hovers (drag-through safe) and cross-page text selection gestures.
pub(crate) fn handle_select_and_links(
    ui: &egui::Ui,
    hit: SelectHit,
    tab: &mut DocumentTab,
    response: &Response,
    locale: Locale,
    t: Palette,
) -> Option<Cmd> {
    let SelectHit {
        area,
        has_hscroll,
        page,
        pt,
    } = hit;
    let hovered_link = tab
        .page_links(page)
        .iter()
        .find(|l| l.rect.contains(pt))
        .cloned();

    // Only treat link as active click when user is NOT dragging a text selection across it.
    let dragging_selection = response.dragged() && tab.selection.is_some();
    if !dragging_selection && let Some(link) = hovered_link {
        paint_link_preview_capsule(
            &ui.painter().with_clip_rect(area),
            area,
            has_hscroll,
            &link.target,
            locale,
            t,
        );
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        if response.clicked() && !response.drag_started() {
            match link.target {
                LinkTarget::Page { page: target, top } => {
                    return Some(Cmd::GoToPage(target, top));
                }
                LinkTarget::Uri(url) => {
                    if is_safe_external_uri(&url) {
                        ui.ctx()
                            .open_url(egui::OpenUrl::new_tab(url.trim().to_owned()));
                    } else {
                        return Some(Cmd::BlockedUri(url));
                    }
                }
            }
        }
        if !response.drag_started() {
            return None;
        }
    }

    let layer = tab.page_text(page)?;
    if hit_test(&layer, pt).is_some() {
        ui.ctx().set_cursor_icon(CursorIcon::Text);
    }

    if response.triple_clicked() {
        if let Some((a, b)) = select_paragraph_at(&layer, pt) {
            set_single_page_selection(tab, page, &layer, a, b);
        }
    } else if response.double_clicked() {
        if let Some((a, b)) = select_word_at(&layer, pt) {
            set_single_page_selection(tab, page, &layer, a, b);
        }
    } else if response.clicked() {
        let shift = ui.input(|i| i.modifiers.shift);
        if shift
            && let Some((sp, sa)) = tab
                .selection
                .as_ref()
                .map(|s| (s.start_page, s.anchor_start))
            && let Some(end_a) = hit_test(&layer, pt)
        {
            update_multi_page_selection(tab, sp, sa, page, end_a);
        } else {
            tab.selection = None;
        }
    } else if response.drag_started() {
        if let Some(a) = hit_test(&layer, pt) {
            set_single_page_selection(tab, page, &layer, a, a);
        } else {
            // Starting a new drag in blank whitespace clears any prior stale selection.
            tab.selection = None;
        }
    } else if response.dragged()
        && let Some(b) = hit_test(&layer, pt)
    {
        if let Some((sp, sa, le)) = tab
            .selection
            .as_ref()
            .map(|s| (s.start_page, s.anchor_start, s.last_end))
        {
            if le != (page, b) {
                update_multi_page_selection(tab, sp, sa, page, b);
            }
        } else {
            set_single_page_selection(tab, page, &layer, b, b);
        }
    }
    None
}

pub(crate) fn set_single_page_selection(
    tab: &mut DocumentTab,
    page: PageIndex,
    layer: &PageTextLayer,
    a: TextAnchor,
    b: TextAnchor,
) {
    let res = select_range(layer, a, b);
    let per_page_rects = if res.rects.is_empty() {
        Vec::new()
    } else {
        vec![(page, res.rects)]
    };
    tab.selection = Some(ActiveSelection {
        start_page: page,
        anchor_start: a,
        last_end: (page, b),
        text: res.text,
        per_page_rects,
    });
}

pub(crate) fn update_multi_page_selection(
    tab: &mut DocumentTab,
    start_page: PageIndex,
    start_anchor: TextAnchor,
    end_page: PageIndex,
    end_anchor: TextAnchor,
) {
    // Clamp `end_page` relative to `start_page` (±23 pages) so BOTH forward and reverse
    // drags ALWAYS include `start_page` while bounding per-frame work at 24 pages.
    let clamped_end_idx = end_page.0.clamp(
        start_page.0.saturating_sub(23),
        start_page.0.saturating_add(23),
    );
    let clamped_end = PageIndex(clamped_end_idx);
    let lo = start_page.0.min(clamped_end.0);
    let hi = start_page.0.max(clamped_end.0);

    let mut owned_layers: Vec<(PageIndex, Arc<PageTextLayer>)> = Vec::new();
    for idx in lo..=hi {
        let p = PageIndex(idx);
        if let Some(layer) = tab.page_text(p) {
            owned_layers.push((p, layer));
        }
    }
    let refs: Vec<(PageIndex, &PageTextLayer)> =
        owned_layers.iter().map(|(p, l)| (*p, l.as_ref())).collect();
    let (text, per_page_rects) =
        select_multi_page(&refs, start_page, start_anchor, clamped_end, end_anchor);
    tab.selection = Some(ActiveSelection {
        start_page,
        anchor_start: start_anchor,
        last_end: (clamped_end, end_anchor),
        text,
        per_page_rects,
    });
}
