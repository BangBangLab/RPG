//! Acrobat-style Direct PDF Content Editing ribbon and right-hand Format Inspector.

use crate::commands::{Cmd, EditTool};
use crate::i18n::Locale;
use crate::tab::{DocumentTab, SelectedEditObject};
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText, Stroke, Vec2};
use egui_phosphor::regular as ph;
use rpg_edit::{UpdateImageCmd, UpdateTextBlockCmd};
use rpg_model::{AnnotColor, TextAlign, TextFontFamily};

/// Single-row contextual ribbon displayed when `WorkspaceMode::Edit` is active.
pub(crate) fn show_edit_ribbon(
    ui: &mut egui::Ui,
    tab: &DocumentTab,
    edit_tool: EditTool,
    locale: Locale,
    cmd: &mut Option<Cmd>,
) {
    ui.spacing_mut().item_spacing.x = 5.0;
    if ui
        .add_enabled(
            tab.history.can_undo(),
            egui::Button::new(ph::ARROW_U_UP_LEFT),
        )
        .clicked()
    {
        *cmd = Some(Cmd::Undo);
    }
    if ui
        .add_enabled(
            tab.history.can_redo(),
            egui::Button::new(ph::ARROW_U_UP_RIGHT),
        )
        .clicked()
    {
        *cmd = Some(Cmd::Redo);
    }
    ui.separator();

    let editable = !tab.doc.is_encrypted() && tab.doc.security_info().can_modify();

    if ui
        .selectable_label(
            edit_tool == EditTool::Select,
            format!(
                "{} {}",
                ph::CURSOR,
                locale.pick("选择与编辑", "Edit Object")
            ),
        )
        .on_hover_text(locale.pick(
            "单击选中、拖动位置/缩放，双击文字块直接原地编辑",
            "Click to select/move/resize; double-click text to edit in-place",
        ))
        .clicked()
    {
        *cmd = Some(Cmd::SetEditTool(EditTool::Select));
    }
    if ui
        .add_enabled(
            editable,
            egui::Button::selectable(
                edit_tool == EditTool::AddText,
                format!("{} {}", ph::TEXT_T, locale.pick("添加文字", "Add Text")),
            ),
        )
        .on_hover_text(locale.pick(
            "点击页面任意空白处插入新原生文字块",
            "Click anywhere on a page to insert a new native text block",
        ))
        .clicked()
    {
        *cmd = Some(Cmd::SetEditTool(EditTool::AddText));
    }
    if ui
        .add_enabled(
            editable,
            egui::Button::new(format!(
                "{} {}",
                ph::IMAGE,
                locale.pick("添加图片...", "Add Image...")
            )),
        )
        .clicked()
    {
        *cmd = Some(Cmd::InsertEditImageDialog);
    }

    let is_img_sel = matches!(tab.selected_edit, Some(SelectedEditObject::Image(_)));
    if is_img_sel
        && ui
            .add_enabled(
                editable,
                egui::Button::new(format!(
                    "{} {}",
                    ph::ARROWS_CLOCKWISE,
                    locale.pick("替换图片...", "Replace Image...")
                )),
            )
            .clicked()
    {
        *cmd = Some(Cmd::ReplaceSelectedEditImageDialog);
    }

    if tab.selected_edit.is_some()
        && ui
            .add_enabled(
                editable,
                egui::Button::new(format!(
                    "{} {}",
                    ph::TRASH,
                    locale.pick("删除对象", "Delete")
                )),
            )
            .clicked()
    {
        *cmd = Some(Cmd::DeleteSelectedEditObject);
    }

    ui.separator();
    let dirty = tab.overlay.is_dirty();
    if ui
        .add_enabled(
            dirty,
            egui::Button::new(format!(
                "{} {}",
                ph::FLOPPY_DISK,
                locale.pick("保存", "Save")
            )),
        )
        .on_hover_text("Ctrl+S")
        .clicked()
    {
        *cmd = Some(Cmd::SaveDocument);
    }
}

/// Right-hand Acrobat-style Format / Image Properties inspector panel for `WorkspaceMode::Edit`.
pub(crate) fn show_edit_inspector(
    ui: &mut egui::Ui,
    tab: &mut DocumentTab,
    locale: Locale,
    palette: Palette,
) -> Option<Cmd> {
    let mut cmd = None;
    let encrypted = tab.doc.is_encrypted();
    let can_modify = !encrypted && tab.doc.security_info().can_modify();

    egui::Panel::right("rpg_edit_inspector")
        .resizable(true)
        .default_size(258.0)
        .size_range(220.0..=340.0)
        .frame(
            egui::Frame::new()
                .fill(palette.panel_bg)
                .inner_margin(egui::Margin::same(12))
                .stroke(Stroke::new(1.0, palette.border)),
        )
        .show(ui, |ui| {
            ui.strong(format!(
                "{} {}",
                ph::SLIDERS_HORIZONTAL,
                locale.pick("格式与对象属性", "Format Inspector")
            ));
            ui.separator();

            if !can_modify {
                let msg = if encrypted {
                    locale.pick(
                        "加密 PDF 暂不支持直接重写内容流；请先在「安全」模式解密后再编辑。",
                        "Direct content editing requires an unencrypted PDF. Decrypt in Security mode first.",
                    )
                } else {
                    locale.pick(
                        "当前文档权限禁止修改页面内容。",
                        "Document permissions disallow content modification.",
                    )
                };
                ui.colored_label(Color32::from_rgb(198, 92, 16), msg);
                ui.add_space(8.0);
                if encrypted
                    && ui
                        .button(format!(
                            "{} {}",
                            ph::LOCK_SIMPLE_OPEN,
                            locale.pick("前往安全解密", "Open Security Studio")
                        ))
                        .clicked()
                {
                    cmd = Some(Cmd::SetWorkspaceMode(crate::commands::WorkspaceMode::Security));
                }
                return;
            }

            match tab.selected_edit {
                Some(SelectedEditObject::Text(id)) => {
                    if let Some(block) = tab.overlay.text_block(id).cloned() {
                        show_text_format_controls(ui, tab, block, locale, palette, &mut cmd);
                    }
                }
                Some(SelectedEditObject::Image(id)) => {
                    if let Some(img) = tab.overlay.editable_image(id).cloned() {
                        show_image_controls(ui, tab, img, locale, palette, &mut cmd);
                    }
                }
                None => {
                    let blocks_n = tab.overlay.page_text_blocks(tab.current_page).len();
                    let imgs_n = tab.overlay.page_editable_images(tab.current_page).len();
                    ui.colored_label(
                        palette.text_muted,
                        locale.pick(
                            "点击页面上的蓝虚线文字块或青虚线图像框即可选中调整；双击文字块直接原地编辑中英文内容。",
                            "Click any dashed text or image box to move/resize; double-click text to edit in-place.",
                        ),
                    );
                    ui.add_space(10.0);
                    ui.label(format!(
                        "{}: P.{}",
                        locale.pick("当前页", "Current Page"),
                        tab.current_page.to_number()
                    ));
                    ui.colored_label(
                        palette.text_muted,
                        format!(
                            "{}: {blocks_n}  |  {}: {imgs_n}",
                            locale.pick("可编辑段落", "Text blocks"),
                            locale.pick("可编辑图像", "Images")
                        ),
                    );
                }
            }
        });
    cmd
}

fn show_text_format_controls(
    ui: &mut egui::Ui,
    tab: &mut DocumentTab,
    mut block: rpg_model::EditableTextBlock,
    locale: Locale,
    palette: Palette,
    cmd: &mut Option<Cmd>,
) {
    let mut changed = false;
    ui.label(RichText::new(locale.pick("文字内容", "Text Content")).strong());
    let resp = ui.add(
        egui::TextEdit::multiline(&mut block.text)
            .id_salt(("rpg_edit_insp_txt", block.id.0))
            .desired_rows(4)
            .desired_width(f32::INFINITY),
    );
    if resp.changed() {
        changed = true;
    }

    ui.add_space(8.0);
    ui.label(RichText::new(locale.pick("字体族", "Font Family")).strong());
    ui.horizontal(|ui| {
        for (fam, zh, en) in [
            (TextFontFamily::Sans, "无衬线", "Sans"),
            (TextFontFamily::Serif, "衬线", "Serif"),
            (TextFontFamily::Mono, "等宽", "Mono"),
        ] {
            if ui
                .selectable_label(block.style.family == fam, locale.pick(zh, en))
                .clicked()
            {
                block.style.family = fam;
                changed = true;
            }
        }
    });

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label(locale.pick("字号 (pt)", "Size (pt)"));
        if ui
            .add(
                egui::DragValue::new(&mut block.style.font_size_pt)
                    .range(6.0..=144.0)
                    .speed(0.5)
                    .fixed_decimals(1),
            )
            .changed()
        {
            changed = true;
        }
    });

    ui.horizontal(|ui| {
        if ui
            .selectable_label(block.style.bold, RichText::new("B").strong())
            .on_hover_text(locale.pick("粗体", "Bold"))
            .clicked()
        {
            block.style.bold = !block.style.bold;
            changed = true;
        }
        if ui
            .selectable_label(block.style.italic, RichText::new("I").italics())
            .on_hover_text(locale.pick("斜体", "Italic"))
            .clicked()
        {
            block.style.italic = !block.style.italic;
            changed = true;
        }
        ui.separator();
        for (align, icon) in [
            (TextAlign::Left, ph::TEXT_ALIGN_LEFT),
            (TextAlign::Center, ph::TEXT_ALIGN_CENTER),
            (TextAlign::Right, ph::TEXT_ALIGN_RIGHT),
        ] {
            if ui
                .selectable_label(block.style.align == align, icon)
                .clicked()
            {
                block.style.align = align;
                changed = true;
            }
        }
    });

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label(locale.pick("行距", "Leading"));
        if ui
            .add(
                egui::DragValue::new(&mut block.style.line_height_ratio)
                    .range(1.0..=2.2)
                    .speed(0.05)
                    .fixed_decimals(2),
            )
            .changed()
        {
            changed = true;
        }
    });

    ui.add_space(6.0);
    ui.label(locale.pick("文字颜色", "Text Color"));
    ui.horizontal_wrapped(|ui| {
        for swatch in [
            AnnotColor::BLACK,
            AnnotColor::rgba(30, 64, 175, 255),
            AnnotColor::RED,
            AnnotColor::GREEN,
            AnnotColor::rgba(100, 116, 139, 255),
        ] {
            let cur = block.style.color == swatch;
            let btn = egui::Button::new("")
                .fill(Color32::from_rgb(swatch.r, swatch.g, swatch.b))
                .min_size(Vec2::splat(20.0))
                .stroke(Stroke::new(
                    if cur { 2.0 } else { 1.0 },
                    if cur { palette.accent } else { palette.border },
                ));
            if ui.add(btn).clicked() {
                block.style.color = swatch;
                changed = true;
            }
        }
    });

    ui.add_space(10.0);
    ui.colored_label(
        palette.text_muted,
        format!(
            "X:{:.0} Y:{:.0}  {:.0}×{:.0} pt",
            block.rect.x0,
            block.rect.y0,
            block.rect.width(),
            block.rect.height()
        ),
    );
    ui.add_space(6.0);
    if ui
        .button(format!(
            "{} {}",
            ph::TRASH,
            locale.pick("删除此文字块", "Delete Text Block")
        ))
        .clicked()
    {
        *cmd = Some(Cmd::DeleteSelectedEditObject);
    }

    if changed {
        tab.history
            .execute(Box::new(UpdateTextBlockCmd::new(block)), &mut tab.overlay);
    }
}

fn show_image_controls(
    ui: &mut egui::Ui,
    tab: &mut DocumentTab,
    mut img: rpg_model::EditableImage,
    locale: Locale,
    palette: Palette,
    cmd: &mut Option<Cmd>,
) {
    let mut changed = false;
    ui.label(RichText::new(locale.pick("图像对象", "Image Object")).strong());
    ui.colored_label(
        palette.text_muted,
        format!(
            "X:{:.0} Y:{:.0}  {:.0}×{:.0} pt",
            img.rect.x0,
            img.rect.y0,
            img.rect.width(),
            img.rect.height()
        ),
    );
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.label(locale.pick("旋转", "Rotate"));
        let mut rotated_90 = false;
        if ui.button(ph::ARROW_COUNTER_CLOCKWISE).clicked() {
            img.rotation_deg = (img.rotation_deg - 90).rem_euclid(360);
            rotated_90 = true;
            changed = true;
        }
        if ui.button(ph::ARROW_CLOCKWISE).clicked() {
            img.rotation_deg = (img.rotation_deg + 90).rem_euclid(360);
            rotated_90 = true;
            changed = true;
        }
        if rotated_90 {
            let (pw, ph) = tab
                .doc
                .page_metrics(img.page)
                .map_or((595.0, 842.0), |m| (m.width_pt, m.height_pt));
            let cx = (img.rect.x0 + img.rect.x1) * 0.5;
            let cy = (img.rect.y0 + img.rect.y1) * 0.5;
            let nw = img.rect.height().min(pw.max(16.0));
            let nh = img.rect.width().min(ph.max(16.0));
            let nx0 = (cx - nw * 0.5).clamp(0.0, (pw - nw).max(0.0));
            let ny0 = (cy - nh * 0.5).clamp(0.0, (ph - nh).max(0.0));
            img.rect = rpg_model::PageRect::new(nx0, ny0, nx0 + nw, ny0 + nh);
        }
        ui.label(format!("{}°", img.rotation_deg));
    });

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label(locale.pick("不透明度", "Opacity"));
        if ui
            .add(egui::Slider::new(&mut img.opacity, 0.1..=1.0).fixed_decimals(2))
            .changed()
        {
            changed = true;
        }
    });

    ui.add_space(10.0);
    if ui
        .button(format!(
            "{} {}",
            ph::ARROWS_CLOCKWISE,
            locale.pick("替换图片文件...", "Replace Image...")
        ))
        .clicked()
    {
        *cmd = Some(Cmd::ReplaceSelectedEditImageDialog);
    }
    if ui
        .button(format!(
            "{} {}",
            ph::TRASH,
            locale.pick("删除此图像", "Delete Image")
        ))
        .clicked()
    {
        *cmd = Some(Cmd::DeleteSelectedEditObject);
    }

    if changed {
        tab.history
            .execute(Box::new(UpdateImageCmd::new(img)), &mut tab.overlay);
    }
}
