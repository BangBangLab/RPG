//! Full-canvas virtualized Page Organizer thumbnail grid supporting multi-selection,
//! Shift-range select, multi-page drag-and-drop card reordering with edge auto-scroll,
//! external PDF thumbnails, rotation, crop indicators, blank/image/external-PDF insertion,
//! deletion, merge, split, and extraction (zero per-frame O(N) plan cloning).

use crate::canvas::render::RenderEnv;
use crate::chrome::organizer_thumb::{
    CardSlot, card_caption, paint_entry_thumbnail, show_card_action_buttons,
};
use crate::commands::{Cmd, ContextMenuTarget, MenuKind, OpenMenu, WorkspaceMode};
use crate::i18n::Locale;
use crate::tab::DocumentTab;
use crate::theme::{bold, divider_h, text_width};
use eframe::egui::{
    self, Align2, Color32, CursorIcon, Id, LayerId, Order, Rect, Stroke, StrokeKind, Vec2,
};
use egui_phosphor::regular as ph;
use rpg_model::{PageIndex, PagePlan, PagePlanEntry, PlanSaveKind, Rotation};

/// Render the virtualized interactive Page Organizer grid inside the central panel.
pub(crate) fn show_organizer(
    ui: &mut egui::Ui,
    tab: &mut DocumentTab,
    env: &mut RenderEnv<'_>,
) -> Option<Cmd> {
    let encrypted = tab.doc.is_encrypted();
    let can_assemble = tab.doc.security_info().can_assemble();
    let total_orig = tab.doc.page_count();
    let total_entries = tab.overlay.page_plan().map_or(total_orig, PagePlan::len);
    let plan_kind = tab
        .overlay
        .page_plan()
        .map_or(PlanSaveKind::Unchanged, PagePlan::save_kind);

    let mut cmd = show_organizer_header(
        ui,
        total_entries,
        tab.org_selected.len(),
        plan_kind,
        encrypted,
        can_assemble,
        env,
    );
    ui.add_space(10.0);

    let avail_w = (ui.available_width() - 40.0).max(220.0);
    let card_size = Vec2::new(204.0, 264.0);
    let gap = 16.0f32;
    let cols = ((avail_w + gap) / (card_size.x + gap)).floor().max(1.0) as usize;
    let total_rows = total_entries.div_ceil(cols);
    let mut drop_target: Option<usize> = None;
    let scroll_bounds = ui.available_rect_before_wrap();

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show_rows(ui, card_size.y + gap, total_rows, |ui, row_range| {
            apply_drag_edge_autoscroll(ui, tab.org_drag_from.is_some(), scroll_bounds);
            let vis_start = row_range.start.saturating_mul(cols).min(total_entries);
            let vis_end = row_range.end.saturating_mul(cols).min(total_entries);
            let visible_entries: Vec<PagePlanEntry> =
                (vis_start..vis_end).map(|i| entry_at(tab, i)).collect();

            for row in row_range {
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    ui.spacing_mut().item_spacing.x = gap;
                    for col in 0..cols {
                        let idx = row * cols + col;
                        let Some(entry) = visible_entries.get(idx.saturating_sub(vis_start)) else {
                            break;
                        };
                        let slot = CardSlot {
                            idx,
                            total: total_entries,
                            size: card_size,
                            can_assemble,
                            encrypted,
                        };
                        if let Some(c) = show_page_card(ui, tab, slot, entry, env, &mut drop_target)
                        {
                            cmd = Some(c);
                        }
                    }
                });
                ui.add_space(gap);
            }
        });

    if let Some(from_idx) = tab.org_drag_from {
        if ui.input(|i| i.pointer.primary_down()) {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            paint_drag_ghost_badge(ui.ctx(), tab.org_selected.len().max(1), env);
        } else {
            if let Some(to_idx) = drop_target
                && can_assemble
                && !encrypted
            {
                if tab.org_selected.len() > 1 {
                    cmd = Some(Cmd::MoveSelectedOrgPages(to_idx));
                } else if to_idx != from_idx {
                    cmd = Some(Cmd::MovePage(from_idx, to_idx));
                }
            }
            tab.org_drag_from = None;
        }
    }
    cmd
}

fn entry_at(tab: &DocumentTab, idx: usize) -> PagePlanEntry {
    if let Some(plan) = tab.overlay.page_plan()
        && let Some(e) = plan.entries().get(idx)
    {
        return e.clone();
    }
    PagePlanEntry::Source {
        source_page: PageIndex(idx as u32),
        extra_rotation: Rotation::Deg0,
        crop_override: None,
    }
}

fn apply_drag_edge_autoscroll(ui: &mut egui::Ui, dragging: bool, scroll_bounds: Rect) {
    if !dragging {
        return;
    }
    let Some(pos) = ui.input(|i| i.pointer.latest_pos()) else {
        return;
    };
    if pos.x < scroll_bounds.left() || pos.x > scroll_bounds.right() {
        return;
    }
    let dt = ui.input(|i| i.stable_dt).clamp(0.004, 0.05);
    let speed = 720.0 * dt;
    let edge = 44.0_f32;
    let delta_y = if pos.y < scroll_bounds.top() + edge && pos.y >= scroll_bounds.top() - 24.0 {
        let ratio = ((scroll_bounds.top() + edge - pos.y) / edge).clamp(0.0, 1.0);
        speed * ratio
    } else if pos.y > scroll_bounds.bottom() - edge && pos.y <= scroll_bounds.bottom() + 24.0 {
        let ratio = ((pos.y - (scroll_bounds.bottom() - edge)) / edge).clamp(0.0, 1.0);
        -speed * ratio
    } else {
        0.0
    };
    if delta_y.abs() > 0.2 {
        ui.scroll_with_delta(Vec2::new(0.0, delta_y));
        ui.ctx().request_repaint();
    }
}

fn paint_drag_ghost_badge(ctx: &egui::Context, count: usize, env: &RenderEnv<'_>) {
    let Some(pos) = ctx.input(|i| i.pointer.latest_pos()) else {
        return;
    };
    let label = match env.locale {
        Locale::ZhCn => format!("{} 移动 {count} 页", ph::FILES),
        Locale::En => format!("{} Moving {count} page(s)", ph::FILES),
    };
    let p = ctx.layer_painter(LayerId::new(
        Order::Tooltip,
        Id::NULL.with("rpg_org_drag_ghost"),
    ));
    let badge_w = (text_width(&p, &label, bold(12.0)) + 20.0).clamp(88.0, 220.0);
    let r = Rect::from_min_size(pos + Vec2::new(14.0, 14.0), Vec2::new(badge_w, 28.0));
    p.rect_filled(r, 6u8, env.palette.button);
    p.text(
        r.center(),
        Align2::CENTER_CENTER,
        label,
        bold(12.0),
        Color32::WHITE,
    );
}

fn show_organizer_header(
    ui: &mut egui::Ui,
    entry_count: usize,
    selected_count: usize,
    plan_kind: PlanSaveKind,
    encrypted: bool,
    can_assemble: bool,
    env: &RenderEnv<'_>,
) -> Option<Cmd> {
    let mut cmd = None;
    let locale = env.locale;
    let palette = env.palette;
    let resp = egui::Frame::new()
        .fill(palette.panel)
        .inner_margin(egui::Margin::symmetric(14, 8))
        .stroke(Stroke::NONE)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.strong(locale.pick("页面组织器", "Page Organizer"));
                ui.separator();
                ui.colored_label(
                    palette.muted,
                    format!(
                        "{entry_count} {}  |  {selected_count} {}",
                        locale.pick("页", "pages"),
                        locale.pick("已选", "selected")
                    ),
                );
                let (mode_color, mode_badge) = match plan_kind {
                    PlanSaveKind::Unchanged => {
                        (palette.muted, locale.pick("无结构变更", "Unchanged"))
                    }
                    PlanSaveKind::IncrementalOnly => (
                        palette.accent,
                        locale.pick("增量保存（仅旋转/裁剪）", "Incremental Save (Rotate/Crop)"),
                    ),
                    PlanSaveKind::StructuralRewrite => (
                        palette.accent,
                        locale.pick("待保存结构重写", "Pending Structural Rewrite"),
                    ),
                };
                ui.separator();
                ui.colored_label(mode_color, mode_badge);
                if encrypted || !can_assemble {
                    ui.separator();
                    let warn = if encrypted {
                        locale.pick(
                            "加密文档仅支持增量旋转/裁剪；结构增删插替请先在「安全」模式解密",
                            "Encrypted PDF: structural edits require unlocking in Security studio",
                        )
                    } else {
                        locale.pick(
                            "受保护文档权限禁止页面重组",
                            "Page assembly is restricted by PDF permissions",
                        )
                    };
                    ui.colored_label(palette.warn, warn);
                    if encrypted && ui.small_button(locale.pick("前往解密", "Unlock")).clicked()
                    {
                        cmd = Some(Cmd::SetWorkspaceMode(WorkspaceMode::Security));
                    }
                }
            });
        });
    divider_h(
        ui.painter(),
        resp.response.rect,
        resp.response.rect.bottom() - 0.5,
        palette.border,
    );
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
    let palette = env.palette;
    let is_selected = tab.org_selected.contains(&slot.idx);
    let border_col = if is_selected {
        palette.accent
    } else {
        palette.border
    };
    let fill_col = if is_selected {
        palette.selected
    } else {
        palette.panel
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
                if let Some(c) =
                    handle_card_thumbnail(ui, tab, slot, entry, inner_w, env, drop_target)
                {
                    cmd = Some(c);
                }
                ui.add_space(8.0);
                let (caption, rot_badge) = card_caption(slot.idx, entry, env.locale);
                ui.horizontal(|ui| {
                    ui.strong(caption);
                    if let Some(badge) = rot_badge {
                        ui.colored_label(palette.warn, badge);
                    }
                });
                ui.add_space(4.0);
                if let Some(c) = show_card_action_buttons(ui, slot, entry, env.locale) {
                    cmd = Some(c);
                }
            });
        });
    cmd
}

fn handle_card_thumbnail(
    ui: &mut egui::Ui,
    tab: &mut DocumentTab,
    slot: CardSlot,
    entry: &PagePlanEntry,
    inner_w: f32,
    env: &mut RenderEnv<'_>,
    drop_target: &mut Option<usize>,
) -> Option<Cmd> {
    let mut cmd = None;
    let (thumb_rect, mut resp) =
        ui.allocate_exact_size(Vec2::new(inner_w, 176.0), egui::Sense::click_and_drag());
    if slot.can_assemble && !slot.encrypted {
        resp = resp.on_hover_cursor(if tab.org_drag_from.is_some() {
            CursorIcon::Grabbing
        } else {
            CursorIcon::Grab
        });
    }
    if resp.clicked() {
        apply_card_selection_click(ui, tab, slot.idx);
    }
    if resp.double_clicked()
        && let PagePlanEntry::Source { source_page, .. } = entry
    {
        cmd = Some(Cmd::GoToPage(*source_page, None));
    }
    if resp.secondary_clicked()
        && let Some(pos) = ui.input(|i| i.pointer.interact_pos())
    {
        if !tab.org_selected.contains(&slot.idx) {
            tab.org_selected.clear();
            tab.org_selected.insert(slot.idx);
        }
        cmd = Some(Cmd::OpenMenu(OpenMenu {
            kind: MenuKind::Context(ContextMenuTarget::PageThumb(slot.idx)),
            anchor: pos,
            align_right: false,
        }));
    }
    if resp.drag_started() && slot.can_assemble && !slot.encrypted {
        if !tab.org_selected.contains(&slot.idx) {
            tab.org_selected.clear();
            tab.org_selected.insert(slot.idx);
            tab.org_last_clicked = Some(slot.idx);
        }
        tab.org_drag_from = Some(slot.idx);
    }
    if let Some(from_idx) = tab.org_drag_from
        && (from_idx != slot.idx && !tab.org_selected.contains(&slot.idx))
        && ui.rect_contains_pointer(thumb_rect)
    {
        *drop_target = Some(slot.idx);
        ui.painter().rect_stroke(
            thumb_rect.expand(3.0),
            4u8,
            Stroke::new(2.5, env.palette.accent),
            StrokeKind::Outside,
        );
    }
    paint_entry_thumbnail(ui, tab, entry, thumb_rect, env);
    cmd
}

fn apply_card_selection_click(ui: &egui::Ui, tab: &mut DocumentTab, idx: usize) {
    let mods = ui.input(|i| i.modifiers);
    if mods.shift
        && let Some(anchor) = tab.org_last_clicked
    {
        let (lo, hi) = (anchor.min(idx), anchor.max(idx));
        if !mods.command {
            tab.org_selected.clear();
        }
        for i in lo..=hi {
            tab.org_selected.insert(i);
        }
    } else if mods.command {
        if !tab.org_selected.remove(&idx) {
            tab.org_selected.insert(idx);
        }
        tab.org_last_clicked = Some(idx);
    } else {
        tab.org_selected.clear();
        tab.org_selected.insert(idx);
        tab.org_last_clicked = Some(idx);
    }
}
