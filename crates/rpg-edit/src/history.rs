//! Reversible command trait and bounded undo/redo stack.

use crate::overlay::DocumentOverlay;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const MAX_UNDO_DEPTH: usize = 256;
const COALESCE_WINDOW: Duration = Duration::from_millis(700);

/// Reversible logical edit operation on a [`DocumentOverlay`].
pub trait EditCommand: Send + Sync {
    /// Short human-readable label for Undo/Redo menus.
    fn label(&self) -> &str;
    /// Apply the change to `overlay`.
    fn apply(&mut self, overlay: &mut DocumentOverlay);
    /// Revert the change on `overlay`.
    fn undo(&mut self, overlay: &mut DocumentOverlay);
    /// Optionally merge a consecutive identical-target edit into `self` so rapid
    /// typing or slider adjustments consume one Undo slot instead of hundreds.
    fn coalesce_with(&mut self, _next: &dyn EditCommand) -> bool {
        false
    }
    /// Downcast hook used by [`Self::coalesce_with`].
    fn as_any(&self) -> &dyn std::any::Any {
        &()
    }
}

/// Atomic composite command grouping multiple sub-commands into one Undo/Redo step.
pub struct CompositeCmd {
    label: String,
    cmds: Vec<Box<dyn EditCommand>>,
}

impl CompositeCmd {
    /// Create a composite command executed forward on `apply` and in reverse on `undo`.
    #[must_use]
    pub fn new(label: impl Into<String>, cmds: Vec<Box<dyn EditCommand>>) -> Self {
        Self {
            label: label.into(),
            cmds,
        }
    }
}

impl EditCommand for CompositeCmd {
    fn label(&self) -> &str {
        &self.label
    }

    fn apply(&mut self, overlay: &mut DocumentOverlay) {
        for cmd in &mut self.cmds {
            cmd.apply(overlay);
        }
    }

    fn undo(&mut self, overlay: &mut DocumentOverlay) {
        for cmd in self.cmds.iter_mut().rev() {
            cmd.undo(overlay);
        }
    }
}

/// Bounded undo/redo history stack with 700ms operation-aware coalescing.
#[derive(Default)]
pub struct UndoStack {
    done: VecDeque<Box<dyn EditCommand>>,
    undone: Vec<Box<dyn EditCommand>>,
    last_edit_at: Option<Instant>,
}

impl UndoStack {
    /// Create an empty history stack.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Break the current coalescing burst so the next edit starts a fresh Undo step.
    pub fn seal_coalescing(&mut self) {
        self.last_edit_at = None;
    }

    /// Apply `cmd` to `overlay` and push it onto the undo stack, coalescing consecutive
    /// same-target/same-category edits only within the 700ms interactive burst window.
    pub fn execute(&mut self, mut cmd: Box<dyn EditCommand>, overlay: &mut DocumentOverlay) {
        cmd.apply(overlay);
        self.undone.clear();
        let now = Instant::now();
        let within_window = self
            .last_edit_at
            .is_some_and(|prev| now.saturating_duration_since(prev) <= COALESCE_WINDOW);
        self.last_edit_at = Some(now);
        if within_window
            && let Some(top) = self.done.back_mut()
            && top.coalesce_with(cmd.as_ref())
        {
            return;
        }
        if self.done.len() >= MAX_UNDO_DEPTH {
            self.done.pop_front();
        }
        self.done.push_back(cmd);
    }

    /// Undo the most recent command, returning its label if one existed.
    pub fn undo(&mut self, overlay: &mut DocumentOverlay) -> Option<String> {
        let mut cmd = self.done.pop_back()?;
        let label = cmd.label().to_owned();
        cmd.undo(overlay);
        self.undone.push(cmd);
        self.last_edit_at = None;
        Some(label)
    }

    /// Redo the most recently undone command, returning its label if one existed.
    pub fn redo(&mut self, overlay: &mut DocumentOverlay) -> Option<String> {
        let mut cmd = self.undone.pop()?;
        let label = cmd.label().to_owned();
        cmd.apply(overlay);
        self.done.push_back(cmd);
        self.last_edit_at = None;
        Some(label)
    }

    /// Whether an undo step is available.
    #[must_use]
    pub fn can_undo(&self) -> bool {
        !self.done.is_empty()
    }

    /// Whether a redo step is available.
    #[must_use]
    pub fn can_redo(&self) -> bool {
        !self.undone.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{
        AddAnnotationCmd, AttachOcrPageCmd, DeleteAnnotationCmd, MovePageCmd, RotatePageCmd,
    };
    use rpg_model::{
        AnnotColor, AnnotId, Annotation, AnnotationKind, OcrPageResult, PageIndex, PageRect,
        PageTextLayer, PlanSaveKind, TextSource,
    };

    #[test]
    fn undo_redo_ocr_annotation_and_page_plan_commands() {
        let mut overlay = DocumentOverlay::new();
        let mut stack = UndoStack::new();
        assert!(!overlay.is_dirty());

        let result = OcrPageResult {
            page: PageIndex(0),
            layer: PageTextLayer::empty(PageIndex(0), TextSource::Ocr),
            elapsed_ms: 42,
            mean_confidence: 0.95,
        };
        stack.execute(Box::new(AttachOcrPageCmd::new(result)), &mut overlay);
        assert!(overlay.is_dirty());
        assert_eq!(overlay.ocr_page_count(), 1);
        assert!(stack.undo(&mut overlay).is_some());
        assert!(!overlay.is_dirty());
        assert!(stack.redo(&mut overlay).is_some());

        let annot = Annotation {
            id: AnnotId(500),
            page: PageIndex(0),
            rect: PageRect::new(10.0, 20.0, 120.0, 40.0),
            color: AnnotColor::HIGHLIGHT_YELLOW,
            contents: "note".into(),
            author: "tester".into(),
            modified: String::new(),
            kind: AnnotationKind::StickyNote,
            pdf_obj_num: None,
        };
        stack.execute(Box::new(AddAnnotationCmd::new(annot)), &mut overlay);
        assert!(overlay.annotation(AnnotId(500)).is_some());
        stack.execute(
            Box::new(DeleteAnnotationCmd::new(AnnotId(500))),
            &mut overlay,
        );
        assert!(overlay.annotation(AnnotId(500)).is_none());
        assert!(stack.undo(&mut overlay).is_some());
        assert!(overlay.annotation(AnnotId(500)).is_some());

        stack.execute(Box::new(RotatePageCmd::new(0, 3, 90)), &mut overlay);
        assert_eq!(
            overlay.page_plan().unwrap().save_kind(),
            PlanSaveKind::IncrementalOnly
        );
        stack.execute(Box::new(MovePageCmd::new(0, 2, 3)), &mut overlay);
        assert_eq!(
            overlay.page_plan().unwrap().save_kind(),
            PlanSaveKind::StructuralRewrite
        );
        assert!(stack.undo(&mut overlay).is_some());
        assert_eq!(
            overlay.page_plan().unwrap().save_kind(),
            PlanSaveKind::IncrementalOnly
        );
    }

    #[test]
    fn radio_batch_command_undoes_atomically_and_clears_dirty() {
        use crate::commands::SetFormBatchCmd;
        use rpg_model::{FormFieldId, FormFieldKind, FormWidget};

        let mut overlay = DocumentOverlay::new();
        let make_radio = |obj: u32, opt: &str, sel: &str| FormWidget {
            field_id: FormFieldId("Tier".into()),
            label: "Tier".into(),
            page: PageIndex(0),
            rect: PageRect::new(10.0, 10.0, 24.0, 24.0),
            kind: FormFieldKind::Radio {
                option_value: opt.into(),
                selected: Some(sel.into()),
                options: vec!["A".into(), "B".into()],
            },
            read_only: false,
            required: false,
            widget_obj_num: obj,
            parent_obj_num: Some(99),
            draft_id: None,
        };
        // Seed clean initial widgets via restore_form_widget(..., false).
        overlay.restore_form_widget(make_radio(10, "A", "A"), false);
        overlay.restore_form_widget(make_radio(11, "B", "A"), false);
        assert!(!overlay.is_dirty());

        let mut stack = UndoStack::new();
        stack.execute(
            Box::new(SetFormBatchCmd::new(vec![
                make_radio(10, "A", "B"),
                make_radio(11, "B", "B"),
            ])),
            &mut overlay,
        );
        assert!(overlay.is_dirty());
        assert_eq!(overlay.form_widget(10).unwrap().display_value(), "B");
        assert_eq!(overlay.form_widget(11).unwrap().display_value(), "B");

        // Single undo restores both siblings AND clears dirty status!
        assert!(stack.undo(&mut overlay).is_some());
        assert!(!overlay.is_dirty());
        assert_eq!(overlay.form_widget(10).unwrap().display_value(), "A");
        assert_eq!(overlay.form_widget(11).unwrap().display_value(), "A");

        assert!(stack.redo(&mut overlay).is_some());
        assert!(overlay.is_dirty());
        assert_eq!(overlay.form_widget(11).unwrap().display_value(), "B");
    }
}
