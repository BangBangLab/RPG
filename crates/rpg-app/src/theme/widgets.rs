//! Self-drawn minimalist UI widget primitives modeled on `Rabbit-Markdown`
//! (`1px StrokeKind::Inside`, crisp icon/pill buttons, single-line ellipsis labels).

use super::fonts::{bold, font, icon};
use super::palette::{Palette, darken_opaque};
use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Frame, Id, Modal, Painter, Pos2, Rect, Response,
    Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};

/// Build a rectangle from `(x, y, width, height)`, clamping negative extents to `0`.
#[must_use]
pub(crate) fn bounds(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w.max(0.0), h.max(0.0)))
}

/// Paint a crisp 1px interior border (`StrokeKind::Inside`) preventing `2px` seams.
pub(crate) fn stroke(p: &Painter, r: Rect, radius: u8, color: Color32) {
    p.rect_stroke(r, radius, Stroke::new(1.0, color), StrokeKind::Inside);
}

/// Paint a horizontal 1px hairline along `y`.
pub(crate) fn divider_h(p: &Painter, r: Rect, y: f32, color: Color32) {
    p.hline(r.x_range(), y, Stroke::new(1.0, color));
}

/// Paint a vertical 1px hairline at `x` from `y` to `y + height`.
pub(crate) fn divider_v(p: &Painter, x: f32, y: f32, height: f32, color: Color32) {
    p.vline(x, y..=y + height, Stroke::new(1.0, color));
}

/// Paint a centered Phosphor vector glyph using the dedicated `Icon` family.
pub(crate) fn glyph(p: &Painter, pos: Pos2, sym: &str, size: f32, color: Color32) {
    p.text(pos, Align2::CENTER_CENTER, sym, icon(size), color);
}

/// Paint a left-centered text label.
pub(crate) fn label(p: &Painter, pos: Pos2, text: &str, face: FontId, color: Color32) {
    p.text(pos, Align2::LEFT_CENTER, text, face, color);
}

/// Measure unwrapped single-line text width in logical pixels.
#[must_use]
pub(crate) fn text_width(p: &Painter, text: &str, face: FontId) -> f32 {
    p.layout_no_wrap(text.to_owned(), face, Color32::WHITE)
        .size()
        .x
        .ceil()
}

/// Paint single-line text clipped cleanly to `max_w` with vertical centering at `pos.y`.
pub(crate) fn short(p: &Painter, pos: Pos2, text: &str, face: FontId, color: Color32, max_w: f32) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), face, color);
    job.wrap.max_width = max_w.max(1.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = p.layout_job(job);
    p.galley(pos2(pos.x, pos.y - galley.size().y * 0.5), galley, color);
}

/// Paint a centered icon + caption that degrades gracefully to text-only or icon-only when narrow.
pub(crate) fn caption(
    p: &Painter,
    r: Rect,
    symbol: &str,
    name: &str,
    face: FontId,
    color: Color32,
) {
    let w = text_width(p, name, face.clone());
    let center = r.center();
    if w + 28.0 <= r.width() {
        glyph(p, center - vec2(w * 0.5 + 3.0, 0.0), symbol, 15.5, color);
        label(p, center + vec2(10.0 - w * 0.5, 0.0), name, face, color);
    } else if w + 6.0 <= r.width() {
        p.text(center, Align2::CENTER_CENTER, name, face, color);
    } else {
        glyph(p, center, symbol, 16.5, color);
    }
}

/// Register a clickable hit-rect with pointing-hand cursor and optional tooltip.
pub(crate) fn hover(
    ui: &Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    r: Rect,
    tip: &str,
) -> Response {
    let resp = ui
        .interact(r, ui.scope_id().with(id), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    if tip.is_empty() {
        resp
    } else {
        resp.on_hover_text(tip)
    }
}

/// Self-drawn square/rounded ghost icon button (`hover` neutral tint, `active` soft accent tint).
pub(crate) fn icon_button(
    ui: &Ui,
    t: Palette,
    id: impl std::hash::Hash + std::fmt::Debug,
    r: Rect,
    sym: &str,
    tip: &str,
    active: bool,
) -> bool {
    let resp = hover(ui, id, r, tip);
    let fg = if active {
        t.accent
    } else if resp.hovered() {
        t.ink
    } else {
        t.minor
    };
    if active || resp.hovered() {
        ui.painter()
            .rect_filled(r, 6u8, if active { t.selected } else { t.hover });
    }
    glyph(ui.painter(), r.center(), sym, 18.0, fg);
    resp.clicked()
}

/// Disabled icon button painted muted with an explanatory hover tooltip.
pub(crate) fn disabled_icon_button(
    ui: &Ui,
    t: Palette,
    id: impl std::hash::Hash + std::fmt::Debug,
    r: Rect,
    sym: &str,
    tip: &str,
) {
    let resp = ui.interact(r, ui.scope_id().with(id), Sense::hover());
    if !tip.is_empty() {
        let _ = resp.on_hover_text(tip);
    }
    glyph(ui.painter(), r.center(), sym, 18.0, t.muted);
}

/// Configuration for a self-drawn primary/secondary action button.
pub(crate) struct ActionButton<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub symbol: &'a str,
    pub tip: &'a str,
    pub primary: bool,
}

/// Self-drawn action button (solid Acrobat Crimson CTA when `primary`, subtle bordered card otherwise).
pub(crate) fn item_button(ui: &Ui, t: Palette, r: Rect, spec: &ActionButton<'_>) -> bool {
    let resp = hover(ui, spec.id, r, spec.tip);
    let p = ui.painter();
    let fg = if spec.primary { Color32::WHITE } else { t.text };
    let bg = if spec.primary {
        if resp.hovered() {
            darken_opaque(t.button, 0.88)
        } else {
            t.button
        }
    } else if resp.hovered() {
        t.hover
    } else {
        t.panel
    };
    p.rect_filled(r, 7u8, bg);
    if !spec.primary {
        stroke(p, r, 7, t.border);
    }
    caption(
        p,
        r,
        spec.symbol,
        spec.name,
        if spec.primary { bold(13.5) } else { font(13.5) },
        fg,
    );
    resp.clicked()
}

/// Styled modal action button (solid crimson primary or subtle bordered secondary).
/// Avoids double-dimming when `!enabled` by letting `visuals.disabled_alpha` (`0.75`) tint `t.text`.
pub(crate) fn dialog_button(
    ui: &mut Ui,
    t: Palette,
    label_text: &str,
    primary: bool,
    enabled: bool,
) -> Response {
    let min_w = (text_width(ui.painter(), label_text, bold(13.0)) + 28.0).max(84.0);
    let fg = if !enabled {
        t.text
    } else if primary {
        Color32::WHITE
    } else {
        t.text
    };
    let fill = if !enabled {
        t.code_bg
    } else if primary {
        t.button
    } else {
        t.panel
    };
    let mut btn = egui::Button::new(egui::RichText::new(label_text).font(bold(13.0)).color(fg))
        .fill(fill)
        .corner_radius(7u8)
        .min_size(Vec2::new(min_w, 32.0));
    if !primary || !enabled {
        btn = btn.stroke(Stroke::new(1.0, t.border));
    }
    ui.add_enabled(enabled, btn)
}

/// Unified centered dimmed-backdrop modal container shared across all RPG dialogs.
#[must_use]
pub(crate) fn styled_modal(id_salt: &str, t: Palette) -> Modal {
    Modal::new(Id::NULL.with(id_salt))
        .backdrop_color(t.backdrop)
        .frame(
            Frame::new()
                .fill(t.panel)
                .inner_margin(22)
                .corner_radius(12u8)
                .stroke(Stroke::new(1.0, t.border)),
        )
}

/// Paint the minimalist 26×26 Acrobat Crimson rounded square `[R]` emblem.
pub(crate) fn paint_brand_mark(p: &Painter, r: Rect, t: Palette) {
    p.rect_filled(r, 7u8, t.button);
    p.text(
        r.center() + vec2(0.0, 0.5),
        Align2::CENTER_CENTER,
        "R",
        bold(r.height() * 0.58),
        Color32::WHITE,
    );
}
