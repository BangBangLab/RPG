//! Full-canvas virtualized Page Organizer thumbnail grid supporting multi-selection,
//! Shift-range select, drag-and-drop card reordering, external PDF thumbnails,
//! rotation, blank/image/external-PDF insertion, deletion, merge, and extraction.

use crate::canvas::render::RenderEnv;
use crate::chrome::organizer_thumb::paint_entry_thumbnail;
use crate::commands::{Cmd, WorkspaceMode};
use crate::tab::DocumentTab;
use eframe::egui::{self, Color32, Stroke, StrokeKind, Vec2};
use egui_phosphor::regular as ph;
use rpg_model::{PagePlan, PagePlanEntry, PlanSaveKind, Rotation};

#[derive(Clone, Copy)]
struct CardSlot {
    idx: usize,
    total: usize,
    size: Vec2,
    can_assemble: bool,
    encrypted: bool,
}

/// Render the virtualized interactive Page Organizer grid inside the central panel.
pub(crate) fn show_organizer(
    ui: &mut egui::Ui,
    tab: &mut DocumentTab,
    env: &mut RenderEnv<'_>,
) -> Option<Cmd> {
    let mut cmd: Option<Cmd> = None;
    let locale = env.locale;
    let palette = env.palette;
    let encrypted = tab.doc.is_encrypted();
    let can_assemble = tab.doc.security_info().can_assemble();
    let total_orig = tab.doc.page_count();
    let entries: Vec<PagePlanEntry> = tab.overlay.page_plan_mut(total_orig).entries().to_vec();
    let plan_kind = tab
        .overlay
        .page_plan()
        .map_or(PlanSaveKind::Unchanged, PagePlan::save_kind);

    egui::Frame::new()
        .fill(palette.panel_bg)
        .inner_margin(egui::Margin::symmetric(14, 8))
        .stroke(Stroke::new(1.0, palette.border))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.strong(locale.pick("页面组织器", "Page Organizer"));
                ui.separator();
                ui.colored_label(
                    palette.text_muted,
                    format!(
                        "{} {}  |  {} {}",
                        entries.len(),
                        locale.pick("页", "pages"),
                        tab.org_selected.len(),
                        locale.pick("已选", "selected")
                    ),
                );
                let mode_badge = match plan_kind {
                    PlanSaveKind::Unchanged => locale.pick("无结构变更", "Unchanged"),
                    PlanSaveKind::IncrementalOnly => {
                        locale.pick("增量保存（仅旋转/裁剪）", "O(1) Incremental (Rotate/Crop)")
                    }
                    PlanSaveKind::StructuralRewrite => {
                        locale.pick("待保存结构重写", "Pending Structural Rewrite")
                    }
                };
                ui.separator();
                ui.colored_label(palette.accent, mode_badge);
                if encrypted || !can_assemble {
                    ui.separator();
                    let warn = if encrypted {
                        locale.pick(
                            "加密文档仅支持增量旋转/裁剪；结构增删插替请先在「安全」模式解密",
                            "Encrypted PDF: structural insert/delete/reorder requires unlocking in Security studio",
                        )
                    } else {
                        locale.pick(
                            "受保护文档权限禁止页面重组",
                            "Page assembly is restricted by PDF permissions",
                        )
                    };
                    ui.colored_label(Color32::from_rgb(198, 92, 16), warn);
                    if encrypted
                        && ui
                            .small_button(locale.pick("前往解密", "Unlock"))
                            .clicked()
                    {
                        cmd = Some(Cmd::SetWorkspaceMode(WorkspaceMode::Security));
                    }
                }
            });
        });

    ui.add_space(10.0);

    let avail_w = (ui.available_width() - 24.0).max(220.0);
    let card_size = Vec2::new(204.0, 264.0);
    let gap = 16.0f32;
    let cols = ((avail_w + gap) / (card_size.x + gap)).floor().max(1.0) as usize;
    let total_rows = entries.len().div_ceil(cols);
    let mut drop_target: Option<usize> = None;

    // Virtualized row scrolling keeps 2,000-page PDFs at steady 60fps in Organize mode.
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show_rows(ui, card_size.y + gap, total_rows, |ui, row_range| {
            for row in row_range {
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    for col in 0..cols {
                        let idx = row * cols + col;
                        let Some(entry) = entries.get(idx) else {
                            break;
                        };
                        let slot = CardSlot {
                            idx,
                            total: entries.len(),
                            size: card_size,
                            can_assemble,
                            encrypted,
                        };
                        if let Some(c) = show_page_card(ui, tab, slot, entry, env, &mut drop_target)
                        {
                            cmd = Some(c);
                        }
                        ui.add_space(gap);
                    }
                });
                ui.add_space(gap);
            }
        });

    // Commit drag-and-drop card reorder cleanly AFTER all visible cards have been hit-tested.
    if let Some(from_idx) = tab.org_drag_from
        && !ui.input(|i| i.pointer.primary_down())
    {
        if let Some(to_idx) = drop_target
            && to_idx != from_idx
            && can_assemble
            && !encrypted
        {
            cmd = Some(Cmd::MovePage(from_idx, to_idx));
        }
        tab.org_drag_from = None;
    }

    cmd
}

fn show_page_card(
    ui: &mut egui::Ui,
    tab: &mut DocumentTab,
    slot: CardSlot,
    entry: &PagePlanEntry,
    env: &mut RenderEnv<'_>,
    drop_target: &mut Option<usize>,
) -> Option<Cmd> {
    let mut cmd = None;
    let locale = env.locale;
    let palette = env.palette;
    let is_selected = tab.org_selected.contains(&slot.idx);
    let border_col = if is_selected {
        palette.accent
    } else {
        palette.border
    };
    let fill_col = if is_selected {
        palette.accent_soft
    } else {
        palette.panel_bg
    };

    egui::Frame::new()
        .fill(fill_col)
        .corner_radius(8u8)
        .inner_margin(egui::Margin::same(10))
        .stroke(Stroke::new(if is_selected { 2.0 } else { 1.0 }, border_col))
        .show(ui, |ui| {
            let inner_w = slot.size.x - 20.0;
            ui.vertical(|ui| {
                ui.set_width(inner_w);
                ui.set_min_height(slot.size.y - 20.0);

                let thumb_size = Vec2::new(inner_w, 176.0);
                let (thumb_rect, resp) =
                    ui.allocate_exact_size(thumb_size, egui::Sense::click_and_drag());
                if resp.clicked() {
                    let mods = ui.input(|i| i.modifiers);
                    if mods.shift
                        && let Some(anchor) = tab.org_last_clicked
                    {
                        let (lo, hi) = (anchor.min(slot.idx), anchor.max(slot.idx));
                        if !mods.command {
                            tab.org_selected.clear();
                        }
                        for i in lo..=hi {
                            tab.org_selected.insert(i);
                        }
                    } else if mods.command {
                        if !tab.org_selected.remove(&slot.idx) {
                            tab.org_selected.insert(slot.idx);
                        }
                        tab.org_last_clicked = Some(slot.idx);
                    } else {
                        tab.org_selected.clear();
                        tab.org_selected.insert(slot.idx);
                        tab.org_last_clicked = Some(slot.idx);
                    }
                }
                if resp.double_clicked()
                    && let PagePlanEntry::Source { source_page, .. } = entry
                {
                    cmd = Some(Cmd::GoToPage(*source_page, None));
                }

                // Grid-wide drag-and-drop card reordering (immune to egui's drag-hover suppression).
                if resp.drag_started() && slot.can_assemble && !slot.encrypted {
                    tab.org_drag_from = Some(slot.idx);
                }
                if let Some(from_idx) = tab.org_drag_from
                    && from_idx != slot.idx
                    && ui.rect_contains_pointer(thumb_rect)
                {
                    *drop_target = Some(slot.idx);
                    ui.painter().rect_stroke(
                        thumb_rect.expand(3.0),
                        4u8,
                        Stroke::new(2.5, palette.accent),
                        StrokeKind::Outside,
                    );
                }

                paint_entry_thumbnail(ui, tab, entry, thumb_rect, env);
                ui.add_space(8.0);

                ui.horizontal(|ui| {
                    let (caption, rot_badge) = match entry {
                        PagePlanEntry::Source {
                            source_page,
                            extra_rotation,
                            ..
                        } => {
                            let badge = (*extra_rotation != Rotation::Deg0)
                                .then(|| format!("+{}°", extra_rotation.degrees()));
                            let cap = match locale {
                                crate::i18n::Locale::ZhCn => {
                                    format!(
                                        "第 {} 页 · P.{}",
                                        slot.idx + 1,
                                        source_page.to_number()
                                    )
                                }
                                crate::i18n::Locale::En => {
                                    format!("#{} · P.{}", slot.idx + 1, source_page.to_number())
                                }
                            };
                            (cap, badge)
                        }
                        PagePlanEntry::Blank { .. } => (
                            match locale {
                                crate::i18n::Locale::ZhCn => {
                                    format!("第 {} 页 · 空白页", slot.idx + 1)
                                }
                                crate::i18n::Locale::En => format!("#{} · Blank", slot.idx + 1),
                            },
                            None,
                        ),
                        PagePlanEntry::InsertedImage { .. } => (
                            match locale {
                                crate::i18n::Locale::ZhCn => {
                                    format!("第 {} 页 · 图片页", slot.idx + 1)
                                }
                                crate::i18n::Locale::En => format!("#{} · Image", slot.idx + 1),
                            },
                            None,
                        ),
                        PagePlanEntry::ExternalPdfPage {
                            source_page,
                            extra_rotation,
                            ..
                        } => {
                            let badge = (*extra_rotation != Rotation::Deg0)
                                .then(|| format!("+{}°", extra_rotation.degrees()));
                            let cap = match locale {
                                crate::i18n::Locale::ZhCn => {
                                    format!(
                                        "第 {} 页 · 外P.{}",
                                        slot.idx + 1,
                                        source_page.to_number()
                                    )
                                }
                                crate::i18n::Locale::En => {
                                    format!("#{} · Ext P.{}", slot.idx + 1, source_page.to_number())
                                }
                            };
                            (cap, badge)
                        }
                    };
                    ui.strong(caption);
                    if let Some(badge) = rot_badge {
                        ui.colored_label(Color32::from_rgb(208, 108, 22), badge);
                    }
                });

                ui.add_space(4.0);
                let rotatable = slot.can_assemble
                    && matches!(
                        entry,
                        PagePlanEntry::Source { .. } | PagePlanEntry::ExternalPdfPage { .. }
                    );
                let struct_ok = slot.can_assemble && !slot.encrypted;

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    if ui
                        .add_enabled(
                            rotatable,
                            egui::Button::new(ph::ARROW_COUNTER_CLOCKWISE).small(),
                        )
                        .on_hover_text(locale.pick("逆时针旋转 90°", "Rotate 90° CCW"))
                        .clicked()
                    {
                        cmd = Some(Cmd::RotatePage(slot.idx, -90));
                    }
                    if ui
                        .add_enabled(rotatable, egui::Button::new(ph::ARROW_CLOCKWISE).small())
                        .on_hover_text(locale.pick("顺时针旋转 90°", "Rotate 90° CW"))
                        .clicked()
                    {
                        cmd = Some(Cmd::RotatePage(slot.idx, 90));
                    }
                    if ui
                        .add_enabled(
                            struct_ok && slot.idx > 0,
                            egui::Button::new(ph::ARROW_LEFT).small(),
                        )
                        .on_hover_text(locale.pick("前移一页", "Move Earlier"))
                        .clicked()
                    {
                        cmd = Some(Cmd::MovePage(slot.idx, slot.idx - 1));
                    }
                    if ui
                        .add_enabled(
                            struct_ok && slot.idx + 1 < slot.total,
                            egui::Button::new(ph::ARROW_RIGHT).small(),
                        )
                        .on_hover_text(locale.pick("后移一页", "Move Later"))
                        .clicked()
                    {
                        cmd = Some(Cmd::MovePage(slot.idx, slot.idx + 1));
                    }
                    if ui
                        .add_enabled(
                            struct_ok && slot.total > 1,
                            egui::Button::new(ph::TRASH).small(),
                        )
                        .on_hover_text(locale.pick("删除此页", "Delete Page"))
                        .clicked()
                    {
                        cmd = Some(Cmd::DeletePage(slot.idx));
                    }
                });
            });
        });

    cmd
}
