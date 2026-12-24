//! Confirmation modals for permanent redaction, signed-document rewrite, and dirty reload.

use super::RpgApp;
use crate::commands::{Cmd, NavCmd};
use crate::theme::{Palette, bold, dialog_button, styled_modal};
use eframe::egui::{self, Frame, RichText, Stroke, Vec2};
use egui_phosphor::regular as ph;

impl RpgApp {
    pub(super) fn show_redact_confirm_modal(
        &mut self,
        ctx: &egui::Context,
        esc_dismiss: bool,
        t: Palette,
    ) -> Option<Cmd> {
        if !self.confirm_redact {
            return None;
        }
        if esc_dismiss {
            self.confirm_redact = false;
            return None;
        }
        let pending_count = self
            .tabs
            .get(self.active_tab)
            .map_or(0, |t| t.overlay.pending_redaction_count());
        let mut emitted = None;
        let l = self.locale;
        let resp = styled_modal("rpg_redact_confirm_modal", t).show(ctx, |ui| {
            ui.set_width(430.0_f32.min(ui.ctx().content_rect().width() - 48.0));
            ui.spacing_mut().item_spacing = Vec2::new(10.0, 10.0);
            ui.label(
                RichText::new(format!(
                    "{} {}",
                    ph::SHIELD_WARNING,
                    l.pick("确认永久密文脱敏", "Confirm Permanent Redaction")
                ))
                .font(bold(17.5))
                .color(t.error),
            );
            Frame::new()
                .fill(t.error_bg)
                .stroke(Stroke::new(1.0, t.error_border))
                .corner_radius(8u8)
                .inner_margin(10)
                .show(ui, |ui| {
                    ui.colored_label(
                        t.error,
                        l.pick(
                            "密文脱敏将永久销毁框选区域内的底层文本与图像像素，并清除旧修订历史，操作不可逆。",
                            "Applying redactions permanently removes underlying text and image pixels and strips prior revision history. This cannot be undone.",
                        ),
                    );
                });
            ui.label(format!(
                "{}: {pending_count}",
                l.pick("待脱敏区域数", "Pending redaction areas")
            ));
            ui.add_space(4.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if dialog_button(
                    ui,
                    t,
                    l.pick("永久脱敏并另存为…", "Redact & Save As…"),
                    true,
                    true,
                )
                .clicked()
                {
                    emitted = Some(Cmd::ConfirmApplyRedactions);
                }
                if dialog_button(ui, t, l.pick("取消", "Cancel"), false, true).clicked() {
                    self.confirm_redact = false;
                }
            });
        });
        if resp.backdrop_response.clicked() {
            self.confirm_redact = false;
        }
        emitted
    }

    pub(super) fn show_signed_save_modal(
        &mut self,
        ctx: &egui::Context,
        esc_dismiss: bool,
        t: Palette,
    ) -> Option<Cmd> {
        if !self.confirm_signed_save {
            return None;
        }
        if esc_dismiss {
            self.confirm_signed_save = false;
            self.pending_close_after_sig_confirm = None;
            return None;
        }
        let mut emitted = None;
        let l = self.locale;
        let resp = styled_modal("rpg_signed_save_modal", t).show(ctx, |ui| {
            ui.set_width(430.0_f32.min(ui.ctx().content_rect().width() - 48.0));
            ui.spacing_mut().item_spacing = Vec2::new(10.0, 10.0);
            ui.label(
                RichText::new(format!(
                    "{} {}",
                    ph::WARNING,
                    l.pick("既有数字签名失效提醒", "Existing Digital Signature Warning")
                ))
                .font(bold(17.5))
                .color(t.warn),
            );
            Frame::new()
                .fill(t.warn_bg)
                .stroke(Stroke::new(1.0, t.warn_border))
                .corner_radius(8u8)
                .inner_margin(10)
                .show(ui, |ui| {
                    ui.colored_label(
                        t.warn,
                        l.pick(
                            "当前文档包含既有数字签名。保存内容重写或页面结构变更会使原签名失效，建议另存为副本。",
                            "This PDF carries existing digital signatures. Content or page structure rewrites will invalidate those signatures; saving as a copy is recommended.",
                        ),
                    );
                });
            ui.add_space(4.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if dialog_button(
                    ui,
                    t,
                    l.pick("继续另存为副本…", "Continue & Save Copy…"),
                    true,
                    true,
                )
                .clicked()
                {
                    emitted = Some(Cmd::ConfirmSaveSignedRewrite);
                }
                if dialog_button(ui, t, l.pick("取消", "Cancel"), false, true).clicked() {
                    self.confirm_signed_save = false;
                    self.pending_close_after_sig_confirm = None;
                }
            });
        });
        if resp.backdrop_response.clicked() {
            self.confirm_signed_save = false;
            self.pending_close_after_sig_confirm = None;
        }
        emitted
    }

    pub(super) fn show_reload_confirm_modal(
        &mut self,
        ctx: &egui::Context,
        esc_dismiss: bool,
        t: Palette,
    ) -> Option<Cmd> {
        if !self.confirm_reload {
            return None;
        }
        if esc_dismiss {
            self.confirm_reload = false;
            return None;
        }
        let mut emitted = None;
        let l = self.locale;
        let resp = styled_modal("rpg_reload_confirm_modal", t).show(ctx, |ui| {
            ui.set_width(420.0_f32.min(ui.ctx().content_rect().width() - 48.0));
            ui.spacing_mut().item_spacing = Vec2::new(10.0, 10.0);
            ui.label(
                RichText::new(format!(
                    "{} {}",
                    ph::WARNING,
                    l.pick("放弃未保存更改并重新加载？", "Discard Changes & Reload?")
                ))
                .font(bold(17.5))
                .color(t.warn),
            );
            ui.colored_label(
                t.text,
                l.pick(
                    "当前文档存在未保存的编辑。从磁盘重新加载将放弃这些未保存修改，也可先「另存为」保留副本。",
                    "This document has unsaved changes. Reloading from disk will discard them; you can Save As first to keep a copy.",
                ),
            );
            ui.add_space(4.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if dialog_button(
                    ui,
                    t,
                    l.pick("放弃更改并重新加载", "Discard & Reload"),
                    true,
                    true,
                )
                .clicked()
                {
                    emitted = Some(Cmd::Nav(NavCmd::ConfirmReloadActiveDocument));
                }
                if dialog_button(ui, t, l.pick("取消", "Cancel"), false, true).clicked() {
                    self.confirm_reload = false;
                }
            });
        });
        if resp.backdrop_response.clicked() {
            self.confirm_reload = false;
        }
        emitted
    }
}
