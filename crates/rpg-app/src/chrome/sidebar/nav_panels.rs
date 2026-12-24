//! Sidebar Annotations inspector (cached sorted IDs, push_id scroll stability,
//! read-only guards) and fixed-height virtualized self-drawn Search panel.

use super::SidebarUiState;
use crate::app::{is_ime_busy, is_overlay_active};
use crate::commands::{Cmd, ContextMenuTarget, MenuKind, OpenMenu};
use crate::i18n::Locale;
use crate::tab::DocumentTab;
use crate::theme::{
    Palette, annot_to_color32, bold, disabled_icon_button, font, icon_button, short,
};
use eframe::egui::{self, Color32, CursorIcon, Id, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2};
use egui_phosphor::regular as ph;
use rpg_edit::{AnnotEditKind, UpdateAnnotationCmd};
use rpg_model::{AnnotId, Annotation};

pub(super) fn show_annotations_list(
    ui: &mut Ui,
    tab: &mut DocumentTab,
    ui_state: &mut SidebarUiState,
    locale: Locale,
    t: Palette,
) -> Option<Cmd> {
    if !tab.overlay.ensure_annotations_batch(&tab.doc, 16) {
        ui.ctx().request_repaint();
    }
    let cache_key = (
        tab.doc.doc_id(),
        tab.overlay.revision().0,
        tab.overlay.loaded_annot_page_count(),
    );
    if ui_state.annot_cache_key != cache_key {
        let mut pairs: Vec<(rpg_model::PageIndex, AnnotId)> =
            tab.overlay.annotations().map(|a| (a.page, a.id)).collect();
        pairs.sort_unstable();
        ui_state.annot_sorted_ids = pairs.into_iter().map(|(_, id)| id).collect();
        ui_state.annot_cache_key = cache_key;
    }

    if ui_state.annot_sorted_ids.is_empty() {
        ui.add_space(12.0);
        ui.colored_label(
            t.muted,
            locale.pick("暂无批注，切换到「批注」即可添加", "No annotations yet"),
        );
        return None;
    }

    let mut cmd = None;
    let mut updated: Option<Annotation> = None;
    let mut newly_selected: Option<AnnotId> = None;
    let can_annotate = tab.doc.security_info().can_annotate();
    let cur_selected = tab.selected_annot;

    egui::ScrollArea::vertical()
        .id_salt(("rpg_side_annots", tab.doc.doc_id()))
        .show(ui, |ui| {
            for &id in &ui_state.annot_sorted_ids {
                let Some(annot) = tab.overlay.annotation(id) else {
                    continue;
                };
                let is_sel = cur_selected == Some(id);
                // Stable push_id prevents egui auto-ID shifts across visibility-culling boundaries.
                let (item_cmd, item_sel, item_upd) = ui
                    .push_id(id.0, |ui| {
                        show_annotation_card(ui, annot, is_sel, can_annotate, locale, t)
                    })
                    .inner;
                if let Some(c) = item_cmd {
                    cmd = Some(c);
                }
                if let Some(s) = item_sel {
                    newly_selected = Some(s);
                }
                if let Some(u) = item_upd {
                    updated = Some(u);
                }
                ui.add_space(4.0);
            }
        });

    if let Some(sel) = newly_selected {
        tab.selected_annot = Some(sel);
    }
    if let Some(next) = updated {
        tab.history.execute(
            Box::new(UpdateAnnotationCmd::with_kind(next, AnnotEditKind::Text)),
            &mut tab.overlay,
        );
    }
    cmd
}

fn show_annotation_card(
    ui: &mut Ui,
    annot: &Annotation,
    is_sel: bool,
    can_annotate: bool,
    locale: Locale,
    t: Palette,
) -> (Option<Cmd>, Option<AnnotId>, Option<Annotation>) {
    let mut cmd = None;
    let mut sel = None;
    let mut updated = None;
    if !is_sel {
        let est_h = if annot.contents.is_empty() {
            34.0
        } else {
            54.0
        };
        let est_rect = Rect::from_min_size(ui.cursor().min, Vec2::new(ui.available_width(), est_h));
        if !ui.is_rect_visible(est_rect) {
            ui.allocate_space(Vec2::new(ui.available_width(), est_h));
            return (None, None, None);
        }
    }
    egui::Frame::new()
        .fill(if is_sel {
            t.selected
        } else {
            Color32::TRANSPARENT
        })
        .corner_radius(7u8)
        .inner_margin(egui::Margin::same(6))
        .stroke(Stroke::new(1.0, if is_sel { t.marker } else { t.border }))
        .show(ui, |ui| {
            let (hc, hs) = draw_annot_card_header(ui, annot, is_sel, can_annotate, locale, t);
            cmd = hc;
            sel = hs;
            if is_sel && can_annotate {
                updated = edit_annotation_body(ui, annot, locale);
            } else if !annot.contents.is_empty() {
                let preview: String = annot.contents.chars().take(48).collect();
                ui.colored_label(t.muted, preview);
            }
        });
    (cmd, sel, updated)
}

fn draw_annot_card_header(
    ui: &mut Ui,
    annot: &Annotation,
    is_sel: bool,
    can_annotate: bool,
    locale: Locale,
    t: Palette,
) -> (Option<Cmd>, Option<AnnotId>) {
    let (hdr_r, hdr_resp) =
        ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::click());
    let hdr_resp = hdr_resp.on_hover_cursor(CursorIcon::PointingHand);
    let p = ui.painter();
    p.circle_filled(
        pos2(hdr_r.left() + 6.0, hdr_r.center().y),
        4.5,
        annot_to_color32(annot.color),
    );
    let hdr = format!(
        "P.{} · {}",
        annot.page.to_number(),
        locale.annot_kind_label(&annot.kind)
    );
    let trash_r = Rect::from_center_size(
        pos2(hdr_r.right() - 11.0, hdr_r.center().y),
        vec2(22.0, 22.0),
    );
    short(
        p,
        pos2(hdr_r.left() + 16.0, hdr_r.center().y),
        &hdr,
        if is_sel { bold(12.5) } else { font(12.5) },
        if is_sel { t.accent } else { t.text },
        (trash_r.left() - hdr_r.left() - 20.0).max(20.0),
    );
    let del_clicked = if can_annotate {
        icon_button(
            ui,
            t,
            ("annot_del", annot.id.0),
            trash_r,
            ph::TRASH,
            locale.pick("删除批注", "Delete"),
            false,
        )
    } else {
        disabled_icon_button(
            ui,
            t,
            ("annot_del_dis", annot.id.0),
            trash_r,
            ph::TRASH,
            locale.pick("受保护文档禁止删除批注", "Protected PDF disallows deleting"),
        );
        false
    };
    if del_clicked {
        return (Some(Cmd::DeleteAnnotation(annot.id)), None);
    }
    if hdr_resp.clicked() {
        return (
            Some(Cmd::GoToPage(
                annot.page,
                Some((annot.rect.y0 - 40.0).max(0.0)),
            )),
            Some(annot.id),
        );
    }
    if hdr_resp.secondary_clicked()
        && let Some(pos) = ui.input(|i| i.pointer.interact_pos())
    {
        return (
            Some(Cmd::OpenMenu(OpenMenu {
                kind: MenuKind::Context(ContextMenuTarget::Annotation(annot.id)),
                anchor: pos,
                align_right: false,
            })),
            Some(annot.id),
        );
    }
    (None, None)
}

fn edit_annotation_body(ui: &mut Ui, annot: &Annotation, locale: Locale) -> Option<Annotation> {
    let mut body = match &annot.kind {
        rpg_model::AnnotationKind::FreeText { text, .. } => text.clone(),
        _ => annot.contents.clone(),
    };
    if !ui
        .add(
            egui::TextEdit::multiline(&mut body)
                .id(Id::NULL.with(("rpg_annot_body", annot.id.0)))
                .desired_rows(2)
                .desired_width(f32::INFINITY)
                .hint_text(locale.pick("添加批注说明…", "Add comment…")),
        )
        .changed()
    {
        return None;
    }
    let mut next = annot.clone();
    next.contents = body.clone();
    if let rpg_model::AnnotationKind::FreeText { font_size_pt, .. } = next.kind {
        next.kind = rpg_model::AnnotationKind::FreeText {
            text: body,
            font_size_pt,
        };
    }
    Some(next)
}

pub(super) fn show_search_panel(
    ui: &mut Ui,
    tab: &mut DocumentTab,
    locale: Locale,
    t: Palette,
) -> Option<Cmd> {
    let mut cmd = None;
    let overlay_active = is_overlay_active(ui.ctx());
    let ime_busy = is_ime_busy(ui.ctx());
    ui.add_space(2.0);
    let resp = ui.add(
        egui::TextEdit::singleline(&mut tab.search.query)
            .id(Id::NULL.with(("rpg_side_search_input", tab.doc.doc_id())))
            .desired_width(f32::INFINITY)
            .margin(egui::Margin::symmetric(8, 5))
            .hint_text(locale.pick("在当前文档中搜索…", "Search in document…")),
    );
    if resp.changed() {
        tab.search.schedule_debounced();
    } else if !overlay_active
        && !ime_busy
        && (resp.has_focus() || resp.lost_focus())
        && ui.input(|i| i.key_pressed(egui::Key::Enter))
    {
        if tab.search.query != tab.search.last_executed_query {
            tab.search.schedule_immediate();
        } else {
            let shift = ui.input(|i| i.modifiers.shift);
            cmd = Some(if shift { Cmd::FindPrev } else { Cmd::FindNext });
        }
        resp.request_focus();
    }

    ui.add_space(6.0);
    if tab.search.in_progress {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.colored_label(t.muted, locale.pick("正在搜索…", "Searching…"));
        });
        return cmd;
    }
    if let Some(err) = &tab.search.error {
        ui.colored_label(t.error, err);
        return cmd;
    }
    if tab.search.query.is_empty() {
        ui.colored_label(
            t.muted,
            locale.pick("输入关键词开始搜索", "Type a keyword to search"),
        );
        return cmd;
    }
    if tab.search.hits.is_empty() {
        ui.colored_label(t.muted, locale.pick("未找到匹配内容", "No matches found"));
        return cmd;
    }

    // Strictly fixed-height 28px self-drawn rows keep `show_rows` virtual scrolling exact & O(visible).
    let row_h = 28.0;
    let total = tab.search.hits.len();
    let mut clicked_hit: Option<usize> = None;
    egui::ScrollArea::vertical()
        .id_salt(("rpg_side_search", tab.doc.doc_id()))
        .show_rows(ui, row_h, total, |ui, range| {
            for idx in range {
                if let Some(hit) = tab.search.hits.get(idx)
                    && draw_search_hit_row(ui, hit, idx == tab.search.active_hit, row_h, t)
                {
                    clicked_hit = Some(idx);
                }
            }
        });
    if let Some(idx) = clicked_hit {
        tab.search.active_hit = idx;
        tab.scroll_to_active_search_hit();
    }
    cmd
}

fn draw_search_hit_row(
    ui: &mut Ui,
    hit: &rpg_model::SearchHit,
    is_cur: bool,
    row_h: f32,
    t: Palette,
) -> bool {
    let lbl = format!("P.{}  {}", hit.page.to_number(), hit.snippet);
    let (row, r_resp) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), Sense::click());
    let r_resp = r_resp
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(&hit.snippet);
    if is_cur || r_resp.hovered() {
        ui.painter()
            .rect_filled(row, 6u8, if is_cur { t.selected } else { t.hover });
    }
    if is_cur {
        let bar = Rect::from_center_size(pos2(row.left() + 2.0, row.center().y), vec2(3.0, 13.0));
        ui.painter().rect_filled(bar, 2u8, t.accent);
    }
    short(
        ui.painter(),
        pos2(row.left() + 8.0, row.center().y),
        &lbl,
        if is_cur { bold(12.0) } else { font(12.0) },
        if is_cur { t.accent } else { t.text },
        (row.width() - 14.0).max(20.0),
    );
    r_resp.clicked()
}
