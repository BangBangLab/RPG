//! Top-level `RpgApp` shell implementing `eframe::App` and single-frame coordination.

mod actions;
mod batch_ops;
mod convert_ops;
mod diff_ops;
mod edit_ops;
mod file_ops;
pub(crate) mod jobs;
mod modals;
mod org_ops;
mod security_ops;
mod workspace;

use crate::canvas::tiles::TexturePool;
use crate::chrome::{
    BatchState, CommandPalette, ConvertState, DiffState, ExternalInsertModal, SecurityState,
    StatusTelemetry, ToolbarState, show_status_bar, show_top_chrome,
};
use crate::commands::{
    EditTool, FormDesignTool, FormMode, PointerTool, SidebarTab, WorkspaceMode, poll_shortcuts,
};
use crate::i18n::Locale;
use crate::tab::DocumentTab;
use crate::theme::{UiTheme, install_fonts};
use diff_ops::DiffPreviewPayload;
use edit_ops::{EditInspectMsg, EditInspectReq, spawn_edit_inspect_worker};
use eframe::egui;
use jobs::AsyncJobRunner;
use modals::PasswordPrompt;
use rpg_io::ResourceLocator;
use rpg_model::{
    AnnotColor, BatchEvent, JobToken, OcrConfig, ResourceLimits, SignatureVerification, StampKind,
};
use rpg_ocr::{OcrEvent, StreamingOcrScheduler};
use rpg_pdf::PdfDocument;
use rpg_render::{RenderScheduler, RenderTheme};
use rpg_security::TrustStore;
use std::path::PathBuf;
use std::sync::{Arc, Weak, mpsc};
use std::time::{Duration, Instant};

#[cfg(test)]
use rpg_model::PageIndex;

type SigVerifyMsg = (
    Weak<PdfDocument>,
    u64,
    Result<Vec<SignatureVerification>, String>,
);

struct Toast {
    text: String,
    until: Instant,
}

/// Main desktop application state for RPG (Rust PDF Glyph).
pub(crate) struct RpgApp {
    pub(super) ctx: egui::Context,
    pub(super) interactive: bool,
    pub(super) limits: ResourceLimits,
    pub(super) locale: Locale,
    pub(super) ui_theme: UiTheme,
    pub(super) render_theme: RenderTheme,
    pub(super) mode: WorkspaceMode,
    pub(super) edit_tool: EditTool,
    pub(super) form_mode: FormMode,
    pub(super) form_design_tool: FormDesignTool,
    pub(super) tool: PointerTool,
    pub(super) annot_color: AnnotColor,
    pub(super) stamp_kind: StampKind,
    pub(super) sidebar_open: bool,
    pub(super) sidebar_tab: SidebarTab,
    pub(super) auto_ocr: bool,
    pub(super) show_ocr_overlay: bool,
    pub(super) tabs: Vec<DocumentTab>,
    pub(super) active_tab: usize,
    pub(super) scheduler: RenderScheduler,
    pub(super) ocr_scheduler: StreamingOcrScheduler,
    pub(super) textures: TexturePool,
    pub(super) jobs: AsyncJobRunner,
    pub(super) convert_state: ConvertState,
    pub(super) security_state: SecurityState,
    pub(super) diff_state: DiffState,
    pub(super) batch_state: BatchState,
    pub(super) batch_token: Option<JobToken>,
    pub(super) batch_rx: Option<mpsc::Receiver<BatchEvent>>,
    diff_preview_tx: mpsc::Sender<DiffPreviewPayload>,
    diff_preview_rx: mpsc::Receiver<DiffPreviewPayload>,
    pub(super) trust_anchor_count: usize,
    pub(super) sig_verify_tx: mpsc::Sender<SigVerifyMsg>,
    pub(super) sig_verify_rx: mpsc::Receiver<SigVerifyMsg>,
    edit_inspect_tx: mpsc::Sender<EditInspectReq>,
    edit_inspect_rx: mpsc::Receiver<EditInspectMsg>,
    pub(super) ext_insert_modal: ExternalInsertModal,
    palette_modal: CommandPalette,
    password_prompt: Option<PasswordPrompt>,
    show_properties: bool,
    confirm_redact: bool,
    pub(super) confirm_signed_save: bool,
    toast: Option<Toast>,
}

impl RpgApp {
    /// Construct the interactive desktop application for `eframe`.
    #[must_use]
    pub fn new(cc: &eframe::CreationContext<'_>, initial_files: Vec<PathBuf>) -> Self {
        let mut app = Self::create(cc.egui_ctx.clone(), true);
        for path in initial_files {
            app.open_path(path, "");
        }
        app
    }

    /// Construct a headless instance for offscreen `egui::Context` Harness tests.
    #[cfg(test)]
    #[must_use]
    pub fn new_headless(ctx: egui::Context) -> Self {
        Self::create(ctx, false)
    }

    fn create(ctx: egui::Context, interactive: bool) -> Self {
        install_fonts(&ctx);
        let ui_theme = UiTheme::Light;
        ui_theme.apply(&ctx);
        let locale = if interactive {
            Locale::detect()
        } else {
            Locale::En
        };
        let limits = ResourceLimits::default();
        let wake_ctx = ctx.clone();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || wake_ctx.request_repaint());
        let scheduler = RenderScheduler::new(limits, 0, Some(Arc::clone(&wake)));
        let ocr_scheduler = StreamingOcrScheduler::new(
            OcrConfig::default(),
            ResourceLocator::new(),
            limits,
            Some(Arc::clone(&wake)),
        );
        let jobs = AsyncJobRunner::new(Arc::clone(&wake));
        let (sig_verify_tx, sig_verify_rx) = mpsc::channel();
        let (diff_preview_tx, diff_preview_rx) = mpsc::channel();
        let (edit_inspect_tx, edit_inspect_rx) = spawn_edit_inspect_worker(wake);

        Self {
            ctx,
            interactive,
            limits,
            locale,
            ui_theme,
            render_theme: RenderTheme::Normal,
            mode: WorkspaceMode::Read,
            edit_tool: EditTool::Select,
            form_mode: FormMode::Fill,
            form_design_tool: FormDesignTool::Select,
            tool: PointerTool::Select,
            annot_color: AnnotColor::HIGHLIGHT_YELLOW,
            stamp_kind: StampKind::Approved,
            sidebar_open: true,
            sidebar_tab: SidebarTab::Thumbnails,
            auto_ocr: true,
            show_ocr_overlay: false,
            tabs: Vec::new(),
            active_tab: 0,
            scheduler,
            ocr_scheduler,
            textures: TexturePool::default(),
            jobs,
            convert_state: ConvertState::default(),
            security_state: SecurityState::default(),
            diff_state: DiffState::default(),
            batch_state: BatchState::default(),
            batch_token: None,
            batch_rx: None,
            diff_preview_tx,
            diff_preview_rx,
            trust_anchor_count: TrustStore::load_default().len(),
            sig_verify_tx,
            sig_verify_rx,
            edit_inspect_tx,
            edit_inspect_rx,
            ext_insert_modal: ExternalInsertModal::default(),
            palette_modal: CommandPalette::default(),
            password_prompt: None,
            show_properties: false,
            confirm_redact: false,
            confirm_signed_save: false,
            toast: None,
        }
    }

    /// Open an already-parsed [`PdfDocument`] (used by tests or synthetic documents).
    pub fn push_document(&mut self, title: String, path: Option<PathBuf>, doc: Arc<PdfDocument>) {
        let wake_ctx = self.ctx.clone();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || wake_ctx.request_repaint());
        let tab = DocumentTab::new(title, path, doc, &self.limits, Some(wake));
        self.tabs.push(tab);
        self.active_tab = self.tabs.len() - 1;
        self.request_active_sig_verification(false);
        self.ctx.request_repaint();
    }

    pub(super) fn notify(&mut self, text: impl Into<String>) {
        self.toast = Some(Toast {
            text: text.into(),
            until: Instant::now() + Duration::from_secs(4),
        });
        self.ctx.request_repaint();
    }

    fn poll_background(&mut self) {
        for resp in self.scheduler.poll_ready() {
            if let Ok(bmp) = resp.result {
                self.textures.upload(&self.ctx, &bmp);
            }
        }
        for event in self.ocr_scheduler.poll_events() {
            match event {
                OcrEvent::Completed(res) => {
                    let page_num = res.page.to_number();
                    let lines = res.layer.lines.len();
                    let ms = res.elapsed_ms;
                    if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                        tab.install_ocr_result(res);
                    }
                    self.notify(format!(
                        "OCR P.{page_num}: {lines} {} ({ms} ms)",
                        self.locale.pick("行已识别", "lines")
                    ));
                }
                OcrEvent::Failed { page, error } => {
                    if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                        tab.ocr_requested.remove(&page);
                        tab.ocr_failed.insert(page, error.clone());
                    }
                    self.notify(format!("OCR P.{}: {error}", page.to_number()));
                }
            }
        }
        if let Some(outcome) = self.jobs.poll() {
            if let Some((doc_weak, rev)) = outcome.clear_dirty {
                for tab in &mut self.tabs {
                    if std::sync::Weak::ptr_eq(&Arc::downgrade(&tab.doc), &doc_weak) {
                        tab.overlay.mark_clean_at(rev);
                    }
                }
            }
            if let Some((doc_weak, rev)) = outcome.clear_redactions {
                for tab in &mut self.tabs {
                    if std::sync::Weak::ptr_eq(&Arc::downgrade(&tab.doc), &doc_weak) {
                        tab.overlay.clear_redactions_if_matching(rev);
                    }
                }
            }
            self.notify(outcome.message);
            if let Some(p12) = outcome.set_p12_path {
                self.security_state.p12_path = Some(p12);
            }
            if let Some(audit) = outcome.pdfa_audit {
                self.convert_state.pdfa_audit_report = Some(audit);
            }
            if let Some((is_a, name, path, doc)) = outcome.diff_doc_loaded {
                if is_a {
                    self.diff_state.doc_a = Some(doc);
                    self.diff_state.doc_a_label = name;
                    self.diff_state.doc_a_path = Some(path);
                } else {
                    self.diff_state.doc_b = Some(doc);
                    self.diff_state.doc_b_label = name;
                    self.diff_state.doc_b_path = Some(path);
                }
                self.diff_state.report = None;
                self.diff_state.requested_preview = None;
            }
            if let Some(diff_rep) = outcome.diff_report {
                self.diff_state.active_slot = diff_rep
                    .pages
                    .iter()
                    .position(|p| p.status != rpg_model::PageDiffStatus::Identical)
                    .unwrap_or(0);
                self.diff_state.report = Some(diff_rep);
                self.diff_state.requested_preview = None;
            }
            if let Some((ext_path, ext_doc)) = outcome.external_pdf_loaded {
                self.ext_insert_modal.set_loaded_source(ext_path, ext_doc);
            }
            if let Some((doc_weak, replace_sel, payload)) = outcome.edit_image_loaded {
                self.apply_loaded_edit_image(doc_weak, replace_sel, payload);
            }
            if let Some((doc_weak, payloads)) = outcome.org_images_loaded {
                self.apply_loaded_org_images(doc_weak, payloads);
            }
            if let Some(path) = outcome.open_pdf {
                let prev_tabs = self.tabs.len();
                self.open_path(path, "");
                if matches!(self.mode, WorkspaceMode::Convert | WorkspaceMode::Security)
                    && self.tabs.len() > prev_tabs
                {
                    self.mode = WorkspaceMode::Read;
                }
            }
        }
        self.poll_signature_verification();
        self.poll_batch_events();
        self.poll_diff_preview();
        self.poll_edit_inspections();
        if let Some(t) = &self.toast
            && Instant::now() >= t.until
        {
            self.toast = None;
        }
    }

    /// Single-frame entry point driven by both `eframe::App::ui` and offscreen Harness tests.
    pub fn frame(&mut self, ui: &mut egui::Ui) {
        self.textures.begin_frame();
        self.poll_background();

        let dropped: Vec<PathBuf> = ui.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        for path in dropped {
            self.open_path(path, "");
        }

        let text_focused = ui.ctx().egui_wants_keyboard_input();
        if !self.palette_modal.visible
            && self.password_prompt.is_none()
            && !self.confirm_redact
            && !self.confirm_signed_save
            && !self.ext_insert_modal.open
            && let Some(cmd) = poll_shortcuts(ui.ctx(), text_focused)
        {
            self.apply(cmd);
        }

        let palette = self.ui_theme.palette();
        let mut page_jump_buf = self
            .tabs
            .get(self.active_tab)
            .map(|t| t.page_jump_input.clone())
            .unwrap_or_default();

        let toolbar_state = ToolbarState {
            tabs: &self.tabs,
            active_tab: self.active_tab,
            locale: self.locale,
            palette,
            ui_theme: self.ui_theme,
            render_theme: self.render_theme,
            mode: self.mode,
            edit_tool: self.edit_tool,
            form_mode: self.form_mode,
            form_design_tool: self.form_design_tool,
            tool: self.tool,
            annot_color: self.annot_color,
            stamp_kind: &self.stamp_kind,
            sidebar_open: self.sidebar_open,
            auto_ocr: self.auto_ocr,
            show_ocr_overlay: self.show_ocr_overlay,
        };
        let (top_cmd, switch_to) = show_top_chrome(ui, &toolbar_state, &mut page_jump_buf);
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            tab.page_jump_input = page_jump_buf;
        }
        if let Some(idx) = switch_to {
            if let Some(prev_tab) = self.tabs.get_mut(self.active_tab) {
                prev_tab.clear_transient_interactions();
            }
            self.active_tab = idx.min(self.tabs.len().saturating_sub(1));
            self.request_active_sig_verification(false);
        }
        if let Some(cmd) = top_cmd {
            self.apply(cmd);
        }

        let stats = self.scheduler.cache().stats();
        let status = StatusTelemetry {
            locale: self.locale,
            palette,
            ocr_pending: self.ocr_scheduler.pending_len(),
            tile_cache_bytes: stats.bytes_used,
            gpu_bytes: self.textures.bytes_used(),
            active_job: self.jobs.status_label(),
            toast: self.toast.as_ref().map(|t| t.text.as_str()),
        };
        show_status_bar(ui, self.tabs.get(self.active_tab), &status);

        let deferred_cmd = self.render_central_workspace(ui, palette);

        if let Some(cmd) = deferred_cmd {
            self.apply(cmd);
        }
        if let Some(cmd) = self.palette_modal.show(ui.ctx(), self.locale, palette) {
            self.apply(cmd);
        }
        if let Some(cmd) = self.show_modals(ui.ctx()) {
            self.apply(cmd);
        }
    }

    #[cfg(test)]
    pub(crate) fn active_page(&self) -> Option<PageIndex> {
        self.tabs.get(self.active_tab).map(|t| t.current_page)
    }

    #[cfg(test)]
    pub(crate) fn active_zoom(&self) -> Option<f32> {
        self.tabs.get(self.active_tab).map(|t| t.layout.zoom)
    }

    #[cfg(test)]
    pub(crate) fn active_search_hits(&self) -> usize {
        self.tabs
            .get(self.active_tab)
            .map_or(0, |t| t.search.hits.len())
    }

    #[cfg(test)]
    pub(crate) fn set_search_query_and_run(&mut self, query: &str) {
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            tab.search.visible = true;
            tab.search.query = query.to_owned();
            tab.run_search();
        }
    }

    #[cfg(test)]
    pub(crate) fn set_locale(&mut self, locale: Locale) {
        self.locale = locale;
    }

    #[cfg(test)]
    pub(crate) fn set_ui_theme(&mut self, theme: UiTheme) {
        self.ui_theme = theme;
        self.ui_theme.apply(&self.ctx);
    }

    #[cfg(test)]
    pub(crate) fn set_render_theme(&mut self, theme: RenderTheme) {
        self.render_theme = theme;
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            let g = tab.bump_generation();
            self.scheduler.set_generation(g);
        }
    }

    #[cfg(test)]
    pub(crate) fn active_tab_mut(&mut self) -> Option<&mut DocumentTab> {
        self.tabs.get_mut(self.active_tab)
    }

    #[cfg(test)]
    pub(crate) fn is_render_idle(&self) -> bool {
        self.scheduler.is_idle() && (self.tabs.is_empty() || self.textures.bytes_used() > 0)
    }
}

impl eframe::App for RpgApp {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.frame(ui);
    }
}
