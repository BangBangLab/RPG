//! Transaction-based in-memory document overlay, reversible command catalog,
//! undo/redo history, and smart incremental-vs-rewrite save orchestration.
#![forbid(unsafe_code)]

mod annot_form_state;
pub mod commands;
mod commit;
pub mod content_cmds;
mod content_state;
pub mod error;
pub mod form_cmds;
pub mod history;
pub mod overlay;
pub mod page_batch_cmds;
pub mod page_cmds;

pub use commands::{
    AddAnnotationCmd, AnnotEditKind, AttachOcrPageCmd, CropPageCmd, DeleteAnnotationCmd,
    DeletePageCmd, InsertBlankPageCmd, MovePageCmd, RotatePageCmd, SetFormBatchCmd,
    SetFormFieldCmd, UpdateAnnotationCmd,
};
pub use content_cmds::{
    AddImageCmd, AddTextBlockCmd, DeleteImageCmd, DeleteTextBlockCmd, EditOpKind, UpdateImageCmd,
    UpdateTextBlockCmd,
};
pub use error::EditError;
pub use form_cmds::{AddFormFieldCmd, DeleteFormFieldCmd};
pub use history::{CompositeCmd, EditCommand, UndoStack};
pub use overlay::{DocumentOverlay, SaveOutcome};
pub use page_batch_cmds::{
    CropPagesCmd, DuplicatePagesCmd, MovePagesCmd, compute_duplicate_page_range,
    compute_moved_page_range,
};
pub use page_cmds::{
    DeletePagesCmd, InsertExternalPagesCmd, InsertImagePageCmd, InsertImagePagesCmd,
    ReplacePagesCmd, RotatePagesCmd,
};
