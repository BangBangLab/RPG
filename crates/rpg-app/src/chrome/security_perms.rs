//! Permissions checkboxes, live capability chips, and active-job banner split
//! from [`super::security`] to keep each Security Studio module focused and concise.

use crate::chrome::security_state::SecurityState;
use crate::commands::Cmd;
use crate::i18n::Locale;
use crate::theme::Palette;
use eframe::egui::{self, RichText};
use egui_phosphor::regular as ph;
use rpg_model::{PdfPermissions, SecurityInfo};

pub(super) fn show_permission_checkboxes(
    ui: &mut egui::Ui,
    perms: &mut PdfPermissions,
    locale: Locale,
    palette: Palette,
) {
    ui.colored_label(
        palette.muted,
        locale.pick(
            "用户会话允许的操作权限：",
            "Permissions granted to User sessions:",
        ),
    );
    ui.add_space(4.0);
    egui::Grid::new("rpg_perm_checks")
        .num_columns(2)
        .spacing([14.0, 4.0])
        .show(ui, |ui| {
            let prev_high = perms.print_high;
            ui.checkbox(
                &mut perms.print_high,
                locale.pick("允许高清打印", "High-Res Printing"),
            );
            if perms.print_high && !prev_high {
                perms.print_low = true;
            }
            ui.checkbox(
                &mut perms.copy_extract,
                locale.pick("允许复制文字与图像", "Copy / Extract Text"),
            );
            ui.end_row();
            ui.checkbox(
                &mut perms.annotate_forms,
                locale.pick("允许批注与评论", "Annotate & Comment"),
            );
            ui.checkbox(
                &mut perms.fill_forms,
                locale.pick("允许填写表单与签名", "Fill Forms & Sign"),
            );
            ui.end_row();
            ui.checkbox(
                &mut perms.assemble,
                locale.pick("允许组织页面（旋转/重排）", "Assemble Pages"),
            );
            ui.checkbox(
                &mut perms.modify_contents,
                locale.pick("允许修改正文/脱敏", "Modify Contents"),
            );
            ui.end_row();
            ui.checkbox(
                &mut perms.accessibility,
                locale.pick("允许辅助阅读提取", "Accessibility Access"),
            );
            ui.checkbox(
                &mut perms.print_low,
                locale.pick("允许低分辨率打印", "Low-Res Printing"),
            );
            if !perms.print_low {
                perms.print_high = false;
            }
            ui.end_row();
        });
}

pub(super) fn show_decryption_section(
    ui: &mut egui::Ui,
    state: &mut SecurityState,
    locale: Locale,
    busy: bool,
    cmd: &mut Option<Cmd>,
) {
    ui.add_space(10.0);
    ui.separator();
    ui.add_space(8.0);
    ui.strong(locale.pick("移除当前 PDF 加密", "Remove Encryption from Active PDF"));
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut state.unlock_owner_password)
                .password(!state.show_unlock_password)
                .desired_width(185.0)
                .hint_text(locale.pick("输入所有者密码...", "Enter Owner password...")),
        );
        let eye = if state.show_unlock_password {
            ph::EYE_SLASH
        } else {
            ph::EYE
        };
        if ui
            .small_button(eye)
            .on_hover_text(locale.pick("显示/隐藏密码", "Show/hide password"))
            .clicked()
        {
            state.show_unlock_password = !state.show_unlock_password;
        }
        let can_unlock = !busy && !state.unlock_owner_password.is_empty();
        let dis_tip = if busy {
            locale.pick("请等待当前后台任务完成", "Wait for active task to finish")
        } else {
            locale.pick("请先输入所有者密码", "Enter the Owner password first")
        };
        if ui
            .add_enabled(
                can_unlock,
                egui::Button::new(format!(
                    "{} {}",
                    ph::LOCK_OPEN,
                    locale.pick("解密并另存为...", "Unlock & Save As...")
                )),
            )
            .on_disabled_hover_text(dis_tip)
            .clicked()
        {
            *cmd = Some(Cmd::DecryptActivePdf);
        }
    });
}

pub(super) fn show_live_permissions_strip(
    ui: &mut egui::Ui,
    info: &SecurityInfo,
    locale: Locale,
    palette: Palette,
) {
    let chips = [
        (info.can_print(), locale.pick("打印", "Print")),
        (info.can_copy(), locale.pick("复制", "Copy")),
        (info.can_annotate(), locale.pick("批注", "Annotate")),
        (info.can_fill_forms(), locale.pick("表单", "Forms")),
        (info.can_assemble(), locale.pick("组织页", "Organize")),
        (info.can_modify(), locale.pick("修改/脱敏", "Modify")),
    ];
    ui.horizontal_wrapped(|ui| {
        for (allowed, label) in chips {
            let (color, icon) = if allowed {
                (palette.ok, ph::CHECK_CIRCLE)
            } else {
                (palette.error, ph::PROHIBIT)
            };
            ui.colored_label(color, RichText::new(format!("{icon} {label}")).size(11.5));
        }
    });
}
