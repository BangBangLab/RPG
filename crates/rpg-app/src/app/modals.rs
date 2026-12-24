//! Password unlock, irreversible redaction confirmation, and document properties modals.

use super::RpgApp;
use crate::commands::Cmd;
use eframe::egui::{self, Color32, RichText};
use std::path::PathBuf;
use zeroize::Zeroize;

pub(super) struct PasswordPrompt {
    pub path: PathBuf,
    pub password: String,
    pub error: Option<String>,
}

impl Drop for PasswordPrompt {
    fn drop(&mut self) {
        self.password.zeroize();
    }
}

impl RpgApp {
    pub(super) fn show_modals(&mut self, ctx: &egui::Context) -> Option<Cmd> {
        let mut emitted: Option<Cmd> = None;

        if let Some(mut prompt) = self.password_prompt.take() {
            let mut submit = false;
            let mut cancel = false;
            egui::Window::new(self.locale.pick("需要 PDF 密码", "PDF Password Required"))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label(prompt.path.display().to_string());
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut prompt.password)
                            .password(true)
                            .hint_text(self.locale.pick("请输入密码", "Enter password")),
                    );
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        submit = true;
                    }
                    if let Some(err) = &prompt.error {
                        ui.colored_label(Color32::from_rgb(210, 60, 50), err);
                    }
                    ui.horizontal(|ui| {
                        if ui.button(self.locale.pick("解锁", "Unlock")).clicked() {
                            submit = true;
                        }
                        if ui.button(self.locale.pick("取消", "Cancel")).clicked() {
                            cancel = true;
                        }
                    });
                });
            if submit {
                let path = prompt.path.clone();
                let pw = zeroize::Zeroizing::new(std::mem::take(&mut prompt.password));
                self.open_path(path, &pw);
            } else if !cancel {
                self.password_prompt = Some(prompt);
            }
        }

        if self.confirm_redact {
            let pending_count = self
                .tabs
                .get(self.active_tab)
                .map_or(0, |t| t.overlay.pending_redaction_count());
            egui::Window::new(self.locale.pick(
                "确认永久密文脱敏",
                "Confirm Permanent Redaction",
            ))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .default_width(420.0)
            .show(ctx, |ui| {
                ui.colored_label(
                    Color32::from_rgb(205, 44, 38),
                    self.locale.pick(
                        "警告：密文脱敏将永久销毁框选区域内的底层文本与图像像素，并清除所有旧修订历史，操作不可逆。",
                        "WARNING: Applying redactions permanently removes underlying text and image pixels and strips previous PDF revision history. This cannot be undone.",
                    ),
                );
                ui.add_space(6.0);
                ui.label(format!(
                    "{}: {pending_count}",
                    self.locale.pick("待脱敏区域数", "Pending redaction areas")
                ));
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let confirm_btn = egui::Button::new(
                        RichText::new(self.locale.pick("永久脱敏并另存为...", "Redact & Save As..."))
                            .color(Color32::WHITE),
                    )
                    .fill(Color32::from_rgb(198, 36, 36));
                    if ui.add(confirm_btn).clicked() {
                        emitted = Some(Cmd::ConfirmApplyRedactions);
                    }
                    if ui.button(self.locale.pick("取消", "Cancel")).clicked() {
                        self.confirm_redact = false;
                    }
                });
            });
        }

        if self.confirm_signed_save {
            egui::Window::new(self.locale.pick(
                "既有数字签名失效提醒",
                "Existing Digital Signature Warning",
            ))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .default_width(420.0)
            .show(ctx, |ui| {
                ui.colored_label(
                    Color32::from_rgb(198, 92, 16),
                    self.locale.pick(
                        "当前文档包含既有数字签名。保存内容流重写或页面结构变更会使原有数字签名失效，强烈建议另存为副本。",
                        "This PDF carries existing digital signatures. Saving content-stream or structural page edits will invalidate those signatures; saving as a copy is recommended.",
                    ),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui
                        .button(self.locale.pick("继续另存为副本...", "Continue & Save Copy..."))
                        .clicked()
                    {
                        emitted = Some(Cmd::ConfirmSaveSignedRewrite);
                    }
                    if ui.button(self.locale.pick("取消", "Cancel")).clicked() {
                        self.confirm_signed_save = false;
                    }
                });
            });
        }

        let sel_org_count = self
            .tabs
            .get(self.active_tab)
            .map_or(1, |t| t.org_selected.len().max(1));
        if let Some(c) = self.ext_insert_modal.show(ctx, self.locale, sel_org_count) {
            emitted = Some(c);
        }

        if self.show_properties
            && let Some(tab) = self.tabs.get(self.active_tab)
        {
            let meta = tab.doc.metadata().clone();
            let mut open = self.show_properties;
            egui::Window::new(self.locale.pick("文档属性", "Document Properties"))
                .open(&mut open)
                .collapsible(false)
                .show(ctx, |ui| {
                    egui::Grid::new("rpg_props_grid")
                        .num_columns(2)
                        .show(ui, |ui| {
                            let row = |ui: &mut egui::Ui, k: &str, v: &str| {
                                ui.strong(k);
                                ui.label(v);
                                ui.end_row();
                            };
                            row(ui, "PDF Version", &meta.pdf_version);
                            row(
                                ui,
                                "PDF/A Compliance",
                                tab.doc.declared_pdfa_level().map_or("None", |l| l.label()),
                            );
                            row(ui, "Pages", &meta.page_count.to_string());
                            row(
                                ui,
                                "File Size",
                                &format!(
                                    "{:.2} MiB ({} B)",
                                    meta.file_size_bytes as f64 / (1024.0 * 1024.0),
                                    meta.file_size_bytes
                                ),
                            );
                            row(ui, "IO Mode", &format!("{:?}", tab.doc.backing_mode()));
                            let sec = tab.doc.security_info();
                            row(
                                ui,
                                "Encryption",
                                &if sec.encrypted {
                                    format!(
                                        "{} (R={}, {})",
                                        sec.algorithm.map_or("Encrypted", |a| a.label()),
                                        sec.revision,
                                        if sec.unlocked_as_owner {
                                            "Owner"
                                        } else {
                                            "User"
                                        }
                                    )
                                } else {
                                    "None".to_owned()
                                },
                            );
                            row(
                                ui,
                                "Permissions",
                                &format!(
                                    "Print:{} Copy:{} Annot:{} Forms:{} Assemble:{} Modify:{}",
                                    yn(sec.can_print()),
                                    yn(sec.can_copy()),
                                    yn(sec.can_annotate()),
                                    yn(sec.can_fill_forms()),
                                    yn(sec.can_assemble()),
                                    yn(sec.can_modify()),
                                ),
                            );
                            if let Some(p) = &tab.path {
                                row(ui, "Path", &p.display().to_string());
                            }
                            if let Some(t) = &meta.title {
                                row(ui, "Title", t);
                            }
                            if let Some(a) = &meta.author {
                                row(ui, "Author", a);
                            }
                            if let Some(p) = &meta.producer {
                                row(ui, "Producer", p);
                            }
                        });
                });
            self.show_properties = open;
        }

        emitted
    }
}

fn yn(v: bool) -> &'static str {
    if v { "Yes" } else { "No" }
}
