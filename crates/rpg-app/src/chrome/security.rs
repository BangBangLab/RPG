//! Security & Signatures Studio workspace (`WorkspaceMode::Security`) providing
//! AES-256/128 encryption & permission controls, offline X.509 certificate generation,
//! PKCS#7 / PAdES digital signing, and streaming signature verification.

use crate::chrome::security_sig::show_signature_card;
use crate::commands::Cmd;
use crate::i18n::Locale;
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText, Stroke, Vec2};
use egui_phosphor::regular as ph;
use rpg_model::{
    DocMdpPermission, EncryptionAlgorithm, PdfPermissions, SecurityInfo, SignatureSubFilter,
    SignatureVerification,
};
use rpg_security::KeyAlgorithm;
use std::path::PathBuf;
use zeroize::Zeroize;

/// Corner preset for placing a visible signature seal on the target PDF page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum StampCorner {
    #[default]
    BottomRight,
    BottomLeft,
    TopRight,
}

/// Persistent UI configuration and password buffers for Security Studio.
#[derive(Clone)]
pub(crate) struct SecurityState {
    // Encryption / Permissions form
    pub enc_algorithm: EncryptionAlgorithm,
    pub enc_user_password: String,
    pub enc_owner_password: String,
    pub enc_permissions: PdfPermissions,
    pub unlock_owner_password: String,

    // Digital signing form
    pub p12_path: Option<PathBuf>,
    pub p12_password: String,
    pub sub_filter: SignatureSubFilter,
    pub visible_stamp: bool,
    pub stamp_page_input: String,
    pub stamp_corner: StampCorner,
    pub sign_reason: String,
    pub sign_location: String,
    pub doc_mdp: Option<DocMdpPermission>,

    // One-click offline self-signed certificate form
    pub gen_cn: String,
    pub gen_org: String,
    pub gen_algo: KeyAlgorithm,
    pub gen_password: String,
}

impl Default for SecurityState {
    fn default() -> Self {
        Self {
            enc_algorithm: EncryptionAlgorithm::Aes256,
            enc_user_password: String::new(),
            enc_owner_password: String::new(),
            enc_permissions: PdfPermissions::all(),
            unlock_owner_password: String::new(),
            p12_path: None,
            p12_password: String::new(),
            sub_filter: SignatureSubFilter::EtsiCadesDetached,
            visible_stamp: true,
            stamp_page_input: "1".to_owned(),
            stamp_corner: StampCorner::BottomRight,
            sign_reason: "Approved & Reviewed".to_owned(),
            sign_location: "Offline Workstation".to_owned(),
            doc_mdp: None,
            gen_cn: "RPG Local Signer".to_owned(),
            gen_org: "RPG Offline".to_owned(),
            gen_algo: KeyAlgorithm::P256,
            gen_password: String::new(),
        }
    }
}

impl std::fmt::Debug for SecurityState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SecurityState")
            .field("enc_algorithm", &self.enc_algorithm)
            .field("enc_passwords", &"<REDACTED>")
            .field("p12_path", &self.p12_path)
            .field("sub_filter", &self.sub_filter)
            .finish()
    }
}

impl Drop for SecurityState {
    fn drop(&mut self) {
        self.enc_user_password.zeroize();
        self.enc_owner_password.zeroize();
        self.unlock_owner_password.zeroize();
        self.p12_password.zeroize();
        self.gen_password.zeroize();
    }
}

/// Snapshot passed into [`show_security_studio`].
pub(crate) struct SecurityStudioContext<'a> {
    pub active_doc_title: Option<&'a str>,
    pub active_doc_pages: usize,
    pub security_info: Option<&'a SecurityInfo>,
    pub signatures: Option<&'a [SignatureVerification]>,
    pub trust_anchor_count: usize,
    pub locale: Locale,
    pub palette: Palette,
    pub active_job: Option<&'a str>,
}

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
        let container_w = avail_w.min(1180.0);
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
                        palette.text_muted,
                        locale.pick(
                            "100% 纯 Rust 离线加密与签名 · AES-256 / PKCS#7 / PAdES-B-B · 零网络依赖",
                            "100% pure-Rust offline security · AES-256 / PKCS#7 / PAdES-B-B · zero network I/O",
                        ),
                    );
                });
                let perms_restricted = state.enc_permissions != PdfPermissions::all();
        if perms_restricted
            && !state.enc_user_password.is_empty()
            && state.enc_owner_password.is_empty()
        {
            ui.add_space(4.0);
            ui.colored_label(
                Color32::from_rgb(194, 118, 12),
                RichText::new(locale.pick(
                    "提示：请设置不同的权限密码 (Owner)，否则使用打开密码将自动获得所有者权限。",
                    "Tip: Set a distinct Owner password; otherwise the open password grants Owner access.",
                ))
                .size(11.0),
            );
        }

        ui.add_space(10.0);

                if let Some(job_label) = ctx.active_job {
                    show_active_job_banner(ui, job_label, locale, palette, &mut cmd);
                    let perms_restricted = state.enc_permissions != PdfPermissions::all();
        if perms_restricted
            && !state.enc_user_password.is_empty()
            && state.enc_owner_password.is_empty()
        {
            ui.add_space(4.0);
            ui.colored_label(
                Color32::from_rgb(194, 118, 12),
                RichText::new(locale.pick(
                    "提示：请设置不同的权限密码 (Owner)，否则使用打开密码将自动获得所有者权限。",
                    "Tip: Set a distinct Owner password; otherwise the open password grants Owner access.",
                ))
                .size(11.0),
            );
        }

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
    card_frame(palette).show(ui, |ui| {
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

        if let (Some(title), Some(info)) = (ctx.active_doc_title, ctx.security_info) {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(palette.accent, ph::FILE_PDF);
                ui.strong(title);
                ui.colored_label(
                    palette.text_muted,
                    format!("({} {})", ctx.active_doc_pages, locale.pick("页", "pages")),
                );
                if info.encrypted {
                    let algo = info.algorithm.map_or("Encrypted", |a| a.label());
                    let role = if info.unlocked_as_owner {
                        locale.pick("所有者权限", "Owner Access")
                    } else {
                        locale.pick("受限用户会话", "Restricted User")
                    };
                    ui.colored_label(
                        Color32::from_rgb(194, 118, 12),
                        format!("{} {algo} (R={}) · {role}", ph::LOCK_SIMPLE, info.revision),
                    );
                } else {
                    ui.colored_label(
                        Color32::from_rgb(22, 148, 72),
                        format!(
                            "{} {}",
                            ph::LOCK_OPEN,
                            locale.pick("当前未加密", "Unencrypted")
                        ),
                    );
                }
            });
            ui.add_space(6.0);
            show_live_permissions_strip(ui, info, locale);
        } else {
            ui.horizontal(|ui| {
                ui.colored_label(
                    palette.text_muted,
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

        ui.add_space(10.0);
        ui.separator();
        ui.add_space(8.0);

        ui.strong(locale.pick(
            "设置加密密码与文档权限",
            "Protect PDF with Password & Permissions",
        ));
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(locale.pick("加密算法：", "Cipher:"));
            if ui
                .selectable_label(
                    state.enc_algorithm == EncryptionAlgorithm::Aes256,
                    locale.pick("AES-256 (推荐 · ISO 32000-2)", "AES-256 (Recommended)"),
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

        egui::Grid::new("rpg_enc_pw_grid")
            .num_columns(2)
            .spacing([10.0, 6.0])
            .show(ui, |ui| {
                ui.label(locale.pick("打开密码 (User)：", "Open Password (User):"));
                ui.add(
                    egui::TextEdit::singleline(&mut state.enc_user_password)
                        .password(true)
                        .desired_width(240.0)
                        .hint_text(
                            locale.pick("留空=无密码打开仅限权", "Optional (empty = open freely)"),
                        ),
                );
                ui.end_row();

                ui.label(locale.pick("权限密码 (Owner)：", "Master Password (Owner):"));
                ui.add(
                    egui::TextEdit::singleline(&mut state.enc_owner_password)
                        .password(true)
                        .desired_width(240.0)
                        .hint_text(
                            locale
                                .pick("用于解锁权限与移除加密", "Required for permission control"),
                        ),
                );
                ui.end_row();
            });

        ui.add_space(8.0);
        ui.colored_label(
            palette.text_muted,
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
                let prev_high = state.enc_permissions.print_high;
                ui.checkbox(
                    &mut state.enc_permissions.print_high,
                    locale.pick("允许高清打印", "High-Res Printing"),
                );
                if state.enc_permissions.print_high && !prev_high {
                    state.enc_permissions.print_low = true;
                }
                ui.checkbox(
                    &mut state.enc_permissions.copy_extract,
                    locale.pick("允许复制文字与图像", "Copy / Extract Text"),
                );
                ui.end_row();

                ui.checkbox(
                    &mut state.enc_permissions.annotate_forms,
                    locale.pick("允许批注与评论", "Annotate & Comment"),
                );
                ui.checkbox(
                    &mut state.enc_permissions.fill_forms,
                    locale.pick("允许填写表单与签名", "Fill Forms & Sign"),
                );
                ui.end_row();

                ui.checkbox(
                    &mut state.enc_permissions.assemble,
                    locale.pick("允许组织页面（旋转/重排）", "Assemble Pages"),
                );
                ui.checkbox(
                    &mut state.enc_permissions.modify_contents,
                    locale.pick("允许修改正文/脱敏", "Modify Contents"),
                );
                ui.end_row();

                ui.checkbox(
                    &mut state.enc_permissions.accessibility,
                    locale.pick("允许辅助阅读提取", "Accessibility Access"),
                );
                ui.checkbox(
                    &mut state.enc_permissions.print_low,
                    locale.pick("允许低分辨率打印", "Low-Res Printing"),
                );
                if !state.enc_permissions.print_low {
                    state.enc_permissions.print_high = false;
                }
                ui.end_row();
            });

        let perms_restricted = state.enc_permissions != PdfPermissions::all();
        if perms_restricted
            && !state.enc_user_password.is_empty()
            && state.enc_owner_password.is_empty()
        {
            ui.add_space(4.0);
            ui.colored_label(
                Color32::from_rgb(194, 118, 12),
                RichText::new(locale.pick(
                    "提示：请设置不同的权限密码 (Owner)，否则使用打开密码将自动获得所有者权限。",
                    "Tip: Set a distinct Owner password; otherwise the open password grants Owner access.",
                ))
                .size(11.0),
            );
        }

        ui.add_space(10.0);
        let has_pw = !state.enc_user_password.is_empty() || !state.enc_owner_password.is_empty();
        let can_enc = ctx.active_doc_title.is_some() && !busy && has_pw;
        ui.with_layout(
            egui::Layout::top_down_justified(egui::Align::Center),
            |ui| {
                let btn = egui::Button::new(
                    RichText::new(format!(
                        "{} {}",
                        ph::LOCK,
                        locale.pick("应用加密并另存为...", "Encrypt & Save As...")
                    ))
                    .color(Color32::WHITE)
                    .strong(),
                )
                .fill(palette.accent)
                .min_size(Vec2::new(ui.available_width(), 34.0));
                if ui.add_enabled(can_enc, btn).clicked() {
                    *cmd = Some(Cmd::EncryptActivePdf);
                }
            },
        );

        if ctx.security_info.is_some_and(|i| i.encrypted) {
            let perms_restricted = state.enc_permissions != PdfPermissions::all();
        if perms_restricted
            && !state.enc_user_password.is_empty()
            && state.enc_owner_password.is_empty()
        {
            ui.add_space(4.0);
            ui.colored_label(
                Color32::from_rgb(194, 118, 12),
                RichText::new(locale.pick(
                    "提示：请设置不同的权限密码 (Owner)，否则使用打开密码将自动获得所有者权限。",
                    "Tip: Set a distinct Owner password; otherwise the open password grants Owner access.",
                ))
                .size(11.0),
            );
        }

        ui.add_space(10.0);
            ui.separator();
            ui.add_space(8.0);
            ui.strong(locale.pick("移除当前 PDF 加密", "Remove Encryption from Active PDF"));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut state.unlock_owner_password)
                        .password(true)
                        .desired_width(210.0)
                        .hint_text(locale.pick("输入所有者密码...", "Enter Owner password...")),
                );
                let can_unlock = !busy && !state.unlock_owner_password.is_empty();
                if ui
                    .add_enabled(
                        can_unlock,
                        egui::Button::new(format!(
                            "{} {}",
                            ph::LOCK_OPEN,
                            locale.pick("解密并另存为...", "Unlock & Save As...")
                        )),
                    )
                    .clicked()
                {
                    *cmd = Some(Cmd::DecryptActivePdf);
                }
            });
        }
    });
}

fn show_live_permissions_strip(ui: &mut egui::Ui, info: &SecurityInfo, locale: Locale) {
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
                (Color32::from_rgb(22, 148, 72), ph::CHECK_CIRCLE)
            } else {
                (Color32::from_rgb(198, 52, 52), ph::PROHIBIT)
            };
            ui.colored_label(color, RichText::new(format!("{icon} {label}")).size(11.5));
        }
    });
}

fn show_active_job_banner(
    ui: &mut egui::Ui,
    label: &str,
    locale: Locale,
    palette: Palette,
    cmd: &mut Option<Cmd>,
) {
    egui::Frame::new()
        .fill(palette.panel_bg)
        .stroke(Stroke::new(1.2, palette.accent))
        .corner_radius(8u8)
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.add_space(6.0);
                ui.strong(label);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .button(format!(
                            "{} {}",
                            ph::X_CIRCLE,
                            locale.pick("取消", "Cancel")
                        ))
                        .clicked()
                    {
                        *cmd = Some(Cmd::CancelActiveJob);
                    }
                });
            });
        });
}

pub(crate) fn card_frame(palette: Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(palette.panel_bg)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(10u8)
        .inner_margin(egui::Margin::same(16))
}
