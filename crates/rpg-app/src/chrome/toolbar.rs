//! Top tab strip, contextual workspace mode switcher, and shared toolbar controls.

use crate::chrome::edit_ui::show_edit_ribbon;
use crate::chrome::form_designer::show_forms_mode_ribbon;
use crate::chrome::ribbons::{show_annotate_ribbon, show_organize_ribbon, show_read_ribbon};
use crate::commands::{Cmd, EditTool, FormDesignTool, FormMode, PointerTool, WorkspaceMode};
use crate::i18n::Locale;
use crate::tab::DocumentTab;
use crate::theme::{Palette, UiTheme};
use eframe::egui::{self, Stroke};
use egui_phosphor::regular as ph;
use rpg_model::{AnnotColor, StampKind};
use rpg_render::RenderTheme;

/// Parameter snapshot passed into top chrome and mode ribbons (eliminates long arg lists).
pub(crate) struct ToolbarState<'a> {
    pub tabs: &'a [DocumentTab],
    pub active_tab: usize,
    pub locale: Locale,
    pub palette: Palette,
    pub ui_theme: UiTheme,
    pub render_theme: RenderTheme,
    pub mode: WorkspaceMode,
    pub edit_tool: EditTool,
    pub form_mode: FormMode,
    pub form_design_tool: FormDesignTool,
    pub tool: PointerTool,
    pub annot_color: AnnotColor,
    pub stamp_kind: &'a StampKind,
    pub sidebar_open: bool,
    pub auto_ocr: bool,
    pub show_ocr_overlay: bool,
}

/// Draw top tab strip + mode pills + contextual single-row action ribbon.
pub(crate) fn show_top_chrome(
    ui: &mut egui::Ui,
    state: &ToolbarState<'_>,
    page_jump_buf: &mut String,
) -> (Option<Cmd>, Option<usize>) {
    let mut cmd: Option<Cmd> = None;
    let mut switch_to: Option<usize> = None;

    egui::Panel::top("rpg_top_chrome")
        .frame(
            egui::Frame::new()
                .fill(state.palette.chrome_bg)
                .inner_margin(egui::Margin::symmetric(10, 6))
                .stroke(Stroke::new(1.0, state.palette.border)),
        )
        .show(ui, |ui| {
            // Tier 1: Compact document tabs + 9 single-row mode pills + right utility icons.
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.spacing_mut().button_padding = egui::Vec2::new(5.0, 2.5);
                for (idx, t) in state.tabs.iter().enumerate() {
                    let is_active = idx == state.active_tab;
                    let dirty = if t.overlay.is_dirty() { " •" } else { "" };
                    let short_title: String = if t.title.chars().count() > 16 {
                        format!("{}…", t.title.chars().take(15).collect::<String>())
                    } else {
                        t.title.clone()
                    };
                    let label = format!("{short_title}{dirty}");
                    if ui
                        .selectable_label(is_active, label)
                        .on_hover_text(&t.title)
                        .clicked()
                    {
                        switch_to = Some(idx);
                    }
                    if ui
                        .small_button(ph::X)
                        .on_hover_text(state.locale.pick("关闭标签", "Close Tab"))
                        .clicked()
                    {
                        cmd = Some(Cmd::CloseTab(idx));
                    }
                }
                if ui
                    .small_button(ph::PLUS)
                    .on_hover_text(state.locale.pick("打开 PDF (Ctrl+O)", "Open PDF (Ctrl+O)"))
                    .clicked()
                {
                    cmd = Some(Cmd::OpenDialog);
                }

                ui.separator();

                for (m, icon, zh, en) in [
                    (WorkspaceMode::Read, ph::BOOK_OPEN_TEXT, "阅读", "Read"),
                    (WorkspaceMode::Edit, ph::PENCIL_LINE, "编辑", "Edit"),
                    (WorkspaceMode::Annotate, ph::HIGHLIGHTER_CIRCLE, "批注", "Annot"),
                    (WorkspaceMode::Organize, ph::SQUARES_FOUR, "页面", "Pages"),
                    (WorkspaceMode::Forms, ph::CHECK_SQUARE_OFFSET, "表单", "Forms"),
                    (WorkspaceMode::Convert, ph::ARROWS_LEFT_RIGHT, "转换", "Convert"),
                    (WorkspaceMode::Security, ph::SHIELD_CHECK, "安全", "Security"),
                    (WorkspaceMode::Diff, ph::GIT_DIFF, "对比", "Diff"),
                    (WorkspaceMode::Batch, ph::STACK, "批处理", "Batch"),
                ] {
                    let text = format!("{icon} {}", state.locale.pick(zh, en));
                    if ui.selectable_label(state.mode == m, text).clicked() {
                        cmd = Some(Cmd::SetWorkspaceMode(m));
                    }
                }

                show_right_controls(ui, state, &mut cmd);
            });

            ui.separator();

            // Tier 2: Single uncluttered contextual ribbon for the active mode.
            ui.horizontal_wrapped(|ui| {
                if ui
                    .button(format!(
                        "{} {}",
                        ph::FOLDER_OPEN,
                        state.locale.pick("打开", "Open")
                    ))
                    .clicked()
                {
                    cmd = Some(Cmd::OpenDialog);
                }
                if !matches!(
                    state.mode,
                    WorkspaceMode::Organize
                        | WorkspaceMode::Convert
                        | WorkspaceMode::Security
                        | WorkspaceMode::Diff
                        | WorkspaceMode::Batch
                ) && ui
                    .selectable_label(state.sidebar_open, ph::SIDEBAR_SIMPLE)
                    .on_hover_text(state.locale.pick("切换侧边栏", "Toggle Sidebar"))
                    .clicked()
                {
                    cmd = Some(Cmd::ToggleSidebar);
                }

                if state.mode == WorkspaceMode::Convert {
                    ui.separator();
                    ui.colored_label(
                        state.palette.text_muted,
                        state.locale.pick(
                            "双向纯 Rust 离线转换与 ISO 19005 PDF/A 长期归档（支持预检、1b/2b/2u/3b/3u/4 导出与关联附件）",
                            "Pure-Rust offline bidirectional converter & ISO 19005 PDF/A archival preflight & export",
                        ),
                    );
                } else if state.mode == WorkspaceMode::Security {
                    ui.separator();
                    ui.colored_label(
                        state.palette.text_muted,
                        state.locale.pick(
                            "100% 纯 Rust 离线安全：AES-256/128 加密权限控制、自签证书生成、PKCS#7 / PAdES 数字签名与流式验签",
                            "100% pure-Rust offline security: AES-256/128 encryption, X.509 cert gen, PKCS#7 / PAdES signing & verification",
                        ),
                    );
                } else if state.mode == WorkspaceMode::Diff {
                    ui.separator();
                    ui.colored_label(
                        state.palette.text_muted,
                        state.locale.pick(
                            "多文档智能对比：LCS 页面对齐 · 词级语义红绿高亮 · 像素热力图 · HTML5 / PDF 差异报告导出",
                            "Multi-document PDF diff: smart LCS page alignment, word highlights, pixel visual heatmap & HTML/PDF reports",
                        ),
                    );
                } else if state.mode == WorkspaceMode::Batch {
                    ui.separator();
                    ui.colored_label(
                        state.palette.text_muted,
                        state.locale.pick(
                            "多步骤批量文档工作流：多线程并行执行 OCR / 脱敏 / 水印 / PDF/A / 加密 / 数字签名，支持配方 JSON 与 CSV 报告",
                            "Multi-step batch document workflow: parallel OCR / Redact / Watermark / PDF/A / Encrypt / Sign with JSON recipes & CSV reports",
                        ),
                    );
                } else if let Some(tab) = state.tabs.get(state.active_tab) {
                    ui.separator();
                    match state.mode {
                        WorkspaceMode::Read => {
                            show_read_ribbon(ui, tab, state, page_jump_buf, &mut cmd);
                        }
                        WorkspaceMode::Edit => {
                            show_edit_ribbon(ui, tab, state.edit_tool, state.locale, &mut cmd);
                        }
                        WorkspaceMode::Annotate => show_annotate_ribbon(ui, tab, state, &mut cmd),
                        WorkspaceMode::Organize => {
                            show_organize_ribbon(ui, tab, state.locale, &mut cmd);
                        }
                        WorkspaceMode::Forms => {
                            show_forms_mode_ribbon(
                                ui,
                                tab,
                                state.form_mode,
                                state.form_design_tool,
                                state.locale,
                                &mut cmd,
                            );
                        }
                        WorkspaceMode::Convert
                        | WorkspaceMode::Security
                        | WorkspaceMode::Diff
                        | WorkspaceMode::Batch => {}
                    }
                }
            });
        });

    (cmd, switch_to)
}

fn show_right_controls(ui: &mut egui::Ui, state: &ToolbarState<'_>, cmd: &mut Option<Cmd>) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if ui
            .button(ph::COMMAND)
            .on_hover_text(
                state
                    .locale
                    .pick("命令面板 (Ctrl+Shift+P)", "Command Palette (Ctrl+Shift+P)"),
            )
            .clicked()
        {
            *cmd = Some(Cmd::TogglePalette);
        }
        if ui.button(state.locale.pick("EN", "中文")).clicked() {
            *cmd = Some(Cmd::ToggleLocale);
        }
        let paper_icon = match state.render_theme {
            RenderTheme::Normal => ph::SUN,
            RenderTheme::Sepia => ph::BOOK,
            RenderTheme::DarkInvert => ph::MOON,
        };
        if ui
            .button(paper_icon)
            .on_hover_text(state.locale.pick("切换纸张滤镜", "Cycle paper filter"))
            .clicked()
        {
            *cmd = Some(Cmd::CycleRenderTheme);
        }
        let theme_icon = match state.ui_theme {
            UiTheme::Light => ph::MOON_STARS,
            UiTheme::Dark => ph::SUN_DIM,
        };
        if ui
            .button(theme_icon)
            .on_hover_text(state.locale.pick("切换亮暗主题", "Toggle Light/Dark UI"))
            .clicked()
        {
            *cmd = Some(Cmd::ToggleUiTheme);
        }
    });
}
