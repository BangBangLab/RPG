//! Dockable left sidebar showing lazy thumbnails, bookmark outline tree,
//! annotations inspector (with inline note editing), and search hits.

use crate::canvas::render::{RenderEnv, ThumbnailSpec, draw_or_enqueue_thumbnail};
use crate::commands::{Cmd, SidebarTab};
use crate::i18n::Locale;
use crate::tab::DocumentTab;
use crate::theme::Palette;
use eframe::egui::{self, Color32, Pos2, Rect, Stroke, StrokeKind, Vec2};
use egui_phosphor::regular as ph;
use rpg_edit::UpdateAnnotationCmd;
use rpg_model::{Annotation, OutlineNode, PageIndex, Rotation};

/// Draw the dockable left navigation sidebar.
pub(crate) fn show_sidebar(
    ui: &mut egui::Ui,
    tab: &mut DocumentTab,
    sidebar_tab: SidebarTab,
    env: &mut RenderEnv<'_>,
) -> Option<Cmd> {
    let mut cmd = None;
    let locale = env.locale;
    let palette = env.palette;

    egui::Panel::left("rpg_sidebar")
        .resizable(true)
        .default_size(252.0)
        .min_size(200.0)
        .max_size(420.0)
        .frame(
            egui::Frame::new()
                .fill(palette.panel_bg)
                .inner_margin(egui::Margin::same(8))
                .stroke(Stroke::new(1.0, palette.border)),
        )
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                for (st, zh, en) in [
                    (SidebarTab::Thumbnails, "缩略图", "Pages"),
                    (SidebarTab::Outline, "目录", "Outline"),
                    (SidebarTab::Annotations, "批注", "Notes"),
                    (SidebarTab::Search, "搜索", "Search"),
                ] {
                    if ui
                        .selectable_label(sidebar_tab == st, locale.pick(zh, en))
                        .clicked()
                    {
                        cmd = Some(Cmd::SetSidebarTab(st));
                    }
                }
            });
            ui.separator();

            match sidebar_tab {
                SidebarTab::Thumbnails => {
                    if let Some(c) = show_thumbnails(ui, tab, env) {
                        cmd = Some(c);
                    }
                }
                SidebarTab::Outline => {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        let outline = tab.doc.outline().to_vec();
                        if outline.is_empty() {
                            ui.colored_label(
                                palette.text_muted,
                                locale.pick("此文档不包含书签目录。", "No outline bookmarks."),
                            );
                        } else {
                            for node in &outline {
                                if let Some(c) = show_outline_node(ui, node) {
                                    cmd = Some(c);
                                }
                            }
                        }
                    });
                }
                SidebarTab::Annotations => {
                    if let Some(c) = show_annotations_list(ui, tab, locale, palette) {
                        cmd = Some(c);
                    }
                }
                SidebarTab::Search => {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        if tab.search.hits.is_empty() {
                            ui.colored_label(
                                palette.text_muted,
                                locale.pick("按 Ctrl+F 搜索全文。", "Press Ctrl+F to search."),
                            );
                        } else {
                            for (idx, hit) in tab.search.hits.iter().enumerate() {
                                let is_cur = idx == tab.search.active_hit;
                                let label = format!("P.{}  {}", hit.page.to_number(), hit.snippet);
                                if ui.selectable_label(is_cur, label).clicked() {
                                    tab.search.active_hit = idx;
                                    let top = hit.rects.first().map(|r| (r.y0 - 40.0).max(0.0));
                                    cmd = Some(Cmd::GoToPage(hit.page, top));
                                }
                            }
                        }
                    });
                }
            }
        });

    cmd
}

fn show_annotations_list(
    ui: &mut egui::Ui,
    tab: &mut DocumentTab,
    locale: Locale,
    palette: Palette,
) -> Option<Cmd> {
    if !tab.overlay.ensure_annotations_batch(&tab.doc, 128) {
        ui.ctx().request_repaint();
    }
    let mut cmd = None;
    let mut list: Vec<Annotation> = tab.overlay.annotations().cloned().collect();
    list.sort_by_key(|a| (a.page, a.id));

    if list.is_empty() {
        ui.colored_label(
            palette.text_muted,
            locale.pick(
                "暂无批注。切换到「批注与脱敏」或在划词后添加批注。",
                "No annotations yet. Switch to Annotate mode or select text.",
            ),
        );
        return None;
    }

    let mut updated: Option<Annotation> = None;

    egui::ScrollArea::vertical().show(ui, |ui| {
        for annot in &list {
            let is_sel = tab.selected_annot == Some(annot.id);
            let dot = Color32::from_rgb(annot.color.r, annot.color.g, annot.color.b);
            egui::Frame::new()
                .fill(if is_sel {
                    palette.accent_soft
                } else {
                    Color32::TRANSPARENT
                })
                .corner_radius(6u8)
                .inner_margin(egui::Margin::same(6))
                .stroke(Stroke::new(
                    1.0,
                    if is_sel {
                        palette.accent
                    } else {
                        palette.border
                    },
                ))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let (dot_r, _) =
                            ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
                        ui.painter().circle_filled(dot_r.center(), 4.5, dot);
                        let header = format!(
                            "P.{} · {}",
                            annot.page.to_number(),
                            locale.annot_kind_label(&annot.kind)
                        );
                        if ui.selectable_label(is_sel, header).clicked() {
                            tab.selected_annot = Some(annot.id);
                            cmd = Some(Cmd::GoToPage(
                                annot.page,
                                Some((annot.rect.y0 - 40.0).max(0.0)),
                            ));
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .small_button(ph::TRASH)
                                .on_hover_text(locale.pick("删除批注", "Delete"))
                                .clicked()
                            {
                                cmd = Some(Cmd::DeleteAnnotation(annot.id));
                            }
                        });
                    });

                    if is_sel && tab.doc.security_info().can_annotate() {
                        let mut body = match &annot.kind {
                            rpg_model::AnnotationKind::FreeText { text, .. } => text.clone(),
                            _ => annot.contents.clone(),
                        };
                        let resp = ui.add(
                            egui::TextEdit::multiline(&mut body)
                                .desired_rows(2)
                                .desired_width(f32::INFINITY)
                                .hint_text(locale.pick("添加批注说明...", "Add comment...")),
                        );
                        if resp.changed() {
                            let mut next = annot.clone();
                            next.contents = body.clone();
                            if let rpg_model::AnnotationKind::FreeText { font_size_pt, .. } =
                                next.kind
                            {
                                next.kind = rpg_model::AnnotationKind::FreeText {
                                    text: body,
                                    font_size_pt,
                                };
                            }
                            updated = Some(next);
                        }
                    } else if !annot.contents.is_empty() {
                        let preview: String = annot.contents.chars().take(48).collect();
                        ui.colored_label(palette.text_muted, preview);
                    }
                });
            ui.add_space(4.0);
        }
    });

    if let Some(next) = updated {
        tab.history
            .execute(Box::new(UpdateAnnotationCmd::new(next)), &mut tab.overlay);
    }

    cmd
}

fn show_thumbnails(ui: &mut egui::Ui, tab: &DocumentTab, env: &mut RenderEnv<'_>) -> Option<Cmd> {
    let mut cmd = None;
    let total = tab.doc.page_count();
    let row_height = 172.0;
    let palette = env.palette;

    egui::ScrollArea::vertical().show_rows(ui, row_height, total, |ui, row_range| {
        for idx in row_range {
            let page = PageIndex(idx as u32);
            let is_cur = page == tab.current_page;
            let (rect, resp) = ui.allocate_exact_size(
                Vec2::new(ui.available_width().max(120.0), row_height - 8.0),
                egui::Sense::click(),
            );
            if resp.clicked() {
                cmd = Some(Cmd::GoToPage(page, None));
            }
            let painter = ui.painter();
            let border_col = if is_cur {
                palette.accent
            } else {
                palette.border
            };
            painter.rect_filled(
                rect,
                4u8,
                if is_cur {
                    palette.accent_soft
                } else {
                    Color32::TRANSPARENT
                },
            );

            if let Ok(pm) = tab.doc.page_metrics(page) {
                let thumb_box = Rect::from_min_max(
                    Pos2::new(rect.min.x + 16.0, rect.min.y + 6.0),
                    Pos2::new(rect.max.x - 16.0, rect.max.y - 24.0),
                );
                let scale = (thumb_box.width() / pm.width_pt.max(1.0))
                    .min(thumb_box.height() / pm.height_pt.max(1.0));
                let draw_rect = Rect::from_center_size(
                    thumb_box.center(),
                    Vec2::new(pm.width_pt * scale, pm.height_pt * scale),
                );
                painter.rect_filled(draw_rect, 1u8, Color32::WHITE);
                draw_or_enqueue_thumbnail(
                    ui,
                    painter,
                    &tab.doc,
                    ThumbnailSpec {
                        page,
                        rect: draw_rect,
                        max_side_px: 160.0,
                        extra_rotation: Rotation::Deg0,
                    },
                    env,
                );
                painter.rect_stroke(
                    draw_rect,
                    0u8,
                    Stroke::new(if is_cur { 2.0 } else { 1.0 }, border_col),
                    StrokeKind::Outside,
                );
            }

            painter.text(
                Pos2::new(rect.center().x, rect.max.y - 10.0),
                egui::Align2::CENTER_CENTER,
                format!("{}", page.to_number()),
                egui::FontId::proportional(12.0),
                if is_cur {
                    palette.accent
                } else {
                    palette.text_muted
                },
            );
        }
    });
    cmd
}

fn show_outline_node(ui: &mut egui::Ui, node: &OutlineNode) -> Option<Cmd> {
    show_outline_node_depth(ui, node, 0)
}

fn show_outline_node_depth(ui: &mut egui::Ui, node: &OutlineNode, depth: usize) -> Option<Cmd> {
    let mut cmd = None;
    if node.children.is_empty() {
        if ui.selectable_label(false, &node.title).clicked()
            && let Some(page) = node.target_page
        {
            cmd = Some(Cmd::GoToPage(page, node.target_y));
        }
    } else {
        egui::CollapsingHeader::new(&node.title)
            .default_open(depth < 2)
            .show(ui, |ui| {
                if let Some(page) = node.target_page
                    && ui
                        .small_button(format!("-> P.{}", page.to_number()))
                        .clicked()
                {
                    cmd = Some(Cmd::GoToPage(page, node.target_y));
                }
                for child in &node.children {
                    if let Some(c) = show_outline_node_depth(ui, child, depth + 1) {
                        cmd = Some(c);
                    }
                }
            });
    }
    cmd
}
