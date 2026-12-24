//! Transaction-based in-memory document overlay, reversible command catalog,
//! undo/redo history, and smart incremental-vs-rewrite save orchestration.
#![forbid(unsafe_code)]

pub mod commands;
mod commit;
pub mod content_cmds;
mod content_state;
pub mod error;
pub mod form_cmds;
pub mod history;
pub mod overlay;
pub mod page_cmds;

pub use commands::{
    AddAnnotationCmd, AttachOcrPageCmd, CropPageCmd, DeleteAnnotationCmd, DeletePageCmd,
    InsertBlankPageCmd, MovePageCmd, RotatePageCmd, SetFormBatchCmd, SetFormFieldCmd,
    UpdateAnnotationCmd,
};
pub use content_cmds::{
    AddImageCmd, AddTextBlockCmd, DeleteImageCmd, DeleteTextBlockCmd, UpdateImageCmd,
    UpdateTextBlockCmd,
};
pub use error::EditError;
pub use form_cmds::{AddFormFieldCmd, DeleteFormFieldCmd};
pub use history::{EditCommand, UndoStack};
pub use overlay::{DocumentOverlay, SaveOutcome};
pub use page_cmds::{
    DeletePagesCmd, InsertExternalPagesCmd, InsertImagePageCmd, InsertImagePagesCmd,
    ReplacePagesCmd, RotatePagesCmd,
};
