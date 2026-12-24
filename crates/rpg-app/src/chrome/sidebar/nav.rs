//! Left sidebar 4-icon document navigator: PagePlan-synced virtualized Thumbnails,
//! path-keyed Outline (zero per-frame clone, single active highlight, visibility culling),
//! Annotations inspector, and fixed-height virtualized Search panel.

use super::SidebarUiState;
use super::nav_panels::{show_annotations_list, show_search_panel};
use crate::canvas::render::RenderEnv;
use crate::chrome::organizer_thumb::paint_entry_thumbnail;
use crate::commands::{Cmd, ContextMenuTarget, MenuKind, OpenMenu, SidebarTab};
use crate::i18n::Locale;
use crate::tab::DocumentTab;
use crate::theme::{Palette, bold, bounds, divider_h, font, glyph, hover, stroke};
use eframe::egui::{self, Align2, Id, Pos2, Rect, Stroke, StrokeKind, Ui, UiBuilder, Vec2, pos2};
use egui_phosphor::regular as ph;
use rpg_model::{OutlineNode, PageIndex, PagePlanEntry};

pub(super) fn show_nav_panel(
    ui: &mut Ui,
    r: Rect,
    tab: &mut DocumentTab,
    sidebar_tab: SidebarTab,
    ui_state: &mut SidebarUiState,
    env: &mut RenderEnv<'_>,
) -> Option<Cmd> {
    if r.height() < 64.0 {
        return None;
    }
    let t = env.palette;
    let locale = env.locale;
    divider_h(
        ui.painter(),
        r.shrink2(Vec2::new(14.0, 0.0)),
        r.top() + 0.5,
        t.border,
    );

    let mut cmd = show_nav_tabs(
        ui,
        bounds(
            r.left() + 14.0,
            r.top() + 8.0,
            (r.width() - 28.0).max(0.0),
            30.0,
        ),
        sidebar_tab,
        locale,
        t,
    );

    let body = bounds(
        r.left() + 10.0,
        r.top() + 44.0,
        (r.width() - 20.0).max(0.0),
        (r.height() - 48.0).max(0.0),
    );
    ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
        ui.set_clip_rect(body);
        let inner_cmd = match sidebar_tab {
            SidebarTab::Thumbnails => show_thumbnails(ui, tab, env),
            SidebarTab::Outline => show_outline_tree(ui, tab, locale, t),
            SidebarTab::Annotations => show_annotations_list(ui, tab, ui_state, locale, t),
            SidebarTab::Search => show_search_panel(ui, tab, locale, t),
        };
        if let Some(c) = inner_cmd {
            cmd = Some(c);
        }
    });
    cmd
}

fn show_nav_tabs(
    ui: &Ui,
    r: Rect,
    active_tab: SidebarTab,
    locale: Locale,
    t: Palette,
) -> Option<Cmd> {
    let p = ui.painter();
    p.rect_filled(r, 7u8, t.code_bg);
    let items = [
        (
            SidebarTab::Thumbnails,
            ph::SQUARES_FOUR,
            "缩略图",
            "Thumbnails",
        ),
        (SidebarTab::Outline, ph::LIST_BULLETS, "目录大纲", "Outline"),
        (
            SidebarTab::Annotations,
            ph::CHAT_TEXT,
            "批注列表",
            "Annotations",
        ),
        (
            SidebarTab::Search,
            ph::MAGNIFYING_GLASS,
            "全文搜索",
            "Search",
        ),
    ];
    let w = (r.width() - 4.0) / 4.0;
    let mut cmd = None;
    for (i, (st, sym, zh, en)) in items.into_iter().enumerate() {
        let cell = bounds(
            r.left() + 2.0 + i as f32 * w,
            r.top() + 2.0,
            w,
            r.height() - 4.0,
        );
        let active = active_tab == st;
        let resp = hover(ui, ("side_nav_tab", i), cell, locale.pick(zh, en));
        if active {
            p.rect_filled(cell, 5u8, t.panel);
            stroke(p, cell, 5, t.border);
        } else if resp.hovered() {
            p.rect_filled(cell, 5u8, t.hover);
        }
        let fg = if active {
            t.accent
        } else if resp.hovered() {
            t.ink
        } else {
            t.minor
        };
        glyph(p, cell.center(), sym, 16.0, fg);
        if resp.clicked() {
            cmd = Some(Cmd::SetSidebarTab(st));
        }
    }
    cmd
}

fn show_thumbnails(ui: &mut Ui, tab: &mut DocumentTab, env: &mut RenderEnv<'_>) -> Option<Cmd> {
    let mut cmd = None;
    let total_orig = tab.doc.page_count();
    let follow_page = tab.thumb_follow_page.take();
    let (total_rows, follow_slot) = {
        let entries = tab.overlay.page_plan_mut(total_orig).entries();
        let slot = follow_page.and_then(|fp| {
            entries.iter().position(
                |e| matches!(e, PagePlanEntry::Source { source_page, .. } if *source_page == fp),
            )
        });
        (entries.len(), slot)
    };
    let row_height = 158.0;

    let mut scroll = egui::ScrollArea::vertical().id_salt(("rpg_side_thumbs", tab.doc.doc_id()));
    if let Some(slot_idx) = follow_slot {
        let target_y = (slot_idx as f32 * row_height - 32.0).max(0.0);
        scroll = scroll.vertical_scroll_offset(target_y);
    }

    scroll.show_rows(ui, row_height, total_rows, |ui, row_range| {
        let start = row_range.start;
        let visible: Vec<PagePlanEntry> = tab
            .overlay
            .page_plan_mut(total_orig)
            .entries()
            .get(row_range)
            .map(<[PagePlanEntry]>::to_vec)
            .unwrap_or_default();
        for (offset, entry) in visible.iter().enumerate() {
            if let Some(c) = show_thumbnail_row(ui, tab, start + offset, entry, row_height, env) {
                cmd = Some(c);
            }
        }
    });
    cmd
}

fn show_thumbnail_row(
    ui: &mut Ui,
    tab: &mut DocumentTab,
    idx: usize,
    entry: &PagePlanEntry,
    row_height: f32,
    env: &mut RenderEnv<'_>,
) -> Option<Cmd> {
    let mut cmd = None;
    let source_page = match entry {
        PagePlanEntry::Source { source_page, .. } => Some(*source_page),
        _ => None,
    };
    let is_cur = source_page == Some(tab.current_page);
    let t = env.palette;
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(ui.available_width().max(100.0), row_height),
        egui::Sense::click(),
    );
    if resp.clicked()
        && let Some(p) = source_page
    {
        // Clicking an already-visible thumbnail navigates without jolting the thumbnail list.
        cmd = Some(Cmd::GoToPage(p, None));
        tab.thumb_follow_page = None;
    }
    if resp.secondary_clicked()
        && let Some(pos) = ui.input(|i| i.pointer.interact_pos())
    {
        if !tab.org_selected.contains(&idx) {
            tab.org_selected.clear();
            tab.org_selected.insert(idx);
        }
        cmd = Some(Cmd::OpenMenu(OpenMenu {
            kind: MenuKind::Context(ContextMenuTarget::PageThumb(idx)),
            anchor: pos,
            align_right: false,
        }));
    }
    let painter = ui.painter();
    if is_cur || resp.hovered() {
        painter.rect_filled(rect, 7u8, if is_cur { t.selected } else { t.hover });
    }

    let thumb_box = Rect::from_min_max(
        Pos2::new(rect.min.x + 14.0, rect.min.y + 6.0),
        Pos2::new(rect.max.x - 14.0, rect.max.y - 22.0),
    );
    let drawn = paint_entry_thumbnail(ui, tab, entry, thumb_box, env);
    if is_cur {
        ui.painter().rect_stroke(
            drawn.unwrap_or(thumb_box),
            2u8,
            Stroke::new(2.0, t.accent),
            StrokeKind::Outside,
        );
    }

    let caption = match entry {
        PagePlanEntry::Source { .. } => format!("{}", idx + 1),
        PagePlanEntry::Blank { .. } => {
            format!("{} · {}", idx + 1, env.locale.pick("空白", "Blank"))
        }
        PagePlanEntry::InsertedImage { .. } => {
            format!("{} · {}", idx + 1, env.locale.pick("图片", "Img"))
        }
        PagePlanEntry::ExternalPdfPage { .. } => {
            format!("{} · {}", idx + 1, env.locale.pick("外部", "Ext"))
        }
    };
    ui.painter().text(
        Pos2::new(rect.center().x, rect.max.y - 10.0),
        Align2::CENTER_CENTER,
        caption,
        if is_cur { bold(11.5) } else { font(11.5) },
        if is_cur { t.accent } else { t.minor },
    );
    cmd
}

/// Pre-select at most ONE outline path matching `current_page` so multiple entries
/// pointing to the same page never all light up crimson simultaneously.
fn find_active_outline_id(
    nodes: &[OutlineNode],
    parent_id: Id,
    current_page: PageIndex,
) -> Option<Id> {
    for (idx, node) in nodes.iter().enumerate() {
        let id = parent_id.with(idx);
        if node.target_page == Some(current_page) {
            return Some(id);
        }
        if let Some(found) = find_active_outline_id(&node.children, id, current_page) {
            return Some(found);
        }
    }
    None
}

fn show_outline_tree(ui: &mut Ui, tab: &DocumentTab, locale: Locale, t: Palette) -> Option<Cmd> {
    let mut cmd = None;
    let outline = tab.doc.outline();
    let root_id = Id::NULL.with(("rpg_outline", tab.doc.doc_id()));
    let active_id = find_active_outline_id(outline, root_id, tab.current_page);

    egui::ScrollArea::vertical()
        .id_salt(("rpg_side_outline", tab.doc.doc_id()))
        .show(ui, |ui| {
            if outline.is_empty() {
                ui.add_space(12.0);
                ui.colored_label(
                    t.muted,
                    locale.pick("此文档暂无书签目录", "No outline bookmarks"),
                );
            } else {
                for (idx, node) in outline.iter().enumerate() {
                    if let Some(c) = show_outline_node(ui, node, root_id.with(idx), 0, active_id, t)
                    {
                        cmd = Some(c);
                    }
                }
            }
        });
    cmd
}

struct OutlineRowSpec<'a> {
    row: Rect,
    node: &'a OutlineNode,
    id: Id,
    depth: usize,
    is_cur: bool,
    has_children: bool,
    open: bool,
    t: Palette,
}

fn show_outline_node(
    ui: &mut Ui,
    node: &OutlineNode,
    id: Id,
    depth: usize,
    active_id: Option<Id>,
    t: Palette,
) -> Option<Cmd> {
    let mut cmd = None;
    let is_cur = active_id == Some(id);
    let has_children = !node.children.is_empty();
    let mut open = has_children
        && egui::collapsing_header::CollapsingState::load_with_default_open(
            ui.ctx(),
            id,
            depth < 2,
        )
        .is_open();

    let (row, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.0), egui::Sense::hover());
    if ui.is_rect_visible(row) {
        let (row_cmd, toggle_now) = paint_outline_row(
            ui,
            OutlineRowSpec {
                row,
                node,
                id,
                depth,
                is_cur,
                has_children,
                open,
                t,
            },
        );
        cmd = row_cmd;
        if toggle_now {
            open = !open;
            let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(
                ui.ctx(),
                id,
                depth < 2,
            );
            state.set_open(open);
            state.store(ui.ctx());
        }
    }

    if open {
        for (ci, child) in node.children.iter().enumerate() {
            if let Some(c) = show_outline_node(ui, child, id.with(ci), depth + 1, active_id, t) {
                cmd = Some(c);
            }
        }
    }
    cmd
}

fn paint_outline_row(ui: &Ui, s: OutlineRowSpec<'_>) -> (Option<Cmd>, bool) {
    let p = ui.painter();
    let t = s.t;
    // Offset toggle caret +5px clear of the 3px crimson active indicator bar.
    let indent = 5.0 + (s.depth as f32 * 12.0).min(48.0);
    let toggle_r = bounds(s.row.left() + indent, s.row.center().y - 9.0, 18.0, 18.0);
    let label_r = Rect::from_min_max(pos2(toggle_r.right() + 2.0, s.row.top()), s.row.max);

    let row_resp = hover(ui, ("ol_jump", s.id), label_r, &s.node.title);
    if s.is_cur || row_resp.hovered() {
        p.rect_filled(s.row, 6u8, if s.is_cur { t.selected } else { t.hover });
    }
    if s.is_cur {
        let bar = Rect::from_center_size(
            pos2(s.row.left() + 2.0, s.row.center().y),
            Vec2::new(3.0, 13.0),
        );
        p.rect_filled(bar, 2u8, t.accent);
    }

    let mut toggle_now = false;
    if s.has_children {
        let tog_resp = hover(ui, ("ol_tog", s.id), toggle_r, "");
        glyph(
            p,
            toggle_r.center(),
            if s.open {
                ph::CARET_DOWN
            } else {
                ph::CARET_RIGHT
            },
            11.0,
            if tog_resp.hovered() { t.ink } else { t.minor },
        );
        if tog_resp.clicked() {
            toggle_now = true;
        }
    }

    crate::theme::short(
        p,
        pos2(label_r.left() + 2.0, s.row.center().y),
        &s.node.title,
        if s.is_cur { bold(12.5) } else { font(12.5) },
        if s.is_cur { t.accent } else { t.text },
        (label_r.width() - 6.0).max(16.0),
    );
    let mut cmd = None;
    if row_resp.clicked() {
        if let Some(page) = s.node.target_page {
            cmd = Some(Cmd::GoToPage(page, s.node.target_y));
        } else if s.has_children {
            toggle_now = true;
        }
    }
    if row_resp.secondary_clicked()
        && let Some(pos) = ui.input(|i| i.pointer.interact_pos())
    {
        cmd = Some(Cmd::OpenMenu(OpenMenu {
            kind: MenuKind::Context(ContextMenuTarget::OutlineNode {
                page: s.node.target_page,
                top_y: s.node.target_y,
            }),
            anchor: pos,
            align_right: false,
        }));
    }
    (cmd, toggle_now)
}
