//! Multi-Document Side-by-Side Comparison & Visual Diff Studio (`WorkspaceMode::Diff`).

use crate::chrome::diff_inspector::show_change_inspector;
use crate::commands::Cmd;
use crate::i18n::Locale;
use crate::theme::Palette;
use eframe::egui::{self, Color32, Pos2, Rect, RichText, Stroke, TextureHandle, Vec2};
use egui_phosphor::regular as ph;
use rpg_model::{DiffReport, PageAlignMode, PageDiff, PageDiffStatus, PageRect};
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
    pub show_heatmap: bool,
    pub report: Option<DiffReport>,
    pub active_slot: usize,
    /// `(slot_index, include_heatmap)` requested for background rendering.
    pub requested_preview: Option<(usize, bool)>,
    pub preview_gen: u64,
    pub tex_a: Option<(TextureHandle, [f32; 2])>,
    pub tex_b: Option<(TextureHandle, [f32; 2])>,
    pub tex_heatmap: Option<(TextureHandle, [f32; 2])>,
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
            show_heatmap: false,
            report: None,
            active_slot: 0,
            requested_preview: None,
            preview_gen: 0,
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
    let locale = ctx.locale;
    let palette = ctx.palette;
    let busy = ctx.active_job.is_some();

    egui::Frame::new()
        .fill(palette.panel_bg)
        .stroke(Stroke::new(1.0, palette.border))
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(Color32::from_rgb(185, 28, 28), RichText::new("A:").strong());
                let lbl_a = if state.doc_a_label.is_empty() {
                    locale.pick("未选择基线 PDF", "Select Base PDF").to_owned()
                } else {
                    state.doc_a_label.clone()
                };
                ui.strong(lbl_a);
                if ui
                    .small_button(format!(
                        "{} {}",
                        ph::FOLDER_OPEN,
                        locale.pick("选 A", "Pick A")
                    ))
                    .clicked()
                {
                    cmd = Some(Cmd::DiffPickDocA);
                }
                if ctx.has_active_tab
                    && ui
                        .small_button(locale.pick("用当前页签", "Active Tab"))
                        .clicked()
                {
                    cmd = Some(Cmd::DiffUseActiveAsA);
                }

                ui.separator();
                ui.colored_label(Color32::from_rgb(21, 128, 61), RichText::new("B:").strong());
                let lbl_b = if state.doc_b_label.is_empty() {
                    locale
                        .pick("未选择目标 PDF", "Select Target PDF")
                        .to_owned()
                } else {
                    state.doc_b_label.clone()
                };
                ui.strong(lbl_b);
                if ui
                    .small_button(format!(
                        "{} {}",
                        ph::FOLDER_OPEN,
                        locale.pick("选 B", "Pick B")
                    ))
                    .clicked()
                {
                    cmd = Some(Cmd::DiffPickDocB);
                }

                ui.separator();
                if ui
                    .selectable_label(
                        state.align_mode == PageAlignMode::SmartContent,
                        locale.pick("智能对齐", "Smart LCS"),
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

                ui.checkbox(
                    &mut state.show_heatmap,
                    locale.pick("热力图叠加", "Visual Heatmap"),
                );

                let can_run = state.doc_a.is_some() && state.doc_b.is_some() && !busy;
                let run_btn = egui::Button::new(
                    RichText::new(format!(
                        "{} {}",
                        ph::GIT_DIFF,
                        locale.pick("开始对比", "Compare")
                    ))
                    .color(Color32::WHITE)
                    .strong(),
                )
                .fill(palette.accent);
                if ui.add_enabled(can_run, run_btn).clicked() {
                    cmd = Some(Cmd::DiffRunCompare);
                }

                if state.report.is_some() {
                    ui.separator();
                    if ui.small_button(format!("{} HTML", ph::EXPORT)).clicked() {
                        cmd = Some(Cmd::DiffExportHtml);
                    }
                    if ui.small_button(format!("{} PDF", ph::FILE_PDF)).clicked() {
                        cmd = Some(Cmd::DiffExportPdf);
                    }
                }
            });

            if let Some(rep) = &state.report {
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    let s = &rep.summary;
                    kpi_pill(
                        ui,
                        Color32::from_rgb(194, 118, 12),
                        &format!("{} {}", locale.pick("修改页", "Modified"), s.modified_pages),
                    );
                    kpi_pill(
                        ui,
                        Color32::from_rgb(21, 128, 61),
                        &format!("+{} {}", s.added_pages, locale.pick("新增", "Added")),
                    );
                    kpi_pill(
                        ui,
                        Color32::from_rgb(185, 28, 28),
                        &format!("-{} {}", s.removed_pages, locale.pick("删除", "Removed")),
                    );
                    kpi_pill(
                        ui,
                        palette.accent,
                        &format!(
                            "{} {}",
                            s.total_text_hunks,
                            locale.pick("处文本差异", "Text Hunks")
                        ),
                    );
                    if let Some(sim) = s.overall_visual_similarity {
                        kpi_pill(
                            ui,
                            Color32::from_rgb(15, 118, 110),
                            &format!("{}: {sim:.1}%", locale.pick("视觉相似度", "Visual Sim")),
                        );
                    }
                    if s.metadata_changes > 0 {
                        kpi_pill(
                            ui,
                            Color32::from_rgb(100, 116, 139),
                            &format!(
                                "{} {}",
                                s.metadata_changes,
                                locale.pick("项属性变更", "Meta Diffs")
                            ),
                        );
                    }
                });
            }
        });

    let Some(report) = state.report.clone() else {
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
                    palette.text_muted,
                    locale.pick(
                        "请在上方选择基线文档 A 与目标文档 B，然后点击“开始对比”查看双页同步红绿高亮与像素热力图。",
                        "Pick Base Document A and Target Document B above, then click Compare for side-by-side highlights and visual heatmaps.",
                    ),
                );
            });
        });
        return cmd;
    };

    if report.pages.is_empty() {
        return cmd;
    }
    state.active_slot = state.active_slot.min(report.pages.len() - 1);
    let active_page = &report.pages[state.active_slot];

    let total_w = ui.available_width().max(760.0);
    let insp_w = 310.0f32.min(total_w * 0.30);
    let canvas_w = (total_w - insp_w - 14.0).max(420.0);

    ui.add_space(6.0);
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            Vec2::new(canvas_w, ui.available_height()),
            egui::Layout::top_down(egui::Align::Min),
            |ui| show_dual_viewport(ui, state, &report, active_page, locale, palette),
        );
        ui.add_space(8.0);
        ui.allocate_ui_with_layout(
            Vec2::new(insp_w, ui.available_height()),
            egui::Layout::top_down(egui::Align::Min),
            |ui| show_change_inspector(ui, state, &report, locale, palette),
        );
    });

    cmd
}

fn show_dual_viewport(
    ui: &mut egui::Ui,
    state: &mut DiffState,
    report: &DiffReport,
    slot: &PageDiff,
    locale: Locale,
    palette: Palette,
) {
    ui.horizontal(|ui| {
        if ui
            .small_button(format!(
                "{} {}",
                ph::CARET_LEFT,
                locale.pick("上一差异", "Prev Change")
            ))
            .clicked()
            && let Some(prev) = (0..state.active_slot)
                .rev()
                .find(|&i| report.pages[i].status != PageDiffStatus::Identical)
        {
            state.active_slot = prev;
        }
        if ui
            .small_button(format!(
                "{} {}",
                locale.pick("下一差异", "Next Change"),
                ph::CARET_RIGHT
            ))
            .clicked()
            && let Some(next) = ((state.active_slot + 1)..report.pages.len())
                .find(|&i| report.pages[i].status != PageDiffStatus::Identical)
        {
            state.active_slot = next;
        }
        ui.separator();
        let a_str = slot
            .page_a
            .map_or_else(|| "—".to_owned(), |p| format!("A P.{}", p.to_number()));
        let b_str = slot
            .page_b
            .map_or_else(|| "—".to_owned(), |p| format!("B P.{}", p.to_number()));
        ui.strong(format!(
            "{} {} / {}  ({a_str} ↔ {b_str})",
            locale.pick("对齐槽", "Slot"),
            state.active_slot + 1,
            report.pages.len()
        ));
        if let Some(sim) = slot.visual_similarity {
            ui.colored_label(palette.text_muted, format!("· {sim:.1}%"));
        }
    });

    ui.add_space(6.0);
    let pane_w = ((ui.available_width() - 10.0) * 0.5).max(200.0);
    let pane_h = (ui.available_height() - 12.0).max(260.0);

    let rects_a: Vec<PageRect> = slot
        .text_hunks
        .iter()
        .flat_map(|h| h.rects_a.iter().copied())
        .collect();
    let rects_b: Vec<PageRect> = slot
        .text_hunks
        .iter()
        .flat_map(|h| h.rects_b.iter().copied())
        .collect();

    ui.horizontal_top(|ui| {
        let base_title = format!("{} (Base A)", locale.pick("基线文档", "Base"));
        render_pane_box(
            ui,
            &PagePaneSpec {
                w: pane_w,
                h: pane_h,
                title: &base_title,
                tex: state.tex_a.as_ref(),
                highlights: &rects_a,
                fill: Color32::from_rgba_unmultiplied(225, 29, 72, 62),
                stroke: Color32::from_rgb(225, 29, 72),
                palette,
            },
        );
        ui.add_space(10.0);
        if state.show_heatmap && state.tex_heatmap.is_some() {
            let vis_rects: Vec<PageRect> = slot.visual_regions.iter().map(|r| r.rect).collect();
            render_pane_box(
                ui,
                &PagePaneSpec {
                    w: pane_w,
                    h: pane_h,
                    title: locale.pick("视觉差异热力图 (Heatmap)", "Visual Diff Heatmap"),
                    tex: state.tex_heatmap.as_ref(),
                    highlights: &vis_rects,
                    fill: Color32::from_rgba_unmultiplied(225, 29, 72, 24),
                    stroke: Color32::from_rgb(225, 29, 72),
                    palette,
                },
            );
        } else {
            let target_title = format!("{} (Target B)", locale.pick("目标文档", "Target"));
            render_pane_box(
                ui,
                &PagePaneSpec {
                    w: pane_w,
                    h: pane_h,
                    title: &target_title,
                    tex: state.tex_b.as_ref(),
                    highlights: &rects_b,
                    fill: Color32::from_rgba_unmultiplied(16, 185, 129, 62),
                    stroke: Color32::from_rgb(16, 163, 127),
                    palette,
                },
            );
        }
    });
}

struct PagePaneSpec<'a> {
    w: f32,
    h: f32,
    title: &'a str,
    tex: Option<&'a (TextureHandle, [f32; 2])>,
    highlights: &'a [PageRect],
    fill: Color32,
    stroke: Color32,
    palette: Palette,
}

fn render_pane_box(ui: &mut egui::Ui, spec: &PagePaneSpec<'_>) {
    egui::Frame::new()
        .fill(spec.palette.panel_bg)
        .stroke(Stroke::new(1.0, spec.palette.border))
        .corner_radius(8u8)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width((spec.w - 18.0).max(160.0));
            ui.set_min_height((spec.h - 18.0).max(200.0));
            ui.colored_label(
                spec.palette.text_muted,
                RichText::new(spec.title).strong().size(12.0),
            );
            ui.add_space(4.0);

            if let Some((tex, [pt_w, pt_h])) = spec.tex {
                let avail_w = ui.available_width().max(120.0);
                let avail_h = (ui.available_height() - 4.0).max(180.0);
                let scale = (avail_w / pt_w.max(1.0)).min(avail_h / pt_h.max(1.0));
                let draw_w = (pt_w * scale).max(1.0);
                let draw_h = (pt_h * scale).max(1.0);
                let pad_x = ((avail_w - draw_w) * 0.5).max(0.0);
                let rect = ui
                    .horizontal(|ui| {
                        if pad_x > 0.5 {
                            ui.add_space(pad_x);
                        }
                        ui.allocate_exact_size(Vec2::new(draw_w, draw_h), egui::Sense::hover())
                            .0
                    })
                    .inner;
                let painter = ui.painter_at(rect);
                painter.image(
                    tex.id(),
                    rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
                painter.rect_stroke(
                    rect,
                    0.0,
                    Stroke::new(1.0, spec.palette.border),
                    egui::StrokeKind::Inside,
                );
                for hr in spec.highlights {
                    let screen = Rect::from_min_max(
                        Pos2::new(rect.min.x + hr.x0 * scale, rect.min.y + hr.y0 * scale),
                        Pos2::new(rect.min.x + hr.x1 * scale, rect.min.y + hr.y1 * scale),
                    );
                    painter.rect_filled(screen, 2.0, spec.fill);
                    painter.rect_stroke(
                        screen,
                        2.0,
                        Stroke::new(1.0, spec.stroke),
                        egui::StrokeKind::Outside,
                    );
                }
            } else {
                ui.add_space(80.0);
                ui.centered_and_justified(|ui| {
                    ui.colored_label(spec.palette.text_muted, "—");
                });
            }
        });
}

fn kpi_pill(ui: &mut egui::Ui, color: Color32, text: &str) {
    egui::Frame::new()
        .fill(Color32::from_rgba_unmultiplied(
            color.r(),
            color.g(),
            color.b(),
            20,
        ))
        .stroke(Stroke::new(1.0, color))
        .corner_radius(99u8)
        .inner_margin(egui::Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.colored_label(color, RichText::new(text).strong().size(11.5));
        });
}
