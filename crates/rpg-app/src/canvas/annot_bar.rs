//! Anti-occlusion floating quick-edit mini-toolbar anchored near a selected annotation
//! for instant recoloring, inline `FreeText`/`StickyNote` editing, and one-click delete.

use crate::app::is_ime_busy;
use crate::commands::{Cmd, PointerTool};
use crate::i18n::Locale;
use crate::tab::DocumentTab;
use crate::theme::{
    CanvasPalette, Palette, annot_to_color32, bounds, divider_v, glyph, hover, icon_button, stroke,
};
use eframe::egui::{
    self, CursorIcon, FontId, Key, Painter, Pos2, Rect, Stroke, StrokeKind, Ui, UiBuilder, Vec2,
};
use egui_phosphor::regular as ph;
use rpg_edit::{AnnotEditKind, DeleteAnnotationCmd, UpdateAnnotationCmd};
use rpg_model::{AnnotColor, AnnotId, Annotation, AnnotationKind, PageIndex, PagePoint, PageRect};

const ANNOT_SWATCHES: [AnnotColor; 6] = [
    AnnotColor::HIGHLIGHT_YELLOW,
    AnnotColor::GREEN,
    AnnotColor::BLUE,
    AnnotColor::PINK,
    AnnotColor::RED,
    AnnotColor::BLACK,
];

/// Render the floating annotation quick-bar anchored near `target_sr` and return its rect.
pub(crate) fn show_annot_floating_bar(
    ui: &mut Ui,
    tab: &mut DocumentTab,
    annot_id: AnnotId,
    target_sr: Rect,
    canvas_clip: Rect,
    locale: Locale,
    t: Palette,
) -> Option<Rect> {
    if !tab.doc.security_info().can_annotate() {
        return None;
    }
    let annot = tab.overlay.annotation(annot_id)?.clone();
    let has_text = matches!(
        annot.kind,
        AnnotationKind::FreeText { .. } | AnnotationKind::StickyNote
    );
    let show_swatches = !matches!(annot.kind, AnnotationKind::Redaction { .. });
    let bar_rect = place_annot_bar_rect(target_sr, canvas_clip, has_text, show_swatches);
    let _ = ui.interact(
        bar_rect,
        ui.scope_id().with(("rpg_annot_fbar", annot_id.0)),
        egui::Sense::click_and_drag(),
    );

    let p = ui.painter().with_clip_rect(canvas_clip);
    p.rect_filled(bar_rect.translate(Vec2::new(0.0, 2.0)), 10u8, t.page_shadow);
    p.rect_filled(bar_rect, 10u8, t.panel);
    stroke(&p, bar_rect, 10, t.border);

    let mut cx = bar_rect.left() + 10.0;
    let cy = bar_rect.top() + 5.0;
    let h = 28.0;
    let mut updated: Option<(Annotation, AnnotEditKind)> = None;
    if show_swatches && let Some(next) = draw_annot_swatches(ui, &p, &annot, &mut cx, cy, locale, t)
    {
        updated = Some((next, AnnotEditKind::Color));
    }

    if has_text {
        cx += 4.0;
        divider_v(&p, cx, bar_rect.top() + 8.0, 22.0, t.border);
        cx += 8.0;
        let edit_w = (bar_rect.right() - 46.0 - cx).max(110.0);
        let edit_r = bounds(cx, cy + 2.0, edit_w, 24.0);
        let request_focus = tab.annot_text_focus_requested == Some(annot_id);
        if request_focus {
            tab.annot_text_focus_requested = None;
        }
        if let Some(next_text) = draw_inline_annot_text(ui, &annot, edit_r, request_focus, locale) {
            let mut next = updated
                .as_ref()
                .map_or_else(|| annot.clone(), |(a, _)| a.clone());
            next.contents.clone_from(&next_text);
            if let AnnotationKind::FreeText { text, .. } = &mut next.kind {
                *text = next_text;
            }
            updated = Some((next, AnnotEditKind::Text));
        }
    }

    let del_r = bounds(bar_rect.right() - 34.0, cy, 28.0, h);
    if show_swatches || has_text {
        divider_v(&p, del_r.left() - 5.0, bar_rect.top() + 8.0, 22.0, t.border);
    }
    let deleted = icon_button(
        ui,
        t,
        ("afbar_del", annot_id.0),
        del_r,
        ph::TRASH,
        locale.pick("删除批注 (Delete)", "Delete Annotation (Delete)"),
        false,
    );

    if deleted {
        tab.selected_annot = None;
        tab.annot_drag = None;
        tab.history.execute(
            Box::new(DeleteAnnotationCmd::new(annot_id)),
            &mut tab.overlay,
        );
    } else if let Some((next, kind)) = updated {
        tab.history.execute(
            Box::new(UpdateAnnotationCmd::with_kind(next, kind)),
            &mut tab.overlay,
        );
    }
    Some(bar_rect)
}

fn swatch_rgb_dist(a: AnnotColor, b: AnnotColor) -> u16 {
    i16::from(a.r).abs_diff(i16::from(b.r))
        + i16::from(a.g).abs_diff(i16::from(b.g))
        + i16::from(a.b).abs_diff(i16::from(b.b))
}

fn active_swatch_index(color: AnnotColor) -> Option<usize> {
    ANNOT_SWATCHES
        .iter()
        .enumerate()
        .map(|(i, &sw)| (i, swatch_rgb_dist(color, sw)))
        .filter(|&(_, dist)| dist <= 64)
        .min_by_key(|&(_, dist)| dist)
        .map(|(i, _)| i)
}

fn draw_annot_swatches(
    ui: &Ui,
    p: &egui::Painter,
    annot: &Annotation,
    cx: &mut f32,
    cy: f32,
    locale: Locale,
    t: Palette,
) -> Option<Annotation> {
    let mut updated = None;
    let active_idx = active_swatch_index(annot.color);
    for (idx, swatch) in ANNOT_SWATCHES.into_iter().enumerate() {
        let sr = bounds(*cx, cy + 6.5, 15.0, 15.0);
        let active = active_idx == Some(idx);
        let tip = locale.pick("更改批注颜色", "Change annotation color");
        if hover(ui, ("afbar_sw", annot.id.0, idx), sr.expand(2.5), tip).clicked() && !active {
            let mut next = annot.clone();
            next.color = AnnotColor::rgba(swatch.r, swatch.g, swatch.b, annot.color.a);
            updated = Some(next);
        }
        p.rect_filled(sr, 4u8, annot_to_color32(swatch));
        if active {
            p.rect_stroke(
                sr.expand(1.0),
                5u8,
                Stroke::new(1.5, t.panel),
                StrokeKind::Outside,
            );
            p.rect_stroke(
                sr.expand(2.5),
                6u8,
                Stroke::new(1.6, t.ink),
                StrokeKind::Outside,
            );
        } else {
            p.rect_stroke(
                sr,
                4u8,
                Stroke::new(1.0, t.control_border),
                StrokeKind::Inside,
            );
        }
        *cx += 21.0;
    }
    updated
}

fn draw_inline_annot_text(
    ui: &mut Ui,
    annot: &Annotation,
    edit_r: Rect,
    request_focus: bool,
    locale: Locale,
) -> Option<String> {
    let cur = match &annot.kind {
        AnnotationKind::FreeText { text, .. } if !text.is_empty() => text.as_str(),
        _ => annot.contents.as_str(),
    };
    let mut buf = cur.to_owned();
    let mut changed = false;
    let id = egui::Id::NULL.with(("rpg_afbar_tx", annot.id.0));
    ui.scope_builder(UiBuilder::new().max_rect(edit_r), |ui| {
        ui.set_clip_rect(edit_r);
        let resp = ui.add(
            egui::TextEdit::singleline(&mut buf)
                .id(id)
                .hint_text(locale.pick("输入批注文字…", "Edit annotation text…"))
                .desired_width(edit_r.width()),
        );
        if request_focus {
            resp.request_focus();
        }
        if resp.has_focus() && !is_ime_busy(ui.ctx()) && ui.input(|i| i.key_pressed(Key::Enter)) {
            resp.surrender_focus();
        }
        changed = resp.changed();
    });
    changed.then_some(buf)
}

fn place_annot_bar_rect(
    target_sr: Rect,
    canvas_clip: Rect,
    has_text: bool,
    show_swatches: bool,
) -> Rect {
    let base_w: f32 = if has_text {
        428.0
    } else if show_swatches {
        192.0
    } else {
        50.0
    };
    let bar_w = base_w.min((canvas_clip.width() - 16.0).max(50.0));
    let bar_h = 38.0;
    let x = (target_sr.center().x - bar_w * 0.5).clamp(
        canvas_clip.left() + 8.0,
        (canvas_clip.right() - bar_w - 8.0).max(canvas_clip.left() + 8.0),
    );
    let above = target_sr.top() - bar_h - 8.0;
    let below = target_sr.bottom() + 8.0;
    let y = if above >= canvas_clip.top() + 8.0 {
        above
    } else if below + bar_h <= canvas_clip.bottom() - 8.0 {
        below
    } else {
        (canvas_clip.top() + 8.0).min(canvas_clip.bottom() - bar_h - 8.0)
    };
    bounds(x, y, bar_w, bar_h)
}

/// Floating quick-action toolbar appearing right above an active text selection.
pub(crate) fn show_selection_quick_bar(
    ctx: &egui::Context,
    canvas_area: Rect,
    anchor_screen: Pos2,
    locale: Locale,
    palette: Palette,
) -> Option<Cmd> {
    let mut cmd = None;
    let est_w = 270.0;
    let pos = Pos2::new(
        (anchor_screen.x - est_w * 0.5).clamp(
            canvas_area.left() + 8.0,
            (canvas_area.right() - est_w - 8.0).max(canvas_area.left() + 8.0),
        ),
        (anchor_screen.y - 40.0).clamp(
            canvas_area.top() + 8.0,
            (canvas_area.bottom() - 36.0).max(canvas_area.top() + 8.0),
        ),
    );
    egui::Area::new(egui::Id::NULL.with("rpg_selection_quickbar"))
        .fixed_pos(pos)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(palette.panel)
                .corner_radius(7u8)
                .inner_margin(egui::Margin::symmetric(6, 4))
                .stroke(Stroke::new(1.0, palette.border))
                .shadow(egui::Shadow {
                    offset: [0, 3],
                    blur: 10,
                    spread: 0,
                    color: palette.page_shadow,
                })
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let items = [
                            (
                                locale.pick("高亮", "Highlight"),
                                Cmd::MarkupSelection(PointerTool::Highlight),
                            ),
                            (
                                locale.pick("下划线", "Underline"),
                                Cmd::MarkupSelection(PointerTool::Underline),
                            ),
                            (
                                locale.pick("删除线", "Strike"),
                                Cmd::MarkupSelection(PointerTool::StrikeOut),
                            ),
                            (
                                locale.pick("密文", "Redact"),
                                Cmd::MarkupSelection(PointerTool::Redact),
                            ),
                            (locale.pick("复制", "Copy"), Cmd::CopySelection),
                        ];
                        for (i, (lbl, c)) in items.into_iter().enumerate() {
                            let w = crate::theme::text_width(
                                ui.painter(),
                                lbl,
                                crate::theme::font(12.0),
                            ) + 14.0;
                            let (r, resp) =
                                ui.allocate_exact_size(Vec2::new(w, 24.0), egui::Sense::click());
                            let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                            if resp.hovered() {
                                ui.painter().rect_filled(r, 5u8, palette.hover);
                            }
                            ui.painter().text(
                                r.center(),
                                egui::Align2::CENTER_CENTER,
                                lbl,
                                crate::theme::font(12.0),
                                if i == 3 { palette.error } else { palette.text },
                            );
                            if resp.clicked() {
                                cmd = Some(c);
                            }
                        }
                    });
                });
        });
    cmd
}

/// Snap a markup drag rectangle onto intersecting text lines on `page`, falling back to `[drag_rect]`.
pub(crate) fn snap_markup_quads(
    tab: &DocumentTab,
    page: PageIndex,
    drag_rect: PageRect,
) -> Vec<PageRect> {
    let Some(layer) = tab.page_text(page) else {
        return vec![drag_rect];
    };
    let mut quads = Vec::new();
    for line in &layer.lines {
        if !line.rect.intersects(drag_rect) {
            continue;
        }
        let x0 = line.rect.x0.max(drag_rect.x0);
        let x1 = line.rect.x1.min(drag_rect.x1);
        if x1 - x0 >= 3.0 {
            quads.push(PageRect::new(x0, line.rect.y0, x1, line.rect.y1));
        }
    }
    if quads.is_empty() {
        vec![drag_rect]
    } else {
        quads
    }
}

/// Translate markup quads by `(dx, dy)`.
pub(crate) fn translate_quads(quads: &[PageRect], dx: f32, dy: f32) -> Vec<PageRect> {
    quads
        .iter()
        .map(|q| PageRect::new(q.x0 + dx, q.y0 + dy, q.x1 + dx, q.y1 + dy))
        .collect()
}

/// Proportionally remap arrow endpoints `(start, end)` when its bounding box moves or resizes.
pub(crate) fn remap_arrow_for_rect(
    start: PagePoint,
    end: PagePoint,
    orig: PageRect,
    next: PageRect,
) -> (PagePoint, PagePoint) {
    let map_pt = |p: PagePoint| {
        let tx = if orig.width() > 0.5 {
            (p.x - orig.x0) / orig.width()
        } else {
            0.0
        };
        let ty = if orig.height() > 0.5 {
            (p.y - orig.y0) / orig.height()
        } else {
            0.0
        };
        PagePoint::new(next.x0 + tx * next.width(), next.y0 + ty * next.height())
    };
    (map_pt(start), map_pt(end))
}

/// Paint an elevated StickyNote floating card beside its badge (shown only on hover/selection).
pub(crate) fn paint_sticky_note_card(
    painter: &Painter,
    annot: &Annotation,
    outer: Rect,
    page_screen: Rect,
    zoom: f32,
    cp: CanvasPalette,
) {
    if annot.contents.is_empty() {
        return;
    }
    let badge = Rect::from_min_size(outer.min, Vec2::splat((22.0 * zoom).clamp(18.0, 32.0)));
    let mut snippet: String = annot.contents.chars().take(48).collect();
    if annot.contents.chars().nth(48).is_some() {
        snippet.push('…');
    }
    let galley = painter.layout(
        snippet,
        FontId::proportional(11.5),
        cp.sticky_note_card_ink,
        180.0,
    );
    let tip_size = galley.size() + Vec2::new(12.0, 8.0);
    let right_pos = Pos2::new(badge.max.x + 6.0, badge.min.y);
    let tip_pos = if right_pos.x + tip_size.x > page_screen.max.x - 4.0 {
        Pos2::new(
            (badge.min.x - 6.0 - tip_size.x).max(page_screen.min.x + 4.0),
            badge.min.y,
        )
    } else {
        right_pos
    };
    let tip_rect = Rect::from_min_size(tip_pos, tip_size);
    painter.rect_filled(tip_rect, 5u8, cp.sticky_note_card_bg);
    painter.rect_stroke(
        tip_rect,
        5u8,
        Stroke::new(1.0, cp.sticky_note_card_border),
        StrokeKind::Inside,
    );
    painter.galley(
        tip_pos + Vec2::new(6.0, 4.0),
        galley,
        cp.sticky_note_card_ink,
    );
}

/// Paint a compact collapsed StickyNote icon badge on the canvas using the dedicated Icon track.
pub(crate) fn paint_sticky_note_badge(
    painter: &Painter,
    outer: Rect,
    zoom: f32,
    solid: eframe::egui::Color32,
    cp: CanvasPalette,
) {
    let badge = Rect::from_min_size(outer.min, Vec2::splat((22.0 * zoom).clamp(18.0, 32.0)));
    painter.rect_filled(badge, 4u8, solid);
    painter.rect_stroke(
        badge,
        4u8,
        Stroke::new(1.2, cp.sticky_note_border),
        StrokeKind::Inside,
    );
    glyph(
        painter,
        badge.center(),
        ph::NOTE_PENCIL,
        (14.0 * zoom).clamp(11.0, 20.0),
        cp.sticky_note_ink,
    );
}
