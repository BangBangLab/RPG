//! Unified workspace modes, tools, menus, commands, and global keyboard shortcuts.

use crate::canvas::layout::ViewMode;
use crate::tab::SelectedEditObject;
use crate::theme::AccentTheme;
use eframe::egui::{self, Key, KeyboardShortcut, Modifiers, Pos2};
use rpg_model::{AnnotColor, AnnotId, LinkTarget, PageIndex, StampKind};
use rpg_render::RenderTheme;
use std::path::PathBuf;

/// Top-level workspace mode (5 core document modes + 4 Toolbox studios).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(crate) enum WorkspaceMode {
    /// Reading, navigation, search, and offline OCR.
    #[default]
    Read,
    /// Acrobat-style direct in-place PDF text & image content editing.
    Edit,
    /// Markup annotations, shapes, ink, stamps, and redaction.
    Annotate,
    /// Multi-column Page Organizer grid (reorder, rotate, delete, insert/replace, merge, split).
    Organize,
    /// Interactive AcroForm filling & visual Prepare Form designer.
    Forms,
    /// Bidirectional PDF export, PDF creation, and PDF/A archival preflight studio.
    Convert,
    /// PDF encryption, permissions, digital signing, and signature verification studio.
    Security,
    /// Multi-document side-by-side comparison and visual diff studio.
    Diff,
    /// Composable multi-step batch document workflow studio.
    Batch,
}

impl WorkspaceMode {
    /// Returns `true` when this mode is one of the 4 heavy Toolbox studios.
    #[must_use]
    pub const fn is_toolbox(self) -> bool {
        matches!(
            self,
            Self::Convert | Self::Security | Self::Diff | Self::Batch
        )
    }
}

/// Active sub-tool inside [`WorkspaceMode::Edit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum EditTool {
    /// Select, move, resize, and inline-edit text paragraphs and images.
    #[default]
    Select,
    /// Click anywhere on a page to place a brand-new native text block.
    AddText,
}

/// Sub-mode inside [`WorkspaceMode::Forms`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum FormMode {
    /// Fill existing interactive AcroForm fields.
    #[default]
    Fill,
    /// Acrobat "Prepare Form": place, move, resize, configure, and delete fields.
    Design,
}

/// Field creation tool inside [`FormMode::Design`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum FormDesignTool {
    /// Select, drag, and resize existing or newly created form fields.
    #[default]
    Select,
    /// Create a text input field.
    Text,
    /// Create a checkbox.
    Checkbox,
    /// Create a radio button.
    Radio,
    /// Create a dropdown choice box.
    Choice,
    /// Create a digital signature placeholder.
    Signature,
}

/// Left sidebar navigation tab selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SidebarTab {
    /// Lazy page thumbnails.
    #[default]
    Thumbnails,
    /// Bookmark / Outline tree.
    Outline,
    /// Document annotations & comments inspector.
    Annotations,
    /// Full-text search panel.
    Search,
}

/// Active pointer interaction tool on the PDF canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum PointerTool {
    /// Select text & click links.
    #[default]
    Select,
    /// Pan viewport by dragging.
    Hand,
    /// Highlight selected text or dragged rectangle.
    Highlight,
    /// Underline selected text or dragged rectangle.
    Underline,
    /// Strike out selected text or dragged rectangle.
    StrikeOut,
    /// Place sticky note comment.
    StickyNote,
    /// Place free-text box.
    FreeText,
    /// Draw freehand ink strokes.
    Ink,
    /// Draw rectangle shape.
    Rectangle,
    /// Draw ellipse shape.
    Ellipse,
    /// Draw directed arrow.
    Arrow,
    /// Place rubber stamp.
    Stamp,
    /// Draw permanent redaction preview box.
    Redact,
}

impl PointerTool {
    /// Returns `true` for annotation/redaction authoring tools.
    #[must_use]
    pub const fn is_annot_tool(self) -> bool {
        !matches!(self, Self::Select | Self::Hand)
    }
}

/// Target scenario for the 9 unified right-click context menus.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ContextMenuTarget {
    CanvasBlank,
    Selection,
    Link(LinkTarget),
    Annotation(AnnotId),
    EditObject(SelectedEditObject),
    FormField(u64),
    SidebarDoc(usize),
    PageThumb(usize),
    OutlineNode {
        page: Option<PageIndex>,
        top_y: Option<f32>,
    },
}

/// Popup dropdown and right-click context menu kinds.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum MenuKind {
    /// Current document actions (Open, Recent, Save, Save As, Print, Properties, Close).
    File,
    /// Quick export targets (Markdown, Word, Excel, Images, PDF/A).
    Export,
    /// Four Toolbox studios (Convert/PDF-A, Security, Diff, Batch).
    Toolbox,
    /// Overflow utilities (Command Palette, Focus Mode, OCR, Preferences, Help).
    More,
    /// Zoom preset list (Fit Width, Fit Page, 50%..400%).
    Zoom,
    /// Compact open-document switcher when the sidebar is auto-collapsed on narrow screens.
    Docs,
    /// Context-sensitive right-click menu covering all 9 reader/sidebar/authoring scenarios.
    Context(ContextMenuTarget),
}

impl MenuKind {
    /// Stable integer tag for `egui::Id` without requiring `Hash` on `LinkTarget`.
    #[must_use]
    pub(crate) const fn id_tag(&self) -> u8 {
        match self {
            Self::File => 1,
            Self::Export => 2,
            Self::Toolbox => 3,
            Self::More => 4,
            Self::Zoom => 5,
            Self::Docs => 6,
            Self::Context(_) => 7,
        }
    }
}

/// Active anchored popup or context menu state.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OpenMenu {
    pub kind: MenuKind,
    pub anchor: Pos2,
    pub align_right: bool,
}

/// Navigation, view-mode, selection, clipboard, reload, save-as, and print sub-commands.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum NavCmd {
    FirstPage,
    LastPage,
    NavBack,
    NavForward,
    ScrollBy(f32, f32),
    SetViewMode(ViewMode),
    RotateView(i32),
    SelectAllText,
    SearchSelectedText,
    CopyText(String),
    CloseOtherTabs(usize),
    FocusAnnotation(AnnotId),
    ReloadActiveDocument,
    ConfirmReloadActiveDocument,
    SaveDocumentAs,
    PrintDocument,
    OpenFind,
    CloseActiveTab,
    NextTab,
    PrevTab,
}

/// Quick export shortcut selected from the top-right `Export ▾` dropdown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuickExportTarget {
    Markdown,
    Docx,
    Xlsx,
    Images,
    PdfA,
}

/// Preference and view-mode commands routed from Settings, Help, Focus, and Menus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PrefCmd {
    ToggleFocusMode,
    SetAccentTheme(AccentTheme),
    SetRenderTheme(RenderTheme),
    ToggleSettings,
    ToggleHelp,
}

/// Sub-commands routed to Batch Processing Studio (`WorkspaceMode::Batch`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BatchCmd {
    AddFiles,
    AddFolder,
    PickOutputDir,
    OpenOutputDir,
    PickP12,
    LoadRecipe,
    SaveRecipe,
    Run,
    RetryFailed,
    Cancel,
    ExportCsv,
    ExportJson,
}

/// Unified command routed from menus, chrome, keyboard shortcuts, and Command Palette.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Cmd {
    OpenDialog,
    OpenRecent(PathBuf),
    SwitchTab(usize),
    CloseTab(usize),
    SetWorkspaceMode(WorkspaceMode),
    PrevPage,
    NextPage,
    GoToPage(PageIndex, Option<f32>),
    ZoomIn,
    ZoomOut,
    SetZoom(f32),
    FitWidth,
    FitPage,
    ToggleFacingMode,
    Nav(NavCmd),
    BlockedUri(String),
    ToggleSidebar,
    SetSidebarTab(SidebarTab),
    ToggleFind,
    FindNext,
    FindPrev,
    SetTool(PointerTool),
    SetEditTool(EditTool),
    InsertEditImageDialog,
    ReplaceSelectedEditImageDialog,
    DeleteSelectedEditObject,
    SetFormMode(FormMode),
    SetFormDesignTool(FormDesignTool),
    DeleteSelectedFormField,
    SetAnnotColor(AnnotColor),
    SetStampKind(StampKind),
    CopySelection,
    MarkupSelection(PointerTool),
    DeleteAnnotation(AnnotId),
    PromptApplyRedactions,
    ConfirmApplyRedactions,
    RotatePage(usize, i32),
    MovePage(usize, usize),
    MoveSelectedOrgPages(usize),
    DuplicateSelectedOrgPages,
    InvertOrgSelection,
    OpenSplitModal,
    ConfirmSplitPdf,
    OpenCropModal,
    ConfirmCropOrgPages,
    ResetSelectedOrgCrop,
    DeletePage(usize),
    DeleteSelectedOrgPages,
    RotateSelectedOrgPages(i32),
    DeleteSelectedContext,
    EscapeContext,
    InsertBlankPage(usize),
    OpenExternalInsertModal(bool),
    PickExternalInsertPdf,
    ConfirmExternalInsertPdf,
    InsertImagePagesDialog,
    MergePdfDialog,
    ExtractSelectedPages,
    OcrCurrentPage,
    OcrWholeDocument,
    PromoteOcrLayer,
    ToggleAutoOcr,
    ToggleOcrOverlay,
    SaveDocument,
    ConfirmSaveSignedRewrite,
    ConfirmCloseSave,
    ConfirmCloseDiscard,
    CancelActiveJob,
    Undo,
    Redo,
    ToggleUiTheme,
    CycleRenderTheme,
    ToggleLocale,
    TogglePalette,
    ShowProperties,
    Pref(PrefCmd),
    OpenMenu(OpenMenu),
    QuickExport(QuickExportTarget),
    ExportActivePdf,
    CreatePdfFromDocuments,
    CreatePdfFromImages,
    RunPdfAAudit,
    ExportActivePdfA,
    OpenExportedPdfA,
    PickPdfAAttachment,
    DiffPickDocA,
    DiffPickDocB,
    DiffSwapDocs,
    DiffUseActiveAsA,
    DiffRunCompare,
    DiffExportHtml,
    DiffExportPdf,
    Batch(BatchCmd),
    EncryptActivePdf,
    DecryptActivePdf,
    SignActivePdf,
    VerifyActiveSignatures,
    GenerateSelfSignedCert,
    ImportTrustCa,
    PickP12File,
}

/// Inspect global keyboard shortcuts for the current frame (safe while text fields hold focus).
pub(crate) fn poll_shortcuts(
    ctx: &egui::Context,
    text_input_focused: bool,
    suppress_arrows: bool,
) -> Option<Cmd> {
    ctx.input_mut(|i| {
        poll_global_shortcuts(i).or_else(|| {
            if text_input_focused {
                None
            } else {
                poll_canvas_shortcuts(i, suppress_arrows)
            }
        })
    })
}

fn poll_global_shortcuts(i: &mut egui::InputState) -> Option<Cmd> {
    if i.consume_shortcut(&KeyboardShortcut::new(
        Modifiers::COMMAND | Modifiers::SHIFT,
        Key::P,
    )) {
        return Some(Cmd::TogglePalette);
    }
    if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::O)) {
        return Some(Cmd::OpenDialog);
    }
    if i.consume_shortcut(&KeyboardShortcut::new(
        Modifiers::COMMAND | Modifiers::SHIFT,
        Key::S,
    )) {
        return Some(Cmd::Nav(NavCmd::SaveDocumentAs));
    }
    if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::S)) {
        return Some(Cmd::SaveDocument);
    }
    if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::P)) {
        return Some(Cmd::Nav(NavCmd::PrintDocument));
    }
    if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::F)) {
        return Some(Cmd::Nav(NavCmd::OpenFind));
    }
    if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::W)) {
        return Some(Cmd::Nav(NavCmd::CloseActiveTab));
    }
    if i.consume_shortcut(&KeyboardShortcut::new(
        Modifiers::COMMAND | Modifiers::SHIFT,
        Key::Tab,
    )) {
        return Some(Cmd::Nav(NavCmd::PrevTab));
    }
    if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::Tab)) {
        return Some(Cmd::Nav(NavCmd::NextTab));
    }
    if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::SHIFT, Key::F3)) {
        return Some(Cmd::FindPrev);
    }
    if i.consume_key(Modifiers::NONE, Key::F3) {
        return Some(Cmd::FindNext);
    }
    if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::ALT, Key::ArrowLeft)) {
        return Some(Cmd::Nav(NavCmd::NavBack));
    }
    if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::ALT, Key::ArrowRight)) {
        return Some(Cmd::Nav(NavCmd::NavForward));
    }
    if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::D)) {
        return Some(Cmd::ShowProperties);
    }
    if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::Comma)) {
        return Some(Cmd::Pref(PrefCmd::ToggleSettings));
    }
    if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::Equals))
        || i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::Plus))
    {
        return Some(Cmd::ZoomIn);
    }
    if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::Minus)) {
        return Some(Cmd::ZoomOut);
    }
    if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::Num0)) {
        return Some(Cmd::FitPage);
    }
    if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::Num1)) {
        return Some(Cmd::FitWidth);
    }
    if i.consume_key(Modifiers::NONE, Key::F8) {
        return Some(Cmd::Pref(PrefCmd::ToggleFocusMode));
    }
    None
}

fn poll_canvas_shortcuts(i: &mut egui::InputState, suppress_arrows: bool) -> Option<Cmd> {
    if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::Z)) {
        Some(Cmd::Undo)
    } else if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::Y)) {
        Some(Cmd::Redo)
    } else if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::C)) {
        Some(Cmd::CopySelection)
    } else if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::A)) {
        Some(Cmd::Nav(NavCmd::SelectAllText))
    } else if i.consume_key(Modifiers::NONE, Key::Delete) {
        Some(Cmd::DeleteSelectedContext)
    } else if i.consume_key(Modifiers::NONE, Key::PageDown) {
        Some(Cmd::NextPage)
    } else if i.consume_key(Modifiers::NONE, Key::PageUp) {
        Some(Cmd::PrevPage)
    } else if i.consume_key(Modifiers::NONE, Key::Home) {
        Some(Cmd::Nav(NavCmd::FirstPage))
    } else if i.consume_key(Modifiers::NONE, Key::End) {
        Some(Cmd::Nav(NavCmd::LastPage))
    } else if !suppress_arrows && i.consume_key(Modifiers::NONE, Key::ArrowDown) {
        Some(Cmd::Nav(NavCmd::ScrollBy(0.0, 96.0)))
    } else if !suppress_arrows && i.consume_key(Modifiers::NONE, Key::ArrowUp) {
        Some(Cmd::Nav(NavCmd::ScrollBy(0.0, -96.0)))
    } else if !suppress_arrows && i.consume_key(Modifiers::NONE, Key::ArrowRight) {
        Some(Cmd::Nav(NavCmd::ScrollBy(96.0, 0.0)))
    } else if !suppress_arrows && i.consume_key(Modifiers::NONE, Key::ArrowLeft) {
        Some(Cmd::Nav(NavCmd::ScrollBy(-96.0, 0.0)))
    } else if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::SHIFT, Key::Space)) {
        Some(Cmd::Nav(NavCmd::ScrollBy(0.0, -420.0)))
    } else if i.consume_key(Modifiers::NONE, Key::H) {
        Some(Cmd::SetTool(PointerTool::Hand))
    } else if i.consume_key(Modifiers::NONE, Key::V) {
        Some(Cmd::SetTool(PointerTool::Select))
    } else {
        None
    }
}
