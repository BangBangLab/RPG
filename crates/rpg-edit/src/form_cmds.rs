//! Reversible `EditCommand` implementations for the visual AcroForm Designer
//! (create, move/resize/configure, and delete interactive form fields).

use crate::history::EditCommand;
use crate::overlay::DocumentOverlay;
use rpg_model::FormWidget;

/// Command adding a newly designed AcroForm widget onto a page.
pub struct AddFormFieldCmd {
    widget: FormWidget,
    label: String,
}

impl AddFormFieldCmd {
    /// Create a reversible add-form-field command (widget must have `draft_id: Some(...)`).
    #[must_use]
    pub fn new(widget: FormWidget) -> Self {
        let label = format!("Add form field `{}`", widget.field_id.0);
        Self { widget, label }
    }
}

impl EditCommand for AddFormFieldCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, overlay: &mut DocumentOverlay) {
        overlay.set_form_widget(self.widget.clone());
    }

    fn undo(&mut self, overlay: &mut DocumentOverlay) {
        let _ = overlay.remove_form_widget(self.widget.session_key());
    }
}

/// Command deleting an existing or newly designed AcroForm widget.
pub struct DeleteFormFieldCmd {
    session_key: u64,
    removed: Option<FormWidget>,
    was_dirty: bool,
    label: String,
}

impl DeleteFormFieldCmd {
    /// Create a reversible delete-form-field command.
    #[must_use]
    pub fn new(session_key: u64) -> Self {
        Self {
            session_key,
            removed: None,
            was_dirty: false,
            label: "Delete form field".to_owned(),
        }
    }
}

impl EditCommand for DeleteFormFieldCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, overlay: &mut DocumentOverlay) {
        self.was_dirty = overlay.is_form_widget_dirty(self.session_key);
        self.removed = overlay.remove_form_widget(self.session_key);
    }

    fn undo(&mut self, overlay: &mut DocumentOverlay) {
        if let Some(prev) = self.removed.take() {
            overlay.restore_form_widget(prev, self.was_dirty);
        }
    }
}
