//! Desktop chrome facade re-exporting toolbar, ribbons, palette, sidebar, organizer, find bar, and status bar.

mod bars;
pub(crate) mod batch;
mod batch_progress;
pub(crate) mod convert;
mod convert_create;
pub(crate) mod diff;
mod diff_inspector;
mod edit_ui;
mod form_designer;
mod organizer;
pub(crate) mod organizer_insert;
mod organizer_thumb;
pub(crate) mod palette;
mod pdfa;
mod ribbons;
pub(crate) mod security;
mod security_sig;
mod sidebar;
mod toolbar;

pub(crate) use bars::{StatusTelemetry, show_find_bar, show_signature_banner, show_status_bar};
pub(crate) use batch::{BatchState, show_batch_studio};
pub(crate) use convert::{
    ConvertState, ConvertStudioContext, ConvertStudioTab, show_convert_studio,
};
pub(crate) use diff::{DiffState, DiffStudioContext, show_diff_studio};
pub(crate) use edit_ui::show_edit_inspector;
pub(crate) use form_designer::show_form_inspector;
pub(crate) use organizer::show_organizer;
pub(crate) use organizer_insert::{ExternalInsertModal, InsertLocation};
pub(crate) use palette::CommandPalette;
pub(crate) use security::{SecurityState, SecurityStudioContext, show_security_studio};
pub(crate) use sidebar::show_sidebar;
pub(crate) use toolbar::{ToolbarState, show_top_chrome};
