//! Headless test-only inspection & injection helpers on [`RpgApp`].

use super::RpgApp;
use super::jobs::JobOutcome;
use super::modals::PendingClose;
use crate::i18n::Locale;
use crate::tab::DocumentTab;
use crate::theme::{AccentTheme, UiTheme};
use rpg_model::PageIndex;
use rpg_render::RenderTheme;

impl RpgApp {
    pub(crate) fn active_page(&self) -> Option<PageIndex> {
        self.tabs.get(self.active_tab).map(|t| t.current_page)
    }

    pub(crate) fn active_zoom(&self) -> Option<f32> {
        self.tabs.get(self.active_tab).map(|t| t.layout.zoom)
    }

    pub(crate) fn active_search_hits(&self) -> usize {
        self.tabs
            .get(self.active_tab)
            .map_or(0, |t| t.search.hits.len())
    }

    pub(crate) fn set_search_query_and_run(&mut self, query: &str) {
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            tab.search.visible = true;
            tab.search.query = query.to_owned();
            tab.run_search();
        }
    }

    pub(crate) fn set_locale(&mut self, locale: Locale) {
        self.locale = locale;
    }

    pub(crate) fn set_ui_theme(&mut self, theme: UiTheme) {
        self.ui_theme = theme;
        self.ui_theme
            .apply_with_accent(self.accent_theme, &self.ctx);
    }

    pub(crate) fn set_accent_theme(&mut self, accent: AccentTheme) {
        self.accent_theme = accent;
        self.ui_theme
            .apply_with_accent(self.accent_theme, &self.ctx);
    }

    pub(crate) fn set_render_theme(&mut self, theme: RenderTheme) {
        self.render_theme = theme;
        self.scheduler.advance_generation();
    }

    pub(crate) fn active_tab_mut(&mut self) -> Option<&mut DocumentTab> {
        self.tabs.get_mut(self.active_tab)
    }

    pub(crate) fn is_render_idle(&self) -> bool {
        self.scheduler.is_idle() && (self.tabs.is_empty() || self.textures.bytes_used() > 0)
    }

    pub(crate) fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    pub(crate) fn active_tab_title(&self) -> Option<&str> {
        self.tabs.get(self.active_tab).map(|t| t.title.as_str())
    }

    pub(crate) fn has_pending_close(&self) -> bool {
        self.pending_close.is_some()
    }

    pub(crate) fn tab_at(&self, idx: usize) -> Option<&DocumentTab> {
        self.tabs.get(idx)
    }

    pub(crate) fn tab_at_mut(&mut self, idx: usize) -> Option<&mut DocumentTab> {
        self.tabs.get_mut(idx)
    }

    pub(crate) fn set_active_tab_index(&mut self, idx: usize) {
        self.active_tab = idx.min(self.tabs.len().saturating_sub(1));
        self.scheduler.advance_generation();
    }

    pub(crate) fn inject_ocr_event_for_test(&mut self, ev: rpg_ocr::OcrEvent) {
        self.handle_ocr_event(ev);
    }

    pub(crate) fn apply_job_outcome_for_test(&mut self, outcome: JobOutcome) {
        self.apply_job_outcome(outcome);
    }

    pub(crate) fn simulate_pending_close_after_save(
        &mut self,
        target_doc_id: Option<u64>,
        outcome: JobOutcome,
    ) {
        self.pending_close_after_save = Some(match target_doc_id {
            Some(id) => PendingClose::Tab(id),
            None => PendingClose::AppExit,
        });
        self.apply_job_outcome(outcome);
    }

    pub(crate) fn is_allow_app_close(&self) -> bool {
        self.allow_app_close
    }

    pub(crate) fn show_properties_open(&self) -> bool {
        self.show_properties
    }

    pub(crate) fn show_settings_open(&self) -> bool {
        self.show_settings
    }

    pub(crate) fn show_help_open(&self) -> bool {
        self.show_help
    }

    pub(crate) fn palette_open(&self) -> bool {
        self.palette_modal.visible
    }

    pub(crate) fn open_menu_kind(&self) -> Option<crate::commands::MenuKind> {
        self.open_menu.as_ref().map(|m| m.kind.clone())
    }

    pub(crate) fn active_view_mode(&self) -> Option<crate::canvas::layout::ViewMode> {
        self.tabs.get(self.active_tab).map(|t| t.layout.view_mode)
    }

    pub(crate) fn active_view_rotation(&self) -> Option<rpg_model::Rotation> {
        self.tabs
            .get(self.active_tab)
            .map(|t| t.layout.view_rotation)
    }

    pub(crate) fn active_selection_text(&self) -> Option<String> {
        self.tabs
            .get(self.active_tab)
            .and_then(|t| t.selection.as_ref())
            .map(|s| s.text.clone())
    }

    pub(crate) fn last_toast_text(&self) -> Option<&str> {
        self.toast.as_ref().map(|t| t.text.as_str())
    }

    pub(crate) fn open_menu_for_test(&mut self, menu: crate::commands::OpenMenu) {
        self.open_menu = Some(menu);
    }

    pub(crate) fn is_focus_mode(&self) -> bool {
        self.focus_mode
    }

    pub(crate) fn workspace_mode(&self) -> crate::commands::WorkspaceMode {
        self.mode
    }

    pub(crate) fn is_sidebar_open(&self) -> bool {
        self.sidebar_open
    }

    pub(crate) fn recent_count(&self) -> usize {
        self.prefs.data.recent_files.len()
    }

    pub(crate) fn active_find_visible(&self) -> bool {
        self.tabs
            .get(self.active_tab)
            .is_some_and(|t| t.search.visible)
    }

    pub(crate) fn push_recent_for_test(&mut self, path: std::path::PathBuf) {
        self.prefs.data.push_recent(path);
    }

    pub(crate) fn attach_temp_prefs_for_test(&mut self, path: std::path::PathBuf) {
        self.prefs = crate::prefs::PrefsStore::with_path(path);
    }

    pub(crate) fn convert_state_mut(&mut self) -> &mut crate::chrome::ConvertState {
        &mut self.convert_state
    }

    pub(crate) fn security_state_mut(&mut self) -> &mut crate::chrome::SecurityState {
        &mut self.security_state
    }

    pub(crate) fn diff_state_mut(&mut self) -> &mut crate::chrome::DiffState {
        &mut self.diff_state
    }

    pub(crate) fn batch_state_mut(&mut self) -> &mut crate::chrome::BatchState {
        &mut self.batch_state
    }

    pub(crate) fn split_modal_mut(&mut self) -> &mut crate::chrome::SplitPdfModal {
        &mut self.split_modal
    }

    pub(crate) fn crop_modal_mut(&mut self) -> &mut crate::chrome::CropPagesModal {
        &mut self.crop_modal
    }

    pub(crate) fn password_prompt_open(&self) -> bool {
        self.password_prompt.is_some()
    }
}
