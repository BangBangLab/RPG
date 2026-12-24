//! Inline search bar (`Ctrl+F`) and bottom telemetry status bar.

use crate::commands::{Cmd, WorkspaceMode};
use crate::i18n::Locale;
use crate::tab::DocumentTab;
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText, Stroke};
use egui_phosphor::regular as ph;
use rpg_model::{RevisionCoverage, TextSource, TrustStatus};

/// Snapshot of runtime telemetry shown in the bottom status bar.
pub(crate) struct StatusTelemetry<'a> {
    pub locale: Locale,
    pub palette: Palette,
    pub ocr_pending: usize,
    pub tile_cache_bytes: usize,
    pub gpu_bytes: usize,
    pub active_job: Option<&'a str>,
    pub toast: Option<&'a str>,
}

/// Draw the inline find bar when visible for the active tab.
pub(crate) fn show_find_bar(
    ui: &mut egui::Ui,
    tab: &mut DocumentTab,
    locale: Locale,
    palette: Palette,
) -> Option<Cmd> {
    if !tab.search.visible {
        return None;
    }
    let mut cmd = None;
    egui::Panel::top("rpg_find_bar")
        .frame(
            egui::Frame::new()
                .fill(palette.panel_bg)
                .inner_margin(egui::Margin::symmetric(12, 5))
                .stroke(Stroke::new(1.0, palette.border)),
        )
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(ph::MAGNIFYING_GLASS);
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut tab.search.query)
                        .desired_width(240.0)
                        .hint_text(locale.pick("输入关键词或正则...", "Find text or regex...")),
                );
                if resp.changed()
                    || (resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                {
                    tab.run_search();
                }
                let mut opts_changed = false;
                if ui
                    .selectable_label(tab.search.options.case_sensitive, "Aa")
                    .on_hover_text(locale.pick("区分大小写", "Case sensitive"))
                    .clicked()
                {
                    tab.search.options.case_sensitive = !tab.search.options.case_sensitive;
                    opts_changed = true;
                }
                if ui
                    .selectable_label(tab.search.options.regex, ".*")
                    .on_hover_text(locale.pick("正则表达式", "Regular expression"))
                    .clicked()
                {
                    tab.search.options.regex = !tab.search.options.regex;
                    opts_changed = true;
                }
                if ui
                    .selectable_label(tab.search.options.whole_word, locale.pick("整词", "Word"))
                    .on_hover_text(locale.pick("全词匹配", "Whole word"))
                    .clicked()
                {
                    tab.search.options.whole_word = !tab.search.options.whole_word;
                    opts_changed = true;
                }
                if opts_changed {
                    tab.run_search();
                }

                if ui.button(ph::CARET_UP).clicked() {
                    cmd = Some(Cmd::FindPrev);
                }
                if ui.button(ph::CARET_DOWN).clicked() {
                    cmd = Some(Cmd::FindNext);
                }

                let counter = if tab.search.hits.is_empty() {
                    "0 / 0".to_owned()
                } else {
                    format!("{} / {}", tab.search.active_hit + 1, tab.search.hits.len())
                };
                ui.colored_label(palette.text_muted, counter);
                if let Some(err) = &tab.search.error {
                    ui.colored_label(Color32::from_rgb(210, 60, 50), err);
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button(ph::X).clicked() {
                        cmd = Some(Cmd::ToggleFind);
                    }
                });
            });
        });
    cmd
}

/// Compact Read-mode digital signature trust banner displayed when a PDF carries signatures.
pub(crate) fn show_signature_banner(
    ui: &mut egui::Ui,
    tab: &DocumentTab,
    locale: Locale,
    palette: Palette,
) -> Option<Cmd> {
    let sigs = tab.signatures.as_ref()?;
    if sigs.is_empty() {
        return None;
    }

    let any_invalid = sigs.iter().any(|s| !s.is_cryptographically_valid());
    let any_mdp_violated = sigs.iter().any(|s| {
        matches!(
            s.coverage,
            RevisionCoverage::IncrementalUpdatesAfterSignature {
                doc_mdp_violated: true
            }
        )
    });
    let any_modified_after = sigs.iter().any(|s| {
        matches!(
            s.coverage,
            RevisionCoverage::IncrementalUpdatesAfterSignature { .. }
        )
    });
    let all_trusted = sigs
        .iter()
        .all(|s| s.is_cryptographically_valid() && matches!(s.trust, TrustStatus::TrustedByStore));

    let (bg, border, icon, fg, summary) = if any_invalid || any_mdp_violated {
        let bad = sigs
            .iter()
            .find(|s| {
                !s.is_cryptographically_valid()
                    || matches!(
                        s.coverage,
                        RevisionCoverage::IncrementalUpdatesAfterSignature {
                            doc_mdp_violated: true
                        }
                    )
            })
            .unwrap_or(&sigs[0]);
        (
            Color32::from_rgba_unmultiplied(210, 44, 44, 24),
            Color32::from_rgb(205, 48, 48),
            ph::SHIELD_WARNING,
            Color32::from_rgb(185, 32, 32),
            format!(
                "{} ({})",
                locale.pick(
                    "警告：检测到无效、被篡改或违反 DocMDP 锁定的数字签名！",
                    "WARNING: Invalid, tampered, or DocMDP-violated signature detected!",
                ),
                bad.signer_name
            ),
        )
    } else if all_trusted && !any_modified_after {
        let first = &sigs[0];
        (
            Color32::from_rgba_unmultiplied(22, 163, 74, 22),
            Color32::from_rgb(22, 163, 74),
            ph::SEAL_CHECK,
            Color32::from_rgb(16, 128, 60),
            format!(
                "{} ({}) · {}: {} ({}, {})",
                locale.pick(
                    "所有数字签名有效且受离线信任库认证",
                    "All digital signatures are valid and trusted"
                ),
                sigs.len(),
                locale.pick("签名人", "Signer"),
                first.signer_name,
                first.signature_algorithm,
                first.digest_algorithm,
            ),
        )
    } else {
        let focus = sigs
            .iter()
            .find(|s| {
                !matches!(s.trust, TrustStatus::TrustedByStore)
                    || !matches!(s.coverage, RevisionCoverage::WholeFile)
            })
            .unwrap_or(&sigs[0]);
        let note = if any_modified_after && all_trusted {
            locale.pick(
                "签后包含后续增量修订（请检查历史版本）",
                "Incremental updates were appended after signing",
            )
        } else if any_modified_after {
            locale.pick(
                "含签后增量修订且签发证书未加入本地信任库",
                "Incremental updates follow & signer not in TrustStore",
            )
        } else {
            locale.pick(
                "签发证书未加入本地信任库",
                "Signer certificate not in local TrustStore",
            )
        };
        (
            Color32::from_rgba_unmultiplied(217, 119, 6, 22),
            Color32::from_rgb(217, 119, 6),
            ph::SHIELD_CHECK,
            Color32::from_rgb(176, 94, 4),
            format!(
                "{} ({}) · {}: {} ({}, {}) · {note}",
                locale.pick(
                    "数字签名加密完整",
                    "Digital signature cryptographically valid"
                ),
                sigs.len(),
                locale.pick("签名人", "Signer"),
                focus.signer_name,
                focus.signature_algorithm,
                focus.digest_algorithm,
            ),
        )
    };

    let mut cmd = None;
    egui::Panel::top("rpg_sig_banner")
        .frame(
            egui::Frame::new()
                .fill(bg)
                .inner_margin(egui::Margin::symmetric(12, 6))
                .stroke(Stroke::new(1.0, border)),
        )
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.colored_label(
                    fg,
                    RichText::new(format!("{icon} {summary}"))
                        .strong()
                        .size(12.5),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .small_button(format!(
                            "{} {}",
                            ph::SHIELD_CHECK,
                            locale.pick("签名详情与信任管理", "Signature Details")
                        ))
                        .clicked()
                    {
                        cmd = Some(Cmd::SetWorkspaceMode(WorkspaceMode::Security));
                    }
                    if let Some((page, rect)) = sigs.first().and_then(|s| s.widget)
                        && ui
                            .small_button(format!(
                                "{} {}",
                                ph::MAP_PIN,
                                locale.pick("定位印章", "Jump to Seal")
                            ))
                            .clicked()
                    {
                        cmd = Some(Cmd::GoToPage(page, Some((rect.y0 - 40.0).max(0.0))));
                    }
                });
            });
            let _ = palette;
        });
    cmd
}

/// Bottom status bar displaying IO mode, text layer source, index progress, OCR queue, and cache MB.
pub(crate) fn show_status_bar(
    ui: &mut egui::Ui,
    tab: Option<&DocumentTab>,
    info: &StatusTelemetry<'_>,
) {
    let locale = info.locale;
    let palette = info.palette;
    egui::Panel::bottom("rpg_status_bar")
        .frame(
            egui::Frame::new()
                .fill(palette.chrome_bg)
                .inner_margin(egui::Margin::symmetric(12, 4))
                .stroke(Stroke::new(1.0, palette.border)),
        )
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                if let Some(tab) = tab {
                    let meta = tab.doc.metadata();
                    ui.label(
                        RichText::new(format!(
                            "P.{} / {}  |  PDF {}  |  {:.2} MiB ({:?})",
                            tab.current_page.to_number(),
                            meta.page_count,
                            meta.pdf_version,
                            meta.file_size_bytes as f64 / (1024.0 * 1024.0),
                            tab.doc.backing_mode()
                        ))
                        .size(12.0),
                    );
                    ui.separator();

                    let source_badge = match tab.page_text(tab.current_page) {
                        Some(layer) if layer.source == TextSource::Ocr => {
                            locale.pick("文字源: 离线OCR", "Text: Offline OCR")
                        }
                        Some(layer) if layer.is_likely_scanned() => {
                            locale.pick("文字源: 扫描图", "Text: Scanned Image")
                        }
                        _ => locale.pick("文字源: 原生文字层", "Text: Native"),
                    };
                    ui.colored_label(palette.accent, RichText::new(source_badge).size(12.0));

                    let prog = tab.text_index.progress();
                    if prog.indexed_pages < prog.total_pages {
                        ui.separator();
                        ui.colored_label(
                            palette.text_muted,
                            RichText::new(format!(
                                "{} {:.0}%",
                                locale.pick("全文索引", "Indexing"),
                                prog.fraction() * 100.0
                            ))
                            .size(12.0),
                        );
                    }
                    let sec = tab.doc.security_info();
                    if let Some(pdfa_lvl) = tab.doc.declared_pdfa_level() {
                        ui.separator();
                        ui.colored_label(
                            Color32::from_rgb(16, 138, 70),
                            RichText::new(format!("{} {}", ph::ARCHIVE, pdfa_lvl.label()))
                                .strong()
                                .size(12.0),
                        );
                    }
                    if sec.encrypted {
                        ui.separator();
                        let algo = sec.algorithm.map_or("ENC", |a| a.label());
                        let role = if sec.unlocked_as_owner {
                            locale.pick("所有者", "Owner")
                        } else {
                            locale.pick("受限", "User")
                        };
                        ui.colored_label(
                            Color32::from_rgb(194, 118, 12),
                            RichText::new(format!("{} {algo} ({role})", ph::LOCK_SIMPLE))
                                .size(12.0),
                        );
                    }
                    if let Some(sigs) = &tab.signatures
                        && !sigs.is_empty()
                    {
                        ui.separator();
                        let all_ok = sigs.iter().all(|s| {
                            s.is_cryptographically_valid()
                                && !matches!(
                                    s.coverage,
                                    RevisionCoverage::IncrementalUpdatesAfterSignature {
                                        doc_mdp_violated: true
                                    }
                                )
                        });
                        let (color, label) = if all_ok {
                            (
                                Color32::from_rgb(22, 148, 72),
                                format!(
                                    "{} {} {}",
                                    ph::SEAL_CHECK,
                                    sigs.len(),
                                    locale.pick("个签名有效", "Sig Valid")
                                ),
                            )
                        } else {
                            (
                                Color32::from_rgb(205, 44, 44),
                                format!(
                                    "{} {}",
                                    ph::SHIELD_WARNING,
                                    locale.pick("签名异常", "Sig Invalid")
                                ),
                            )
                        };
                        ui.colored_label(color, RichText::new(label).size(12.0));
                    }
                    if info.ocr_pending > 0 {
                        ui.separator();
                        ui.colored_label(
                            palette.accent,
                            RichText::new(format!(
                                "OCR: {} {}",
                                info.ocr_pending,
                                locale.pick("页队列中", "queued")
                            ))
                            .size(12.0),
                        );
                    }
                } else {
                    ui.colored_label(
                        palette.text_muted,
                        locale.pick("RPG — Rust PDF Glyph 就绪", "RPG — Rust PDF Glyph Ready"),
                    );
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.colored_label(
                        palette.text_muted,
                        RichText::new(format!(
                            "Cache {:.1} MiB | GPU {:.1} MiB",
                            info.tile_cache_bytes as f64 / (1024.0 * 1024.0),
                            info.gpu_bytes as f64 / (1024.0 * 1024.0),
                        ))
                        .size(11.5),
                    );
                    if let Some(job) = info.active_job {
                        ui.separator();
                        ui.colored_label(palette.accent, RichText::new(job).size(12.0));
                    } else if let Some(msg) = info.toast {
                        ui.separator();
                        ui.colored_label(palette.accent, RichText::new(msg).size(12.0));
                    }
                });
            });
        });
}
