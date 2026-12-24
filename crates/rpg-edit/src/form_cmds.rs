//! Reversible `EditCommand` implementations for interactive AcroForm fills
//! and visual AcroForm Designer operations (create, update, batch, delete).

use crate::history::EditCommand;
use crate::overlay::DocumentOverlay;
use rpg_model::FormWidget;

/// Command updating an interactive AcroForm widget value or geometry.
pub struct SetFormFieldCmd {
    next: FormWidget,
    prev: Option<(FormWidget, bool)>,
    label: String,
}

impl SetFormFieldCmd {
    /// Create a reversible form field update command.
    #[must_use]
    pub fn new(next: FormWidget) -> Self {
        let label = format!("Update form field `{}`", next.field_id.0);
        Self {
            next,
            prev: None,
            label,
        }
    }
}

impl EditCommand for SetFormFieldCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, overlay: &mut DocumentOverlay) {
        let was_dirty = overlay.is_form_widget_dirty(self.next.session_key());
        self.prev = overlay
            .set_form_widget(self.next.clone())
            .map(|old| (old, was_dirty));
    }

    fn undo(&mut self, overlay: &mut DocumentOverlay) {
        if let Some((prev, was_dirty)) = self.prev.clone() {
            overlay.restore_form_widget(prev, was_dirty);
        }
    }

    fn coalesce_with(&mut self, next: &dyn EditCommand) -> bool {
        if let Some(other) = next.as_any().downcast_ref::<Self>()
            && other.next.session_key() == self.next.session_key()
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

/// Command updating multiple related AcroForm widgets (e.g. a radio button group) as one undo step.
pub struct SetFormBatchCmd {
    next: Vec<FormWidget>,
    prev: Vec<(FormWidget, bool)>,
    label: String,
}

impl SetFormBatchCmd {
    /// Create a single undoable command covering `widgets`.
    #[must_use]
    pub fn new(widgets: Vec<FormWidget>) -> Self {
        let name = widgets
            .first()
            .map_or("form group", |w| w.field_id.0.as_str());
        let label = format!("Update form field `{name}`");
        Self {
            next: widgets,
            prev: Vec::new(),
            label,
        }
    }
}

impl EditCommand for SetFormBatchCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, overlay: &mut DocumentOverlay) {
        self.prev.clear();
        for w in &self.next {
            let was_dirty = overlay.is_form_widget_dirty(w.session_key());
            if let Some(old) = overlay.set_form_widget(w.clone()) {
                self.prev.push((old, was_dirty));
            }
        }
    }

    fn undo(&mut self, overlay: &mut DocumentOverlay) {
        for (old, was_dirty) in self.prev.iter().rev() {
            overlay.restore_form_widget(old.clone(), *was_dirty);
        }
    }

    fn coalesce_with(&mut self, next: &dyn EditCommand) -> bool {
        let Some(other) = next.as_any().downcast_ref::<Self>() else {
            return false;
        };
        if self.next.len() != other.next.len() {
            return false;
        }
        let same_keys = self
            .next
            .iter()
            .zip(other.next.iter())
            .all(|(a, b)| a.session_key() == b.session_key());
        if same_keys {
            self.next.clone_from(&other.next);
            return true;
        }
        false
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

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
