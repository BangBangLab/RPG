//! Multi-Document Side-by-Side Comparison & Visual Diff Studio (`WorkspaceMode::Diff`).

use crate::chrome::diff_inspector::show_change_inspector;
use crate::chrome::diff_viewport::show_dual_viewport;
use crate::commands::Cmd;
use crate::i18n::Locale;
use crate::theme::{self, Palette, with_alpha};
use eframe::egui::{self, Color32, RichText, Stroke, TextureHandle, Vec2};
use egui_phosphor::regular as ph;
use rpg_model::{DiffReport, PageAlignMode};
use rpg_pdf::PdfDocument;
use std::path::PathBuf;
use std::sync::Arc;

/// Persistent UI state for the Document Diff Studio.
pub(crate) struct DiffState {
    pub doc_a: Option<Arc<PdfDocument>>,
    pub doc_a_label: String,
    pub doc_a_path: Option<PathBuf>,
    pub doc_b: Option<Arc<PdfDocument>>,
    pub doc_b_label: String,
    pub doc_b_path: Option<PathBuf>,
    pub align_mode: PageAlignMode,
    pub ignore_whitespace: bool,
    pub ignore_case: bool,
    pub auto_ocr: bool,
    pub show_heatmap: bool,
    pub report: Option<Arc<DiffReport>>,
    pub active_slot: usize,
    pub requested_preview: Option<(usize, bool)>,
    pub preview_gen: u64,
    pub preview_loading: bool,
    pub preview_zoom: f32,
    pub preview_pan: Vec2,
    pub tex_a: Option<(TextureHandle, [f32; 2])>,
    pub tex_b: Option<(TextureHandle, [f32; 2])>,
    pub tex_heatmap: Option<(TextureHandle, [f32; 2])>,
}

impl DiffState {
    /// Reset comparison report & cached preview bitmaps when source documents change.
    pub fn invalidate_results(&mut self) {
        self.report = None;
        self.requested_preview = None;
        self.preview_loading = false;
        self.tex_a = None;
        self.tex_b = None;
        self.tex_heatmap = None;
        self.preview_pan = Vec2::ZERO;
    }
}

impl Default for DiffState {
    fn default() -> Self {
        Self {
            doc_a: None,
            doc_a_label: String::new(),
            doc_a_path: None,
            doc_b: None,
            doc_b_label: String::new(),
            doc_b_path: None,
            align_mode: PageAlignMode::SmartContent,
            ignore_whitespace: true,
            ignore_case: false,
            auto_ocr: false,
            show_heatmap: false,
            report: None,
            active_slot: 0,
            requested_preview: None,
            preview_gen: 0,
            preview_loading: false,
            preview_zoom: 1.0,
            preview_pan: Vec2::ZERO,
            tex_a: None,
            tex_b: None,
            tex_heatmap: None,
        }
    }
}

/// Context passed into [`show_diff_studio`].
pub(crate) struct DiffStudioContext<'a> {
    pub has_active_tab: bool,
    pub locale: Locale,
    pub palette: Palette,
    pub active_job: Option<&'a str>,
}

/// Render the synchronized Side-by-Side Diff Studio with change inspector.
pub(crate) fn show_diff_studio(
    ui: &mut egui::Ui,
    state: &mut DiffState,
    ctx: &DiffStudioContext<'_>,
) -> Option<Cmd> {
    let mut cmd: Option<Cmd> = None;
    show_diff_header_bar(ui, state, ctx, &mut cmd);

    let Some(report) = state.report.clone() else {
        show_diff_empty_state(ui, ctx.locale, ctx.palette);
        return cmd;
    };
    if report.pages.is_empty() {
        return cmd;
    }
    state.active_slot = state.active_slot.min(report.pages.len() - 1);

    let pad = 14.0;
    let total_w = (ui.available_width() - pad * 2.0).max(740.0);
    let insp_w = 310.0f32.min(total_w * 0.30);
    let canvas_w = (total_w - insp_w - 14.0).max(400.0);

    ui.add_space(6.0);
    ui.horizontal_top(|ui| {
        ui.add_space(pad);
        ui.allocate_ui_with_layout(
            Vec2::new(canvas_w, ui.available_height()),
            egui::Layout::top_down(egui::Align::Min),
            |ui| show_dual_viewport(ui, state, &report, ctx.locale, ctx.palette),
        );
        ui.add_space(10.0);
        ui.allocate_ui_with_layout(
            Vec2::new(insp_w, ui.available_height()),
            egui::Layout::top_down(egui::Align::Min),
            |ui| show_change_inspector(ui, state, &report, ctx.locale, ctx.palette),
        );
    });
    cmd
}

fn show_diff_header_bar(
    ui: &mut egui::Ui,
    state: &mut DiffState,
    ctx: &DiffStudioContext<'_>,
    cmd: &mut Option<Cmd>,
) {
    let locale = ctx.locale;
    let palette = ctx.palette;
    let busy = ctx.active_job.is_some();

    let hdr = egui::Frame::new()
        .fill(palette.panel)
        .stroke(Stroke::NONE)
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            show_diff_doc_pickers(ui, state, ctx, busy, cmd);
            ui.add_space(5.0);
            show_diff_options_and_actions(ui, state, locale, palette, busy, cmd);
            if let Some(rep) = &state.report {
                ui.add_space(6.0);
                show_diff_kpi_row(ui, rep, locale, palette);
            }
        });
    let r = hdr.response.rect;
    theme::divider_h(ui.painter(), r, r.bottom(), palette.border);
}

fn show_diff_doc_pickers(
    ui: &mut egui::Ui,
    state: &DiffState,
    ctx: &DiffStudioContext<'_>,
    busy: bool,
    cmd: &mut Option<Cmd>,
) {
    let locale = ctx.locale;
    let palette = ctx.palette;
    let busy_tip = locale.pick(
        "对比任务运行中，请先等待或取消",
        "Comparison running — wait or cancel first",
    );
    ui.horizontal_wrapped(|ui| {
        ui.colored_label(palette.error, RichText::new("A:").strong());
        let lbl_a = if state.doc_a_label.is_empty() {
            locale.pick("未选择基线 PDF", "Select Base PDF").to_owned()
        } else {
            state.doc_a_label.clone()
        };
        ui.strong(lbl_a);
        if ui
            .add_enabled(
                !busy,
                egui::Button::new(format!(
                    "{} {}",
                    ph::FOLDER_OPEN,
                    locale.pick("选 A", "Pick A")
                ))
                .small(),
            )
            .on_disabled_hover_text(busy_tip)
            .clicked()
        {
            *cmd = Some(Cmd::DiffPickDocA);
        }
        if ctx.has_active_tab
            && ui
                .add_enabled(
                    !busy,
                    egui::Button::new(locale.pick("用当前页签", "Active Tab")).small(),
                )
                .on_disabled_hover_text(busy_tip)
                .clicked()
        {
            *cmd = Some(Cmd::DiffUseActiveAsA);
        }

        let can_swap = !busy && (state.doc_a.is_some() || state.doc_b.is_some());
        let swap_tip = if busy {
            busy_tip
        } else {
            locale.pick("请先至少选择一个文档", "Pick at least one document first")
        };
        if ui
            .add_enabled(
                can_swap,
                egui::Button::new(format!("{} A / B", ph::ARROWS_LEFT_RIGHT)).small(),
            )
            .on_hover_text(locale.pick("交换基线文档 A 与目标文档 B", "Swap Document A and B"))
            .on_disabled_hover_text(swap_tip)
            .clicked()
        {
            *cmd = Some(Cmd::DiffSwapDocs);
        }

        ui.colored_label(palette.ok, RichText::new("B:").strong());
        let lbl_b = if state.doc_b_label.is_empty() {
            locale
                .pick("未选择目标 PDF", "Select Target PDF")
                .to_owned()
        } else {
            state.doc_b_label.clone()
        };
        ui.strong(lbl_b);
        if ui
            .add_enabled(
                !busy,
                egui::Button::new(format!(
                    "{} {}",
                    ph::FOLDER_OPEN,
                    locale.pick("选 B", "Pick B")
                ))
                .small(),
            )
            .on_disabled_hover_text(busy_tip)
            .clicked()
        {
            *cmd = Some(Cmd::DiffPickDocB);
        }
    });
}

fn show_diff_options_and_actions(
    ui: &mut egui::Ui,
    state: &mut DiffState,
    locale: Locale,
    palette: Palette,
    busy: bool,
    cmd: &mut Option<Cmd>,
) {
    ui.horizontal_wrapped(|ui| {
        if ui
            .selectable_label(
                state.align_mode == PageAlignMode::SmartContent,
                locale.pick("智能对齐", "Smart Align"),
            )
            .clicked()
        {
            state.align_mode = PageAlignMode::SmartContent;
        }
        if ui
            .selectable_label(
                state.align_mode == PageAlignMode::Positional,
                locale.pick("逐页 1:1", "1:1 Positional"),
            )
            .clicked()
        {
            state.align_mode = PageAlignMode::Positional;
        }
        ui.separator();
        ui.checkbox(
            &mut state.ignore_whitespace,
            locale.pick("忽略空白", "Ignore Spaces"),
        );
        ui.checkbox(
            &mut state.ignore_case,
            locale.pick("忽略大小写", "Ignore Case"),
        );
        ui.checkbox(&mut state.auto_ocr, locale.pick("扫描页 OCR", "Auto OCR"));
        ui.checkbox(
            &mut state.show_heatmap,
            locale.pick("热力图叠加", "Visual Heatmap"),
        );
        ui.separator();

        if busy {
            ui.spinner();
            if ui
                .button(format!(
                    "{} {}",
                    ph::X_CIRCLE,
                    locale.pick("取消对比", "Cancel")
                ))
                .clicked()
            {
                *cmd = Some(Cmd::CancelActiveJob);
            }
        } else {
            show_diff_compare_button(ui, state, locale, palette, cmd);
        }

        if state.report.is_some() {
            show_diff_export_buttons(ui, locale, busy, cmd);
        }
    });
}

fn show_diff_compare_button(
    ui: &mut egui::Ui,
    state: &DiffState,
    locale: Locale,
    palette: Palette,
    cmd: &mut Option<Cmd>,
) {
    let can_run = state.doc_a.is_some() && state.doc_b.is_some();
    let (fill, fg, bstroke) = if can_run {
        (palette.button, Color32::WHITE, Stroke::NONE)
    } else {
        (
            palette.code_bg,
            palette.text,
            Stroke::new(1.0, palette.border),
        )
    };
    let run_btn = egui::Button::new(
        RichText::new(format!(
            "{} {}",
            ph::GIT_DIFF,
            locale.pick("开始对比", "Compare")
        ))
        .color(fg)
        .strong(),
    )
    .fill(fill)
    .stroke(bstroke);
    if ui
        .add_enabled(can_run, run_btn)
        .on_disabled_hover_text(locale.pick(
            "请先选择基线文档 A 与目标文档 B",
            "Pick both Base Document A and Target Document B first",
        ))
        .clicked()
    {
        *cmd = Some(Cmd::DiffRunCompare);
    }
}

fn show_diff_export_buttons(ui: &mut egui::Ui, locale: Locale, busy: bool, cmd: &mut Option<Cmd>) {
    let busy_tip = locale.pick(
        "后台任务运行中，请稍候",
        "Wait for the running job to finish",
    );
    ui.separator();
    if ui
        .add_enabled(
            !busy,
            egui::Button::new(format!("{} HTML", ph::EXPORT)).small(),
        )
        .on_disabled_hover_text(busy_tip)
        .clicked()
    {
        *cmd = Some(Cmd::DiffExportHtml);
    }
    if ui
        .add_enabled(
            !busy,
            egui::Button::new(format!("{} PDF", ph::FILE_PDF)).small(),
        )
        .on_disabled_hover_text(busy_tip)
        .clicked()
    {
        *cmd = Some(Cmd::DiffExportPdf);
    }
}

fn show_diff_kpi_row(ui: &mut egui::Ui, rep: &DiffReport, locale: Locale, palette: Palette) {
    ui.horizontal_wrapped(|ui| {
        let s = &rep.summary;
        kpi_pill(
            ui,
            palette.warn,
            &format!("{} {}", locale.pick("修改页", "Modified"), s.modified_pages),
        );
        kpi_pill(
            ui,
            palette.ok,
            &format!("+{} {}", s.added_pages, locale.pick("新增", "Added")),
        );
        kpi_pill(
            ui,
            palette.error,
            &format!("-{} {}", s.removed_pages, locale.pick("删除", "Removed")),
        );
        kpi_pill(
            ui,
            palette.accent,
            &format!(
                "{} {}",
                s.total_text_hunks,
                locale.pick("处文本差异", "Text Diffs")
            ),
        );
        if let Some(sim) = s.overall_visual_similarity {
            kpi_pill(
                ui,
                palette.ok,
                &format!("{}: {sim:.1}%", locale.pick("视觉相似度", "Visual Sim")),
            );
        }
        if s.metadata_changes > 0 {
            kpi_pill(
                ui,
                palette.muted,
                &format!(
                    "{} {}",
                    s.metadata_changes,
                    locale.pick("项属性变更", "Meta Diffs")
                ),
            );
        }
    });
}

fn show_diff_empty_state(ui: &mut egui::Ui, locale: Locale, palette: Palette) {
    ui.centered_and_justified(|ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(100.0);
            ui.label(
                RichText::new(format!(
                    "{} {}",
                    ph::GIT_DIFF,
                    locale.pick("多文档智能对比工作台", "Multi-Document PDF Diff Studio")
                ))
                .size(20.0)
                .strong(),
            );
            ui.add_space(8.0);
            ui.colored_label(
                palette.muted,
                locale.pick(
                    "请在上方选择基线文档 A 与目标文档 B，然后点击“开始对比”查看双页同步红绿高亮与像素热力图。",
                    "Pick Base Document A and Target Document B above, then click Compare for side-by-side highlights and visual heatmaps.",
                ),
            );
        });
    });
}

fn kpi_pill(ui: &mut egui::Ui, color: Color32, text: &str) {
    egui::Frame::new()
        .fill(with_alpha(color, 20))
        .stroke(Stroke::new(1.0, color))
        .corner_radius(99u8)
        .inner_margin(egui::Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.colored_label(color, RichText::new(text).strong().size(11.5));
        });
}
