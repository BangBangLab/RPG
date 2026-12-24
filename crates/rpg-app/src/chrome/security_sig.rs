//! Right-hand card of Security Studio: verified digital signatures list, offline CA
//! TrustStore management, PDF signing controls (including existing signature field
//! targeting & 4-corner visual placement preview), and self-signed cert generator.

use crate::chrome::security::{SecurityState, SecurityStudioContext, StampCorner};
use crate::chrome::security_certs::{show_cert_generator, show_verified_sig_item};
use crate::chrome::studio_ui::{studio_card_frame, studio_cta_button};
use crate::commands::Cmd;
use crate::i18n::Locale;
use crate::theme::{CanvasPalette, Palette};
use eframe::egui::{self, Pos2, Rect, RichText, Stroke, StrokeKind, Vec2};
use egui_phosphor::regular as ph;
use rpg_model::{DocMdpPermission, SignatureSubFilter};

pub(crate) fn show_signature_card(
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
        show_sig_header(ui, ctx, cmd);
        ui.add_space(8.0);
        show_sig_list(ui, ctx, cmd);
        ui.add_space(10.0);
        ui.separator();
        ui.add_space(8.0);
        show_sign_form(ui, state, ctx, busy, cmd);
        ui.add_space(10.0);
        ui.separator();
        ui.add_space(6.0);
        show_cert_generator(ui, state, locale, palette, busy, cmd);
    });
}

fn show_sig_header(ui: &mut egui::Ui, ctx: &SecurityStudioContext<'_>, cmd: &mut Option<Cmd>) {
    let locale = ctx.locale;
    let palette = ctx.palette;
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
        palette.muted,
        format!(
            "{}: {} {}",
            locale.pick("本地离线信任库", "Offline CA TrustStore"),
            ctx.trust_anchor_count,
            locale.pick("个根证书", "anchors")
        ),
    );
}

fn show_sig_list(ui: &mut egui::Ui, ctx: &SecurityStudioContext<'_>, cmd: &mut Option<Cmd>) {
    let locale = ctx.locale;
    let palette = ctx.palette;
    match ctx.signatures {
        Some(sigs) if !sigs.is_empty() => {
            for (idx, sig) in sigs.iter().enumerate() {
                show_verified_sig_item(ui, idx, sig, locale, palette, cmd);
                ui.add_space(6.0);
            }
        }
        Some(_) => {
            ui.colored_label(
                palette.muted,
                locale.pick(
                    "当前文档尚未包含任何数字签名。",
                    "Active document contains no digital signatures.",
                ),
            );
        }
        None if ctx.active_doc_title.is_some() => {
            ui.colored_label(
                palette.muted,
                locale.pick(
                    "正在后台流式验签...",
                    "Verifying signatures in background...",
                ),
            );
        }
        None => {}
    }
}

fn show_sign_form(
    ui: &mut egui::Ui,
    state: &mut SecurityState,
    ctx: &SecurityStudioContext<'_>,
    busy: bool,
    cmd: &mut Option<Cmd>,
) {
    let locale = ctx.locale;
    let palette = ctx.palette;
    ui.strong(locale.pick("签署当前 PDF（增量更新不破坏既有签名）", "Sign Active PDF"));
    ui.add_space(6.0);
    show_sign_cert_and_profile(ui, state, locale, palette, cmd);
    ui.add_space(6.0);
    show_seal_placement(ui, state, ctx);
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        ui.label(locale.pick("原因：", "Reason:"));
        ui.add(egui::TextEdit::singleline(&mut state.sign_reason).desired_width(148.0));
        ui.label(locale.pick("地点：", "Loc:"));
        ui.add(egui::TextEdit::singleline(&mut state.sign_location).desired_width(142.0));
    });
    ui.add_space(4.0);
    show_doc_mdp_selector(ui, state, locale);
    ui.add_space(10.0);
    let can_sign = ctx.active_doc_title.is_some() && state.p12_path.is_some() && !busy;
    let disabled_tip = if busy {
        locale.pick("后台任务执行中，请稍候", "A background job is running")
    } else if ctx.active_doc_title.is_none() {
        locale.pick("请先打开一个 PDF 文档", "Open a PDF document first")
    } else {
        locale.pick(
            "请先选择或生成一个 .p12 数字证书",
            "Choose or generate a .p12 certificate first",
        )
    };
    let sign_label = format!(
        "{} {}",
        ph::SIGNATURE,
        locale.pick("签署并另存为...", "Sign PDF & Save As...")
    );
    if studio_cta_button(ui, palette, can_sign, 34.0, &sign_label, disabled_tip).clicked() {
        *cmd = Some(Cmd::SignActivePdf);
    }
}

fn show_sign_cert_and_profile(
    ui: &mut egui::Ui,
    state: &mut SecurityState,
    locale: Locale,
    palette: Palette,
    cmd: &mut Option<Cmd>,
) {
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
            ui.colored_label(palette.text, RichText::new(name).strong());
        } else {
            ui.colored_label(palette.muted, locale.pick("未选择证书", "No .p12 selected"));
        }
    });
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(locale.pick("证书密码：", "Keystore PW:"));
        ui.add(
            egui::TextEdit::singleline(&mut state.p12_password)
                .password(!state.show_p12_password)
                .desired_width(148.0)
                .hint_text(locale.pick("输入 .p12 密码", "PKCS#12 passphrase")),
        );
        let eye = if state.show_p12_password {
            ph::EYE_SLASH
        } else {
            ph::EYE
        };
        if ui
            .small_button(eye)
            .on_hover_text(locale.pick("显示/隐藏密码", "Show/hide passphrase"))
            .clicked()
        {
            state.show_p12_password = !state.show_p12_password;
        }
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
}

fn show_seal_placement(
    ui: &mut egui::Ui,
    state: &mut SecurityState,
    ctx: &SecurityStudioContext<'_>,
) {
    let locale = ctx.locale;
    let palette = ctx.palette;
    if let Some(sel) = &state.selected_sig_field
        && !ctx.unsigned_sig_fields.iter().any(|(n, _)| n == sel)
    {
        state.selected_sig_field = None;
    }
    if !ctx.unsigned_sig_fields.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(palette.muted, locale.pick("目标签名域：", "Target Field:"));
            if ui
                .selectable_label(
                    state.selected_sig_field.is_none(),
                    locale.pick("自定义位置", "Custom Corner"),
                )
                .clicked()
            {
                state.selected_sig_field = None;
            }
            for (name, page) in &ctx.unsigned_sig_fields {
                let active = state.selected_sig_field.as_deref() == Some(name.as_str());
                if ui
                    .selectable_label(active, format!("{name} (P.{})", page.to_number()))
                    .clicked()
                {
                    state.selected_sig_field = Some(name.clone());
                    state.visible_stamp = true;
                }
            }
        });
        ui.add_space(4.0);
    }
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(
                    &mut state.visible_stamp,
                    locale.pick("绘制可视化签章", "Visible Seal"),
                );
                if state.visible_stamp && state.selected_sig_field.is_none() {
                    ui.label(locale.pick("页码", "Page"));
                    ui.add(
                        egui::TextEdit::singleline(&mut state.stamp_page_input).desired_width(36.0),
                    );
                }
            });
            if state.visible_stamp && state.selected_sig_field.is_none() {
                ui.horizontal_wrapped(|ui| {
                    for (corner, zh, en) in [
                        (StampCorner::TopLeft, "左上", "TL"),
                        (StampCorner::TopRight, "右上", "TR"),
                        (StampCorner::BottomLeft, "左下", "BL"),
                        (StampCorner::BottomRight, "右下", "BR"),
                    ] {
                        if ui
                            .selectable_label(state.stamp_corner == corner, locale.pick(zh, en))
                            .clicked()
                        {
                            state.stamp_corner = corner;
                        }
                    }
                });
            }
        });
        if state.visible_stamp && state.selected_sig_field.is_none() {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                paint_corner_mini_preview(ui, state.stamp_corner, palette);
            });
        }
    });
}

fn paint_corner_mini_preview(ui: &mut egui::Ui, corner: StampCorner, palette: Palette) {
    let cp = CanvasPalette::for_render_theme(rpg_render::RenderTheme::Normal);
    let (r, _) = ui.allocate_exact_size(Vec2::new(40.0, 52.0), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(r, 2u8, cp.paper_bg);
    p.rect_stroke(r, 2u8, Stroke::new(1.0, palette.border), StrokeKind::Inside);
    let sw = 18.0;
    let sh = 10.0;
    let pad = 4.0;
    let min = match corner {
        StampCorner::TopLeft => Pos2::new(r.left() + pad, r.top() + pad),
        StampCorner::TopRight => Pos2::new(r.right() - pad - sw, r.top() + pad),
        StampCorner::BottomLeft => Pos2::new(r.left() + pad, r.bottom() - pad - sh),
        StampCorner::BottomRight => Pos2::new(r.right() - pad - sw, r.bottom() - pad - sh),
    };
    let seal = Rect::from_min_size(min, Vec2::new(sw, sh));
    p.rect_filled(seal, 1u8, cp.selection);
    p.rect_stroke(
        seal,
        1u8,
        Stroke::new(1.2, cp.canvas_accent),
        StrokeKind::Inside,
    );
}

fn show_doc_mdp_selector(ui: &mut egui::Ui, state: &mut SecurityState, locale: Locale) {
    ui.horizontal_wrapped(|ui| {
        ui.label(locale.pick("签署后权限：", "Post-Sign Policy:"));
        for (opt, zh, en) in [
            (None, "常规签章", "Approval"),
            (
                Some(DocMdpPermission::NoChangesAllowed),
                "锁定文档",
                "Lock Document",
            ),
            (
                Some(DocMdpPermission::FormFillAndSign),
                "仅表单与续签",
                "Forms & Sign Only",
            ),
            (
                Some(DocMdpPermission::AnnotateFormFillAndSign),
                "允许批注与表单",
                "Annotate & Forms",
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
}
