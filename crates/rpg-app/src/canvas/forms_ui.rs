//! Interactive AcroForm widget overlay & read-only fallback painter:
//! - Paper-keyed [`CanvasPalette`] tokens (zero raw `Color32` hues, zero per-frame clones).
//! - Visual reading-order Tab traversal (top-to-bottom, left-to-right).
//! - Zero vanishing AcroForm fields / signed signature seals in Annotate / Edit / Security modes.

use super::forms_widgets::{
    FieldBox, paint_checkbox_visual, paint_radio_visual, paint_signature_visual, show_checkbox,
    show_choice_field, show_radio, show_signature_field, show_text_field,
};
use crate::canvas::layout::page_rect_to_screen_rot;
use crate::commands::{Cmd, WorkspaceMode};
use crate::i18n::Locale;
use crate::tab::DocumentTab;
use crate::theme::{CanvasPalette, Palette};
use eframe::egui::{self, Align2, FontId, Pos2, Rect, Stroke, StrokeKind};
use rpg_edit::{SetFormBatchCmd, SetFormFieldCmd};
use rpg_model::{FormFieldKind, FormWidget, PageIndex, PageMetrics, Rotation};
use rpg_render::RenderTheme;

/// Parameter bundle describing one page's interactive AcroForm overlay geometry.
#[derive(Clone, Copy)]
pub(crate) struct FormOverlayArgs {
    pub page: PageIndex,
    pub metrics: PageMetrics,
    pub view_rotation: Rotation,
    pub page_screen: Rect,
    pub canvas_clip: Rect,
    pub zoom: f32,
    pub highlight_fields: bool,
    pub base_has_native_annots: bool,
    pub block_pointer: bool,
    pub render_theme: RenderTheme,
    pub palette: Palette,
    pub locale: Locale,
}

/// Draw and handle interactive AcroForm fields located on `args.page`, returning any
/// navigation command (e.g. clicking an unsigned signature field opens Security signing).
pub(crate) fn show_page_forms(
    ui: &mut egui::Ui,
    tab: &mut DocumentTab,
    args: FormOverlayArgs,
) -> Option<Cmd> {
    if !tab.overlay.page_has_form_widgets(args.page) {
        return None;
    }
    let can_fill = tab.doc.security_info().can_fill_forms();
    let cp = CanvasPalette::for_render_theme(args.render_theme);
    let fill = if args.highlight_fields {
        cp.form_fill_highlight
    } else {
        cp.form_fill
    };
    let border = if args.highlight_fields {
        cp.canvas_accent
    } else {
        cp.form_border
    };

    let mut acc = FormUpdateAcc::default();
    {
        let mut widgets: Vec<&FormWidget> = tab.overlay.page_form_widgets(args.page);
        // Sort widgets in visual reading order (row-banded top-to-bottom, then left-to-right)
        // so keyboard Tab / Shift+Tab navigation flows naturally across forms.
        widgets.sort_by_key(|w| {
            (
                (w.rect.y0 / 12.0).round() as i32,
                w.rect.x0.round() as i32,
                w.session_key(),
            )
        });
        let painter = ui.painter().with_clip_rect(args.canvas_clip);
        for widget in widgets {
            let screen_r = page_rect_to_screen_rot(
                widget.rect,
                args.metrics.width_pt,
                args.metrics.height_pt,
                args.page_screen,
                args.zoom,
                args.view_rotation,
            );
            if !screen_r.intersects(args.canvas_clip) {
                continue;
            }
            let is_dirty =
                widget.is_new() || tab.overlay.is_form_widget_dirty(widget.session_key());
            let fbox = FieldBox {
                screen_r,
                clip: args.canvas_clip,
                zoom: args.zoom,
                page_h_pt: widget.rect.height(),
                fill,
                border: if widget.required {
                    cp.form_required_border
                } else {
                    border
                },
                read_only: widget.read_only || !can_fill,
                block_pointer: args.block_pointer,
                skip_unfocused_paint: args.base_has_native_annots
                    && !args.highlight_fields
                    && !is_dirty,
                cp,
                palette: args.palette,
                locale: args.locale,
            };
            dispatch_form_widget(ui, &painter, tab, widget, fbox, &mut acc);
        }
    }

    for next in acc.single {
        tab.history
            .execute(Box::new(SetFormFieldCmd::new(next)), &mut tab.overlay);
    }
    for group in acc.batch {
        tab.history
            .execute(Box::new(SetFormBatchCmd::new(group)), &mut tab.overlay);
    }
    acc.cmd
}

/// Non-interactive read-only visual fallback for AcroForm widgets & signed signature seals
/// painted whenever `base_has_native_annots == false` outside `Forms` / `Read` modes
/// (e.g. `Annotate`, `Edit`, `Security`) so switching to `RenderContent::PAGE` never makes
/// form fields or digital signature seals disappear from the page.
pub(crate) fn paint_readonly_page_forms(
    painter: &egui::Painter,
    tab: &DocumentTab,
    args: FormOverlayArgs,
) {
    if !tab.overlay.page_has_form_widgets(args.page) {
        return;
    }
    let cp = CanvasPalette::for_render_theme(args.render_theme);
    let p = painter.with_clip_rect(args.canvas_clip);
    for widget in tab.overlay.page_form_widgets(args.page) {
        let sr = page_rect_to_screen_rot(
            widget.rect,
            args.metrics.width_pt,
            args.metrics.height_pt,
            args.page_screen,
            args.zoom,
            args.view_rotation,
        );
        if !sr.intersects(args.canvas_clip) {
            continue;
        }
        let border = if widget.required {
            cp.form_required_border
        } else {
            cp.form_border
        };
        let font_sz = (widget.rect.height() * args.zoom * 0.54).clamp(9.0, 20.0);
        match &widget.kind {
            FormFieldKind::Checkbox { checked, .. } => {
                paint_checkbox_visual(&p, sr, *checked, cp.form_fill, border, cp);
            }
            FormFieldKind::Radio {
                option_value,
                selected,
                ..
            } => {
                let is_on = selected.as_deref() == Some(option_value.as_str());
                paint_radio_visual(&p, sr, is_on, border, cp);
            }
            FormFieldKind::Text { value, .. } => {
                p.rect_filled(sr, 2u8, cp.form_fill);
                p.rect_stroke(sr, 2u8, Stroke::new(1.0, border), StrokeKind::Inside);
                if !value.is_empty() {
                    let clip_p = p.with_clip_rect(sr.shrink(2.0).intersect(args.canvas_clip));
                    clip_p.text(
                        Pos2::new(sr.min.x + 6.0, sr.center().y),
                        Align2::LEFT_CENTER,
                        value,
                        FontId::proportional(font_sz),
                        cp.form_text_ink,
                    );
                }
            }
            FormFieldKind::Choice { selected, .. } => {
                p.rect_filled(sr, 2u8, cp.form_fill);
                p.rect_stroke(sr, 2u8, Stroke::new(1.0, border), StrokeKind::Inside);
                if let Some(val) = selected.as_deref()
                    && !val.is_empty()
                {
                    let clip_p = p.with_clip_rect(sr.shrink(2.0).intersect(args.canvas_clip));
                    clip_p.text(
                        Pos2::new(sr.min.x + 6.0, sr.center().y),
                        Align2::LEFT_CENTER,
                        val,
                        FontId::proportional(font_sz),
                        cp.form_text_ink,
                    );
                }
            }
            FormFieldKind::SignaturePlaceholder { signed } => {
                paint_signature_visual(&p, sr, &widget.label, *signed, false, cp);
            }
        }
    }
}

#[derive(Default)]
struct FormUpdateAcc {
    single: Vec<FormWidget>,
    batch: Vec<Vec<FormWidget>>,
    cmd: Option<Cmd>,
}

fn dispatch_form_widget(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    tab: &DocumentTab,
    widget: &FormWidget,
    fbox: FieldBox,
    acc: &mut FormUpdateAcc,
) {
    match &widget.kind {
        FormFieldKind::Checkbox { checked, on_state } => {
            if let Some(next) = show_checkbox(ui, painter, widget, fbox, *checked, on_state) {
                acc.single.push(next);
            }
        }
        FormFieldKind::Radio {
            option_value,
            selected,
            options,
        } => {
            if let Some(group) = show_radio(
                ui,
                painter,
                tab,
                widget,
                fbox,
                (option_value, selected, options),
            ) {
                acc.batch.push(group);
            }
        }
        FormFieldKind::Text { .. } => {
            if let Some(next) = show_text_field(ui, painter, widget, fbox) {
                acc.single.push(next);
            }
        }
        FormFieldKind::Choice { .. } => {
            if let Some(next) = show_choice_field(ui, painter, widget, fbox) {
                acc.single.push(next);
            }
        }
        FormFieldKind::SignaturePlaceholder { signed } => {
            if show_signature_field(ui, painter, widget, fbox, *signed) {
                acc.cmd = Some(Cmd::SetWorkspaceMode(WorkspaceMode::Security));
            }
        }
    }
}
