//! Verified signature cards, certificate chain disclosure, and offline self-signed
//! certificate generator split from [`super::security_sig`].

use crate::chrome::security::SecurityState;
use crate::commands::Cmd;
use crate::i18n::Locale;
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText, Stroke};
use egui_phosphor::regular as ph;
use rpg_model::{
    CertSummary, IntegrityStatus, RevisionCoverage, SignatureVerification, TrustStatus,
};
use rpg_security::KeyAlgorithm;

pub(super) fn show_cert_generator(
    ui: &mut egui::Ui,
    state: &mut SecurityState,
    locale: Locale,
    palette: Palette,
    busy: bool,
    cmd: &mut Option<Cmd>,
) {
    egui::CollapsingHeader::new(
        RichText::new(format!(
            "{} {}",
            ph::SPARKLE,
            locale.pick(
                "离线一键生成自签证书 (.p12)",
                "Generate Offline Self-Signed Certificate (.p12)"
            )
        ))
        .strong(),
    )
    .default_open(state.p12_path.is_none())
    .show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(locale.pick("姓名：", "Name:"));
            ui.add(egui::TextEdit::singleline(&mut state.gen_cn).desired_width(142.0));
            ui.label(locale.pick("机构：", "Org:"));
            ui.add(egui::TextEdit::singleline(&mut state.gen_org).desired_width(120.0));
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(locale.pick("密钥：", "Key:"));
            for algo in [
                KeyAlgorithm::P256,
                KeyAlgorithm::P384,
                KeyAlgorithm::Rsa2048,
            ] {
                if ui
                    .selectable_label(state.gen_algo == algo, algo.label())
                    .clicked()
                {
                    state.gen_algo = algo;
                }
            }
        });
        ui.add_space(4.0);
        show_cert_gen_passphrase_fields(ui, state, locale, palette);
        ui.add_space(4.0);
        let confirmed = state.cert_gen_password_confirmed();
        let can_gen = !busy && !state.gen_cn.trim().is_empty() && confirmed;
        let dis_tip = if busy {
            locale.pick("请等待当前后台任务完成", "Wait for active task to finish")
        } else if state.gen_cn.trim().is_empty() {
            locale.pick("请输入证书持有者姓名", "Enter a certificate holder name")
        } else {
            locale.pick(
                "请确保两次输入的保护密码一致",
                "Confirm passphrase must match",
            )
        };
        if ui
            .add_enabled(
                can_gen,
                egui::Button::new(locale.pick("生成并保存 .p12...", "Generate .p12...")),
            )
            .on_disabled_hover_text(dis_tip)
            .clicked()
        {
            *cmd = Some(Cmd::GenerateSelfSignedCert);
        }
    });
}

fn show_cert_gen_passphrase_fields(
    ui: &mut egui::Ui,
    state: &mut SecurityState,
    locale: Locale,
    palette: Palette,
) {
    let masked = !state.show_gen_password;
    ui.horizontal(|ui| {
        ui.label(locale.pick("保护密码：", "Passphrase:"));
        ui.add(
            egui::TextEdit::singleline(&mut state.gen_password)
                .password(masked)
                .desired_width(128.0),
        );
        let eye = if state.show_gen_password {
            ph::EYE_SLASH
        } else {
            ph::EYE
        };
        if ui
            .small_button(eye)
            .on_hover_text(locale.pick("显示/隐藏密码", "Show/hide passphrase"))
            .clicked()
        {
            state.show_gen_password = !state.show_gen_password;
        }
    });
    if state.gen_password.is_empty() && !state.gen_password_confirm.is_empty() {
        zeroize::Zeroize::zeroize(&mut state.gen_password_confirm);
    }
    if !state.gen_password.is_empty() {
        ui.add_space(3.0);
        ui.horizontal(|ui| {
            ui.label(locale.pick("确认密码：", "Confirm:"));
            ui.add(
                egui::TextEdit::singleline(&mut state.gen_password_confirm)
                    .password(masked)
                    .desired_width(128.0),
            );
        });
    }
    if !state.cert_gen_password_confirmed() {
        ui.colored_label(
            palette.error,
            RichText::new(locale.pick("两次输入的保护密码不一致", "Passphrases do not match"))
                .size(11.5),
        );
    }
}

pub(super) fn show_verified_sig_item(
    ui: &mut egui::Ui,
    idx: usize,
    sig: &SignatureVerification,
    locale: Locale,
    palette: Palette,
    cmd: &mut Option<Cmd>,
) {
    let (stroke_color, badge_text) = sig_status_badge(sig, locale, palette);
    egui::Frame::new()
        .fill(palette.canvas)
        .stroke(Stroke::new(1.0, stroke_color))
        .corner_radius(6u8)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.strong(format!("#{} {}", idx + 1, sig.signer_name));
                ui.colored_label(stroke_color, RichText::new(badge_text).strong().size(12.0));
                if let Some((page, rect)) = sig.widget {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .small_button(format!("{} P.{}", ph::MAP_PIN, page.to_number()))
                            .clicked()
                        {
                            *cmd = Some(Cmd::GoToPage(page, Some((rect.y0 - 40.0).max(0.0))));
                        }
                    });
                }
            });
            let cov = match sig.coverage {
                RevisionCoverage::WholeFile => locale.pick("覆盖整份文档", "Whole file"),
                RevisionCoverage::IncrementalUpdatesAfterSignature {
                    doc_mdp_violated: true,
                } => locale.pick("签后被改（违反锁定策略）", "Post-Sign Lock Violated"),
                RevisionCoverage::IncrementalUpdatesAfterSignature {
                    doc_mdp_violated: false,
                } => locale.pick("签后含后续增量修订", "Incremental updates follow"),
            };
            ui.colored_label(
                palette.muted,
                RichText::new(format!(
                    "{} · {} · {} · {cov}",
                    sig.sub_filter.as_pdf_name(),
                    sig.signature_algorithm,
                    sig.digest_algorithm
                ))
                .size(11.5),
            );
            for w in &sig.warnings {
                ui.colored_label(palette.warn, RichText::new(w).size(11.0));
            }
            if !sig.cert_chain.is_empty() {
                show_sig_cert_chain(ui, idx, &sig.cert_chain, locale, palette);
            }
        });
}

fn sig_status_badge(
    sig: &SignatureVerification,
    locale: Locale,
    palette: Palette,
) -> (Color32, &'static str) {
    if matches!(
        sig.coverage,
        RevisionCoverage::IncrementalUpdatesAfterSignature {
            doc_mdp_violated: true
        }
    ) {
        return (
            palette.error,
            locale.pick("违反文档锁定策略", "DOCUMENT LOCK VIOLATED"),
        );
    }
    match (&sig.integrity, &sig.trust) {
        (IntegrityStatus::Valid, TrustStatus::TrustedByStore) => {
            (palette.ok, locale.pick("有效且受信", "Valid & Trusted"))
        }
        (IntegrityStatus::Valid, TrustStatus::SelfSigned) => (
            palette.warn,
            locale.pick("完整 · 自签证书", "Valid · Self-Signed"),
        ),
        (IntegrityStatus::Valid, _) => (
            palette.warn,
            locale.pick("完整 · 未知证书链", "Valid · Untrusted"),
        ),
        _ => (
            palette.error,
            locale.pick("无效 / 已被篡改", "INVALID / TAMPERED"),
        ),
    }
}

fn show_sig_cert_chain(
    ui: &mut egui::Ui,
    idx: usize,
    chain: &[CertSummary],
    locale: Locale,
    palette: Palette,
) {
    ui.push_id(idx, |ui| {
        egui::CollapsingHeader::new(
            RichText::new(locale.pick("证书链详情", "Certificate Chain")).size(11.5),
        )
        .show(ui, |ui| {
            for c in chain {
                ui.label(
                    RichText::new(format!(
                        "• {} ({}: {}, {}..{})",
                        c.subject,
                        locale.pick("签发方", "Issuer"),
                        c.issuer,
                        c.not_before,
                        c.not_after
                    ))
                    .size(11.0),
                );
                ui.colored_label(
                    palette.muted,
                    RichText::new(format!("  SHA-256: {}", c.sha256_fingerprint)).size(10.5),
                );
            }
        });
    });
}
