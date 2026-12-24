//! Slim self-drawn Find bar (`40px`, 150ms debounced async search, auto-select on focus,
//! IME-safe Enter/Esc, self-drawn ghost icons & aligned close button), dismissible Signature
//! verification banner (`36px`), and External File Change banner (`36px`) with clear action hierarchy.

use crate::app::{is_ime_busy, is_overlay_active};
use crate::commands::{Cmd, NavCmd, WorkspaceMode};
use crate::i18n::Locale;
use crate::tab::DocumentTab;
use crate::theme::{
    Palette, bold, bounds, darken_opaque, divider_h, font, glyph, hover, icon_button, mono, short,
    stroke, text_width,
};
use eframe::egui::{self, Align2, Color32, Key, Modifiers, Rect, Ui, UiBuilder, pos2, vec2};
use egui_phosphor::regular as ph;
use rpg_model::{IntegrityStatus, RevisionCoverage, SignatureVerification, TrustStatus};

pub(crate) const FIND_BAR_HEIGHT: f32 = 40.0;
pub(crate) const SIG_BANNER_HEIGHT: f32 = 36.0;
pub(crate) const EXTERNAL_BANNER_HEIGHT: f32 = 36.0;

/// Draw the slim self-drawn inline Find bar strictly inside `r`.
pub(crate) fn show_find_bar(
    ui: &mut Ui,
    r: Rect,
    tab: &mut DocumentTab,
    locale: Locale,
    t: Palette,
) -> Option<Cmd> {
    let p = ui.painter();
    p.rect_filled(r, 0u8, t.panel);
    divider_h(p, r, r.bottom() - 0.5, t.border);

    let mid = r.center().y;
    let close_r = bounds(r.right() - 32.0, mid - 12.0, 24.0, 24.0);
    if icon_button(
        ui,
        t,
        "find_bar_close",
        close_r,
        ph::X,
        locale.pick("关闭查找 (Esc)", "Close Find (Esc)"),
        false,
    ) {
        tab.search.visible = false;
    }

    let mut cmd = None;
    let inner = Rect::from_min_max(
        pos2(r.left() + 14.0, r.top() + 5.0),
        pos2(
            (close_r.left() - 8.0).max(r.left() + 80.0),
            r.bottom() - 5.0,
        ),
    );
    ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            show_find_input_and_nav(ui, tab, locale, t, &mut cmd);
            show_find_flags_and_status(ui, tab, locale, t);
        });
    });
    cmd
}

fn show_find_input_and_nav(
    ui: &mut Ui,
    tab: &mut DocumentTab,
    locale: Locale,
    t: Palette,
    cmd: &mut Option<Cmd>,
) {
    let (icon_r, _) = ui.allocate_exact_size(vec2(18.0, 24.0), egui::Sense::hover());
    glyph(
        ui.painter(),
        icon_r.center(),
        ph::MAGNIFYING_GLASS,
        14.5,
        t.minor,
    );

    let overlay_active = is_overlay_active(ui.ctx());
    let ime_busy = is_ime_busy(ui.ctx());
    let input_id = egui::Id::NULL.with(("rpg_find_bar_input", tab.doc.doc_id()));
    if !overlay_active && ime_busy && ui.memory(|m| m.has_focus(input_id)) {
        ui.ctx().input_mut(|i| {
            let _ = i.consume_key(Modifiers::NONE, Key::Enter);
            let _ = i.consume_key(Modifiers::NONE, Key::Escape);
        });
    }
    let resp = ui.add(
        egui::TextEdit::singleline(&mut tab.search.query)
            .id(input_id)
            .desired_width(236.0)
            .margin(egui::Margin::symmetric(8, 4))
            .hint_text(locale.pick("查找文档文本…", "Find in document…")),
    );
    if tab.search.focus_requested && !overlay_active {
        resp.request_focus();
        if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), input_id) {
            let range = egui::text::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(tab.search.query.chars().count()),
            );
            state.cursor.set_char_range(Some(range));
            state.store(ui.ctx(), input_id);
        }
        tab.search.focus_requested = false;
    }
    if resp.changed() {
        tab.search.schedule_debounced();
    }
    if !overlay_active && !ime_busy {
        let enter = ui.input(|i| i.key_pressed(Key::Enter));
        let shift = ui.input(|i| i.modifiers.shift);
        if (resp.has_focus() || resp.lost_focus()) && enter {
            if tab.search.query != tab.search.last_executed_query {
                tab.search.schedule_immediate();
            } else {
                *cmd = Some(if shift { Cmd::FindPrev } else { Cmd::FindNext });
            }
            resp.request_focus();
        }
        if (resp.has_focus() || resp.lost_focus())
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
        {
            tab.search.visible = false;
        }
    }

    let (prev_r, _) = ui.allocate_exact_size(vec2(24.0, 24.0), egui::Sense::hover());
    if icon_button(
        ui,
        t,
        "find_prev_btn",
        prev_r,
        ph::CARET_UP,
        locale.pick("上一处 (Shift+Enter)", "Previous (Shift+Enter)"),
        false,
    ) {
        *cmd = Some(Cmd::FindPrev);
    }
    let (next_r, _) = ui.allocate_exact_size(vec2(24.0, 24.0), egui::Sense::hover());
    if icon_button(
        ui,
        t,
        "find_next_btn",
        next_r,
        ph::CARET_DOWN,
        locale.pick("下一处 (Enter)", "Next (Enter)"),
        false,
    ) {
        *cmd = Some(Cmd::FindNext);
    }
}

fn find_flag_pill(
    ui: &mut Ui,
    id: &'static str,
    label: &str,
    tip: &str,
    active: bool,
    t: Palette,
) -> bool {
    let w = (text_width(ui.painter(), label, mono(11.5)) + 12.0).max(26.0);
    let (r, _) = ui.allocate_exact_size(vec2(w, 24.0), egui::Sense::hover());
    let resp = hover(ui, id, r, tip);
    if active {
        ui.painter().rect_filled(r, 5u8, t.selected);
        stroke(ui.painter(), r, 5, t.marker);
    } else if resp.hovered() {
        ui.painter().rect_filled(r, 5u8, t.hover);
    }
    ui.painter().text(
        r.center(),
        Align2::CENTER_CENTER,
        label,
        mono(11.5),
        if active {
            t.accent
        } else if resp.hovered() {
            t.ink
        } else {
            t.minor
        },
    );
    resp.clicked()
}

fn show_find_flags_and_status(ui: &mut Ui, tab: &mut DocumentTab, locale: Locale, t: Palette) {
    if find_flag_pill(
        ui,
        "find_flag_case",
        "Aa",
        locale.pick("区分大小写", "Match Case"),
        tab.search.options.case_sensitive,
        t,
    ) {
        tab.search.options.case_sensitive = !tab.search.options.case_sensitive;
        tab.search.schedule_immediate();
    }
    if find_flag_pill(
        ui,
        "find_flag_word",
        "W",
        locale.pick("全词匹配", "Whole Word"),
        tab.search.options.whole_word,
        t,
    ) {
        tab.search.options.whole_word = !tab.search.options.whole_word;
        tab.search.schedule_immediate();
    }
    if find_flag_pill(
        ui,
        "find_flag_regex",
        ".*",
        locale.pick("正则表达式", "Regex"),
        tab.search.options.regex,
        t,
    ) {
        tab.search.options.regex = !tab.search.options.regex;
        tab.search.schedule_immediate();
    }

    ui.add_space(4.0);
    if tab.search.in_progress {
        ui.spinner();
    } else {
        let counter = if tab.search.hits.is_empty() {
            if tab.search.query.is_empty() {
                String::new()
            } else {
                locale.pick("0 处匹配", "0 matches").to_owned()
            }
        } else {
            format!("{}/{}", tab.search.active_hit + 1, tab.search.hits.len())
        };
        ui.colored_label(t.muted, counter);
    }
    if let Some(err) = &tab.search.error {
        ui.colored_label(t.error, err);
    }
}

/// Returns `true` when the external disk-change notification banner should be shown.
#[must_use]
pub(crate) fn should_show_external_banner(tab: &DocumentTab) -> bool {
    tab.external_changed && !tab.external_change_dismissed
}

/// Draw the slim warning banner when the active PDF changed externally on disk.
pub(crate) fn show_external_change_banner(
    ui: &Ui,
    r: Rect,
    tab: &mut DocumentTab,
    locale: Locale,
    t: Palette,
) -> Option<Cmd> {
    if !should_show_external_banner(tab) {
        return None;
    }
    let p = ui.painter();
    p.rect_filled(r, 0u8, t.warn_bg);
    divider_h(p, r, r.bottom() - 0.5, t.border);

    let mid = r.center().y;
    glyph(p, pos2(r.left() + 20.0, mid), ph::WARNING, 15.5, t.warn);

    let close_r = bounds(r.right() - 32.0, mid - 12.0, 24.0, 24.0);
    let mut cmd = None;
    if icon_button(
        ui,
        t,
        "ext_banner_close",
        close_r,
        ph::X,
        locale.pick("忽略此次提示", "Dismiss"),
        false,
    ) {
        tab.external_change_dismissed = true;
    }

    // Secondary action: Save As (high-contrast control_border >= 3.0:1 on warn_bg).
    let save_as_txt = locale.pick("另存为…", "Save As…");
    let sw = text_width(p, save_as_txt, bold(12.0)) + 16.0;
    let save_r = bounds(close_r.left() - sw - 8.0, mid - 12.0, sw, 24.0);
    let s_resp = hover(ui, "ext_banner_save_as", save_r, save_as_txt);
    p.rect_filled(
        save_r,
        6u8,
        if s_resp.hovered() { t.hover } else { t.panel },
    );
    stroke(p, save_r, 6, t.control_border);
    p.text(
        save_r.center(),
        Align2::CENTER_CENTER,
        save_as_txt,
        bold(12.0),
        t.text,
    );
    if s_resp.clicked() {
        cmd = Some(Cmd::Nav(NavCmd::SaveDocumentAs));
    }

    // Primary recovery action: Reload (crimson button fill + white bold text >= 4.5:1).
    let reload_txt = locale.pick("重新加载", "Reload");
    let rw = text_width(p, reload_txt, bold(12.0)) + 18.0;
    let reload_r = bounds(save_r.left() - rw - 6.0, mid - 12.0, rw, 24.0);
    let r_resp = hover(ui, "ext_banner_reload", reload_r, reload_txt);
    let primary_bg = if r_resp.hovered() {
        darken_opaque(t.button, 0.88)
    } else {
        t.button
    };
    p.rect_filled(reload_r, 6u8, primary_bg);
    p.text(
        reload_r.center(),
        Align2::CENTER_CENTER,
        reload_txt,
        bold(12.0),
        Color32::WHITE,
    );
    if r_resp.clicked() {
        cmd = Some(Cmd::Nav(NavCmd::ReloadActiveDocument));
    }

    let msg = locale.pick(
        "此文档已在外部被修改。可重新加载磁盘版本，或将当前内容另存为新文件。",
        "This file was modified externally on disk. Reload from disk or Save As a copy.",
    );
    short(
        p,
        pos2(r.left() + 34.0, mid),
        msg,
        font(12.5),
        t.warn,
        (reload_r.left() - r.left() - 42.0).max(40.0),
    );
    cmd
}

/// Returns `true` when the signature status banner should be shown for `tab`.
#[must_use]
pub(crate) fn should_show_sig_banner(tab: &DocumentTab) -> bool {
    !tab.sig_banner_dismissed && tab.signatures.as_ref().is_some_and(|s| !s.is_empty())
}

fn summarize_signatures(
    sigs: &[SignatureVerification],
    locale: Locale,
    t: Palette,
) -> (Color32, Color32, &'static str, String) {
    let any_tampered = sigs.iter().any(|s| {
        matches!(
            s.integrity,
            IntegrityStatus::Tampered(_)
                | IntegrityStatus::Malformed(_)
                | IntegrityStatus::UnsupportedAlgorithm(_)
        ) || matches!(
            s.coverage,
            RevisionCoverage::IncrementalUpdatesAfterSignature {
                doc_mdp_violated: true
            }
        )
    });
    let all_trusted = sigs
        .iter()
        .all(|s| s.is_cryptographically_valid() && s.trust == TrustStatus::TrustedByStore);
    let any_post_mod = sigs.iter().any(|s| {
        matches!(
            s.coverage,
            RevisionCoverage::IncrementalUpdatesAfterSignature { .. }
        )
    });
    let latest_signer = sigs.last().map_or("Unknown", |s| s.signer_name.as_str());

    if any_tampered {
        (
            t.error_bg,
            t.error,
            ph::SHIELD_WARNING,
            locale
                .pick(
                    "警告：文档在签署后被篡改或签名无效！",
                    "Warning: Document tampered or signature invalid!",
                )
                .to_owned(),
        )
    } else if all_trusted && !any_post_mod {
        (
            t.ok_bg,
            t.ok,
            ph::SEAL_CHECK,
            format!(
                "{} ({}, {} {})",
                locale.pick(
                    "已签名且所有数字签名有效",
                    "Signed and all signatures are valid"
                ),
                latest_signer,
                sigs.len(),
                locale.pick("个签名", "sig(s)"),
            ),
        )
    } else {
        (
            t.warn_bg,
            t.warn,
            ph::SHIELD_CHECK,
            format!(
                "{} ({})",
                locale.pick(
                    "签名完整性有效（签发者尚未信任或存在签后合法增量）",
                    "Signature valid (untrusted signer or permitted post-sign update)",
                ),
                latest_signer,
            ),
        )
    }
}

/// Draw the slim dismissible signature verification status bar strictly inside `r`.
pub(crate) fn show_signature_banner(
    ui: &Ui,
    r: Rect,
    tab: &mut DocumentTab,
    locale: Locale,
    t: Palette,
) -> Option<Cmd> {
    let sigs = tab.signatures.as_deref()?;
    if sigs.is_empty() || tab.sig_banner_dismissed {
        return None;
    }
    let (bg, fg, sym, msg) = summarize_signatures(sigs, locale, t);

    let p = ui.painter();
    p.rect_filled(r, 0u8, bg);
    divider_h(p, r, r.bottom() - 0.5, t.border);

    let mid = r.center().y;
    glyph(p, pos2(r.left() + 20.0, mid), sym, 15.5, fg);

    let close_r = bounds(r.right() - 32.0, mid - 12.0, 24.0, 24.0);
    let mut cmd = None;
    if icon_button(
        ui,
        t,
        "sig_banner_close",
        close_r,
        ph::X,
        locale.pick("隐藏提示条", "Dismiss"),
        false,
    ) {
        tab.sig_banner_dismissed = true;
    }

    let detail_txt = locale.pick("查看详情", "Details");
    let dw = text_width(p, detail_txt, bold(12.0)) + 16.0;
    let detail_r = bounds(close_r.left() - dw - 6.0, mid - 12.0, dw, 24.0);
    let d_resp = hover(ui, "sig_banner_details", detail_r, detail_txt);
    p.rect_filled(
        detail_r,
        6u8,
        if d_resp.hovered() { t.hover } else { t.panel },
    );
    stroke(p, detail_r, 6, t.control_border);
    p.text(
        detail_r.center(),
        Align2::CENTER_CENTER,
        detail_txt,
        bold(12.0),
        fg,
    );
    if d_resp.clicked() {
        cmd = Some(Cmd::SetWorkspaceMode(WorkspaceMode::Security));
    }

    short(
        p,
        pos2(r.left() + 34.0, mid),
        &msg,
        font(12.5),
        fg,
        (detail_r.left() - r.left() - 42.0).max(40.0),
    );
    cmd
}
