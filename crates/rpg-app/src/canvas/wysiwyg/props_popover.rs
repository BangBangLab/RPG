//! On-demand lightweight "More Properties" popover for rich text blocks
//! (custom sRGB ink, line-height stepper, source font, geometry, embedded-graphics notice)
//! and compact floating image toolbar (rotate, opacity, replace, delete).
//!
//! Replaces the retired permanent 256px `chrome/edit_ui.rs` right sidebar,
//! giving users 100% canvas width per `DESIGN_SYSTEM.md` §6.3.

use super::WysiwygSession;
use crate::commands::Cmd;
use crate::i18n::Locale;
use crate::theme::{Palette, bounds, divider_v, font, glyph, hover, icon_button, mono, stroke};
use eframe::egui::{self, Align2, Rect, RichText, Ui, UiBuilder, Vec2, vec2};
use egui_phosphor::regular as ph;
use rpg_edit::EditOpKind;
use rpg_model::{AnnotColor, EditableImage, EditableTextBlock};
use std::ops::Range;

/// Placement context for [`show_text_props_popover`].
#[derive(Clone, Copy)]
pub(crate) struct PopoverAnchor {
    pub bar_rect: Rect,
    pub target_sr: Rect,
    pub canvas_clip: Rect,
}

/// Outcome of rendering [`show_text_props_popover`].
pub(crate) struct PropsPopoverResult {
    pub popover_rect: Rect,
    pub updated_block: Option<(EditableTextBlock, EditOpKind)>,
    pub interacted: bool,
    pub close_requested: bool,
}

/// Render the on-demand lightweight "More Properties" popover anchored near `anchor`.
pub(crate) fn show_text_props_popover(
    ui: &mut Ui,
    block: &EditableTextBlock,
    session: Option<&mut WysiwygSession>,
    anchor: PopoverAnchor,
    locale: Locale,
    t: Palette,
) -> PropsPopoverResult {
    let pop_rect = place_popover_rect(anchor, block.has_embedded_non_text);
    let bg_resp = ui.interact(
        pop_rect,
        ui.scope_id().with(("rpg_wysiwyg_props_pop", block.id.0)),
        egui::Sense::click_and_drag(),
    );
    let p = ui.painter().with_clip_rect(anchor.canvas_clip);
    p.rect_filled(pop_rect.translate(vec2(0.0, 2.0)), 10u8, t.page_shadow);
    p.rect_filled(pop_rect, 10u8, t.panel);
    stroke(&p, pop_rect, 10, t.border);

    let mut res = PropsPopoverResult {
        popover_rect: pop_rect,
        updated_block: None,
        interacted: bg_resp.clicked() || bg_resp.dragged(),
        close_requested: false,
    };
    let inner = pop_rect.shrink2(vec2(10.0, 8.0));
    ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
        ui.set_clip_rect(inner);
        draw_props_body(ui, block, session, locale, t, &mut res);
    });
    res
}

fn place_popover_rect(anchor: PopoverAnchor, has_warn: bool) -> Rect {
    let PopoverAnchor {
        bar_rect,
        target_sr,
        canvas_clip,
    } = anchor;
    let pop_w = 248.0_f32.min((canvas_clip.width() - 16.0).max(196.0));
    let pop_h = if has_warn { 148.0 } else { 104.0 };
    let clamp_x = |raw_x: f32| {
        raw_x.clamp(
            canvas_clip.left() + 8.0,
            (canvas_clip.right() - pop_w - 8.0).max(canvas_clip.left() + 8.0),
        )
    };
    let clamp_y = |raw_y: f32| {
        raw_y.clamp(
            canvas_clip.top() + 8.0,
            (canvas_clip.bottom() - pop_h - 8.0).max(canvas_clip.top() + 8.0),
        )
    };
    // Strict anti-occlusion placement: prefer right of active text box, then below it,
    // then above the floating toolbar — never covering the text being edited!
    if target_sr.right() + 10.0 + pop_w <= canvas_clip.right() - 8.0 {
        return bounds(
            target_sr.right() + 10.0,
            clamp_y(target_sr.top()),
            pop_w,
            pop_h,
        );
    }
    if target_sr.bottom() + 8.0 + pop_h <= canvas_clip.bottom() - 8.0 {
        return bounds(
            clamp_x(bar_rect.right() - pop_w),
            target_sr.bottom() + 8.0,
            pop_w,
            pop_h,
        );
    }
    if bar_rect.top() - pop_h - 6.0 >= canvas_clip.top() + 8.0 {
        return bounds(
            clamp_x(bar_rect.right() - pop_w),
            bar_rect.top() - pop_h - 6.0,
            pop_w,
            pop_h,
        );
    }
    bounds(
        clamp_x(bar_rect.right() - pop_w),
        clamp_y(bar_rect.bottom() + 6.0),
        pop_w,
        pop_h,
    )
}

fn draw_props_body(
    ui: &mut Ui,
    block: &EditableTextBlock,
    session: Option<&mut WysiwygSession>,
    locale: Locale,
    t: Palette,
    res: &mut PropsPopoverResult,
) {
    let (sel, active_style) = match &session {
        Some(s) => (s.selection_range(block.text.len()), s.active_style.clone()),
        None => (0..block.text.len(), block.style_at_byte(0)),
    };
    ui.horizontal(|ui| {
        let src = active_style
            .source_base_font
            .as_deref()
            .map(strip_subset_prefix)
            .filter(|s| !s.is_empty());
        let title = if let Some(name) = src {
            format!("{}: {name}", locale.pick("原字体", "Font"))
        } else {
            locale.pick("段落属性", "Paragraph Properties").to_owned()
        };
        ui.label(RichText::new(title).size(11.5).color(t.muted));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add(egui::Button::new(ph::X).frame(false))
                .on_hover_text(locale.pick("关闭属性浮层", "Close properties"))
                .clicked()
            {
                res.close_requested = true;
            }
        });
    });
    ui.add_space(4.0);

    let mut lh = block.style.line_height_ratio;
    let mut rgb = [
        active_style.color.r,
        active_style.color.g,
        active_style.color.b,
    ];
    let mut lh_changed = false;
    let mut col_changed = false;
    ui.horizontal(|ui| {
        ui.label(RichText::new(locale.pick("行距", "Leading")).size(12.0));
        let lh_resp = ui.add(
            egui::DragValue::new(&mut lh)
                .range(1.0..=2.2)
                .speed(0.05)
                .fixed_decimals(2),
        );
        lh_changed = lh_resp.changed();
        res.interacted |= lh_resp.drag_stopped() || lh_resp.lost_focus();
        ui.add_space(10.0);
        ui.label(RichText::new(locale.pick("自定义色", "Ink")).size(12.0));
        let col_resp = ui.color_edit_button_srgb(&mut rgb);
        col_changed = col_resp.changed();
        res.interacted |= col_resp.clicked();
    });

    if lh_changed || col_changed {
        let mut next = block.clone();
        if lh_changed {
            next.style.line_height_ratio = lh.clamp(1.0, 2.2);
        }
        if col_changed {
            let c = AnnotColor::rgba(rgb[0], rgb[1], rgb[2], 255);
            apply_color_mutation(&mut next, session, &sel, c);
        }
        res.updated_block = Some((next, EditOpKind::FormattingDrag));
    }

    ui.add_space(5.0);
    ui.label(
        RichText::new(format!(
            "X:{:.0}  Y:{:.0}  ·  {:.0}×{:.0} pt",
            block.rect.x0,
            block.rect.y0,
            block.rect.width(),
            block.rect.height()
        ))
        .font(mono(11.0))
        .color(t.muted),
    );
    if block.has_embedded_non_text {
        ui.add_space(5.0);
        ui.label(
            RichText::new(format!(
                "{} {}",
                ph::WARNING,
                locale.pick(
                    "检测到段落内含图形、线条或公式，编辑时已开启保守遮罩保护。",
                    "Embedded graphics/rules detected in this paragraph; conservative masking is active.",
                )
            ))
            .size(11.0)
            .color(t.warn),
        );
    }
}

fn apply_color_mutation(
    next: &mut EditableTextBlock,
    session: Option<&mut WysiwygSession>,
    sel: &Range<usize>,
    c: AnnotColor,
) {
    if let Some(s) = session {
        s.active_style.color = c;
        if !sel.is_empty() {
            next.apply_style_range(sel.clone(), |st| st.color = c);
        }
    } else {
        next.apply_style_range(0..next.text.len(), |st| st.color = c);
    }
}

/// Strip a standard 6-uppercase-letter PDF subset prefix (`ABCDEF+TimesNewRoman` -> `TimesNewRoman`).
pub(crate) fn strip_subset_prefix(name: &str) -> &str {
    if let Some((prefix, rest)) = name.split_once('+')
        && prefix.len() == 6
        && prefix.bytes().all(|b| b.is_ascii_uppercase())
        && !rest.is_empty()
    {
        return rest;
    }
    name
}

/// Outcome of rendering [`show_floating_image_bar`].
pub(crate) struct ImageBarResult {
    pub bar_rect: Rect,
    pub updated_image: Option<EditableImage>,
    pub command: Option<Cmd>,
}

/// Compact floating toolbar anchored near a selected [`EditableImage`].
pub(crate) fn show_floating_image_bar(
    ui: &Ui,
    img: &EditableImage,
    target_sr: Rect,
    canvas_clip: Rect,
    locale: Locale,
    t: Palette,
) -> ImageBarResult {
    let bar_rect = place_image_bar_rect(target_sr, canvas_clip);
    let _ = ui.interact(
        bar_rect,
        ui.scope_id().with(("rpg_edit_img_fbar", img.id.0)),
        egui::Sense::click_and_drag(),
    );
    let p = ui.painter().with_clip_rect(canvas_clip);
    p.rect_filled(bar_rect.translate(Vec2::new(0.0, 2.0)), 10u8, t.page_shadow);
    p.rect_filled(bar_rect, 10u8, t.panel);
    stroke(&p, bar_rect, 10, t.border);

    let (cy, h, mut cx) = (bar_rect.top() + 4.0, 28.0, bar_rect.left() + 6.0);
    let mut updated_image = None;
    let mut command = None;

    if icon_button(
        ui,
        t,
        "fimg_rot",
        bounds(cx, cy, 28.0, h),
        ph::ARROW_CLOCKWISE,
        locale.pick("顺时针旋转 90°", "Rotate 90° CW"),
        false,
    ) {
        let mut next = img.clone();
        next.rotation_deg = (next.rotation_deg + 90).rem_euclid(360);
        updated_image = Some(next);
    }
    cx += 30.0;
    divider_v(&p, cx + 2.0, bar_rect.top() + 8.0, 20.0, t.border);
    cx += 8.0;

    if let Some(next_op) = draw_opacity_stepper(ui, &p, cx, cy, h, img.opacity, locale, t) {
        let mut next = img.clone();
        next.opacity = next_op;
        updated_image = Some(next);
    }
    cx += 95.0;
    divider_v(&p, cx + 2.0, bar_rect.top() + 8.0, 20.0, t.border);
    cx += 8.0;

    if icon_button(
        ui,
        t,
        "fimg_replace",
        bounds(cx, cy, 28.0, h),
        ph::ARROWS_CLOCKWISE,
        locale.pick("替换图片…", "Replace Image…"),
        false,
    ) {
        command = Some(Cmd::ReplaceSelectedEditImageDialog);
    }
    let del_r = bounds(bar_rect.right() - 34.0, cy, 28.0, h);
    if del_r.left() >= cx + 30.0
        && icon_button(
            ui,
            t,
            "fimg_delete",
            del_r,
            ph::TRASH,
            locale.pick("删除图像", "Delete Image"),
            false,
        )
    {
        command = Some(Cmd::DeleteSelectedEditObject);
    }

    ImageBarResult {
        bar_rect,
        updated_image,
        command,
    }
}

fn place_image_bar_rect(target_sr: Rect, canvas_clip: Rect) -> Rect {
    let bar_w = 248.0_f32.min((canvas_clip.width() - 16.0).max(180.0));
    let bar_h = 36.0;
    let x = (target_sr.center().x - bar_w * 0.5).clamp(
        canvas_clip.left() + 8.0,
        (canvas_clip.right() - bar_w - 8.0).max(canvas_clip.left() + 8.0),
    );
    let above_y = target_sr.top() - bar_h - 8.0;
    let below_y = target_sr.bottom() + 8.0;
    let y = if above_y >= canvas_clip.top() + 8.0 {
        above_y
    } else if below_y + bar_h <= canvas_clip.bottom() - 8.0 {
        below_y
    } else {
        (canvas_clip.top() + 8.0).min(canvas_clip.bottom() - bar_h - 8.0)
    };
    bounds(x, y, bar_w, bar_h)
}

#[allow(clippy::too_many_arguments)]
fn draw_opacity_stepper(
    ui: &Ui,
    p: &egui::Painter,
    cx: f32,
    cy: f32,
    h: f32,
    opacity: f32,
    locale: Locale,
    t: Palette,
) -> Option<f32> {
    let mut out = None;
    if icon_button(
        ui,
        t,
        "fimg_op_dec",
        bounds(cx, cy, 24.0, h),
        ph::MINUS,
        locale.pick("降低不透明度", "Decrease Opacity"),
        false,
    ) {
        out = Some((opacity - 0.1).clamp(0.1, 1.0));
    }
    p.text(
        bounds(cx + 25.0, cy, 42.0, h).center(),
        Align2::CENTER_CENTER,
        format!("{:.0}%", (opacity * 100.0).round()),
        mono(11.5),
        t.text,
    );
    if icon_button(
        ui,
        t,
        "fimg_op_inc",
        bounds(cx + 68.0, cy, 24.0, h),
        ph::PLUS,
        locale.pick("提高不透明度", "Increase Opacity"),
        false,
    ) {
        out = Some((opacity + 0.1).clamp(0.1, 1.0));
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_bar_text_pill(
    ui: &Ui,
    p: &egui::Painter,
    t: Palette,
    id: &'static str,
    r: Rect,
    text: &str,
    tip: &str,
    active: bool,
) -> bool {
    let resp = hover(ui, id, r, tip);
    if active {
        p.rect_filled(r, 6u8, t.selected);
        stroke(p, r, 6, t.marker);
    } else if resp.hovered() {
        p.rect_filled(r, 6u8, t.hover);
    }
    p.text(
        r.center(),
        Align2::CENTER_CENTER,
        text,
        font(12.5),
        if active {
            t.accent
        } else if resp.hovered() {
            t.ink
        } else {
            t.text
        },
    );
    resp.clicked()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_bar_icon_toggle(
    ui: &Ui,
    p: &egui::Painter,
    t: Palette,
    id: impl std::hash::Hash + std::fmt::Debug,
    r: Rect,
    sym: &str,
    tip: &str,
    active: bool,
) -> bool {
    let resp = hover(ui, id, r, tip);
    if active {
        p.rect_filled(r, 6u8, t.selected);
        stroke(p, r, 6, t.marker);
    } else if resp.hovered() {
        p.rect_filled(r, 6u8, t.hover);
    }
    let fg = if active {
        t.accent
    } else if resp.hovered() {
        t.ink
    } else {
        t.minor
    };
    glyph(p, r.center(), sym, 16.0, fg);
    resp.clicked()
}
