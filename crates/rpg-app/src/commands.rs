//! Unified workspace modes, tools, commands, and global desktop keyboard shortcuts.

use eframe::egui::{self, Key, KeyboardShortcut, Modifiers};
use rpg_model::{AnnotColor, AnnotId, PageIndex, StampKind};

/// Top-level contextual workspace ribbon mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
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
    /// Create a text input field (`/FT /Tx`).
    Text,
    /// Create a checkbox (`/FT /Btn`).
    Checkbox,
    /// Create a radio button (`/FT /Btn` radio group).
    Radio,
    /// Create a dropdown choice box (`/FT /Ch`).
    Choice,
    /// Create a digital signature placeholder (`/FT /Sig`).
    Signature,
}

/// Left sidebar panel selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SidebarTab {
    /// Lazy page thumbnails.
    #[default]
    Thumbnails,
    /// Bookmark / Outline tree.
    Outline,
    /// Document annotations & comments inspector.
    Annotations,
    /// Full-text search hit list.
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

/// Unified command routed from menus, toolbar, keyboard shortcuts, and Command Palette.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Cmd {
    OpenDialog,
    CloseTab(usize),
    SetWorkspaceMode(WorkspaceMode),
    PrevPage,
    NextPage,
    GoToPage(PageIndex, Option<f32>),
    ZoomIn,
    ZoomOut,
    ZoomReset,
    FitWidth,
    FitPage,
    ToggleFacingMode,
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
    RotateSelectedOrgPages(i32),
    MovePage(usize, usize),
    DeletePage(usize),
    DeleteSelectedOrgPages,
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
    ToggleAutoOcr,
    ToggleOcrOverlay,
    SaveDocument,
    ConfirmSaveSignedRewrite,
    ExportActivePdf,
    CreatePdfFromDocuments,
    CreatePdfFromImages,
    RunPdfAAudit,
    ExportActivePdfA,
    PickPdfAAttachment,
    DiffPickDocA,
    DiffPickDocB,
    DiffUseActiveAsA,
    DiffRunCompare,
    DiffExportHtml,
    DiffExportPdf,
    BatchAddFiles,
    BatchAddFolder,
    BatchPickOutputDir,
    BatchLoadRecipe,
    BatchSaveRecipe,
    BatchRun,
    BatchCancel,
    BatchExportCsv,
    BatchExportJson,
    EncryptActivePdf,
    DecryptActivePdf,
    SignActivePdf,
    VerifyActiveSignatures,
    GenerateSelfSignedCert,
    ImportTrustCa,
    PickP12File,
    CancelActiveJob,
    Undo,
    Redo,
    ToggleUiTheme,
    CycleRenderTheme,
    ToggleLocale,
    TogglePalette,
    ShowProperties,
}

/// Poll global desktop keyboard shortcuts when no modal text field consumes input.
#[must_use]
pub(crate) fn poll_shortcuts(ctx: &egui::Context, text_input_focused: bool) -> Option<Cmd> {
    let mut cmd = None;
    ctx.input_mut(|i| {
        if i.consume_shortcut(&KeyboardShortcut::new(
            Modifiers::COMMAND | Modifiers::SHIFT,
            Key::P,
        )) {
            cmd = Some(Cmd::TogglePalette);
            return;
        }
        if i.consume_shortcut(&KeyboardShortcut::new(
            Modifiers::COMMAND | Modifiers::SHIFT,
            Key::O,
        )) {
            cmd = Some(Cmd::OcrCurrentPage);
            return;
        }
        if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::O)) {
            cmd = Some(Cmd::OpenDialog);
            return;
        }
        if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::S)) {
            cmd = Some(Cmd::SaveDocument);
            return;
        }
        if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::F)) {
            cmd = Some(Cmd::ToggleFind);
            return;
        }
        if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::D)) {
            cmd = Some(Cmd::ShowProperties);
            return;
        }
        if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::Equals))
            || i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::Plus))
        {
            cmd = Some(Cmd::ZoomIn);
            return;
        }
        if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::Minus)) {
            cmd = Some(Cmd::ZoomOut);
            return;
        }
        if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::Num0)) {
            cmd = Some(Cmd::FitPage);
            return;
        }
        if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::Num1)) {
            cmd = Some(Cmd::FitWidth);
            return;
        }
        if i.consume_key(Modifiers::NONE, Key::Escape) {
            cmd = Some(Cmd::EscapeContext);
            return;
        }
        if !text_input_focused {
            if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::Z)) {
                cmd = Some(Cmd::Undo);
            } else if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::Y)) {
                cmd = Some(Cmd::Redo);
            } else if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::C)) {
                cmd = Some(Cmd::CopySelection);
            } else if i.consume_key(Modifiers::NONE, Key::Delete)
                || i.consume_key(Modifiers::NONE, Key::Backspace)
            {
                cmd = Some(Cmd::DeleteSelectedContext);
            } else if i.consume_key(Modifiers::NONE, Key::PageDown) {
                cmd = Some(Cmd::NextPage);
            } else if i.consume_key(Modifiers::NONE, Key::PageUp) {
                cmd = Some(Cmd::PrevPage);
            } else if i.consume_key(Modifiers::NONE, Key::H) {
                cmd = Some(Cmd::SetTool(PointerTool::Hand));
            } else if i.consume_key(Modifiers::NONE, Key::V) {
                cmd = Some(Cmd::SetTool(PointerTool::Select));
            }
        }
    });
    cmd
}
