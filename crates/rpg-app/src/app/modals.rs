//! Unified centered dimmed-backdrop modals (`Overlays::modal` via `egui::Modal`)
//! for Password, Unsaved Close, Permanent Redaction, Signed-Save Warning,
//! External Insert, and fully localized Document Properties.

use super::RpgApp;
use crate::chrome::{SettingsView, show_help_modal, show_settings_modal};
use crate::commands::Cmd;
use crate::i18n::Locale;
use crate::theme::{Palette, bold, dialog_button, font, styled_modal};
use eframe::egui::{self, Id, Key, Modifiers, RichText, Vec2};
use std::path::PathBuf;
use zeroize::Zeroize;

/// Active password dialog state when opening an encrypted PDF (zeroized on drop).
pub(in crate::app) struct PasswordPrompt {
    pub path: PathBuf,
    pub password: String,
    pub error: Option<String>,
    pub focus_requested: bool,
}

impl Drop for PasswordPrompt {
    fn drop(&mut self) {
        self.password.zeroize();
    }
}

/// Pending close target waiting for user confirmation when unsaved edits exist.
/// Keyed by stable `PdfDocument::doc_id()` (never raw tab indices) to prevent index-shift bugs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum PendingClose {
    Tab(u64),
    AppExit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum TopModal {
    UnsavedClose,
    Reload,
    Password,
    Redact,
    SignedSave,
    ExternalInsert,
    SplitPdf,
    CropPages,
    Properties,
    Settings,
    Help,
    Palette,
}

impl RpgApp {
    pub(super) fn topmost_modal(&self) -> Option<TopModal> {
        if self.pending_close.is_some() {
            Some(TopModal::UnsavedClose)
        } else if self.confirm_reload {
            Some(TopModal::Reload)
        } else if self.password_prompt.is_some() {
            Some(TopModal::Password)
        } else if self.confirm_redact {
            Some(TopModal::Redact)
        } else if self.confirm_signed_save {
            Some(TopModal::SignedSave)
        } else if self.ext_insert_modal.open {
            Some(TopModal::ExternalInsert)
        } else if self.split_modal.open {
            Some(TopModal::SplitPdf)
        } else if self.crop_modal.open {
            Some(TopModal::CropPages)
        } else if self.show_properties {
            Some(TopModal::Properties)
        } else if self.show_settings {
            Some(TopModal::Settings)
        } else if self.show_help {
            Some(TopModal::Help)
        } else if self.palette_modal.visible {
            Some(TopModal::Palette)
        } else {
            None
        }
    }

    /// Render ALL modals strictly lowest-priority FIRST, highest-priority (`UnsavedClose`) LAST
    /// so visual z-order, backdrop click capture, and single-layer `Esc` always match.
    pub(super) fn show_modals(&mut self, ctx: &egui::Context, t: Palette) -> Option<Cmd> {
        let mut emitted: Option<Cmd> = None;
        let top = self.topmost_modal();
        // Consume Escape strictly ONCE for the visually topmost modal — never while CJK IME is active.
        let esc_target = top.filter(|_| {
            !super::is_ime_busy(ctx)
                && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
        });

        let palette_is_top = top == Some(TopModal::Palette);
        if esc_target == Some(TopModal::Palette) {
            self.palette_modal.close();
        } else if let Some(c) = self.palette_modal.show(ctx, self.locale, t, palette_is_top) {
            emitted = Some(c);
        }

        show_help_modal(
            ctx,
            &mut self.show_help,
            esc_target == Some(TopModal::Help),
            self.locale,
            t,
        );

        let sview = SettingsView {
            ui_theme: self.ui_theme,
            accent_theme: self.accent_theme,
            render_theme: self.render_theme,
            locale: self.locale,
            palette: t,
        };
        if let Some(c) = show_settings_modal(
            ctx,
            &mut self.show_settings,
            esc_target == Some(TopModal::Settings),
            &sview,
        ) {
            emitted = Some(c);
        }

        self.show_properties_modal(ctx, esc_target == Some(TopModal::Properties), t);
        if let Some(c) = self.show_organizer_modals(ctx, esc_target, t) {
            emitted = Some(c);
        }

        if let Some(c) =
            self.show_signed_save_modal(ctx, esc_target == Some(TopModal::SignedSave), t)
        {
            emitted = Some(c);
        }
        if let Some(c) =
            self.show_redact_confirm_modal(ctx, esc_target == Some(TopModal::Redact), t)
        {
            emitted = Some(c);
        }
        self.show_password_modal(
            ctx,
            esc_target == Some(TopModal::Password),
            top == Some(TopModal::Password),
            t,
        );
        if let Some(c) =
            self.show_reload_confirm_modal(ctx, esc_target == Some(TopModal::Reload), t)
        {
            emitted = Some(c);
        }
        if let Some(c) =
            self.show_unsaved_close_modal(ctx, esc_target == Some(TopModal::UnsavedClose), t)
        {
            emitted = Some(c);
        }
        emitted
    }

    fn show_organizer_modals(
        &mut self,
        ctx: &egui::Context,
        esc_target: Option<TopModal>,
        t: Palette,
    ) -> Option<Cmd> {
        let mut emitted = None;
        let sel_org_count = self
            .tabs
            .get(self.active_tab)
            .map_or(1, |tab| tab.org_selected.len().max(1));
        let active_pages = self.tabs.get(self.active_tab).map_or(1, |tab| {
            tab.overlay
                .page_plan()
                .map_or(tab.doc.page_count(), rpg_model::PagePlan::len)
                .max(1)
        });
        let sample_size = self.tabs.get(self.active_tab).map_or(
            (595.28, 841.89),
            super::org_batch_ops::selected_entry_display_size,
        );
        if let Some(c) = self.crop_modal.show(
            ctx,
            sample_size,
            sel_org_count,
            self.locale,
            t,
            esc_target == Some(TopModal::CropPages),
        ) {
            emitted = Some(c);
        }
        if let Some(c) = self.split_modal.show(
            ctx,
            active_pages,
            self.locale,
            t,
            esc_target == Some(TopModal::SplitPdf),
        ) {
            emitted = Some(c);
        }
        if let Some(c) = self.ext_insert_modal.show(
            ctx,
            self.locale,
            t,
            sel_org_count,
            esc_target == Some(TopModal::ExternalInsert),
        ) {
            emitted = Some(c);
        }
        emitted
    }

    fn show_password_modal(
        &mut self,
        ctx: &egui::Context,
        esc_dismiss: bool,
        is_top: bool,
        t: Palette,
    ) {
        let Some(mut prompt) = self.password_prompt.take() else {
            return;
        };
        let mut submit = false;
        let mut cancel = esc_dismiss;
        let l = self.locale;
        let resp = styled_modal("rpg_pw_modal", t).show(ctx, |ui| {
            ui.set_width(380.0_f32.min(ui.ctx().content_rect().width() - 48.0));
            ui.spacing_mut().item_spacing = Vec2::new(10.0, 10.0);
            ui.label(
                RichText::new(l.pick("需要 PDF 密码", "PDF Password Required"))
                    .font(bold(17.5))
                    .color(t.ink),
            );
            ui.label(
                RichText::new(prompt.path.display().to_string())
                    .font(font(12.5))
                    .color(t.muted),
            );
            let input_id = Id::NULL.with("rpg_pw_modal_input");
            let edit_resp = ui.add(
                egui::TextEdit::singleline(&mut prompt.password)
                    .id(input_id)
                    .password(true)
                    .desired_width(f32::INFINITY)
                    .hint_text(l.pick("请输入密码", "Enter password")),
            );
            if is_top && prompt.focus_requested {
                edit_resp.request_focus();
                prompt.focus_requested = false;
            }
            if is_top
                && (edit_resp.has_focus() || edit_resp.lost_focus())
                && ui.input(|i| i.key_pressed(Key::Enter))
            {
                submit = true;
            }
            if let Some(err) = &prompt.error {
                ui.colored_label(t.error, err);
            }
            ui.add_space(4.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if dialog_button(ui, t, l.pick("解锁", "Unlock"), true, true).clicked() {
                    submit = true;
                }
                if dialog_button(ui, t, l.pick("取消", "Cancel"), false, true).clicked() {
                    cancel = true;
                }
            });
        });
        if resp.backdrop_response.clicked() {
            cancel = true;
        }
        if submit {
            let path = prompt.path.clone();
            let pw = zeroize::Zeroizing::new(std::mem::take(&mut prompt.password));
            self.open_path(path, &pw);
        } else if !cancel {
            self.password_prompt = Some(prompt);
        }
    }

    fn show_unsaved_close_modal(
        &mut self,
        ctx: &egui::Context,
        esc_dismiss: bool,
        t: Palette,
    ) -> Option<Cmd> {
        let pending = self.pending_close?;
        if esc_dismiss {
            self.pending_close = None;
            return None;
        }
        let Some((title, body, discard_label)) = self.unsaved_close_copy(pending) else {
            self.pending_close = None;
            return None;
        };
        let mut emitted = None;
        let mut cancel = false;
        let l = self.locale;
        let resp = styled_modal("rpg_unsaved_close_modal", t).show(ctx, |ui| {
            ui.set_width(400.0_f32.min(ui.ctx().content_rect().width() - 48.0));
            ui.spacing_mut().item_spacing = Vec2::new(10.0, 12.0);
            ui.label(RichText::new(title).font(bold(17.5)).color(t.ink));
            ui.label(RichText::new(body).font(font(13.5)).color(t.text));
            ui.add_space(4.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if dialog_button(ui, t, l.pick("保存", "Save"), true, true).clicked() {
                    emitted = Some(Cmd::ConfirmCloseSave);
                }
                if dialog_button(ui, t, discard_label, false, true).clicked() {
                    emitted = Some(Cmd::ConfirmCloseDiscard);
                }
                if dialog_button(ui, t, l.pick("取消", "Cancel"), false, true).clicked() {
                    cancel = true;
                }
            });
        });
        if cancel || resp.backdrop_response.clicked() {
            self.pending_close = None;
        }
        emitted
    }

    fn unsaved_close_copy(
        &self,
        pending: PendingClose,
    ) -> Option<(&'static str, String, &'static str)> {
        match pending {
            PendingClose::Tab(doc_id) => {
                let tab = self.tabs.iter().find(|t| t.doc.doc_id() == doc_id)?;
                if !tab.overlay.is_dirty() {
                    return None;
                }
                let body = match self.locale {
                    Locale::ZhCn => {
                        format!("文档 “{}” 包含未保存的修改。关闭前是否保存？", tab.title)
                    }
                    Locale::En => format!(
                        "Document \"{}\" has unsaved modifications. Save before closing?",
                        tab.title
                    ),
                };
                Some((
                    self.locale.pick("保存更改？", "Save Changes?"),
                    body,
                    self.locale.pick("不保存", "Don't Save"),
                ))
            }
            PendingClose::AppExit => {
                let dirty_tabs: Vec<&str> = self
                    .tabs
                    .iter()
                    .filter(|t| t.overlay.is_dirty())
                    .map(|t| t.title.as_str())
                    .collect();
                if dirty_tabs.is_empty() {
                    return None;
                }
                let first = dirty_tabs[0];
                let body = match (self.locale, dirty_tabs.len()) {
                    (Locale::ZhCn, 1) => {
                        format!("文档 “{first}” 包含未保存的修改。退出前是否保存？")
                    }
                    (Locale::ZhCn, n) => format!(
                        "当前有 {n} 份文档包含未保存的修改（首个：“{first}”）。退出前是否逐一保存？"
                    ),
                    (Locale::En, 1) => {
                        format!("Document \"{first}\" has unsaved changes. Save before quitting?")
                    }
                    (Locale::En, n) => format!(
                        "{n} documents have unsaved changes (first: \"{first}\"). Save before quitting?"
                    ),
                };
                Some((
                    self.locale
                        .pick("退出前保存更改？", "Save Changes Before Quitting?"),
                    body,
                    self.locale.pick("放弃并退出", "Discard & Quit"),
                ))
            }
        }
    }
}
