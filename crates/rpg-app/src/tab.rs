//! Per-tab open PDF document session state (rendering, selection, search,
//! annotations, AcroForms, page organizer selection, OCR overlay, and undo history).

use crate::canvas::layout::{FitMode, ViewMode, VirtualLayout};
use eframe::egui::{TextureHandle, Vec2};
use rpg_edit::{AttachOcrPageCmd, DocumentOverlay, UndoStack};
use rpg_model::{
    AnnotId, ContentEditId, DocRevision, JobToken, OcrPageResult, PageIndex, PageLink, PagePoint,
    PageRect, PageTextLayer, ResourceLimits, SearchHit, SearchOptions, SignatureVerification,
};
use rpg_pdf::PdfDocument;
use rpg_text::{SelectionResult, TextAnchor, TextIndex};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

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

/// Active text selection anchored on a single page.
#[derive(Debug, Clone)]
pub(crate) struct ActiveSelection {
    pub page: PageIndex,
    pub anchor_start: TextAnchor,
    pub anchor_end: TextAnchor,
    pub result: SelectionResult,
}

/// Interactive document search state for one tab.
#[derive(Debug, Clone, Default)]
pub(crate) struct TabSearch {
    pub visible: bool,
    pub query: String,
    pub options: SearchOptions,
    pub hits: Vec<SearchHit>,
    pub active_hit: usize,
    pub last_executed_query: String,
    pub error: Option<String>,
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
    pub text_index: Arc<TextIndex>,
    pub index_cancel: JobToken,
    pub overlay: DocumentOverlay,
    pub history: UndoStack,
    pub layout: VirtualLayout,
    pub scroll: Vec2,
    pub current_page: PageIndex,
    pub page_jump_input: String,
    pub viewport_generation: u64,
    pub selection: Option<ActiveSelection>,
    pub selected_annot: Option<AnnotId>,
    pub draw_draft: DrawDraft,
    pub org_selected: BTreeSet<usize>,
    pub search: TabSearch,
    pub links_cache: HashMap<PageIndex, Vec<PageLink>>,
    pub ocr_requested: HashSet<PageIndex>,
    pub ocr_completed: HashSet<PageIndex>,
    pub ocr_failed: HashMap<PageIndex, String>,
    pub signatures: Option<Vec<SignatureVerification>>,
    pub sig_verify_requested: bool,
    pub sig_verify_gen: u64,
    // Milestone 6: Direct Content Editing, Form Designer & External Organizer Preview state.
    pub selected_edit: Option<SelectedEditObject>,
    pub editing_text_inline: Option<ContentEditId>,
    pub edit_inline_focus_pending: bool,
    pub edit_drag: Option<BoxDragState>,
    pub edit_inspect_requested: HashSet<PageIndex>,
    pub edit_image_textures: HashMap<(ContentEditId, Option<usize>), TextureHandle>,
    pub visible_pages_snapshot: Vec<PageIndex>,
    pub selected_form_key: Option<u64>,
    pub form_drag: Option<BoxDragState>,
    pub form_name_draft: Option<(u64, String)>,
    pub form_opts_draft: Option<(u64, String)>,
    pub org_drag_from: Option<usize>,
    pub org_last_clicked: Option<usize>,
    pub ext_pdf_docs: HashMap<PathBuf, Arc<PdfDocument>>,
    pub inserted_img_textures: HashMap<usize, TextureHandle>,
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
            text_index,
            index_cancel,
            overlay,
            history: UndoStack::new(),
            layout: VirtualLayout::new(),
            scroll: Vec2::ZERO,
            current_page: PageIndex(0),
            page_jump_input: "1".to_owned(),
            viewport_generation: 1,
            selection: None,
            selected_annot: None,
            draw_draft: DrawDraft::default(),
            org_selected,
            search: TabSearch::default(),
            links_cache: HashMap::new(),
            ocr_requested: HashSet::new(),
            ocr_completed: HashSet::new(),
            ocr_failed: HashMap::new(),
            signatures: None,
            sig_verify_requested: false,
            sig_verify_gen: 0,
            selected_edit: None,
            editing_text_inline: None,
            edit_inline_focus_pending: false,
            edit_drag: None,
            edit_inspect_requested: HashSet::new(),
            edit_image_textures: HashMap::new(),
            visible_pages_snapshot: Vec::new(),
            selected_form_key: None,
            form_drag: None,
            form_name_draft: None,
            form_opts_draft: None,
            org_drag_from: None,
            org_last_clicked: None,
            ext_pdf_docs: HashMap::new(),
            inserted_img_textures: HashMap::new(),
        }
    }

    /// Reconcile transient selection, inline editing, and organizer indices after Undo/Redo.
    pub fn reconcile_after_history(&mut self) {
        self.edit_drag = None;
        self.form_drag = None;
        self.form_name_draft = None;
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
                self.editing_text_inline = None;
            }
        }
        if let Some(inline_id) = self.editing_text_inline
            && self.overlay.text_block(inline_id).is_none_or(|b| b.deleted)
        {
            self.editing_text_inline = None;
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

    /// Clear transient interactive states when switching workspace modes or tabs.
    pub fn clear_transient_interactions(&mut self) {
        self.edit_drag = None;
        self.form_drag = None;
        self.editing_text_inline = None;
        self.edit_inline_focus_pending = false;
        self.selection = None;
        self.org_drag_from = None;
    }

    /// Cache an edit image preview texture with a hard 32-entry cap to bound VRAM usage.
    pub fn cache_edit_image_texture(
        &mut self,
        key: (ContentEditId, Option<usize>),
        tex: TextureHandle,
    ) {
        if self.edit_image_textures.len() >= 32
            && !self.edit_image_textures.contains_key(&key)
            && let Some(evict_key) = self.edit_image_textures.keys().next().copied()
        {
            self.edit_image_textures.remove(&evict_key);
        }
        self.edit_image_textures.insert(key, tex);
    }

    /// Logical revision used in tile cache keys.
    #[must_use]
    pub const fn revision(&self) -> DocRevision {
        self.overlay.revision()
    }

    /// Increment viewport generation to cancel obsolete in-flight tile renders.
    pub fn bump_generation(&mut self) -> u64 {
        self.viewport_generation = self.viewport_generation.saturating_add(1);
        self.viewport_generation
    }

    /// Navigate viewport smoothly to `page` (and optional top offset in page points).
    pub fn jump_to(&mut self, page: PageIndex, top_y: Option<f32>) {
        let max_idx = self.doc.page_count().saturating_sub(1) as u32;
        let clamped = PageIndex(page.0.min(max_idx));
        self.current_page = clamped;
        self.page_jump_input = clamped.to_number().to_string();
        self.scroll.y = self.layout.scroll_y_for_page(clamped, top_y);
        self.bump_generation();
    }

    /// Set manual zoom factor clamped to `[0.25, 8.0]`, preserving vertical scroll proportion.
    pub fn set_zoom(&mut self, new_zoom: f32) {
        let old_zoom = self.layout.zoom.max(0.1);
        let clamped = new_zoom.clamp(0.25, 8.0);
        if (clamped - old_zoom).abs() < 1e-4 {
            return;
        }
        let ratio = clamped / old_zoom;
        self.layout.fit = FitMode::Manual;
        self.layout.zoom = clamped;
        self.layout.invalidate();
        self.scroll.y = (self.scroll.y * ratio).max(0.0);
        self.bump_generation();
    }

    /// Switch automatic fit mode (`FitWidth` or `FitPage`).
    pub fn set_fit(&mut self, fit: FitMode) {
        self.layout.fit = fit;
        self.layout.invalidate();
        self.bump_generation();
    }

    /// Toggle continuous single-page vs facing two-page spread.
    pub fn toggle_facing(&mut self) {
        self.layout.view_mode = match self.layout.view_mode {
            ViewMode::ContinuousSingle => ViewMode::ContinuousFacing,
            ViewMode::ContinuousFacing => ViewMode::ContinuousSingle,
        };
        self.layout.invalidate();
        self.bump_generation();
    }

    /// Install a completed OCR result into both the live search/selection index and undoable overlay.
    pub fn install_ocr_result(&mut self, result: OcrPageResult) {
        let page = result.page;
        self.text_index.install_ocr_layer(result.layer.clone());
        self.history
            .execute(Box::new(AttachOcrPageCmd::new(result)), &mut self.overlay);
        self.ocr_requested.remove(&page);
        self.ocr_failed.remove(&page);
        self.ocr_completed.insert(page);
    }

    /// Lazily fetch interactive links for `page`, caching per tab.
    pub fn page_links(&mut self, page: PageIndex) -> &[PageLink] {
        let doc = &self.doc;
        self.links_cache
            .entry(page)
            .or_insert_with(|| doc.page_links(page).unwrap_or_default())
    }

    /// Retrieve the active text layer (native or live OCR) for `page` on demand.
    #[must_use]
    pub fn page_text(&self, page: PageIndex) -> Option<Arc<PageTextLayer>> {
        self.text_index.page_layer(page).ok()
    }

    /// Execute full-document search against `TextIndex`.
    pub fn run_search(&mut self) {
        let query = self.search.query.clone();
        self.search.last_executed_query = query.clone();
        self.search.error = None;
        if query.is_empty() {
            self.search.hits.clear();
            self.search.active_hit = 0;
            return;
        }
        match self
            .text_index
            .search_document(&query, self.search.options, &JobToken::new())
        {
            Ok(res) => {
                self.search.hits = res.hits;
                self.search.active_hit = 0;
                if let Some(first) = self.search.hits.first() {
                    let top = first.rects.first().map(|r| (r.y0 - 40.0).max(0.0));
                    self.jump_to(first.page, top);
                }
            }
            Err(err) => {
                self.search.hits.clear();
                self.search.error = Some(err.to_string());
            }
        }
    }

    /// Jump to next (`delta = 1`) or previous (`delta = -1`) search hit.
    pub fn step_search_hit(&mut self, delta: isize) {
        let n = self.search.hits.len();
        if n == 0 {
            return;
        }
        let next = (self.search.active_hit as isize + delta).rem_euclid(n as isize) as usize;
        self.search.active_hit = next;
        if let Some(hit) = self.search.hits.get(next).cloned() {
            let top = hit.rects.first().map(|r| (r.y0 - 40.0).max(0.0));
            self.jump_to(hit.page, top);
        }
    }
}

impl Drop for DocumentTab {
    fn drop(&mut self) {
        self.index_cancel.cancel();
    }
}
