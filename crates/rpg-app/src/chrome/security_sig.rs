//! Right-hand card of Security Studio: verified digital signatures list, offline CA
//! TrustStore management, PDF signing controls, and one-click self-signed cert generator.

use crate::chrome::security::{SecurityState, SecurityStudioContext, StampCorner, card_frame};
use crate::commands::Cmd;
use crate::i18n::Locale;
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText, Stroke, Vec2};
use egui_phosphor::regular as ph;
use rpg_model::{
    DocMdpPermission, IntegrityStatus, RevisionCoverage, SignatureSubFilter, SignatureVerification,
    TrustStatus,
};
use rpg_security::KeyAlgorithm;

pub(crate) fn show_signature_card(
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

        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!(
                    "{} {}",
                    ph::SEAL_CHECK,
                    locale.pick("数字签名与离线验签", "Digital Signatures & Verification")
                ))
                .size(16.0)
                .strong(),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .small_button(format!(
                        "{} {}",
                        ph::CERTIFICATE,
                        locale.pick("导入信任 CA...", "Import CA...")
                    ))
                    .clicked()
                {
                    *cmd = Some(Cmd::ImportTrustCa);
                }
                if ctx.active_doc_title.is_some()
                    && ui
                        .small_button(format!(
                            "{} {}",
                            ph::ARROWS_CLOCKWISE,
                            locale.pick("重新验签", "Re-verify")
                        ))
                        .clicked()
                {
                    *cmd = Some(Cmd::VerifyActiveSignatures);
                }
            });
        });

        ui.colored_label(
            palette.text_muted,
            format!(
                "{}: {} {}",
                locale.pick("本地离线信任库", "Offline CA TrustStore"),
                ctx.trust_anchor_count,
                locale.pick("个根证书", "anchors")
            ),
        );
        ui.add_space(8.0);

        match ctx.signatures {
            Some(sigs) if !sigs.is_empty() => {
                for (idx, sig) in sigs.iter().enumerate() {
                    show_verified_sig_item(ui, idx, sig, locale, palette, cmd);
                    ui.add_space(6.0);
                }
            }
            Some(_) => {
                ui.colored_label(
                    palette.text_muted,
                    locale.pick(
                        "当前文档尚未包含任何数字签名。",
                        "Active document contains no digital signatures.",
                    ),
                );
            }
            None if ctx.active_doc_title.is_some() => {
                ui.colored_label(
                    palette.text_muted,
                    locale.pick(
                        "正在后台流式验签...",
                        "Verifying signatures in background...",
                    ),
                );
            }
            None => {}
        }

        ui.add_space(10.0);
        ui.separator();
        ui.add_space(8.0);

        ui.strong(locale.pick("签署当前 PDF（增量更新不破坏既有签名）", "Sign Active PDF"));
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if ui
                .button(format!(
                    "{} {}",
                    ph::KEY,
                    locale.pick("选择 .p12 / .pfx...", "Choose .p12...")
                ))
                .clicked()
            {
                *cmd = Some(Cmd::PickP12File);
            }
            if let Some(p) = &state.p12_path {
                let name = p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("certificate.p12");
                ui.colored_label(palette.accent, name);
            } else {
                ui.colored_label(
                    palette.text_muted,
                    locale.pick("未选择证书", "No .p12 selected"),
                );
            }
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(locale.pick("证书密码：", "Keystore PW:"));
            ui.add(
                egui::TextEdit::singleline(&mut state.p12_password)
                    .password(true)
                    .desired_width(175.0)
                    .hint_text(locale.pick("输入 .p12 密码", "PKCS#12 passphrase")),
            );
            ui.label(locale.pick("格式：", "Profile:"));
            if ui
                .selectable_label(
                    state.sub_filter == SignatureSubFilter::EtsiCadesDetached,
                    "PAdES",
                )
                .clicked()
            {
                state.sub_filter = SignatureSubFilter::EtsiCadesDetached;
            }
            if ui
                .selectable_label(
                    state.sub_filter == SignatureSubFilter::AdbePkcs7Detached,
                    "PKCS#7",
                )
                .clicked()
            {
                state.sub_filter = SignatureSubFilter::AdbePkcs7Detached;
            }
        });
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(
                &mut state.visible_stamp,
                locale.pick("绘制可视化签章", "Visible Seal"),
            );
            if state.visible_stamp {
                ui.label(locale.pick("页码", "Page"));
                ui.add(egui::TextEdit::singleline(&mut state.stamp_page_input).desired_width(36.0));
                for (corner, zh, en) in [
                    (StampCorner::BottomRight, "右下", "BR"),
                    (StampCorner::BottomLeft, "左下", "BL"),
                    (StampCorner::TopRight, "右上", "TR"),
                ] {
                    if ui
                        .selectable_label(state.stamp_corner == corner, locale.pick(zh, en))
                        .clicked()
                    {
                        state.stamp_corner = corner;
                    }
                }
            }
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(locale.pick("原因：", "Reason:"));
            ui.add(egui::TextEdit::singleline(&mut state.sign_reason).desired_width(185.0));
            ui.label(locale.pick("地点：", "Loc:"));
            ui.add(egui::TextEdit::singleline(&mut state.sign_location).desired_width(175.0));
        });
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.label("DocMDP:");
            for (opt, zh, en) in [
                (None, "常规签章", "Approval"),
                (
                    Some(DocMdpPermission::NoChangesAllowed),
                    "P1 锁定",
                    "P1 Lock",
                ),
                (
                    Some(DocMdpPermission::FormFillAndSign),
                    "P2 仅表单/续签",
                    "P2 Forms",
                ),
                (
                    Some(DocMdpPermission::AnnotateFormFillAndSign),
                    "P3 批注",
                    "P3 Annot",
                ),
            ] {
                if ui
                    .selectable_label(state.doc_mdp == opt, locale.pick(zh, en))
                    .clicked()
                {
                    state.doc_mdp = opt;
                }
            }
        });

        ui.add_space(10.0);
        let can_sign = ctx.active_doc_title.is_some() && state.p12_path.is_some() && !busy;
        ui.with_layout(
            egui::Layout::top_down_justified(egui::Align::Center),
            |ui| {
                let btn = egui::Button::new(
                    RichText::new(format!(
                        "{} {}",
                        ph::SIGNATURE,
                        locale.pick("签署并另存为...", "Sign PDF & Save As...")
                    ))
                    .color(Color32::WHITE)
                    .strong(),
                )
                .fill(palette.accent)
                .min_size(Vec2::new(ui.available_width(), 34.0));
                if ui.add_enabled(can_sign, btn).clicked() {
                    *cmd = Some(Cmd::SignActivePdf);
                }
            },
        );

        ui.add_space(10.0);
        ui.separator();
        ui.add_space(6.0);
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
                ui.label("CN:");
                ui.add(egui::TextEdit::singleline(&mut state.gen_cn).desired_width(145.0));
                ui.label("Org:");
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
            ui.horizontal(|ui| {
                ui.label(locale.pick("保护密码：", "Passphrase:"));
                ui.add(
                    egui::TextEdit::singleline(&mut state.gen_password)
                        .password(true)
                        .desired_width(150.0),
                );
                if ui
                    .add_enabled(
                        !busy && !state.gen_cn.trim().is_empty(),
                        egui::Button::new(locale.pick("生成并保存 .p12...", "Generate .p12...")),
                    )
                    .clicked()
                {
                    *cmd = Some(Cmd::GenerateSelfSignedCert);
                }
            });
        });
    });
}

fn show_verified_sig_item(
    ui: &mut egui::Ui,
    idx: usize,
    sig: &SignatureVerification,
    locale: Locale,
    palette: Palette,
    cmd: &mut Option<Cmd>,
) {
    let doc_mdp_violated = matches!(
        sig.coverage,
        RevisionCoverage::IncrementalUpdatesAfterSignature {
            doc_mdp_violated: true
        }
    );
    let (stroke_color, badge_text) = if doc_mdp_violated {
        (
            Color32::from_rgb(205, 44, 44),
            locale.pick("违反 DocMDP /P 1 锁定", "DOCMDP /P 1 VIOLATED"),
        )
    } else {
        match (&sig.integrity, &sig.trust) {
            (IntegrityStatus::Valid, TrustStatus::TrustedByStore) => (
                Color32::from_rgb(22, 163, 74),
                locale.pick("有效且受信", "Valid & Trusted"),
            ),
            (IntegrityStatus::Valid, TrustStatus::SelfSigned) => (
                Color32::from_rgb(217, 119, 6),
                locale.pick("完整 · 自签证书", "Valid · Self-Signed"),
            ),
            (IntegrityStatus::Valid, _) => (
                Color32::from_rgb(217, 119, 6),
                locale.pick("完整 · 未知证书链", "Valid · Untrusted"),
            ),
            _ => (
                Color32::from_rgb(205, 44, 44),
                locale.pick("无效 / 已被篡改", "INVALID / TAMPERED"),
            ),
        }
    };

    egui::Frame::new()
        .fill(palette.canvas_bg)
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
                } => locale.pick("签后被改（违反 DocMDP /P 1）", "DocMDP /P 1 VIOLATED"),
                RevisionCoverage::IncrementalUpdatesAfterSignature {
                    doc_mdp_violated: false,
                } => locale.pick("签后含后续增量修订", "Incremental updates follow"),
            };
            ui.colored_label(
                palette.text_muted,
                RichText::new(format!(
                    "{} · {} · {} · {cov}",
                    sig.sub_filter.as_pdf_name(),
                    sig.signature_algorithm,
                    sig.digest_algorithm
                ))
                .size(11.5),
            );
            for w in &sig.warnings {
                ui.colored_label(Color32::from_rgb(194, 118, 12), RichText::new(w).size(11.0));
            }
            if !sig.cert_chain.is_empty() {
                ui.push_id(idx, |ui| {
                    egui::CollapsingHeader::new(
                        RichText::new(locale.pick("证书链详情", "Certificate Chain")).size(11.5),
                    )
                    .show(ui, |ui| {
                        for c in &sig.cert_chain {
                            ui.label(
                                RichText::new(format!(
                                    "• {} (Issuer: {}, {}..{})",
                                    c.subject, c.issuer, c.not_before, c.not_after
                                ))
                                .size(11.0),
                            );
                            ui.colored_label(
                                palette.text_muted,
                                RichText::new(format!("  SHA-256: {}", c.sha256_fingerprint))
                                    .size(10.5),
                            );
                        }
                    });
                });
            }
        });
}
