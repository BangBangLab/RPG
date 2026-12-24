//! Security & Signatures Studio workspace (`WorkspaceMode::Security`) providing
//! AES-256/128 encryption & permission controls, offline X.509 certificate generation,
//! PKCS#7 / PAdES digital signing, and streaming signature verification.

use crate::chrome::security_perms::{
    show_decryption_section, show_live_permissions_strip, show_permission_checkboxes,
};
use crate::chrome::security_sig::show_signature_card;
pub(crate) use crate::chrome::security_state::{SecurityState, SecurityStudioContext, StampCorner};
use crate::chrome::studio_ui::{show_studio_job_banner, studio_card_frame, studio_cta_button};
use crate::commands::Cmd;
use crate::i18n::Locale;
use eframe::egui::{self, RichText, Vec2};
use egui_phosphor::regular as ph;
use rpg_model::{EncryptionAlgorithm, PdfPermissions};

/// Render the Security & Signatures Studio dual-card workspace inside `CentralPanel`.
pub(crate) fn show_security_studio(
    ui: &mut egui::Ui,
    state: &mut SecurityState,
    ctx: &SecurityStudioContext<'_>,
) -> Option<Cmd> {
    let mut cmd: Option<Cmd> = None;
    let locale = ctx.locale;
    let palette = ctx.palette;
    let busy = ctx.active_job.is_some();

    egui::ScrollArea::vertical().show(ui, |ui| {
        let avail_w = ui.available_width().max(680.0);
        let container_w = (avail_w - 36.0).clamp(640.0, 1180.0);
        let side_margin = ((avail_w - container_w) * 0.5).max(16.0);

        ui.add_space(16.0);
        ui.horizontal(|ui| {
            ui.add_space(side_margin);
            ui.vertical(|ui| {
                ui.set_width(container_w);

                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "{} {}",
                            ph::SHIELD_CHECK,
                            locale.pick("安全与数字签名工作台", "Security & Digital Signatures")
                        ))
                        .size(20.0)
                        .strong(),
                    );
                    ui.add_space(10.0);
                    ui.colored_label(
                        palette.muted,
                        locale.pick(
                            "离线加密与数字签名 · AES-256 / PKCS#7 / PAdES",
                            "Offline encryption & digital signatures · AES-256 / PKCS#7 / PAdES",
                        ),
                    );
                });
                ui.add_space(10.0);

                if let Some(job_label) = ctx.active_job {
                    show_studio_job_banner(ui, job_label, locale, palette, &mut cmd);
                    ui.add_space(10.0);
                }

                let gap = 18.0;
                let card_w = ((container_w - gap) * 0.5).max(340.0);
                ui.horizontal_top(|ui| {
                    ui.set_width(container_w);
                    ui.allocate_ui_with_layout(
                        Vec2::new(card_w, 0.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            show_encryption_card(ui, state, ctx, busy, &mut cmd);
                        },
                    );
                    ui.add_space(gap);
                    ui.allocate_ui_with_layout(
                        Vec2::new(card_w, 0.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            show_signature_card(ui, state, ctx, busy, &mut cmd);
                        },
                    );
                });
            });
        });
        ui.add_space(24.0);
    });

    cmd
}

fn show_encryption_card(
    ui: &mut egui::Ui,
    state: &mut SecurityState,
    ctx: &SecurityStudioContext<'_>,
    busy: bool,
    cmd: &mut Option<Cmd>,
) {
    let locale = ctx.locale;
    let palette = ctx.palette;
    studio_card_frame(palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.set_min_height(520.0);
        ui.label(
            RichText::new(format!(
                "{} {}",
                ph::LOCK_KEY,
                locale.pick("PDF 加密与权限管理", "Encryption & Permissions")
            ))
            .size(16.0)
            .strong(),
        );
        ui.add_space(6.0);
        show_encryption_status_header(ui, ctx, cmd);
        ui.add_space(10.0);
        ui.separator();
        ui.add_space(8.0);
        show_encryption_form(ui, state, ctx, busy, cmd);
        if ctx.security_info.is_some_and(|i| i.encrypted) {
            show_decryption_section(ui, state, locale, busy, cmd);
        }
    });
}

fn show_encryption_status_header(
    ui: &mut egui::Ui,
    ctx: &SecurityStudioContext<'_>,
    cmd: &mut Option<Cmd>,
) {
    let locale = ctx.locale;
    let palette = ctx.palette;
    if let (Some(title), Some(info)) = (ctx.active_doc_title, ctx.security_info) {
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(palette.accent, ph::FILE_PDF);
            ui.strong(title);
            ui.colored_label(
                palette.muted,
                format!("({} {})", ctx.active_doc_pages, locale.pick("页", "pages")),
            );
            if info.encrypted {
                let algo = info
                    .algorithm
                    .map_or(locale.pick("已加密", "Encrypted"), |a| a.label());
                let role = if info.unlocked_as_owner {
                    locale.pick("所有者权限", "Owner Access")
                } else {
                    locale.pick("受限用户会话", "Restricted User")
                };
                ui.colored_label(
                    palette.warn,
                    format!("{} {algo} (R={}) · {role}", ph::LOCK_SIMPLE, info.revision),
                );
            } else {
                ui.colored_label(
                    palette.ok,
                    format!(
                        "{} {}",
                        ph::LOCK_OPEN,
                        locale.pick("当前未加密", "Unencrypted")
                    ),
                );
            }
        });
        ui.add_space(6.0);
        show_live_permissions_strip(ui, info, locale, palette);
    } else {
        ui.horizontal(|ui| {
            ui.colored_label(
                palette.muted,
                locale.pick("请先打开一个 PDF 文档。", "Open a PDF document first."),
            );
            if ui
                .small_button(format!(
                    "{} {}",
                    ph::FOLDER_OPEN,
                    locale.pick("打开 PDF", "Open PDF")
                ))
                .clicked()
            {
                *cmd = Some(Cmd::OpenDialog);
            }
        });
    }
}

fn show_encryption_form(
    ui: &mut egui::Ui,
    state: &mut SecurityState,
    ctx: &SecurityStudioContext<'_>,
    busy: bool,
    cmd: &mut Option<Cmd>,
) {
    let locale = ctx.locale;
    let palette = ctx.palette;
    show_cipher_and_passwords(ui, state, locale);
    ui.add_space(8.0);
    show_permission_checkboxes(ui, &mut state.enc_permissions, locale, palette);

    let perms_restricted = state.enc_permissions != PdfPermissions::all();
    if perms_restricted
        && !state.enc_user_password.is_empty()
        && state.enc_owner_password.is_empty()
    {
        ui.add_space(4.0);
        ui.colored_label(
            palette.warn,
            RichText::new(locale.pick(
                "提示：请设置不同的权限密码 (Owner)，否则使用打开密码将自动获得所有者权限。",
                "Tip: Set a distinct Owner password; otherwise the open password grants Owner access.",
            ))
            .size(11.0),
        );
    }

    let pw_confirmed = state.encrypt_passwords_confirmed();
    if !pw_confirmed {
        ui.add_space(4.0);
        ui.colored_label(
            palette.error,
            RichText::new(locale.pick(
                "两次输入的密码不一致，请核对后再加密。",
                "Password confirmation does not match.",
            ))
            .size(11.5),
        );
    }

    ui.add_space(10.0);
    let has_pw = !state.enc_user_password.is_empty() || !state.enc_owner_password.is_empty();
    let can_enc = ctx.active_doc_title.is_some() && !busy && has_pw && pw_confirmed;
    let dis_tip = if ctx.active_doc_title.is_none() {
        locale.pick("请先打开一个 PDF 文档", "Open a PDF document first")
    } else if busy {
        locale.pick("请等待当前后台任务完成", "Wait for active task to finish")
    } else if !has_pw {
        locale.pick(
            "请至少输入打开密码或权限密码",
            "Enter an Open or Master password first",
        )
    } else {
        locale.pick(
            "请确保两次输入的密码完全一致",
            "Ensure confirmation passwords match",
        )
    };
    let enc_lbl = format!(
        "{} {}",
        ph::LOCK,
        locale.pick("应用加密并另存为...", "Encrypt & Save As...")
    );
    if studio_cta_button(ui, palette, can_enc, 34.0, &enc_lbl, dis_tip).clicked() {
        *cmd = Some(Cmd::EncryptActivePdf);
    }
}

fn show_cipher_and_passwords(ui: &mut egui::Ui, state: &mut SecurityState, locale: Locale) {
    ui.horizontal(|ui| {
        ui.strong(locale.pick(
            "设置加密密码与文档权限",
            "Protect PDF with Password & Permissions",
        ));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let eye = if state.show_enc_passwords {
                ph::EYE_SLASH
            } else {
                ph::EYE
            };
            if ui
                .small_button(format!(
                    "{eye} {}",
                    if state.show_enc_passwords {
                        locale.pick("隐藏", "Hide")
                    } else {
                        locale.pick("显示", "Show")
                    }
                ))
                .clicked()
            {
                state.show_enc_passwords = !state.show_enc_passwords;
            }
        });
    });
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label(locale.pick("加密算法：", "Cipher:"));
        if ui
            .selectable_label(
                state.enc_algorithm == EncryptionAlgorithm::Aes256,
                locale.pick("AES-256 (推荐)", "AES-256 (Recommended)"),
            )
            .clicked()
        {
            state.enc_algorithm = EncryptionAlgorithm::Aes256;
        }
        if ui
            .selectable_label(
                state.enc_algorithm == EncryptionAlgorithm::Aes128,
                "AES-128",
            )
            .clicked()
        {
            state.enc_algorithm = EncryptionAlgorithm::Aes128;
        }
    });
    ui.add_space(6.0);

    let masked = !state.show_enc_passwords;
    show_enc_password_grid(ui, state, masked, locale);
}

fn show_enc_password_grid(
    ui: &mut egui::Ui,
    state: &mut SecurityState,
    masked: bool,
    locale: Locale,
) {
    egui::Grid::new("rpg_enc_pw_grid")
        .num_columns(2)
        .spacing([10.0, 6.0])
        .show(ui, |ui| {
            ui.label(locale.pick("打开密码 (User)：", "Open Password (User):"));
            ui.add(
                egui::TextEdit::singleline(&mut state.enc_user_password)
                    .password(masked)
                    .desired_width(240.0)
                    .hint_text(
                        locale.pick("留空=无密码打开仅限权", "Optional (empty = open freely)"),
                    ),
            );
            ui.end_row();
            if state.enc_user_password.is_empty() && !state.enc_user_confirm.is_empty() {
                zeroize::Zeroize::zeroize(&mut state.enc_user_confirm);
            }
            if !state.enc_user_password.is_empty() {
                ui.label(locale.pick("确认打开密码：", "Confirm Open PW:"));
                ui.add(
                    egui::TextEdit::singleline(&mut state.enc_user_confirm)
                        .password(masked)
                        .desired_width(240.0)
                        .hint_text(locale.pick("再次输入打开密码", "Re-enter Open password")),
                );
                ui.end_row();
            }
            ui.label(locale.pick("权限密码 (Owner)：", "Master Password (Owner):"));
            ui.add(
                egui::TextEdit::singleline(&mut state.enc_owner_password)
                    .password(masked)
                    .desired_width(240.0)
                    .hint_text(
                        locale.pick("用于解锁权限与移除加密", "Required for permission control"),
                    ),
            );
            ui.end_row();
            if state.enc_owner_password.is_empty() && !state.enc_owner_confirm.is_empty() {
                zeroize::Zeroize::zeroize(&mut state.enc_owner_confirm);
            }
            if !state.enc_owner_password.is_empty() {
                ui.label(locale.pick("确认权限密码：", "Confirm Owner PW:"));
                ui.add(
                    egui::TextEdit::singleline(&mut state.enc_owner_confirm)
                        .password(masked)
                        .desired_width(240.0)
                        .hint_text(locale.pick("再次输入权限密码", "Re-enter Owner password")),
                );
                ui.end_row();
            }
        });
}
