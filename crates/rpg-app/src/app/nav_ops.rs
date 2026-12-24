//! Extended reading navigation, tab cycling, selection, clipboard, and document commands ([`NavCmd`]).

use super::RpgApp;
use crate::commands::{NavCmd, SidebarTab};
use crate::tab::ActiveSelection;
use rpg_model::PageIndex;

impl RpgApp {
    pub(super) fn apply_nav_cmd(&mut self, ncmd: NavCmd) {
        match ncmd {
            NavCmd::FirstPage
            | NavCmd::LastPage
            | NavCmd::NavBack
            | NavCmd::NavForward
            | NavCmd::ScrollBy(_, _)
            | NavCmd::SetViewMode(_)
            | NavCmd::RotateView(_) => self.apply_viewport_nav(ncmd),
            NavCmd::SelectAllText => self.select_all_current_page_text(),
            NavCmd::SearchSelectedText => self.search_selected_text(),
            NavCmd::OpenFind => self.open_or_focus_find_bar(),
            NavCmd::CopyText(text) => self.copy_plain_text(text),
            NavCmd::CloseActiveTab => {
                if !self.tabs.is_empty() {
                    self.request_close_tab(self.active_tab);
                }
            }
            NavCmd::NextTab => {
                if self.tabs.len() > 1 {
                    let next = (self.active_tab + 1) % self.tabs.len();
                    self.activate_tab(next);
                    self.request_active_sig_verification(false);
                }
            }
            NavCmd::PrevTab => {
                if self.tabs.len() > 1 {
                    let prev = (self.active_tab + self.tabs.len() - 1) % self.tabs.len();
                    self.activate_tab(prev);
                    self.request_active_sig_verification(false);
                }
            }
            NavCmd::CloseOtherTabs(keep) => self.close_other_tabs(keep),
            NavCmd::FocusAnnotation(id) => self.focus_annotation(id),
            NavCmd::ReloadActiveDocument => self.reload_active_document(false),
            NavCmd::ConfirmReloadActiveDocument => {
                self.confirm_reload = false;
                self.reload_active_document(true);
            }
            NavCmd::SaveDocumentAs => {
                self.pending_close_after_save = None;
                self.pending_close_after_sig_confirm = None;
                self.save_document_dialog(true, false);
            }
            NavCmd::PrintDocument => self.print_active_document(),
        }
    }

    fn apply_viewport_nav(&mut self, ncmd: NavCmd) {
        let Some(tab) = self.tabs.get_mut(self.active_tab) else {
            return;
        };
        let mut moved = true;
        match ncmd {
            NavCmd::FirstPage => tab.jump_to(PageIndex(0), None),
            NavCmd::LastPage => {
                let last = PageIndex(tab.doc.page_count().saturating_sub(1) as u32);
                tab.jump_to(last, None);
            }
            NavCmd::NavBack => moved = tab.nav_back(),
            NavCmd::NavForward => moved = tab.nav_forward(),
            NavCmd::ScrollBy(dx, dy) => {
                let max_x = (tab.layout.content_width - tab.last_canvas_size.x).max(0.0);
                let (min_y, max_y) = tab
                    .layout
                    .vertical_scroll_bounds(tab.current_page, tab.last_canvas_size.y);
                tab.scroll.x = (tab.scroll.x + dx).clamp(0.0, max_x);
                tab.scroll.y = (tab.scroll.y + dy).clamp(min_y, max_y);
            }
            NavCmd::SetViewMode(mode) => tab.set_view_mode(mode),
            NavCmd::RotateView(deg) => tab.rotate_view(deg),
            _ => moved = false,
        }
        if moved {
            self.scheduler.advance_generation();
        }
    }

    /// `Ctrl+F`: open Find bar if hidden, ALWAYS focus & select query, and seed from active selection.
    fn open_or_focus_find_bar(&mut self) {
        let Some(tab) = self.tabs.get_mut(self.active_tab) else {
            return;
        };
        tab.search.visible = true;
        tab.search.focus_requested = true;
        if let Some(sel) = &tab.selection {
            let seeded: String = sel
                .text
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(120)
                .collect();
            if !seeded.is_empty() && seeded != tab.search.query {
                tab.search.query = seeded;
                tab.search.schedule_immediate();
            }
        }
    }

    fn search_selected_text(&mut self) {
        if let Some(tab) = self.tabs.get_mut(self.active_tab)
            && let Some(sel) = &tab.selection
        {
            let q: String = sel
                .text
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(120)
                .collect();
            if !q.is_empty() {
                tab.search.visible = true;
                tab.search.query = q;
                tab.search.schedule_immediate();
            }
        }
    }

    fn focus_annotation(&mut self, id: rpg_model::AnnotId) {
        self.sidebar_open = true;
        self.sidebar_tab = SidebarTab::Annotations;
        if let Some(tab) = self.tabs.get_mut(self.active_tab)
            && let Some(a) = tab.overlay.annotation(id)
        {
            let (page, top) = (a.page, Some((a.rect.y0 - 40.0).max(0.0)));
            tab.selected_annot = Some(id);
            tab.jump_to(page, top);
            self.scheduler.advance_generation();
        }
    }

    fn select_all_current_page_text(&mut self) {
        let Some(tab) = self.tabs.get_mut(self.active_tab) else {
            return;
        };
        if self.mode == crate::commands::WorkspaceMode::Organize {
            let plan_len = tab
                .overlay
                .page_plan()
                .map_or(tab.doc.page_count(), |p| p.len());
            tab.org_selected.clear();
            for i in 0..plan_len {
                tab.org_selected.insert(i);
            }
            return;
        }
        let page = tab.current_page;
        let Some(layer) = tab.page_text(page) else {
            return;
        };
        let Some((start, end)) = rpg_text::page_bounds_anchors(&layer) else {
            return;
        };
        let res = rpg_text::select_range(&layer, start, end);
        if !res.text.is_empty() {
            tab.selection = Some(ActiveSelection {
                start_page: page,
                anchor_start: start,
                last_end: (page, end),
                text: res.text,
                per_page_rects: vec![(page, res.rects)],
            });
        }
    }

    fn copy_plain_text(&mut self, text: String) {
        if text.is_empty() {
            return;
        }
        if self.interactive
            && let Ok(mut cb) = arboard::Clipboard::new()
        {
            let _ = cb.set_text(text.clone());
        }
        self.ctx.copy_text(text);
        self.notify(self.locale.pick("已复制到剪贴板", "Copied to clipboard"));
    }
}
