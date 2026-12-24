//! Atomic 1-step Undo/Redo form field mutations and radio-group sibling synchronization.

use crate::tab::DocumentTab;
use rpg_edit::{
    AddFormFieldCmd, CompositeCmd, DeleteFormFieldCmd, EditCommand, SetFormBatchCmd,
    SetFormFieldCmd,
};
use rpg_model::{FormFieldId, FormFieldKind, FormWidget};

/// Returns `true` if another Radio button in `group_name` already uses `option_val`.
#[must_use]
pub(crate) fn radio_option_conflicts(
    tab: &DocumentTab,
    self_key: u64,
    group_name: &str,
    option_val: &str,
) -> bool {
    tab.overlay.form_widgets().any(|w| {
        w.session_key() != self_key
            && w.field_id.0 == group_name
            && matches!(
                &w.kind,
                FormFieldKind::Radio { option_value, .. } if option_value == option_val
            )
    })
}

/// Add a form field and synchronize its radio group siblings in ONE atomic Undo step.
pub(crate) fn add_form_widget_atomic(tab: &mut DocumentTab, mut widget: FormWidget) {
    let radio_group =
        matches!(widget.kind, FormFieldKind::Radio { .. }).then(|| widget.field_id.0.clone());
    let Some(grp) = radio_group else {
        tab.history
            .execute(Box::new(AddFormFieldCmd::new(widget)), &mut tab.overlay);
        return;
    };
    let mut members: Vec<FormWidget> = tab
        .overlay
        .form_widgets()
        .filter(|w| w.field_id.0 == grp && matches!(w.kind, FormFieldKind::Radio { .. }))
        .cloned()
        .collect();
    let group_selected = members.iter().find_map(|m| match &m.kind {
        FormFieldKind::Radio { selected, .. } => selected.clone(),
        _ => None,
    });
    let mut all_opts = collect_radio_options(&members);
    if let FormFieldKind::Radio {
        option_value,
        selected,
        options,
    } = &mut widget.kind
    {
        if !all_opts.contains(option_value) {
            all_opts.push(option_value.clone());
        }
        if selected.is_none() {
            *selected = group_selected;
        }
        *options = all_opts.clone();
    }
    let updated_siblings: Vec<FormWidget> = members
        .drain(..)
        .filter_map(|mut m| sync_single_radio(&mut m, &all_opts).then_some(m))
        .collect();
    let mut cmds: Vec<Box<dyn EditCommand>> = vec![Box::new(AddFormFieldCmd::new(widget))];
    if !updated_siblings.is_empty() {
        cmds.push(Box::new(SetFormBatchCmd::new(updated_siblings)));
    }
    tab.history.execute(
        Box::new(CompositeCmd::new("Add radio field", cmds)),
        &mut tab.overlay,
    );
}

/// Delete a form field and synchronize remaining radio group siblings in ONE atomic Undo step.
pub(crate) fn delete_form_widget_atomic(tab: &mut DocumentTab, key: u64) {
    let radio_grp = tab
        .overlay
        .form_widget(key)
        .and_then(|w| matches!(w.kind, FormFieldKind::Radio { .. }).then(|| w.field_id.0.clone()));
    let Some(grp) = radio_grp else {
        tab.history
            .execute(Box::new(DeleteFormFieldCmd::new(key)), &mut tab.overlay);
        return;
    };
    let mut remaining: Vec<FormWidget> = tab
        .overlay
        .form_widgets()
        .filter(|w| {
            w.session_key() != key
                && w.field_id.0 == grp
                && matches!(w.kind, FormFieldKind::Radio { .. })
        })
        .cloned()
        .collect();
    let all_opts = collect_radio_options(&remaining);
    let updated_siblings: Vec<FormWidget> = remaining
        .drain(..)
        .filter_map(|mut m| sync_single_radio(&mut m, &all_opts).then_some(m))
        .collect();
    let mut cmds: Vec<Box<dyn EditCommand>> = vec![Box::new(DeleteFormFieldCmd::new(key))];
    if !updated_siblings.is_empty() {
        cmds.push(Box::new(SetFormBatchCmd::new(updated_siblings)));
    }
    tab.history.execute(
        Box::new(CompositeCmd::new("Delete radio field", cmds)),
        &mut tab.overlay,
    );
}

/// Update one form widget and synchronize all affected radio groups in ONE atomic Undo step.
pub(crate) fn update_form_widget_atomic(
    tab: &mut DocumentTab,
    updated: FormWidget,
    old_field_name: &str,
) {
    let key = updated.session_key();
    if !matches!(updated.kind, FormFieldKind::Radio { .. }) {
        tab.history
            .execute(Box::new(SetFormFieldCmd::new(updated)), &mut tab.overlay);
        return;
    }
    let new_group = updated.field_id.0.clone();
    let mut groups = vec![new_group.clone()];
    if old_field_name != new_group {
        groups.push(old_field_name.to_owned());
    }
    let mut batch: Vec<FormWidget> = vec![updated];
    for grp in groups {
        let mut members: Vec<FormWidget> = tab
            .overlay
            .form_widgets()
            .filter(|w| {
                w.session_key() != key
                    && w.field_id.0 == grp
                    && matches!(w.kind, FormFieldKind::Radio { .. })
            })
            .cloned()
            .collect();
        if grp == new_group {
            if old_field_name != new_group {
                let target_sel = members.iter().find_map(|m| match &m.kind {
                    FormFieldKind::Radio { selected, .. } => selected.clone(),
                    _ => None,
                });
                if let FormFieldKind::Radio { selected, .. } = &mut batch[0].kind {
                    *selected = target_sel;
                }
            }
            members.push(batch[0].clone());
        }
        let all_opts = collect_radio_options(&members);
        for mut m in members {
            let changed = sync_single_radio(&mut m, &all_opts);
            if m.session_key() == key {
                batch[0] = m;
            } else if changed {
                batch.push(m);
            }
        }
    }
    tab.history
        .execute(Box::new(SetFormBatchCmd::new(batch)), &mut tab.overlay);
}

/// Flush any uncommitted Form Designer inspector drafts (`name`/`export`/`options`) atomically.
pub(crate) fn flush_tab_form_drafts(tab: &mut DocumentTab) {
    let name_draft = tab.form_name_draft.take();
    let export_draft = tab.form_export_draft.take();
    let opts_draft = tab.form_opts_draft.take();

    let key = name_draft
        .as_ref()
        .map(|(k, _)| *k)
        .or_else(|| export_draft.as_ref().map(|(k, _)| *k))
        .or_else(|| opts_draft.as_ref().map(|(k, _)| *k));
    let Some(sel_key) = key else {
        return;
    };
    let Some(mut widget) = tab.overlay.form_widget(sel_key).cloned() else {
        return;
    };
    let old_name = widget.field_id.0.clone();
    let mut changed = false;

    if let Some((k, raw)) = name_draft
        && k == sel_key
    {
        let trimmed = raw.trim();
        let radio_conflict = match &widget.kind {
            FormFieldKind::Radio { option_value, .. } if trimmed != widget.field_id.0 => {
                let eff_opt = export_draft
                    .as_ref()
                    .filter(|(ek, _)| *ek == sel_key)
                    .map(|(_, s)| s.trim())
                    .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("Off"))
                    .unwrap_or(option_value.as_str());
                radio_option_conflicts(tab, sel_key, trimmed, eff_opt)
            }
            _ => false,
        };
        if !trimmed.is_empty() && trimmed != widget.field_id.0 && !radio_conflict {
            widget.field_id = FormFieldId(trimmed.to_owned());
            changed = true;
        }
    }
    if let Some((k, raw)) = export_draft
        && k == sel_key
    {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("Off") {
            let group_name = widget.field_id.0.clone();
            match &mut widget.kind {
                FormFieldKind::Checkbox { on_state, .. } if trimmed != *on_state => {
                    *on_state = trimmed.to_owned();
                    changed = true;
                }
                FormFieldKind::Radio { option_value, .. }
                    if trimmed != *option_value
                        && !radio_option_conflicts(tab, sel_key, &group_name, trimmed) =>
                {
                    *option_value = trimmed.to_owned();
                    changed = true;
                }
                _ => {}
            }
        }
    }
    if let Some((k, raw)) = opts_draft
        && k == sel_key
        && let FormFieldKind::Choice {
            selected, options, ..
        } = &mut widget.kind
    {
        let parsed: Vec<String> = raw
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        if parsed != *options {
            *options = parsed;
            if let Some(sel) = selected.as_ref()
                && !options.contains(sel)
            {
                *selected = options.first().cloned();
            }
            changed = true;
        }
    }
    if changed {
        update_form_widget_atomic(tab, widget, &old_name);
    }
}

fn collect_radio_options(members: &[FormWidget]) -> Vec<String> {
    let mut all_opts = Vec::new();
    for m in members {
        if let FormFieldKind::Radio { option_value, .. } = &m.kind
            && !all_opts.contains(option_value)
        {
            all_opts.push(option_value.clone());
        }
    }
    all_opts
}

fn sync_single_radio(widget: &mut FormWidget, all_opts: &[String]) -> bool {
    let FormFieldKind::Radio {
        options, selected, ..
    } = &mut widget.kind
    else {
        return false;
    };
    let mut dirty = false;
    if options.as_slice() != all_opts {
        *options = all_opts.to_vec();
        dirty = true;
    }
    if selected.as_ref().is_some_and(|s| !all_opts.contains(s)) {
        *selected = None;
        dirty = true;
    }
    dirty
}

/// Build an atomic batch update selecting `option_value` across every radio sibling in `widget.field_id`.
pub(crate) fn build_radio_selection_batch(
    tab: &DocumentTab,
    widget: &FormWidget,
    option_value: &str,
    fallback_options: &[String],
) -> Option<Vec<FormWidget>> {
    let sib_opts: Vec<String> = tab
        .overlay
        .form_widgets()
        .filter(|w| w.field_id == widget.field_id)
        .filter_map(|w| match &w.kind {
            FormFieldKind::Radio { option_value, .. } => Some(option_value.clone()),
            _ => None,
        })
        .collect();
    let merged_opts = if sib_opts.is_empty() {
        fallback_options.to_vec()
    } else {
        sib_opts
    };
    let group: Vec<FormWidget> = tab
        .overlay
        .form_widgets()
        .filter(|w| w.field_id == widget.field_id)
        .cloned()
        .map(|mut sib| {
            if let FormFieldKind::Radio {
                option_value: sib_opt,
                ..
            } = &sib.kind
            {
                sib.kind = FormFieldKind::Radio {
                    option_value: sib_opt.clone(),
                    selected: Some(option_value.to_owned()),
                    options: merged_opts.clone(),
                };
            }
            sib
        })
        .collect();
    (!group.is_empty()).then_some(group)
}
