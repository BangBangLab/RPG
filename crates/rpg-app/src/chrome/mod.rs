//! Desktop chrome facade re-exporting the minimalist self-drawn shell,
//! header, left sidebar (with document list), always-visible bottom status bar,
//! anchored dropdown menus, centered welcome screen, modals, and studios.

pub(crate) mod batch;
mod batch_progress;
mod batch_step_edit;
mod batch_steps;
pub(crate) mod context_bar;
pub(crate) mod convert;
mod convert_create;
pub(crate) mod diff;
mod diff_inspector;
mod diff_viewport;
mod edit_guard;
pub(crate) mod find_bar;
mod form_designer;
mod form_designer_fields;
pub(crate) mod header;
mod header_actions;
pub(crate) mod menu;
mod organizer;
mod organizer_bar;
pub(crate) mod organizer_insert;
pub(crate) mod organizer_modals;
pub(crate) mod organizer_thumb;
pub(crate) mod palette;
mod palette_entries;
mod pdfa;
pub(crate) mod security;
mod security_certs;
mod security_perms;
mod security_sig;
mod security_state;
pub(crate) mod settings;
pub(crate) mod shell;
pub(crate) mod sidebar;
pub(crate) mod status;
mod status_nav;
mod studio_ui;
pub(crate) mod welcome;

pub(crate) use batch::{BatchState, show_batch_studio};
pub(crate) use context_bar::{ContextBarState, show_context_bar};
pub(crate) use convert::{
    ConvertState, ConvertStudioContext, ConvertStudioTab, show_convert_studio,
};
pub(crate) use diff::{DiffState, DiffStudioContext, show_diff_studio};
pub(crate) use edit_guard::{
    EDIT_GUARD_BANNER_HEIGHT, should_show_edit_guard_banner, show_edit_guard_banner,
};
pub(crate) use find_bar::{
    EXTERNAL_BANNER_HEIGHT, FIND_BAR_HEIGHT, SIG_BANNER_HEIGHT, should_show_external_banner,
    should_show_sig_banner, show_external_change_banner, show_find_bar, show_signature_banner,
};
pub(crate) use form_designer::show_form_inspector;
pub(crate) use header::{HeaderView, show_header};
pub(crate) use menu::{MenuContext, show_active_menu};
pub(crate) use organizer::show_organizer;
pub(crate) use organizer_insert::{ExternalInsertModal, InsertLocation};
pub(crate) use organizer_modals::{CropPagesModal, SplitPdfModal};
pub(crate) use palette::CommandPalette;
pub(crate) use security::{SecurityState, SecurityStudioContext, show_security_studio};
pub(crate) use settings::{SettingsView, show_help_modal, show_settings_modal};
pub(crate) use shell::{
    compute_shell_rects, show_drag_drop_overlay, show_floating_toast, show_focus_exit_button,
    show_studio_bar,
};
pub(crate) use sidebar::{SidebarInput, SidebarUiState, show_sidebar};
pub(crate) use status::{StatusInfo, show_status_bar};
pub(crate) use welcome::show_welcome;
