//! Always-visible 32px bottom navigation, zoom, and semantic status bar.
//!
//! Zero internal engine telemetry jargon (memory pool sizes, GPU counters, or I/O backing modes are omitted).

use super::status_nav::draw_right_nav_controls;
use crate::commands::{Cmd, WorkspaceMode};
use crate::i18n::Locale;
use crate::tab::DocumentTab;
use crate::theme::{Palette, bold, bounds, divider_h, font, glyph, hover, text_width};
use eframe::egui::{Align2, Color32, Rect, Ui, pos2};
use egui_phosphor::regular as ph;
use rpg_model::RevisionCoverage;

/// Snapshot of status bar state for one frame.
pub(crate) struct StatusInfo<'a> {
    pub locale: Locale,
    pub palette: Palette,
    pub ocr_pending: usize,
    pub active_job: Option<&'a str>,
    pub batch_running: Option<(usize, usize)>,
}

/// Draw the always-visible 32px bottom navigation & status bar strictly inside `r`.
pub(crate) fn show_status_bar(
    ui: &mut Ui,
    r: Rect,
    tab: Option<&DocumentTab>,
    info: &StatusInfo<'_>,
    page_jump_buf: &mut String,
) -> Option<Cmd> {
    let t = info.palette;
    let p = ui.painter();
    p.rect_filled(r, 0u8, t.paper);
    divider_h(p, r, r.top() + 0.5, t.border);

    let (right_limit, right_cmd) = draw_right_nav_controls(ui, r, tab, info, page_jump_buf);
    let left_cmd = draw_left_status(ui, r, right_limit, tab, info);
    left_cmd.or(right_cmd)
}

fn draw_left_status(
    ui: &Ui,
    r: Rect,
    right_limit: f32,
    tab: Option<&DocumentTab>,
    info: &StatusInfo<'_>,
) -> Option<Cmd> {
    let t = info.palette;
    let locale = info.locale;
    let p = ui.painter();
    let y = r.center().y;
    let mut x = r.left() + 14.0;
    let mut cmd = None;

    let (dot_col, status_txt) = if let Some(job) = info.active_job {
        (t.accent, job.to_owned())
    } else if let Some(tab) = tab {
        if tab.overlay.is_dirty() {
            (t.marker, locale.pick("未保存", "Unsaved").to_owned())
        } else {
            (t.ok, locale.pick("已保存", "Saved").to_owned())
        }
    } else {
        (t.muted, locale.pick("就绪", "Ready").to_owned())
    };

    p.circle_filled(pos2(x, y), 3.3, dot_col);
    x += 10.0;
    let text_w = text_width(p, &status_txt, font(12.0));
    if x + text_w < right_limit - 8.0 {
        p.text(
            pos2(x, y),
            Align2::LEFT_CENTER,
            &status_txt,
            font(12.0),
            t.minor,
        );
        x += text_w + 10.0;
    }

    if info.active_job.is_some() {
        let cancel_txt = locale.pick("取消", "Cancel");
        let cw = text_width(p, cancel_txt, font(11.5)) + 14.0;
        if x + cw < right_limit - 8.0 {
            let cr = bounds(x, y - 12.0, cw, 24.0);
            let resp = hover(
                ui,
                "status_cancel_job",
                cr,
                locale.pick("取消当前任务", "Cancel task"),
            );
            if resp.hovered() {
                p.rect_filled(cr, 5u8, t.hover);
            }
            p.text(
                cr.center(),
                Align2::CENTER_CENTER,
                cancel_txt,
                font(11.5),
                t.accent,
            );
            if resp.clicked() {
                cmd = Some(Cmd::CancelActiveJob);
            }
            x = cr.right() + 12.0;
        }
    }

    if let Some((done, total)) = info.batch_running {
        let lbl = format!("{} {done}/{total}", locale.pick("批处理", "Batch"));
        if let Some((nx, clicked)) = draw_status_chip(
            ui,
            x,
            y,
            right_limit,
            &StatusChipSpec {
                id: "status_batch_running",
                sym: ph::STACK,
                lbl: &lbl,
                tip: locale.pick("点击查看后台批处理进度", "Click to view running batch job"),
                color: t.accent,
            },
            t,
        ) {
            if clicked {
                cmd = Some(Cmd::SetWorkspaceMode(WorkspaceMode::Batch));
            }
            x = nx;
        }
    }

    if let Some(tab) = tab {
        let (x2, ocr_cmd) = draw_ocr_status_chip(ui, x, y, right_limit, tab, info);
        cmd = ocr_cmd.or(cmd);
        let sec_cmd = draw_security_status_chips(ui, x2, y, right_limit, tab, info);
        cmd = sec_cmd.or(cmd);
    }
    cmd
}

fn draw_ocr_status_chip(
    ui: &Ui,
    mut x: f32,
    y: f32,
    right_limit: f32,
    tab: &DocumentTab,
    info: &StatusInfo<'_>,
) -> (f32, Option<Cmd>) {
    let t = info.palette;
    let locale = info.locale;
    let p = ui.painter();
    let mut cmd = None;

    if tab.has_unpromoted_ocr() {
        let sec = tab.doc.security_info();
        let can_save =
            sec.can_annotate() || sec.can_fill_forms() || sec.can_assemble() || sec.can_modify();
        let lbl = locale.pick("嵌入 OCR 并保存", "Embed OCR & Save");
        let w = text_width(p, lbl, bold(11.5)) + 26.0;
        if x + w < right_limit - 8.0 {
            let pill = bounds(x, y - 12.0, w, 24.0);
            let tip = if can_save {
                locale.pick(
                    "将本次会话识别的 OCR 文字层写入 PDF 并保存",
                    "Embed session OCR text layer and save",
                )
            } else {
                locale.pick(
                    "受限只读文档无法嵌入 OCR 文字层",
                    "Read-only PDF cannot embed OCR layer",
                )
            };
            let resp = hover(ui, "status_embed_ocr", pill, tip);
            p.rect_filled(
                pill,
                5u8,
                if can_save && resp.hovered() {
                    t.selected
                } else {
                    t.code_bg
                },
            );
            let fg = if can_save { t.accent } else { t.muted };
            glyph(p, pos2(pill.left() + 11.0, y), ph::FLOPPY_DISK, 12.5, fg);
            p.text(
                pos2(pill.left() + 20.0, y),
                Align2::LEFT_CENTER,
                lbl,
                bold(11.5),
                fg,
            );
            if can_save && resp.clicked() {
                cmd = Some(Cmd::PromoteOcrLayer);
            }
            x = pill.right() + 10.0;
        }
    } else if info.ocr_pending > 0 {
        let lbl = format!("OCR · {}", info.ocr_pending);
        let w = text_width(p, &lbl, font(11.5));
        if x + w < right_limit - 8.0 {
            p.text(pos2(x, y), Align2::LEFT_CENTER, &lbl, font(11.5), t.accent);
            x += w + 12.0;
        }
    }
    (x, cmd)
}

struct StatusChipSpec<'a> {
    id: &'a str,
    sym: &'a str,
    lbl: &'a str,
    tip: &'a str,
    color: Color32,
}

fn draw_status_chip(
    ui: &Ui,
    x: f32,
    y: f32,
    right_limit: f32,
    spec: &StatusChipSpec<'_>,
    t: Palette,
) -> Option<(f32, bool)> {
    let p = ui.painter();
    let w = text_width(p, spec.lbl, font(11.5)) + 20.0;
    if x + w >= right_limit - 8.0 {
        return None;
    }
    let chip = bounds(x, y - 12.0, w, 24.0);
    let resp = hover(ui, spec.id, chip, spec.tip);
    if resp.hovered() {
        p.rect_filled(chip, 5u8, t.hover);
    }
    glyph(p, pos2(chip.left() + 8.0, y), spec.sym, 12.5, spec.color);
    p.text(
        pos2(chip.left() + 17.0, y),
        Align2::LEFT_CENTER,
        spec.lbl,
        font(11.5),
        spec.color,
    );
    Some((chip.right() + 8.0, resp.clicked()))
}

fn draw_security_status_chips(
    ui: &Ui,
    mut x: f32,
    y: f32,
    right_limit: f32,
    tab: &DocumentTab,
    info: &StatusInfo<'_>,
) -> Option<Cmd> {
    let t = info.palette;
    let locale = info.locale;
    let mut cmd = None;

    if tab.doc.security_info().encrypted
        && let Some((nx, clicked)) = draw_status_chip(
            ui,
            x,
            y,
            right_limit,
            &StatusChipSpec {
                id: "status_sec",
                sym: ph::LOCK_SIMPLE,
                lbl: locale.pick("已加密", "Encrypted"),
                tip: locale.pick("打开安全工作台", "Open Security"),
                color: t.warn,
            },
            t,
        )
    {
        if clicked {
            cmd = Some(Cmd::SetWorkspaceMode(WorkspaceMode::Security));
        }
        x = nx;
    }

    if let Some(sigs) = &tab.signatures
        && !sigs.is_empty()
    {
        let all_ok = sigs.iter().all(|s| {
            s.is_cryptographically_valid()
                && !matches!(
                    s.coverage,
                    RevisionCoverage::IncrementalUpdatesAfterSignature {
                        doc_mdp_violated: true
                    }
                )
        });
        let (color, sym, lbl) = if all_ok {
            (t.ok, ph::SEAL_CHECK, locale.pick("签名有效", "Signed"))
        } else {
            (
                t.error,
                ph::SHIELD_WARNING,
                locale.pick("签名异常", "Sig Warning"),
            )
        };
        if let Some((_, true)) = draw_status_chip(
            ui,
            x,
            y,
            right_limit,
            &StatusChipSpec {
                id: "status_sig",
                sym,
                lbl,
                tip: locale.pick("查看数字签名详情", "Inspect signatures"),
                color,
            },
            t,
        ) {
            cmd = Some(Cmd::SetWorkspaceMode(WorkspaceMode::Security));
        }
    }
    cmd
}
