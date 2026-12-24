//! Modal dialogs for Page Organizer Split PDF (`rpg_pdf::split_pdf`) and
//! Batch Page Crop (visual inset preview + atomic `CropPagesCmd`).

use crate::commands::Cmd;
use crate::i18n::Locale;
use crate::theme::{Palette, bold, dialog_button, font, styled_modal};
use eframe::egui::{self, Pos2, Rect, RichText, Stroke, StrokeKind, Vec2};
use rpg_model::PageRangeSpec;

/// Split strategy for [`SplitPdfModal`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SplitMode {
    /// Split every `n` pages into equal chunks (`1..=total`).
    #[default]
    EveryNPages,
    /// Split according to semicolon-separated range expressions (e.g. `1-3; 4-6; 7-10`).
    CustomRanges,
}

/// Interactive state for the Split PDF modal dialog.
#[derive(Debug, Clone)]
pub(crate) struct SplitPdfModal {
    pub open: bool,
    pub mode: SplitMode,
    pub every_n: usize,
    pub custom_ranges: String,
    pub prefix: String,
    pub error: Option<String>,
}

impl Default for SplitPdfModal {
    fn default() -> Self {
        Self {
            open: false,
            mode: SplitMode::EveryNPages,
            every_n: 1,
            custom_ranges: String::new(),
            prefix: String::new(),
            error: None,
        }
    }
}

impl SplitPdfModal {
    /// Open modal prefilled for a document with `stem` and `total_pages`.
    pub fn open_for(&mut self, stem: &str, total_pages: usize) {
        self.open = true;
        self.error = None;
        self.prefix = stem.to_owned();
        self.every_n = self.every_n.clamp(1, total_pages.max(1));
        if self.custom_ranges.trim().is_empty()
            || self.resolve_ranges(total_pages, Locale::En).is_err()
        {
            let mid = (total_pages / 2).max(1);
            self.custom_ranges = if total_pages <= 1 {
                "1".to_owned()
            } else {
                format!("1-{mid}; {}-{total_pages}", mid + 1)
            };
        }
    }

    /// Close modal cleanly.
    pub fn cancel(&mut self) {
        self.open = false;
        self.error = None;
    }

    /// Compute resolved [`PageRangeSpec`] chunks for `total_pages`.
    pub fn resolve_ranges(
        &self,
        total_pages: usize,
        locale: Locale,
    ) -> Result<Vec<PageRangeSpec>, String> {
        if total_pages == 0 {
            return Err(locale
                .pick("文档不包含任何页面", "Document has no pages")
                .to_owned());
        }
        match self.mode {
            SplitMode::EveryNPages => {
                let step = self.every_n.max(1);
                let mut out = Vec::new();
                let mut start = 1usize;
                while start <= total_pages {
                    let end = (start + step - 1).min(total_pages);
                    let expr = if start == end {
                        format!("{start}")
                    } else {
                        format!("{start}-{end}")
                    };
                    out.push(PageRangeSpec::parse(&expr, total_pages).map_err(|e| e.to_string())?);
                    start = end + 1;
                }
                Ok(out)
            }
            SplitMode::CustomRanges => {
                let mut out = Vec::new();
                for part in self.custom_ranges.split([';', '；']) {
                    let trimmed = part.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    out.push(
                        PageRangeSpec::parse(trimmed, total_pages).map_err(|e| e.to_string())?,
                    );
                }
                if out.is_empty() {
                    return Err(locale
                        .pick(
                            "请至少填写一个页码范围（例如 1-3; 4-6）",
                            "Enter at least one range (e.g. 1-3; 4-6)",
                        )
                        .to_owned());
                }
                Ok(out)
            }
        }
    }

    /// Render the Split PDF modal dialog (`esc_dismiss` handled by caller).
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        total_pages: usize,
        locale: Locale,
        palette: Palette,
        esc_dismiss: bool,
    ) -> Option<Cmd> {
        if !self.open {
            return None;
        }
        if esc_dismiss {
            self.cancel();
            return None;
        }
        let mut cmd = None;
        let resolved = self.resolve_ranges(total_pages, locale);
        let prefix_valid = rpg_pdf::sanitize_split_prefix(&self.prefix).is_ok();
        let resp = styled_modal("rpg_org_split_modal", palette).show(ctx, |ui| {
            ui.set_width(430.0_f32.min(ui.ctx().content_rect().width() - 48.0));
            ui.label(
                RichText::new(locale.pick("拆分 PDF 文档", "Split PDF Document"))
                    .font(bold(17.5))
                    .color(palette.ink),
            );
            ui.add_space(6.0);
            self.show_mode_inputs(ui, total_pages, locale);
            ui.add_space(6.0);
            if !prefix_valid {
                ui.colored_label(
                    palette.error,
                    RichText::new(locale.pick(
                        "请输入有效的文件名前缀（不能包含 / \\ .. 等非法字符）",
                        "Enter a valid filename prefix (no / \\ .. or forbidden chars)",
                    ))
                    .font(font(12.0)),
                );
            } else {
                match &resolved {
                    Ok(specs) => {
                        let preview = match locale {
                            Locale::ZhCn => format!("将生成 {} 个独立 PDF 文件", specs.len()),
                            Locale::En => {
                                format!("Will create {} separate PDF file(s)", specs.len())
                            }
                        };
                        ui.colored_label(palette.ok, RichText::new(preview).font(font(12.5)));
                    }
                    Err(err) => {
                        ui.colored_label(palette.error, RichText::new(err).font(font(12.0)));
                    }
                }
            }
            if let Some(err) = &self.error {
                ui.colored_label(palette.error, err);
            }
            ui.add_space(10.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let ready = resolved.is_ok() && prefix_valid;
                let dis_tip = if !prefix_valid {
                    locale.pick(
                        "请先输入有效的文件名前缀",
                        "Enter a valid filename prefix first",
                    )
                } else {
                    locale.pick(
                        "请修正无效的拆分页码范围",
                        "Fix invalid split page ranges first",
                    )
                };
                if dialog_button(
                    ui,
                    palette,
                    locale.pick("选择输出目录并拆分...", "Split to Folder..."),
                    true,
                    ready,
                )
                .on_disabled_hover_text(dis_tip)
                .clicked()
                {
                    cmd = Some(Cmd::ConfirmSplitPdf);
                }
                if dialog_button(ui, palette, locale.pick("取消", "Cancel"), false, true).clicked()
                {
                    self.cancel();
                }
            });
        });
        if resp.backdrop_response.clicked() {
            self.cancel();
        }
        cmd
    }

    fn show_mode_inputs(&mut self, ui: &mut egui::Ui, total_pages: usize, locale: Locale) {
        ui.horizontal(|ui| {
            ui.radio_value(
                &mut self.mode,
                SplitMode::EveryNPages,
                locale.pick("按固定页数拆分", "Every N Pages"),
            );
            ui.radio_value(
                &mut self.mode,
                SplitMode::CustomRanges,
                locale.pick("按自定义范围拆分", "Custom Ranges"),
            );
        });
        ui.add_space(8.0);
        match self.mode {
            SplitMode::EveryNPages => {
                ui.horizontal(|ui| {
                    ui.label(locale.pick("每份页数：", "Pages per file:"));
                    ui.add(
                        egui::DragValue::new(&mut self.every_n)
                            .range(1..=total_pages.max(1))
                            .speed(0.2),
                    );
                });
            }
            SplitMode::CustomRanges => {
                ui.label(locale.pick(
                    "用分号分隔各输出文件的页码范围（例如 1-2; 3-5）：",
                    "Separate each output file's range with semicolons (e.g. 1-2; 3-5):",
                ));
                ui.add(
                    egui::TextEdit::singleline(&mut self.custom_ranges)
                        .desired_width(f32::INFINITY)
                        .hint_text("1-2; 3-5"),
                );
            }
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(locale.pick("文件名前缀：", "Filename prefix:"));
            ui.add(egui::TextEdit::singleline(&mut self.prefix).desired_width(210.0));
        });
    }
}

/// Interactive state for the Batch Page Crop modal dialog.
#[derive(Debug, Clone, Default)]
pub(crate) struct CropPagesModal {
    pub open: bool,
    pub top_pt: f32,
    pub bottom_pt: f32,
    pub left_pt: f32,
    pub right_pt: f32,
}

impl CropPagesModal {
    /// Open crop modal initialized with `margins` `(top, bottom, left, right)`.
    pub fn open_with(&mut self, margins: (f32, f32, f32, f32)) {
        self.open = true;
        self.top_pt = margins.0.max(0.0);
        self.bottom_pt = margins.1.max(0.0);
        self.left_pt = margins.2.max(0.0);
        self.right_pt = margins.3.max(0.0);
    }

    /// Close modal cleanly.
    pub fn cancel(&mut self) {
        self.open = false;
    }

    /// Render the visual Crop Pages modal (`esc_dismiss` handled by caller).
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        sample_size_pt: (f32, f32),
        selected_count: usize,
        locale: Locale,
        palette: Palette,
        esc_dismiss: bool,
    ) -> Option<Cmd> {
        if !self.open {
            return None;
        }
        if esc_dismiss {
            self.cancel();
            return None;
        }
        let mut cmd = None;
        let (pw, ph) = (sample_size_pt.0.max(72.0), sample_size_pt.1.max(72.0));
        let rem_w = pw - self.left_pt - self.right_pt;
        let rem_h = ph - self.top_pt - self.bottom_pt;
        let valid = rem_w >= 72.0 && rem_h >= 72.0;

        let resp = styled_modal("rpg_org_crop_modal", palette).show(ctx, |ui| {
            ui.set_width(450.0_f32.min(ui.ctx().content_rect().width() - 48.0));
            ui.label(
                RichText::new(locale.pick("裁剪选中页面边距", "Crop Selected Pages"))
                    .font(bold(17.5))
                    .color(palette.ink),
            );
            ui.add_space(6.0);
            show_crop_presets(ui, self, locale, palette);
            ui.add_space(8.0);
            ui.horizontal_top(|ui| {
                paint_crop_preview(ui, (pw, ph), self, palette);
                ui.add_space(12.0);
                ui.vertical(|ui| {
                    show_margin_fields(ui, self, pw, ph, locale);
                    ui.add_space(6.0);
                    let summary = if valid {
                        format!(
                            "{} {:.0} × {:.0} pt",
                            locale.pick("裁剪后：", "Result:"),
                            rem_w,
                            rem_h
                        )
                    } else {
                        locale
                            .pick("裁剪后宽高不能小于 72 pt", "Cropped size must be >= 72 pt")
                            .to_owned()
                    };
                    ui.colored_label(
                        if valid { palette.muted } else { palette.error },
                        RichText::new(summary).font(font(12.0)),
                    );
                });
            });
            ui.add_space(12.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let apply_lbl = match locale {
                    Locale::ZhCn => format!("应用到 {selected_count} 页"),
                    Locale::En => format!("Apply to {selected_count} Page(s)"),
                };
                if dialog_button(ui, palette, &apply_lbl, true, valid)
                    .on_disabled_hover_text(locale.pick(
                        "裁剪后宽度和高度均须不少于 72 pt",
                        "Cropped width and height must each be at least 72 pt",
                    ))
                    .clicked()
                {
                    cmd = Some(Cmd::ConfirmCropOrgPages);
                }
                if dialog_button(
                    ui,
                    palette,
                    locale.pick("重置裁剪", "Reset Crop"),
                    false,
                    true,
                )
                .clicked()
                {
                    cmd = Some(Cmd::ResetSelectedOrgCrop);
                }
                if dialog_button(ui, palette, locale.pick("取消", "Cancel"), false, true).clicked()
                {
                    self.cancel();
                }
            });
        });
        if resp.backdrop_response.clicked() {
            self.cancel();
        }
        cmd
    }
}

fn show_crop_presets(
    ui: &mut egui::Ui,
    modal: &mut CropPagesModal,
    locale: Locale,
    palette: Palette,
) {
    ui.horizontal(|ui| {
        ui.colored_label(palette.muted, locale.pick("快捷预设：", "Preset:"));
        for (pt, zh, en) in [
            (0.0_f32, "0pt 无", "0pt"),
            (18.0, "18pt 窄", "18pt"),
            (36.0, "36pt 标准", "36pt"),
            (72.0, "72pt 宽", "72pt"),
        ] {
            if ui.small_button(locale.pick(zh, en)).clicked() {
                modal.top_pt = pt;
                modal.bottom_pt = pt;
                modal.left_pt = pt;
                modal.right_pt = pt;
            }
        }
    });
}

fn show_margin_fields(
    ui: &mut egui::Ui,
    modal: &mut CropPagesModal,
    pw: f32,
    ph: f32,
    locale: Locale,
) {
    let max_x = (pw - 72.0).max(0.0);
    let max_y = (ph - 72.0).max(0.0);
    egui::Grid::new("rpg_crop_margins_grid")
        .num_columns(2)
        .spacing([8.0, 6.0])
        .show(ui, |ui| {
            ui.label(locale.pick("上边距 (pt)：", "Top (pt):"));
            ui.add(
                egui::DragValue::new(&mut modal.top_pt)
                    .range(0.0..=max_y)
                    .speed(1.0),
            );
            ui.end_row();
            ui.label(locale.pick("下边距 (pt)：", "Bottom (pt):"));
            ui.add(
                egui::DragValue::new(&mut modal.bottom_pt)
                    .range(0.0..=max_y)
                    .speed(1.0),
            );
            ui.end_row();
            ui.label(locale.pick("左边距 (pt)：", "Left (pt):"));
            ui.add(
                egui::DragValue::new(&mut modal.left_pt)
                    .range(0.0..=max_x)
                    .speed(1.0),
            );
            ui.end_row();
            ui.label(locale.pick("右边距 (pt)：", "Right (pt):"));
            ui.add(
                egui::DragValue::new(&mut modal.right_pt)
                    .range(0.0..=max_x)
                    .speed(1.0),
            );
            ui.end_row();
        });
}

fn paint_crop_preview(
    ui: &mut egui::Ui,
    (pw, ph): (f32, f32),
    modal: &CropPagesModal,
    palette: Palette,
) {
    let (slot, _) = ui.allocate_exact_size(Vec2::new(112.0, 146.0), egui::Sense::hover());
    let s = (slot.width() / pw).min(slot.height() / ph);
    let page_r = Rect::from_center_size(slot.center(), Vec2::new(pw * s, ph * s));
    let p = ui.painter();
    p.rect_filled(page_r, 2u8, palette.paper);
    p.rect_stroke(
        page_r,
        2u8,
        Stroke::new(1.0, palette.border),
        StrokeKind::Outside,
    );
    let crop_r = Rect::from_min_max(
        Pos2::new(
            (page_r.left() + modal.left_pt * s).min(page_r.right()),
            (page_r.top() + modal.top_pt * s).min(page_r.bottom()),
        ),
        Pos2::new(
            (page_r.right() - modal.right_pt * s).max(page_r.left()),
            (page_r.bottom() - modal.bottom_pt * s).max(page_r.top()),
        ),
    );
    if crop_r.width() > 2.0 && crop_r.height() > 2.0 {
        p.rect_filled(crop_r, 1u8, palette.selected);
        p.rect_stroke(
            crop_r,
            1u8,
            Stroke::new(1.5, palette.accent),
            StrokeKind::Inside,
        );
    }
}
