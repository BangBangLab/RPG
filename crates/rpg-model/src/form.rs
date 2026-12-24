//! Interactive AcroForm field and widget domain models.

use crate::coords::PageRect;
use crate::page::PageIndex;
use serde::{Deserialize, Serialize};

/// Unique qualified PDF form field name (`/T`) or object-based fallback identifier.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
pub struct FormFieldId(pub String);

/// Type and current interactive value of an AcroForm widget.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FormFieldKind {
    /// Editable single-line or multi-line text field (`/FT /Tx`).
    Text {
        /// Current text value (`/V`).
        value: String,
        /// Multi-line flag (`Ff & (1 << 12)`).
        multiline: bool,
        /// Optional maximum character length (`/MaxLen`).
        max_len: Option<usize>,
    },
    /// Toggle checkbox (`/FT /Btn`, non-radio, non-pushbutton).
    Checkbox {
        /// Current checked state.
        checked: bool,
        /// PDF appearance state name representing "checked" (typically `"Yes"`).
        on_state: String,
    },
    /// Radio button option belonging to a mutual-exclusion radio group (`/FT /Btn`, radio flag).
    Radio {
        /// Appearance state name for this specific radio button widget.
        option_value: String,
        /// Currently selected value of the parent group.
        selected: Option<String>,
        /// All available option names in the group.
        options: Vec<String>,
    },
    /// Dropdown combo box or list box (`/FT /Ch`).
    Choice {
        /// Currently selected option string.
        selected: Option<String>,
        /// Candidate options from `/Opt`.
        options: Vec<String>,
        /// Whether custom freeform entry is permitted (`Ff & (1 << 18)`).
        editable: bool,
    },
    /// Digital signature field placeholder (`/FT /Sig`) ready for PAdES signing.
    SignaturePlaceholder {
        /// Whether this signature field already contains a `/V` signature dictionary.
        signed: bool,
    },
}

/// Interactive AcroForm widget positioned on a PDF page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FormWidget {
    /// Qualified field identifier.
    pub field_id: FormFieldId,
    /// Human-readable tooltip/alternate name (`/TU`) or field name fallback.
    pub label: String,
    /// Zero-based page containing this widget.
    pub page: PageIndex,
    /// Interactive bounding box in display page space.
    pub rect: PageRect,
    /// Field type and current value.
    pub kind: FormFieldKind,
    /// Whether the field is marked read-only (`Ff & 1`).
    pub read_only: bool,
    /// Whether the field is marked required (`Ff & (1 << 1)`).
    #[serde(default)]
    pub required: bool,
    /// Indirect object number of the widget annotation dictionary (`0` for newly designed fields).
    pub widget_obj_num: u32,
    /// Indirect object number of the parent field dictionary, if split from widget.
    pub parent_obj_num: Option<u32>,
    /// Stable session identifier for newly designed fields (`None` for pre-existing PDF fields).
    #[serde(default)]
    pub draft_id: Option<u64>,
}

impl FormWidget {
    /// Returns `true` when this field was newly created in the form designer and not yet persisted.
    #[must_use]
    pub const fn is_new(&self) -> bool {
        self.widget_obj_num == 0 && self.draft_id.is_some()
    }

    /// Stable session key distinguishing both pre-existing PDF widgets and newly designed drafts.
    #[must_use]
    pub const fn session_key(&self) -> u64 {
        if let Some(id) = self.draft_id {
            (1u64 << 63) | id
        } else {
            self.widget_obj_num as u64
        }
    }

    /// Format the current value as a concise string for CLI output or inspector tables.
    #[must_use]
    pub fn display_value(&self) -> String {
        match &self.kind {
            FormFieldKind::Text { value, .. } => value.clone(),
            FormFieldKind::Checkbox { checked, .. } => {
                if *checked { "true" } else { "false" }.to_owned()
            }
            FormFieldKind::Radio { selected, .. } | FormFieldKind::Choice { selected, .. } => {
                selected.clone().unwrap_or_default()
            }
            FormFieldKind::SignaturePlaceholder { signed } => {
                if *signed { "signed" } else { "unsigned" }.to_owned()
            }
        }
    }

    /// Apply a string value (used by CLI `--set key=val` and programmatic form fills).
    pub fn set_from_str(&mut self, raw: &str) -> bool {
        if self.read_only {
            return false;
        }
        match &mut self.kind {
            FormFieldKind::Text { value, max_len, .. } => {
                let mut next = raw.to_owned();
                if let Some(limit) = *max_len {
                    next = next.chars().take(limit).collect();
                }
                *value = next;
                true
            }
            FormFieldKind::Checkbox { checked, .. } => {
                let lower = raw.trim().to_ascii_lowercase();
                *checked = matches!(lower.as_str(), "true" | "1" | "yes" | "on" | "checked");
                true
            }
            FormFieldKind::Radio {
                selected,
                options,
                option_value,
            } => {
                let val = raw.trim();
                if val.is_empty() || val.eq_ignore_ascii_case("off") {
                    *selected = None;
                    true
                } else if options.is_empty()
                    || options.iter().any(|o| o == val)
                    || option_value == val
                {
                    *selected = Some(val.to_owned());
                    true
                } else {
                    false
                }
            }
            FormFieldKind::Choice {
                selected,
                options,
                editable,
            } => {
                let val = raw.trim();
                if val.is_empty() {
                    *selected = None;
                    true
                } else if *editable || options.is_empty() || options.iter().any(|o| o == val) {
                    *selected = Some(val.to_owned());
                    true
                } else {
                    false
                }
            }
            FormFieldKind::SignaturePlaceholder { .. } => false,
        }
    }
}
