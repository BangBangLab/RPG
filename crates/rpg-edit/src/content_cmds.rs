//! Reversible `EditCommand` implementations for direct PDF text & image content editing.

use crate::history::EditCommand;
use crate::overlay::DocumentOverlay;
use rpg_model::{ContentEditId, EditableImage, EditableTextBlock};

/// Command creating a brand-new native text block on a page.
pub struct AddTextBlockCmd {
    block: EditableTextBlock,
    label: String,
}

impl AddTextBlockCmd {
    /// Create a reversible add-text-block command.
    #[must_use]
    pub fn new(block: EditableTextBlock) -> Self {
        let label = format!("Add text on page {}", block.page.to_number());
        Self { block, label }
    }
}

impl EditCommand for AddTextBlockCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, overlay: &mut DocumentOverlay) {
        overlay.upsert_text_block(self.block.clone());
    }

    fn undo(&mut self, overlay: &mut DocumentOverlay) {
        let _ = overlay.remove_text_block(self.block.id);
    }
}

/// Edit category preventing formatting or geometry actions from collapsing into typing undo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditOpKind {
    /// Interactive text insertion/deletion burst (coalesces within 700ms).
    Typing,
    /// Discrete formatting toggle or style property change (never merges into typing).
    Formatting,
    /// Continuous formatting drag (size/leading/color slider; coalesces within 700ms).
    FormattingDrag,
    /// Box move/resize geometry update (coalesces only with geometry updates).
    Geometry,
    /// Generic non-coalescing block update.
    Other,
}

/// Command updating an existing or newly added text block (text, position, size, style, or deletion).
pub struct UpdateTextBlockCmd {
    next: EditableTextBlock,
    prev: Option<EditableTextBlock>,
    prev_dirty: bool,
    kind: EditOpKind,
    label: String,
}

impl UpdateTextBlockCmd {
    /// Create a reversible text-block modification command (`EditOpKind::Other`).
    #[must_use]
    pub fn new(next: EditableTextBlock) -> Self {
        Self::with_kind(next, EditOpKind::Other)
    }

    /// Create a reversible text-block modification command tagged with an [`EditOpKind`].
    #[must_use]
    pub fn with_kind(next: EditableTextBlock, kind: EditOpKind) -> Self {
        let label = if next.deleted {
            format!("Delete text block on page {}", next.page.to_number())
        } else {
            match kind {
                EditOpKind::Typing => format!("Type text on page {}", next.page.to_number()),
                EditOpKind::Formatting | EditOpKind::FormattingDrag => {
                    format!("Format text on page {}", next.page.to_number())
                }
                EditOpKind::Geometry => {
                    format!("Resize/move text on page {}", next.page.to_number())
                }
                EditOpKind::Other => format!("Edit text block on page {}", next.page.to_number()),
            }
        };
        Self {
            next,
            prev: None,
            prev_dirty: false,
            kind,
            label,
        }
    }
}

impl EditCommand for UpdateTextBlockCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, overlay: &mut DocumentOverlay) {
        self.prev_dirty = overlay.is_text_block_dirty(self.next.id);
        self.prev = overlay.upsert_text_block(self.next.clone());
    }

    fn undo(&mut self, overlay: &mut DocumentOverlay) {
        if let Some(prev) = self.prev.take() {
            overlay.restore_text_block(prev, self.prev_dirty);
        } else {
            let _ = overlay.remove_text_block(self.next.id);
        }
    }

    fn coalesce_with(&mut self, next: &dyn EditCommand) -> bool {
        if matches!(self.kind, EditOpKind::Formatting | EditOpKind::Other) {
            return false;
        }
        if let Some(other) = next.as_any().downcast_ref::<Self>()
            && other.next.id == self.next.id
            && other.next.deleted == self.next.deleted
            && other.kind == self.kind
        {
            self.next = other.next.clone();
            return true;
        }
        false
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// Command inserting a newly placed image onto a PDF page.
pub struct AddImageCmd {
    image: EditableImage,
    label: String,
}

impl AddImageCmd {
    /// Create a reversible add-image command.
    #[must_use]
    pub fn new(image: EditableImage) -> Self {
        let label = format!("Insert image on page {}", image.page.to_number());
        Self { image, label }
    }
}

impl EditCommand for AddImageCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, overlay: &mut DocumentOverlay) {
        overlay.upsert_editable_image(self.image.clone());
    }

    fn undo(&mut self, overlay: &mut DocumentOverlay) {
        let _ = overlay.remove_editable_image(self.image.id);
    }
}

/// Command moving, resizing, rotating, replacing, or deleting an editable image.
pub struct UpdateImageCmd {
    next: EditableImage,
    prev: Option<EditableImage>,
    prev_dirty: bool,
    label: String,
}

impl UpdateImageCmd {
    /// Create a reversible image-modification command.
    #[must_use]
    pub fn new(next: EditableImage) -> Self {
        let label = if next.deleted {
            format!("Delete image on page {}", next.page.to_number())
        } else {
            format!("Edit image on page {}", next.page.to_number())
        };
        Self {
            next,
            prev: None,
            prev_dirty: false,
            label,
        }
    }
}

impl EditCommand for UpdateImageCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, overlay: &mut DocumentOverlay) {
        self.prev_dirty = overlay.is_editable_image_dirty(self.next.id);
        self.prev = overlay.upsert_editable_image(self.next.clone());
    }

    fn undo(&mut self, overlay: &mut DocumentOverlay) {
        if let Some(prev) = self.prev.take() {
            overlay.restore_editable_image(prev, self.prev_dirty);
        } else {
            let _ = overlay.remove_editable_image(self.next.id);
        }
    }

    fn coalesce_with(&mut self, next: &dyn EditCommand) -> bool {
        if let Some(other) = next.as_any().downcast_ref::<Self>()
            && other.next.id == self.next.id
            && other.next.deleted == self.next.deleted
            && other.next.replacement_bytes.is_none()
            && self.next.replacement_bytes.is_none()
        {
            self.next = other.next.clone();
            return true;
        }
        false
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// Command deleting a text block by ID (marks native blocks deleted or removes new ones).
pub struct DeleteTextBlockCmd {
    id: ContentEditId,
    prev: Option<EditableTextBlock>,
    prev_dirty: bool,
    label: String,
}

impl DeleteTextBlockCmd {
    /// Create a reversible delete-text-block command.
    #[must_use]
    pub fn new(id: ContentEditId) -> Self {
        Self {
            id,
            prev: None,
            prev_dirty: false,
            label: "Delete text block".to_owned(),
        }
    }
}

impl EditCommand for DeleteTextBlockCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, overlay: &mut DocumentOverlay) {
        self.prev_dirty = overlay.is_text_block_dirty(self.id);
        if let Some(existing) = overlay.text_block(self.id).cloned() {
            self.prev = Some(existing.clone());
            if existing.is_new() {
                let _ = overlay.remove_text_block(self.id);
            } else {
                let mut marked = existing;
                marked.deleted = true;
                overlay.upsert_text_block(marked);
            }
        }
    }

    fn undo(&mut self, overlay: &mut DocumentOverlay) {
        if let Some(prev) = self.prev.take() {
            overlay.restore_text_block(prev, self.prev_dirty);
        }
    }
}

/// Command deleting an editable image (removes newly added images cleanly instead of marking dirty).
pub struct DeleteImageCmd {
    id: ContentEditId,
    prev: Option<EditableImage>,
    prev_dirty: bool,
    label: String,
}

impl DeleteImageCmd {
    /// Create a reversible delete-image command.
    #[must_use]
    pub fn new(id: ContentEditId) -> Self {
        Self {
            id,
            prev: None,
            prev_dirty: false,
            label: "Delete image".to_owned(),
        }
    }
}

impl EditCommand for DeleteImageCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, overlay: &mut DocumentOverlay) {
        self.prev_dirty = overlay.is_editable_image_dirty(self.id);
        if let Some(existing) = overlay.editable_image(self.id).cloned() {
            self.prev = Some(existing.clone());
            if existing.is_new() {
                let _ = overlay.remove_editable_image(self.id);
            } else {
                let mut marked = existing;
                marked.deleted = true;
                overlay.upsert_editable_image(marked);
            }
        }
    }

    fn undo(&mut self, overlay: &mut DocumentOverlay) {
        if let Some(prev) = self.prev.take() {
            overlay.restore_editable_image(prev, self.prev_dirty);
        }
    }
}
