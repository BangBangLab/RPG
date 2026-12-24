//! Single-frame shell layout, overlay rendering, and global input dispatch for [`RpgApp`].

use super::RpgApp;
use super::modals::PendingClose;
use crate::canvas::render::RenderEnv;
use crate::chrome::shell::ShellRects;
use crate::chrome::{
    ContextBarState, HeaderView, MenuContext, SidebarInput, StatusInfo, compute_shell_rects,
    show_active_menu, show_context_bar, show_drag_drop_overlay, show_floating_toast,
    show_focus_exit_button, show_header, show_sidebar, show_status_bar, show_studio_bar,
};
use crate::commands::{Cmd, WorkspaceMode, poll_shortcuts};
use crate::theme::Palette;
use eframe::egui::{self, Id};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const OVERLAY_ACTIVE_KEY: &str = "rpg_overlay_active";
const IME_COMPOSING_KEY: &str = "rpg_ime_composing";
const IME_BUSY_FRAME_KEY: &str = "rpg_ime_busy_frame";

/// Returns `true` when any modal dialog or dropdown popup is currently open above the workspace.
#[must_use]
pub(crate) fn is_overlay_active(ctx: &egui::Context) -> bool {
    ctx.data(|d| {
        d.get_temp::<bool>(Id::NULL.with(OVERLAY_ACTIVE_KEY))
            .unwrap_or(false)
    })
}

/// Returns `true` when CJK/OS IME preedit is active OR committed on the current frame,
/// preventing `Enter`/`Escape`/`Arrow` shortcuts from firing during composition.
#[must_use]
pub(crate) fn is_ime_busy(ctx: &egui::Context) -> bool {
    ctx.data(|d| {
        d.get_temp::<bool>(Id::NULL.with(IME_BUSY_FRAME_KEY))
            .unwrap_or(false)
    })
}

fn update_ime_frame_state(ctx: &egui::Context) {
    let comp_id = Id::NULL.with(IME_COMPOSING_KEY);
    let busy_id = Id::NULL.with(IME_BUSY_FRAME_KEY);
    let was_composing = ctx.data(|d| d.get_temp::<bool>(comp_id).unwrap_or(false));
    let mut composing = was_composing;
    let mut ended_this_frame = false;
    let mut saw_ime_event = false;
    let mut pressed_escape = false;
    ctx.input(|i| {
        pressed_escape = i.key_pressed(egui::Key::Escape);
        for ev in &i.events {
            if let egui::Event::Ime(ime) = ev {
                saw_ime_event = true;
                #[allow(deprecated)]
                match ime {
                    egui::ImeEvent::Preedit { text, .. } => {
                        composing = !text.is_empty();
                        if !composing && was_composing {
                            ended_this_frame = true;
                        }
                    }
                    egui::ImeEvent::Commit(_) => {
                        composing = false;
                        ended_this_frame = true;
                    }
                    egui::ImeEvent::Disabled => {
                        composing = false;
                        if was_composing {
                            ended_this_frame = true;
                        }
                    }
                    _ => {}
                }
            }
        }
    });
    // `egui::Memory::begin_pass` clears `focused_widget` on Escape before `frame()` runs;
    // do not drop `composing` on an Escape frame so active IME suppresses modal dismissal.
    if !saw_ime_event && !pressed_escape && !ctx.egui_wants_keyboard_input() {
        composing = false;
    }
    ctx.data_mut(|d| {
        d.insert_temp(comp_id, composing);
        d.insert_temp(busy_id, composing || ended_this_frame);
    });
}

impl RpgApp {
    /// Single-frame entry point driven by both `eframe::App::ui` and offscreen Harness tests.
    pub fn frame(&mut self, ui: &mut egui::Ui) {
        self.textures.begin_frame();
        update_ime_frame_state(ui.ctx());
        self.poll_background();
        self.sync_window_title(ui.ctx());
        self.handle_frame_inputs(ui);

        let overlay_active = self.any_modal_open() || self.open_menu.is_some();
        let prev_overlay = is_overlay_active(ui.ctx());
        ui.ctx()
            .data_mut(|d| d.insert_temp(Id::NULL.with(OVERLAY_ACTIVE_KEY), overlay_active));
        if overlay_active
            && !prev_overlay
            && let Some(focused) = ui.ctx().memory(|m| m.focused())
        {
            ui.ctx().memory_mut(|m| m.surrender_focus(focused));
        }

        let full = ui.max_rect();
        let palette = self.ui_theme.palette_with_accent(self.accent_theme);
        ui.painter().rect_filled(full, 0u8, palette.paper);

        let has_active_doc = self.tabs.get(self.active_tab).is_some();
        let show_ctx_bar = self.mode.is_toolbox()
            || (has_active_doc
                && matches!(
                    self.mode,
                    WorkspaceMode::Edit
                        | WorkspaceMode::Annotate
                        | WorkspaceMode::Organize
                        | WorkspaceMode::Forms
                ));
        let rects = compute_shell_rects(
            full,
            self.sidebar_open,
            self.sidebar_width,
            self.focus_mode,
            show_ctx_bar,
        );

        let mut frame_cmd = self.render_shell_chrome(ui, full, &rects, palette);
        frame_cmd = self
            .render_central_workspace(ui, rects.workspace, palette)
            .or(frame_cmd);
        frame_cmd = self
            .render_status_or_focus(ui, &rects, overlay_active, palette)
            .or(frame_cmd);

        if let Some(cmd) = frame_cmd {
            self.apply(cmd);
        }

        // Floating overlays: Drag-drop zone, Toast, Popup Menus, Unified Z-Ordered Modals.
        self.render_overlays(ui, full, rects.workspace, palette);
        self.flush_edit_image_decode_queues();

        // Dispatch debounced searches & preference flush AFTER all frame UI/inputs/commands
        // so any keystroke or pref edit during this frame schedules its exact wakeup timer.
        if let Some(wait) = self.dispatch_debounced_searches() {
            ui.ctx()
                .request_repaint_after(wait + Duration::from_millis(16));
        }
        if let Some(wait) = self.prefs.tick_flush() {
            ui.ctx()
                .request_repaint_after(wait + Duration::from_millis(16));
        }
    }

    fn sync_window_title(&mut self, ctx: &egui::Context) {
        let desired = match self.tabs.get(self.active_tab) {
            Some(tab) if tab.overlay.is_dirty() => format!("● {} · RPG", tab.title),
            Some(tab) => format!("{} · RPG", tab.title),
            None => "RPG — Rust PDF Glyph".to_owned(),
        };
        if desired != self.last_window_title {
            self.last_window_title = desired.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(desired));
        }
    }

    fn render_shell_chrome(
        &mut self,
        ui: &mut egui::Ui,
        full: egui::Rect,
        rects: &ShellRects,
        palette: Palette,
    ) -> Option<Cmd> {
        let mut cmd: Option<Cmd> = None;

        if let Some(side_r) = rects.sidebar {
            let mut env = RenderEnv {
                locale: self.locale,
                palette,
                render_theme: self.render_theme,
                scheduler: &self.scheduler,
                textures: &mut self.textures,
            };
            let mut input = SidebarInput {
                tabs: &mut self.tabs,
                active_tab: self.active_tab,
                recent_files: &self.prefs.data.recent_files,
                sidebar_tab: self.sidebar_tab,
                render_theme: self.render_theme,
                locale: self.locale,
                palette,
            };
            let (side_cmd, resized) = show_sidebar(
                ui,
                side_r,
                &mut self.sidebar_ui,
                &mut input,
                &mut env,
                &mut self.sidebar_width,
            );
            if resized {
                self.sync_and_mark_prefs_dirty();
            }
            cmd = side_cmd.or(cmd);
        }

        if let Some(hdr_r) = rects.header {
            let hdr_view = HeaderView {
                active_tab: self.tabs.get(self.active_tab),
                mode: self.mode,
                sidebar_visible: rects.sidebar.is_some(),
                narrow_window: full.width() < crate::chrome::shell::SIDEBAR_MIN_WINDOW_WIDTH,
                find_visible: self
                    .tabs
                    .get(self.active_tab)
                    .is_some_and(|t| t.search.visible),
                locale: self.locale,
                palette,
            };
            cmd = show_header(ui, hdr_r, &hdr_view).or(cmd);
        }

        if let Some(ctx_r) = rects.context_bar {
            if self.mode.is_toolbox() {
                cmd = show_studio_bar(
                    ui,
                    ctx_r,
                    self.mode,
                    !self.tabs.is_empty(),
                    self.locale,
                    palette,
                )
                .or(cmd);
            } else if let Some(tab) = self.tabs.get(self.active_tab) {
                let state = ContextBarState {
                    mode: self.mode,
                    edit_tool: self.edit_tool,
                    form_mode: self.form_mode,
                    form_design_tool: self.form_design_tool,
                    tool: self.tool,
                    annot_color: self.annot_color,
                    stamp_kind: &self.stamp_kind,
                    locale: self.locale,
                    palette,
                };
                cmd = show_context_bar(ui, ctx_r, tab, &state).or(cmd);
            }
        }
        cmd
    }

    fn render_status_or_focus(
        &mut self,
        ui: &mut egui::Ui,
        rects: &ShellRects,
        overlay_active: bool,
        palette: Palette,
    ) -> Option<Cmd> {
        if let Some(st_r) = rects.status {
            let mut page_jump_buf = self
                .tabs
                .get(self.active_tab)
                .map(|t| t.page_jump_input.clone())
                .unwrap_or_default();
            let batch_running = self.batch_state.running.then(|| {
                let done = self
                    .batch_state
                    .items
                    .iter()
                    .filter(|i| {
                        matches!(
                            i.status,
                            rpg_model::BatchItemStatus::Succeeded
                                | rpg_model::BatchItemStatus::Failed(_)
                                | rpg_model::BatchItemStatus::Skipped
                        )
                    })
                    .count();
                (
                    done,
                    self.batch_state
                        .total_items
                        .max(self.batch_state.items.len()),
                )
            });
            let info = StatusInfo {
                locale: self.locale,
                palette,
                ocr_pending: self.ocr_scheduler.pending_len(),
                active_job: self.jobs.status_label(),
                batch_running,
            };
            let st_cmd = show_status_bar(
                ui,
                st_r,
                self.tabs.get(self.active_tab),
                &info,
                &mut page_jump_buf,
            );
            if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                tab.page_jump_input = page_jump_buf;
            }
            st_cmd
        } else {
            show_focus_exit_button(ui, rects.workspace, overlay_active, self.locale, palette)
        }
    }

    fn render_overlays(
        &mut self,
        ui: &egui::Ui,
        full: egui::Rect,
        workspace_rect: egui::Rect,
        palette: Palette,
    ) {
        let hovering_files = !ui.ctx().input(|i| i.raw.hovered_files.is_empty());
        if hovering_files {
            show_drag_drop_overlay(ui, full, self.mode, self.locale, palette);
        }

        if let Some(toast) = &self.toast {
            let remaining = toast.until.saturating_duration_since(Instant::now());
            if !remaining.is_zero() {
                show_floating_toast(ui, workspace_rect, &toast.text, toast.is_error, palette);
                // Schedule a single wakeup at expiry instead of polling every 500ms.
                ui.ctx()
                    .request_repaint_after(remaining + Duration::from_millis(16));
            } else {
                self.toast = None;
            }
        }

        let menu_was_open = self.open_menu.is_some();
        let mctx = MenuContext {
            tabs: &self.tabs,
            active_tab: self.active_tab,
            recent_files: &self.prefs.data.recent_files,
            mode: self.mode,
            auto_ocr: self.auto_ocr,
            show_ocr_overlay: self.show_ocr_overlay,
            focus_mode: self.focus_mode,
            locale: self.locale,
            palette,
        };
        if let Some(cmd) = show_active_menu(ui, full, &mut self.open_menu, &mctx) {
            self.apply(cmd);
        }

        let modal_was_open = menu_was_open || self.any_modal_open();
        if let Some(cmd) = self.show_modals(ui.ctx(), palette) {
            self.apply(cmd);
        }

        if !modal_was_open
            && !is_ime_busy(ui.ctx())
            && ui
                .ctx()
                .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.apply(Cmd::EscapeContext);
        }
    }

    fn any_modal_open(&self) -> bool {
        self.topmost_modal().is_some()
    }

    fn handle_frame_inputs(&mut self, ui: &egui::Ui) {
        if ui.ctx().input(|i| i.viewport().close_requested()) && !self.allow_app_close {
            for tab in &mut self.tabs {
                tab.flush_form_drafts();
            }
            if self.tabs.iter().any(|t| t.overlay.is_dirty()) {
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.open_menu = None;
                self.pending_close = Some(PendingClose::AppExit);
            }
        }

        let dropped: Vec<PathBuf> = ui.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        for path in dropped {
            if self.mode == WorkspaceMode::Batch {
                if !self.batch_state.inputs.contains(&path) {
                    self.batch_state.inputs.push(path);
                }
            } else {
                self.open_path(path, "");
            }
        }

        let text_focused = ui.ctx().egui_wants_keyboard_input()
            || self
                .tabs
                .get(self.active_tab)
                .is_some_and(|t| t.wysiwyg.is_some());
        let suppress_arrows = self.mode == WorkspaceMode::Forms
            && self.form_mode == crate::commands::FormMode::Design
            && self
                .tabs
                .get(self.active_tab)
                .is_some_and(|t| t.selected_form_key.is_some());
        if !self.any_modal_open()
            && self.open_menu.is_none()
            && let Some(cmd) = poll_shortcuts(ui.ctx(), text_focused, suppress_arrows)
        {
            self.apply(cmd);
        }
    }
}
