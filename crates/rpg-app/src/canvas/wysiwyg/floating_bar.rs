//! Minimalist Acrobat Crimson + Rabbit-Markdown anti-occlusion floating formatting
//! toolbar anchored near the active/selected rich-text block without stealing focus.

use super::WysiwygSession;
use super::props_popover::{
    PopoverAnchor, draw_bar_icon_toggle, draw_bar_text_pill, show_text_props_popover,
};
use crate::commands::Cmd;
use crate::i18n::Locale;
use crate::theme::{
    PDF_INK_SWATCHES, Palette, annot_to_color32, bounds, divider_v, glyph, hover, icon_button,
    mono, stroke,
};
use eframe::egui::{self, Align2, Painter, Rect, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use egui_phosphor::regular as ph;
use rpg_edit::EditOpKind;
use rpg_model::{EditableTextBlock, RunStyle, TextAlign, TextFontFamily};
use std::ops::Range;

const BAR_HEIGHT: f32 = 38.0;

/// Outcome of rendering [`show_floating_format_bar`].
pub(crate) struct FloatingBarResult {
    pub bar_rect: Rect,
    pub popover_rect: Option<Rect>,
    pub updated_block: Option<(EditableTextBlock, EditOpKind)>,
    pub command: Option<Cmd>,
    pub keep_editor_focus: bool,
}

struct BarDrawCtx<'a> {
    ui: &'a Ui,
    p: &'a Painter,
    bar_rect: Rect,
    right_limit: f32,
    cy: f32,
    h: f32,
    locale: Locale,
    t: Palette,
}

struct StyleTarget<'a> {
    block: &'a EditableTextBlock,
    next: Option<EditableTextBlock>,
    session: Option<&'a mut WysiwygSession>,
    sel: Range<usize>,
    any_clicked: bool,
}

impl StyleTarget<'_> {
    fn mutate_run<F>(&mut self, mut f: F)
    where
        F: FnMut(&mut RunStyle),
    {
        self.any_clicked = true;
        if let Some(sess) = self.session.as_mut() {
            f(&mut sess.active_style);
            if !self.sel.is_empty() {
                let blk = self.next.get_or_insert_with(|| self.block.clone());
                blk.apply_style_range(self.sel.clone(), f);
            }
        } else {
            let blk = self.next.get_or_insert_with(|| self.block.clone());
            blk.apply_style_range(0..blk.text.len(), f);
        }
    }

    fn set_align(&mut self, align: TextAlign) {
        self.any_clicked = true;
        let current = self.next.as_ref().unwrap_or(self.block).style.align;
        if current != align {
            let blk = self.next.get_or_insert_with(|| self.block.clone());
            blk.style.align = align;
        }
    }
}

/// Draw the anti-occlusion floating WYSIWYG formatting bar (and optional properties popover)
/// for an actively edited OR selected rich-text block.
#[allow(clippy::too_many_arguments)]
pub(crate) fn show_floating_format_bar(
    ui: &mut Ui,
    block: &EditableTextBlock,
    mut session: Option<&mut WysiwygSession>,
    props_open: &mut bool,
    target_sr: Rect,
    canvas_clip: Rect,
    locale: Locale,
    t: Palette,
) -> FloatingBarResult {
    let bar_rect = place_bar_rect(target_sr, canvas_clip, block.has_embedded_non_text);
    let bar_resp = ui.interact(
        bar_rect,
        ui.scope_id().with(("rpg_wysiwyg_fbar", block.id.0)),
        egui::Sense::click_and_drag(),
    );
    let p = ui.painter().with_clip_rect(canvas_clip);
    p.rect_filled(bar_rect.translate(Vec2::new(0.0, 2.0)), 10u8, t.page_shadow);
    p.rect_filled(bar_rect, 10u8, t.panel);
    stroke(&p, bar_rect, 10, t.border);

    let tail_w = if block.has_embedded_non_text {
        92.0
    } else {
        68.0
    };
    let ctx = BarDrawCtx {
        ui,
        p: &p,
        bar_rect,
        right_limit: bar_rect.right() - tail_w,
        cy: bar_rect.top() + 5.0,
        h: 28.0,
        locale,
        t,
    };

    let (sel, style_ref) = match &session {
        Some(s) => (s.selection_range(block.text.len()), s.active_style.clone()),
        None => (0..block.text.len(), block.style_at_byte(0)),
    };
    let mut target = StyleTarget {
        block,
        next: None,
        session: session.as_deref_mut(),
        sel,
        any_clicked: false,
    };
    let mut cx = bar_rect.left() + 6.0;

    draw_family_and_size(&ctx, &mut cx, &style_ref, &mut target);
    draw_biu_group(&ctx, &mut cx, &style_ref, &mut target);
    draw_align_and_swatches(&ctx, &mut cx, &style_ref, &mut target);

    let (command, tail_clicked) = draw_tail_controls(&ctx, block, props_open);
    let bar_clicked =
        target.any_clicked || tail_clicked || bar_resp.clicked() || bar_resp.dragged();

    let mut updated_block = target.next.map(|b| (b, EditOpKind::Formatting));
    let mut popover_rect = None;
    let mut pop_interacted = false;
    if *props_open {
        let base = updated_block.as_ref().map_or(block, |(b, _)| b);
        let pop = show_text_props_popover(
            ui,
            base,
            session,
            PopoverAnchor {
                bar_rect,
                target_sr,
                canvas_clip,
            },
            locale,
            t,
        );
        popover_rect = Some(pop.popover_rect);
        pop_interacted = pop.interacted;
        if pop.updated_block.is_some() {
            updated_block = pop.updated_block;
        }
        if pop.close_requested {
            *props_open = false;
        }
    }

    FloatingBarResult {
        bar_rect,
        popover_rect,
        updated_block,
        command,
        keep_editor_focus: bar_clicked || pop_interacted,
    }
}

fn place_bar_rect(target_sr: Rect, canvas_clip: Rect, has_warn: bool) -> Rect {
    let base_w: f32 = if has_warn { 588.0 } else { 564.0 };
    let bar_w = base_w.min((canvas_clip.width() - 16.0).max(240.0));
    let x = (target_sr.center().x - bar_w * 0.5).clamp(
        canvas_clip.left() + 8.0,
        (canvas_clip.right() - bar_w - 8.0).max(canvas_clip.left() + 8.0),
    );
    let above_y = target_sr.top() - BAR_HEIGHT - 8.0;
    let below_y = target_sr.bottom() + 8.0;
    let y = if above_y >= canvas_clip.top() + 8.0 {
        above_y
    } else if below_y + BAR_HEIGHT <= canvas_clip.bottom() - 8.0 {
        below_y
    } else {
        (canvas_clip.top() + 8.0).min(canvas_clip.bottom() - BAR_HEIGHT - 8.0)
    };
    bounds(x, y, bar_w, BAR_HEIGHT)
}

fn draw_divider(c: &BarDrawCtx<'_>, cx: &mut f32) {
    *cx += 4.0;
    if *cx + 4.0 <= c.right_limit {
        divider_v(
            c.p,
            *cx,
            c.bar_rect.top() + 8.0,
            c.bar_rect.height() - 16.0,
            c.t.border,
        );
    }
    *cx += 5.0;
}

fn draw_family_and_size(
    c: &BarDrawCtx<'_>,
    cx: &mut f32,
    st: &RunStyle,
    tgt: &mut StyleTarget<'_>,
) {
    let fam_label = match (st.family, c.locale) {
        (TextFontFamily::Sans, Locale::ZhCn) => "无衬线",
        (TextFontFamily::Serif, Locale::ZhCn) => "衬线",
        (TextFontFamily::Mono, Locale::ZhCn) => "等宽",
        (fam, Locale::En) => fam.label(),
    };
    if draw_bar_text_pill(
        c.ui,
        c.p,
        c.t,
        "fbar_family",
        bounds(*cx, c.cy, 54.0, c.h),
        fam_label,
        c.locale
            .pick("切换字体族 (无衬线/衬线/等宽)", "Cycle Font Family"),
        false,
    ) {
        let next_fam = match st.family {
            TextFontFamily::Sans => TextFontFamily::Serif,
            TextFontFamily::Serif => TextFontFamily::Mono,
            TextFontFamily::Mono => TextFontFamily::Sans,
        };
        tgt.mutate_run(|s| s.set_family(next_fam));
    }
    *cx += 57.0;

    if icon_button(
        c.ui,
        c.t,
        "fbar_sz_dec",
        bounds(*cx, c.cy, 24.0, c.h),
        ph::MINUS,
        c.locale.pick("减小字号", "Decrease Font Size"),
        false,
    ) {
        let next_sz = (st.font_size_pt - 1.0).clamp(6.0, 144.0);
        if (next_sz - st.font_size_pt).abs() > 1e-3 {
            tgt.mutate_run(|s| s.font_size_pt = next_sz);
        } else {
            tgt.any_clicked = true;
        }
    }
    *cx += 25.0;
    c.p.text(
        bounds(*cx, c.cy, 36.0, c.h).center(),
        Align2::CENTER_CENTER,
        format!("{:.0}pt", st.font_size_pt.round()),
        mono(11.5),
        c.t.text,
    );
    *cx += 37.0;
    if icon_button(
        c.ui,
        c.t,
        "fbar_sz_inc",
        bounds(*cx, c.cy, 24.0, c.h),
        ph::PLUS,
        c.locale.pick("增大字号", "Increase Font Size"),
        false,
    ) {
        let next_sz = (st.font_size_pt + 1.0).clamp(6.0, 144.0);
        if (next_sz - st.font_size_pt).abs() > 1e-3 {
            tgt.mutate_run(|s| s.font_size_pt = next_sz);
        } else {
            tgt.any_clicked = true;
        }
    }
    *cx += 25.0;
    draw_divider(c, cx);
}

fn draw_biu_group(c: &BarDrawCtx<'_>, cx: &mut f32, st: &RunStyle, tgt: &mut StyleTarget<'_>) {
    let items = [
        (
            "fbar_bold",
            ph::TEXT_B,
            c.locale.pick("粗体 (Ctrl+B)", "Bold (Ctrl+B)"),
            st.is_bold(),
            0u8,
        ),
        (
            "fbar_italic",
            ph::TEXT_ITALIC,
            c.locale.pick("斜体 (Ctrl+I)", "Italic (Ctrl+I)"),
            st.italic,
            1u8,
        ),
        (
            "fbar_underline",
            ph::TEXT_UNDERLINE,
            c.locale.pick("下划线 (Ctrl+U)", "Underline (Ctrl+U)"),
            st.underline,
            2u8,
        ),
    ];
    for (id, sym, tip, active, kind) in items {
        let r = bounds(*cx, c.cy, 26.0, c.h);
        if r.right() > c.right_limit {
            break;
        }
        if draw_bar_icon_toggle(c.ui, c.p, c.t, id, r, sym, tip, active) {
            match kind {
                0 => tgt.mutate_run(|s| s.set_bold(!st.is_bold())),
                1 => tgt.mutate_run(|s| s.set_italic(!st.italic)),
                _ => tgt.mutate_run(|s| s.underline = !st.underline),
            }
        }
        *cx += 28.0;
    }
    draw_divider(c, cx);
}

fn draw_align_and_swatches(
    c: &BarDrawCtx<'_>,
    cx: &mut f32,
    st: &RunStyle,
    tgt: &mut StyleTarget<'_>,
) {
    let cur_align = tgt.next.as_ref().unwrap_or(tgt.block).style.align;
    for (idx, (align, sym, zh, en)) in [
        (TextAlign::Left, ph::TEXT_ALIGN_LEFT, "左对齐", "Align Left"),
        (
            TextAlign::Center,
            ph::TEXT_ALIGN_CENTER,
            "居中对齐",
            "Align Center",
        ),
        (
            TextAlign::Right,
            ph::TEXT_ALIGN_RIGHT,
            "右对齐",
            "Align Right",
        ),
        (
            TextAlign::Justify,
            ph::TEXT_ALIGN_JUSTIFY,
            "两端对齐",
            "Justify",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let ar = bounds(*cx, c.cy, 25.0, c.h);
        if ar.right() > c.right_limit {
            break;
        }
        if draw_bar_icon_toggle(
            c.ui,
            c.p,
            c.t,
            ("fbar_align", idx),
            ar,
            sym,
            c.locale.pick(zh, en),
            cur_align == align,
        ) {
            tgt.set_align(align);
        }
        *cx += 26.0;
    }

    if *cx + 28.0 <= c.right_limit {
        draw_divider(c, cx);
        for (idx, swatch) in PDF_INK_SWATCHES.into_iter().enumerate() {
            let sr =
                Rect::from_center_size(pos2(*cx + 9.0, c.bar_rect.center().y), vec2(15.0, 15.0));
            if sr.right() + 5.0 > c.right_limit {
                break;
            }
            let active = st.color == swatch;
            let resp = hover(
                c.ui,
                ("fbar_col", idx),
                sr.expand(3.0),
                c.locale.pick("文字颜色", "Text Color"),
            );
            c.p.rect_filled(sr, 4u8, annot_to_color32(swatch));
            if active {
                // High-contrast separated ring unmistakable on ALL colors including Crimson & Black!
                c.p.rect_stroke(
                    sr.expand(1.0),
                    5u8,
                    Stroke::new(1.5, c.t.panel),
                    StrokeKind::Outside,
                );
                c.p.rect_stroke(
                    sr.expand(2.5),
                    6u8,
                    Stroke::new(1.8, c.t.ink),
                    StrokeKind::Outside,
                );
            } else {
                c.p.rect_stroke(
                    sr,
                    4u8,
                    Stroke::new(1.0, c.t.control_border),
                    StrokeKind::Outside,
                );
            }
            if resp.clicked() {
                if st.color != swatch {
                    tgt.mutate_run(|s| s.color = swatch);
                } else {
                    tgt.any_clicked = true;
                }
            }
            *cx += 21.0;
        }
    }
}

fn draw_tail_controls(
    c: &BarDrawCtx<'_>,
    block: &EditableTextBlock,
    props_open: &mut bool,
) -> (Option<Cmd>, bool) {
    let mut clicked = false;
    let del_r = bounds(c.bar_rect.right() - 32.0, c.cy, 26.0, c.h);
    let more_r = bounds(del_r.left() - 30.0, c.cy, 26.0, c.h);
    let div_x = more_r.left() - 5.0;
    divider_v(
        c.p,
        div_x,
        c.bar_rect.top() + 8.0,
        c.bar_rect.height() - 16.0,
        c.t.border,
    );
    if block.has_embedded_non_text {
        let warn_r = bounds(div_x - 24.0, c.cy, 20.0, c.h);
        let _ = hover(
            c.ui,
            "fbar_emb_warn",
            warn_r,
            c.locale.pick(
                "段落内含图形、线条或公式，已开启保守遮罩保护",
                "Embedded graphics/rules detected; conservative masking active",
            ),
        );
        glyph(c.p, warn_r.center(), ph::WARNING, 15.0, c.t.warn);
    }
    if draw_bar_icon_toggle(
        c.ui,
        c.p,
        c.t,
        "fbar_more",
        more_r,
        ph::SLIDERS_HORIZONTAL,
        c.locale.pick("行距与更多属性", "Leading & More Properties"),
        *props_open,
    ) {
        *props_open = !*props_open;
        clicked = true;
    }
    let command = icon_button(
        c.ui,
        c.t,
        "fbar_delete",
        del_r,
        ph::TRASH,
        c.locale.pick("删除文字块", "Delete Text Block"),
        false,
    )
    .then_some(Cmd::DeleteSelectedEditObject);
    (command, clicked)
}
