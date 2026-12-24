//! Per-tab open PDF document session state (rendering, selection, async search,
//! navigation history, annotations, AcroForms, organizer, OCR overlay, and undo history).
//! Navigation, zoom, rotation, OCR, and search methods live in [`crate::tab_nav`].

use crate::canvas::form_atomic::flush_tab_form_drafts;
use crate::canvas::layout::VirtualLayout;
use crate::canvas::wysiwyg::WysiwygSession;
use eframe::egui::{ColorImage, TextureHandle, Vec2};
use lru::LruCache;
use rpg_edit::{DocumentOverlay, UndoStack};
use rpg_model::{
    AnnotId, ContentEditId, DocRevision, JobToken, OcrPageResult, PageIndex, PageLink, PagePoint,
    PageRect, ResourceLimits, SearchHit, SearchOptions, SignatureVerification,
};
use rpg_pdf::PdfDocument;
use rpg_text::{TextAnchor, TextIndex};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// Currently selected direct-edit object on the canvas (`WorkspaceMode::Edit`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SelectedEditObject {
    Text(ContentEditId),
    Image(ContentEditId),
}

/// Interactive drag/resize handle on a selected edit box or form field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BoxHandle {
    Move,
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
}

/// Live drag/resize gesture committing one clean undo entry on pointer release.
#[derive(Debug, Clone)]
pub(crate) struct BoxDragState {
    pub handle: BoxHandle,
    pub page: PageIndex,
    pub start_pt: PagePoint,
    pub orig_rect: PageRect,
    pub current_rect: PageRect,
}

/// Active text selection spanning one or multiple contiguous pages.
#[derive(Debug, Clone)]
pub(crate) struct ActiveSelection {
    pub start_page: PageIndex,
    pub anchor_start: TextAnchor,
    pub last_end: (PageIndex, TextAnchor),
    pub text: String,
    pub per_page_rects: Vec<(PageIndex, Vec<PageRect>)>,
}

impl ActiveSelection {
    /// Highlight rectangles belonging to `page`.
    #[must_use]
    pub(crate) fn rects_for_page(&self, page: PageIndex) -> &[PageRect] {
        self.per_page_rects
            .iter()
            .find_map(|(p, rs)| (*p == page).then_some(rs.as_slice()))
            .unwrap_or(&[])
    }
}

/// Interactive document search state (150ms debounced async search + sync fallback for tests).
#[derive(Clone, Default)]
pub(crate) struct TabSearch {
    pub visible: bool,
    pub focus_requested: bool,
    pub query: String,
    pub options: SearchOptions,
    pub hits: Vec<SearchHit>,
    pub active_hit: usize,
    pub last_executed_query: String,
    pub error: Option<String>,
    pub dirty_since: Option<Instant>,
    pub immediate_requested: bool,
    pub in_progress: bool,
    pub search_gen: u64,
    pub active_token: Option<JobToken>,
}

impl TabSearch {
    /// Schedule a 150ms debounced background search (non-blocking UI typing).
    pub(crate) fn schedule_debounced(&mut self) {
        self.dirty_since = Some(Instant::now());
        self.immediate_requested = false;
    }

    /// Schedule an immediate background search (e.g. toggling Match Case / Regex / Whole Word).
    pub(crate) fn schedule_immediate(&mut self) {
        self.dirty_since = Some(Instant::now());
        self.immediate_requested = true;
    }
}

/// Active drag gesture state while drawing a shape, arrow, ink stroke, or redaction box.
#[derive(Debug, Clone, Default)]
pub(crate) struct DrawDraft {
    pub page: Option<PageIndex>,
    pub start: Option<PagePoint>,
    pub current: Option<PagePoint>,
    pub ink_points: Vec<PagePoint>,
}

/// Complete state for one open PDF tab.
pub(crate) struct DocumentTab {
    pub title: String,
    pub path: Option<PathBuf>,
    pub doc: Arc<PdfDocument>,
    /// Underlying `PdfDocument` revision used exclusively by base page tile caches
    /// (decoupled from `overlay.revision()` so typing/annotations never thrash `hayro` tiles).
    pub doc_revision: DocRevision,
    pub text_index: Arc<TextIndex>,
    pub index_cancel: JobToken,
    pub overlay: DocumentOverlay,
    pub history: UndoStack,
    pub layout: VirtualLayout,
    pub scroll: Vec2,
    pub last_canvas_size: Vec2,
    pub current_page: PageIndex,
    pub page_jump_input: String,
    pub nav_history: Vec<(PageIndex, Option<f32>)>,
    pub nav_cursor: usize,
    pub thumb_follow_page: Option<PageIndex>,
    pub external_changed: bool,
    pub external_change_dismissed: bool,
    pub last_stamp_check: Instant,
    /// Last disk `FileStamp` written by RPG itself (suppresses false external-change alerts
    /// when a concurrent edit blocks post-save reload of `self.doc`).
    pub last_saved_stamp: Option<rpg_io::FileStamp>,
    pub selection: Option<ActiveSelection>,
    pub selected_annot: Option<AnnotId>,
    pub annot_text_focus_requested: Option<AnnotId>,
    pub annot_drag: Option<BoxDragState>,
    pub draw_draft: DrawDraft,
    pub org_selected: BTreeSet<usize>,
    pub search: TabSearch,
    pub links_cache: HashMap<PageIndex, Vec<PageLink>>,
    pub ocr_requested: HashSet<PageIndex>,
    pub ocr_explicit_pages: HashSet<PageIndex>,
    pub session_ocr_pages: HashMap<PageIndex, OcrPageResult>,
    pub ocr_completed: HashSet<PageIndex>,
    pub ocr_failed: HashMap<PageIndex, String>,
    pub signatures: Option<Vec<SignatureVerification>>,
    pub sig_verify_requested: bool,
    pub sig_verify_gen: u64,
    pub sig_banner_dismissed: bool,
    // Direct Content Editing, Form Designer & External Organizer Preview state.
    pub selected_edit: Option<SelectedEditObject>,
    pub wysiwyg: Option<WysiwygSession>,
    pub edit_props_popover_open: bool,
    pub edit_drag: Option<BoxDragState>,
    pub edit_inspect_requested: HashSet<PageIndex>,
    pub edit_inspect_gen: Arc<AtomicU64>,
    pub edit_backdrop_cache: LruCache<ContentEditId, Option<[u8; 3]>>,
    pub edit_image_previews: LruCache<(ContentEditId, u64), Option<Arc<ColorImage>>>,
    pub edit_image_decode_pending: HashSet<(ContentEditId, u64)>,
    pub edit_image_decode_queue: Vec<(ContentEditId, u64, Arc<[u8]>)>,
    pub edit_image_textures: LruCache<(ContentEditId, u64), TextureHandle>,
    pub visible_pages_snapshot: Vec<PageIndex>,
    pub selected_form_key: Option<u64>,
    pub form_drag: Option<BoxDragState>,
    pub form_create_draft: Option<(PageIndex, PagePoint, PagePoint)>,
    pub form_name_draft: Option<(u64, String)>,
    pub form_export_draft: Option<(u64, String)>,
    pub form_opts_draft: Option<(u64, String)>,
    pub org_drag_from: Option<usize>,
    pub org_last_clicked: Option<usize>,
    pub ext_pdf_docs: HashMap<PathBuf, Arc<PdfDocument>>,
    pub inserted_img_textures: LruCache<u64, TextureHandle>,
}

impl DocumentTab {
    /// Open a new tab around `doc`, preloading annotations/forms and launching background indexing.
    #[must_use]
    pub fn new(
        title: String,
        path: Option<PathBuf>,
        doc: Arc<PdfDocument>,
        limits: &ResourceLimits,
        wake_ui: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Self {
        let text_index = TextIndex::new(&doc, limits);
        let index_cancel = JobToken::new();
        text_index.start_background_indexing(index_cancel.clone(), wake_ui);
        let overlay = DocumentOverlay::from_document(&doc);

        let mut org_selected = BTreeSet::new();
        if doc.page_count() > 0 {
            org_selected.insert(0);
        }

        Self {
            title,
            path,
            doc,
            doc_revision: DocRevision(0),
            text_index,
            index_cancel,
            overlay,
            history: UndoStack::new(),
            layout: VirtualLayout::new(),
            scroll: Vec2::ZERO,
            last_canvas_size: Vec2::new(1000.0, 720.0),
            current_page: PageIndex(0),
            page_jump_input: "1".to_owned(),
            nav_history: vec![(PageIndex(0), None)],
            nav_cursor: 0,
            thumb_follow_page: None,
            external_changed: false,
            external_change_dismissed: false,
            last_stamp_check: Instant::now(),
            last_saved_stamp: None,
            selection: None,
            selected_annot: None,
            annot_text_focus_requested: None,
            annot_drag: None,
            draw_draft: DrawDraft::default(),
            org_selected,
            search: TabSearch::default(),
            links_cache: HashMap::new(),
            ocr_requested: HashSet::new(),
            ocr_explicit_pages: HashSet::new(),
            session_ocr_pages: HashMap::new(),
            ocr_completed: HashSet::new(),
            ocr_failed: HashMap::new(),
            signatures: None,
            sig_verify_requested: false,
            sig_verify_gen: 0,
            sig_banner_dismissed: false,
            selected_edit: None,
            wysiwyg: None,
            edit_props_popover_open: false,
            edit_drag: None,
            edit_inspect_requested: HashSet::new(),
            edit_inspect_gen: Arc::new(AtomicU64::new(0)),
            edit_backdrop_cache: LruCache::new(NonZeroUsize::new(512).unwrap_or(NonZeroUsize::MIN)),
            edit_image_previews: LruCache::new(NonZeroUsize::new(64).unwrap_or(NonZeroUsize::MIN)),
            edit_image_decode_pending: HashSet::new(),
            edit_image_decode_queue: Vec::new(),
            edit_image_textures: LruCache::new(NonZeroUsize::new(32).unwrap_or(NonZeroUsize::MIN)),
            visible_pages_snapshot: Vec::new(),
            selected_form_key: None,
            form_drag: None,
            form_create_draft: None,
            form_name_draft: None,
            form_export_draft: None,
            form_opts_draft: None,
            org_drag_from: None,
            org_last_clicked: None,
            ext_pdf_docs: HashMap::new(),
            inserted_img_textures: LruCache::new(
                NonZeroUsize::new(64).unwrap_or(NonZeroUsize::MIN),
            ),
        }
    }

    /// Replace underlying [`PdfDocument`] after an in-place save or manual reload while
    /// preserving reading position (`current_page`, `scroll`, `zoom`, `view_mode`, `view_rotation`).
    ///
    /// Returns any evicted external PDF `doc_id`s so callers can purge their render/GPU caches.
    pub fn reload_from_document(
        &mut self,
        new_doc: Arc<PdfDocument>,
        new_path: Option<PathBuf>,
        preloaded_forms: Option<Vec<rpg_model::FormWidget>>,
        limits: &ResourceLimits,
        wake_ui: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Vec<u64> {
        self.index_cancel.cancel();
        if let Some(tok) = self.search.active_token.take() {
            tok.cancel();
        }
        self.search.in_progress = false;
        self.search.dirty_since = None;
        self.search.search_gen = self.search.search_gen.wrapping_add(1);

        let anchor =
            self.layout
                .capture_anchor(self.scroll, self.last_canvas_size, self.current_page);
        let evicted_ext_ids: Vec<u64> =
            self.ext_pdf_docs.drain().map(|(_, d)| d.doc_id()).collect();
        self.inserted_img_textures.clear();

        self.doc = new_doc;
        if let Some(p) = new_path {
            if let Some(name) = p.file_name() {
                self.title = name.to_string_lossy().into_owned();
            }
            self.path = Some(p);
        }
        self.doc_revision = self.doc_revision.next();
        self.text_index = TextIndex::new(&self.doc, limits);
        self.index_cancel = JobToken::new();
        self.text_index
            .start_background_indexing(self.index_cancel.clone(), wake_ui);
        self.overlay = match preloaded_forms {
            Some(forms) => DocumentOverlay::from_document_with_forms(&self.doc, forms),
            None => DocumentOverlay::from_document(&self.doc),
        };
        self.history = UndoStack::new();
        self.reset_reload_caches();

        let max_idx = self.doc.page_count().saturating_sub(1) as u32;
        self.current_page = PageIndex(self.current_page.0.min(max_idx));
        self.page_jump_input = self.current_page.to_number().to_string();
        self.nav_history.retain(|&(p, _)| p.0 <= max_idx);
        if self.nav_history.is_empty() {
            self.nav_history.push((self.current_page, None));
        }
        self.nav_cursor = self
            .nav_cursor
            .min(self.nav_history.len().saturating_sub(1));
        self.org_selected.clear();
        if self.doc.page_count() > 0 {
            self.org_selected.insert(self.current_page.as_usize());
        }
        self.layout.invalidate();
        self.layout
            .ensure_layout(self.doc.all_page_metrics(), self.last_canvas_size);
        if let Some(mut a) = anchor {
            a.page = PageIndex(a.page.0.min(max_idx));
            self.scroll = self.layout.restore_anchor(a, self.last_canvas_size);
        }
        if !self.search.query.is_empty() {
            self.search.schedule_immediate();
        } else {
            self.search.hits.clear();
            self.search.active_hit = 0;
        }
        evicted_ext_ids
    }

    fn reset_reload_caches(&mut self) {
        self.links_cache.clear();
        self.ocr_requested.clear();
        self.ocr_explicit_pages.clear();
        self.session_ocr_pages.clear();
        self.ocr_completed.clear();
        self.ocr_failed.clear();
        self.signatures = None;
        self.sig_verify_requested = false;
        self.sig_banner_dismissed = false;
        self.external_changed = false;
        self.external_change_dismissed = false;
        self.last_stamp_check = Instant::now();
        self.last_saved_stamp = None;
        self.selection = None;
        self.selected_annot = None;
        self.annot_text_focus_requested = None;
        self.annot_drag = None;
        self.draw_draft = DrawDraft::default();
        self.selected_edit = None;
        self.wysiwyg = None;
        self.edit_props_popover_open = false;
        self.edit_drag = None;
        self.bump_edit_inspect_gen();
        self.edit_backdrop_cache.clear();
        self.edit_image_previews.clear();
        self.edit_image_decode_pending.clear();
        self.edit_image_decode_queue.clear();
        self.edit_image_textures.clear();
        self.selected_form_key = None;
        self.form_drag = None;
        self.form_create_draft = None;
        self.form_name_draft = None;
        self.form_export_draft = None;
        self.form_opts_draft = None;
        self.org_drag_from = None;
        self.org_last_clicked = None;
    }

    /// Reconcile transient selection, inline editing, and organizer indices after Undo/Redo.
    pub fn reconcile_after_history(&mut self) {
        self.annot_drag = None;
        self.edit_drag = None;
        self.form_drag = None;
        if let Some(aid) = self.selected_annot
            && self.overlay.annotation(aid).is_none()
        {
            self.selected_annot = None;
        }
        self.form_name_draft = None;
        self.form_export_draft = None;
        self.form_opts_draft = None;
        if let Some(sel) = self.selected_edit {
            let alive = match sel {
                SelectedEditObject::Text(id) => {
                    self.overlay.text_block(id).is_some_and(|b| !b.deleted)
                }
                SelectedEditObject::Image(id) => self
                    .overlay
                    .editable_image(id)
                    .is_some_and(|im| !im.deleted),
            };
            if !alive {
                self.selected_edit = None;
                self.wysiwyg = None;
            }
        }
        if let Some(ref mut sess) = self.wysiwyg {
            if let Some(blk) = self
                .overlay
                .text_block(sess.block_id)
                .filter(|b| !b.deleted)
            {
                sess.sync_after_external_mutation(blk);
            } else {
                self.wysiwyg = None;
            }
        }
        if let Some(fk) = self.selected_form_key
            && self.overlay.form_widget(fk).is_none()
        {
            self.selected_form_key = None;
        }
        let plan_len = self
            .overlay
            .page_plan()
            .map_or(self.doc.page_count(), |p| p.len());
        self.org_selected.retain(|&idx| idx < plan_len);
        if self.org_selected.is_empty() && plan_len > 0 {
            self.org_selected.insert(0);
        }
    }

    /// Flush any uncommitted Form Designer inspector draft buffers atomically into `overlay`.
    pub fn flush_form_drafts(&mut self) {
        flush_tab_form_drafts(self);
    }

    /// Clear transient interactive states when switching workspace modes or tabs.
    pub fn clear_transient_interactions(&mut self) {
        self.flush_form_drafts();
        self.history.seal_coalescing();
        self.bump_edit_inspect_gen();
        self.annot_drag = None;
        self.annot_text_focus_requested = None;
        self.draw_draft = DrawDraft::default();
        self.edit_drag = None;
        self.edit_props_popover_open = false;
        self.form_drag = None;
        self.form_create_draft = None;
        self.wysiwyg = None;
        self.selection = None;
        self.org_drag_from = None;
    }

    /// Bump background edit-inspection generation and clear in-flight tracking so
    /// cancelled pages can be re-requested cleanly if the user returns to Edit mode.
    pub fn bump_edit_inspect_gen(&mut self) -> u64 {
        self.edit_inspect_requested.clear();
        self.edit_inspect_gen.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Underlying document revision used in base tile cache keys (decoupled from `overlay`).
    #[must_use]
    pub const fn revision(&self) -> DocRevision {
        self.doc_revision
    }
}

impl Drop for DocumentTab {
    fn drop(&mut self) {
        self.index_cancel.cancel();
        if let Some(tok) = &self.search.active_token {
            tok.cancel();
        }
    }
}
