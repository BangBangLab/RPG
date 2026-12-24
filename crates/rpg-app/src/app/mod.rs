//! Top-level `RpgApp` shell implementing `eframe::App` and single-surface frame layout.

mod actions;
mod annot_ops;
mod batch_ops;
mod confirm_modals;
mod convert_ops;
mod diff_ops;
mod diff_worker;
mod edit_ops;
mod edit_worker;
mod file_ops;
mod frame;
pub(crate) mod jobs;
mod modals;
mod nav_ops;
mod org_batch_ops;
mod org_ops;
mod poll;
mod print_watch_ops;
mod properties_modal;
mod save_ops;
mod search_ops;
mod security_ops;
mod studio_actions;
#[cfg(test)]
mod test_api;
mod workspace;

pub(crate) use frame::{is_ime_busy, is_overlay_active};
#[cfg(test)]
pub(crate) use org_ops::scale_image_page_pt;

use crate::canvas::tiles::TexturePool;
use crate::chrome::{
    BatchState, CommandPalette, ConvertState, CropPagesModal, DiffState, ExternalInsertModal,
    SecurityState, SidebarUiState, SplitPdfModal,
};
use crate::commands::{
    EditTool, FormDesignTool, FormMode, OpenMenu, PointerTool, SidebarTab, WorkspaceMode,
};
use crate::i18n::Locale;
use crate::prefs::{LocalePref, PaperThemePref, PrefsStore};
use crate::tab::DocumentTab;
use crate::theme::{AccentTheme, UiTheme, install_fonts};
use diff_worker::{DiffPreviewPayload, DiffPreviewReq, spawn_diff_preview_worker};
use edit_worker::{EditInspectMsg, EditInspectReq, spawn_edit_inspect_worker};
use eframe::egui;
use jobs::AsyncJobRunner;
use modals::{PasswordPrompt, PendingClose};
use print_watch_ops::{StampCheckMsg, StampCheckReq, spawn_stamp_check_worker};
use rpg_io::ResourceLocator;
use rpg_model::{
    AnnotColor, BatchEvent, JobToken, OcrConfig, ResourceLimits, SignatureVerification, StampKind,
};
use rpg_ocr::StreamingOcrScheduler;
use rpg_pdf::PdfDocument;
use rpg_render::{RenderScheduler, RenderTheme};
use rpg_security::TrustStore;
use search_ops::{SearchMsg, SearchReq, spawn_search_worker};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak, mpsc};
use std::time::{Duration, Instant};

type SigVerifyMsg = (
    Weak<PdfDocument>,
    u64,
    Result<Vec<SignatureVerification>, String>,
);

struct Toast {
    text: String,
    is_error: bool,
    until: Instant,
}

/// Main desktop application state for RPG (Rust PDF Glyph).
pub(crate) struct RpgApp {
    pub(super) ctx: egui::Context,
    pub(super) interactive: bool,
    pub(super) limits: ResourceLimits,
    pub(super) prefs: PrefsStore,
    pub(super) locale: Locale,
    pub(super) ui_theme: UiTheme,
    pub(super) accent_theme: AccentTheme,
    pub(super) render_theme: RenderTheme,
    pub(super) mode: WorkspaceMode,
    pub(super) edit_tool: EditTool,
    pub(super) form_mode: FormMode,
    pub(super) form_design_tool: FormDesignTool,
    pub(super) tool: PointerTool,
    pub(super) annot_color: AnnotColor,
    pub(super) stamp_kind: StampKind,
    pub(super) sidebar_open: bool,
    pub(super) sidebar_width: f32,
    pub(super) sidebar_tab: SidebarTab,
    pub(super) sidebar_ui: SidebarUiState,
    pub(super) focus_mode: bool,
    pub(super) open_menu: Option<OpenMenu>,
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
    diff_preview_req_tx: mpsc::Sender<DiffPreviewReq>,
    diff_preview_rx: mpsc::Receiver<DiffPreviewPayload>,
    pub(super) diff_preview_gen: Arc<AtomicU64>,
    pub(super) trust_anchor_count: usize,
    pub(super) sig_verify_tx: mpsc::Sender<SigVerifyMsg>,
    pub(super) sig_verify_rx: mpsc::Receiver<SigVerifyMsg>,
    edit_inspect_tx: mpsc::Sender<EditInspectReq>,
    edit_inspect_rx: mpsc::Receiver<EditInspectMsg>,
    pub(in crate::app) search_tx: mpsc::Sender<SearchReq>,
    pub(in crate::app) search_rx: mpsc::Receiver<SearchMsg>,
    pub(in crate::app) stamp_tx: mpsc::Sender<StampCheckReq>,
    pub(in crate::app) stamp_rx: mpsc::Receiver<StampCheckMsg>,
    pub(super) ext_insert_modal: ExternalInsertModal,
    pub(super) split_modal: SplitPdfModal,
    pub(super) crop_modal: CropPagesModal,
    palette_modal: CommandPalette,
    password_prompt: Option<PasswordPrompt>,
    show_properties: bool,
    show_settings: bool,
    show_help: bool,
    confirm_redact: bool,
    confirm_signed_save: bool,
    confirm_reload: bool,
    pending_close: Option<PendingClose>,
    pending_close_after_save: Option<PendingClose>,
    pending_close_after_sig_confirm: Option<PendingClose>,
    allow_app_close: bool,
    last_window_title: String,
    pub(in crate::app) temp_print_files: Vec<PathBuf>,
    toast: Option<Toast>,
}

impl Drop for RpgApp {
    fn drop(&mut self) {
        if let Some(tok) = &self.batch_token {
            tok.cancel();
        }
        self.diff_preview_gen.fetch_add(1, Ordering::Relaxed);
        self.prefs.flush_now();
        for p in self.temp_print_files.drain(..) {
            let _ = std::fs::remove_file(p);
        }
    }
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

    fn init_prefs(ctx: &egui::Context, interactive: bool) -> (PrefsStore, Locale, RenderTheme) {
        let prefs = if interactive {
            PrefsStore::load_live()
        } else {
            PrefsStore::headless()
        };
        let render_theme = RenderTheme::from(prefs.data.paper_theme);
        let locale = if interactive {
            Locale::from(prefs.data.locale)
        } else {
            Locale::En
        };
        prefs
            .data
            .ui_theme
            .apply_with_accent(prefs.data.accent_theme, ctx);
        (prefs, locale, render_theme)
    }

    fn create(ctx: egui::Context, interactive: bool) -> Self {
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        install_fonts(&ctx);
        let (prefs, locale, render_theme) = Self::init_prefs(&ctx, interactive);
        let ui_theme = prefs.data.ui_theme;
        let accent_theme = prefs.data.accent_theme;
        let sidebar_open = prefs.data.sidebar_open;
        let sidebar_width = prefs.data.sidebar_width;

        let limits = ResourceLimits::default();
        let wake_ctx = ctx.clone();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || wake_ctx.request_repaint());
        let (sig_verify_tx, sig_verify_rx) = mpsc::channel();
        let diff_preview_gen = Arc::new(AtomicU64::new(0));
        let (diff_preview_req_tx, diff_preview_rx) =
            spawn_diff_preview_worker(Arc::clone(&diff_preview_gen), Arc::clone(&wake));
        let (edit_inspect_tx, edit_inspect_rx) = spawn_edit_inspect_worker(Arc::clone(&wake));
        let (search_tx, search_rx) = spawn_search_worker(Arc::clone(&wake));
        let (stamp_tx, stamp_rx) = spawn_stamp_check_worker(Arc::clone(&wake));
        let ocr_scheduler = StreamingOcrScheduler::new(
            OcrConfig::default(),
            ResourceLocator::new(),
            limits,
            Some(Arc::clone(&wake)),
        );

        Self {
            ctx,
            interactive,
            limits,
            prefs,
            locale,
            ui_theme,
            accent_theme,
            render_theme,
            mode: WorkspaceMode::Read,
            edit_tool: EditTool::Select,
            form_mode: FormMode::Fill,
            form_design_tool: FormDesignTool::Select,
            tool: PointerTool::Select,
            annot_color: AnnotColor::HIGHLIGHT_YELLOW,
            stamp_kind: StampKind::Approved,
            sidebar_open,
            sidebar_width,
            sidebar_tab: SidebarTab::Thumbnails,
            sidebar_ui: SidebarUiState::default(),
            focus_mode: false,
            open_menu: None,
            auto_ocr: true,
            show_ocr_overlay: false,
            tabs: Vec::new(),
            active_tab: 0,
            scheduler: RenderScheduler::new(limits, 0, Some(Arc::clone(&wake))),
            ocr_scheduler,
            textures: TexturePool::default(),
            jobs: AsyncJobRunner::new(wake),
            convert_state: ConvertState::default(),
            security_state: SecurityState::default(),
            diff_state: DiffState::default(),
            batch_state: BatchState::default(),
            batch_token: None,
            batch_rx: None,
            diff_preview_req_tx,
            diff_preview_rx,
            diff_preview_gen,
            trust_anchor_count: TrustStore::load_default().len(),
            sig_verify_tx,
            sig_verify_rx,
            edit_inspect_tx,
            edit_inspect_rx,
            search_tx,
            search_rx,
            stamp_tx,
            stamp_rx,
            ext_insert_modal: ExternalInsertModal::default(),
            split_modal: SplitPdfModal::default(),
            crop_modal: CropPagesModal::default(),
            palette_modal: CommandPalette::default(),
            password_prompt: None,
            show_properties: false,
            show_settings: false,
            show_help: false,
            confirm_redact: false,
            confirm_signed_save: false,
            confirm_reload: false,
            pending_close: None,
            pending_close_after_save: None,
            pending_close_after_sig_confirm: None,
            allow_app_close: false,
            last_window_title: String::new(),
            temp_print_files: Vec::new(),
            toast: None,
        }
    }

    /// Open an already-parsed [`PdfDocument`] (used by tests or synthetic documents).
    pub fn push_document(&mut self, title: String, path: Option<PathBuf>, doc: Arc<PdfDocument>) {
        if let Some(prev) = self.tabs.get_mut(self.active_tab) {
            prev.clear_transient_interactions();
        }
        let wake_ctx = self.ctx.clone();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || wake_ctx.request_repaint());
        let tab = DocumentTab::new(title, path, doc, &self.limits, Some(wake));
        let new_doc_id = tab.doc.doc_id();
        self.tabs.push(tab);
        self.active_tab = self.tabs.len() - 1;
        self.convert_state.sync_active_doc(Some(new_doc_id));
        self.scheduler.advance_generation();
        self.request_active_sig_verification(false);
        self.ctx.request_repaint();
    }

    pub(super) fn notify(&mut self, text: impl Into<String>) {
        let msg = text.into();
        let lower = msg.to_ascii_lowercase();
        let is_error = msg.contains("失败")
            || msg.contains("无法")
            || msg.contains("禁止")
            || msg.contains("错误")
            || msg.contains("阻止")
            || lower.contains("failed")
            || lower.contains("error")
            || lower.contains("restricted")
            || lower.contains("blocked");
        self.toast = Some(Toast {
            text: msg,
            is_error,
            until: Instant::now() + Duration::from_secs(4),
        });
        self.ctx.request_repaint();
    }

    pub(super) fn ensure_not_busy(&mut self) -> bool {
        if self.jobs.status_label().is_some() {
            self.notify(
                self.locale
                    .pick("已有后台任务正在执行", "Another background job is running"),
            );
            return false;
        }
        true
    }

    pub(super) fn sync_and_mark_prefs_dirty(&mut self) {
        self.prefs.data.ui_theme = self.ui_theme;
        self.prefs.data.accent_theme = self.accent_theme;
        self.prefs.data.paper_theme = PaperThemePref::from(self.render_theme);
        self.prefs.data.locale = LocalePref::from(self.locale);
        self.prefs.data.sidebar_open = self.sidebar_open;
        self.prefs.data.sidebar_width = self.sidebar_width;
        self.prefs.mark_dirty();
    }
}

impl eframe::App for RpgApp {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.frame(ui);
    }
}
