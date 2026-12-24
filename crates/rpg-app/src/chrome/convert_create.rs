//! Right-hand "Create PDF From Files" card for Convert Studio.

use crate::chrome::convert::{ConvertState, convert_card_frame};
use crate::commands::Cmd;
use crate::i18n::Locale;
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText, Vec2};
use egui_phosphor::regular as ph;
use rpg_convert::PageSizePreset;

/// Render the Create PDF card (Markdown/Word/HTML/Excel/CSV/TXT/Images/TIFF/SVG -> PDF).
pub(crate) fn show_create_card(
    ui: &mut egui::Ui,
    state: &mut ConvertState,
    locale: Locale,
    palette: Palette,
    busy: bool,
    cmd: &mut Option<Cmd>,
) {
    convert_card_frame(palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.set_min_height(386.0);
        ui.label(
            RichText::new(format!(
                "{} {}",
                ph::FILE_PLUS,
                locale.pick("从文件创建 PDF", "Create PDF From Files")
            ))
            .size(16.0)
            .strong(),
        );
        ui.add_space(6.0);
        ui.colored_label(
            palette.text_muted,
            locale.pick(
                "支持 Markdown · Word (.docx/.doc) · HTML · Excel/ODS · CSV · TXT · 图像/多页 TIFF/SVG",
                "Markdown · Word (.docx/.doc) · HTML · Excel/ODS · CSV · TXT · Images / Multi-page TIFF / SVG",
            ),
        );

        ui.add_space(10.0);
        ui.separator();
        ui.add_space(8.0);

        ui.colored_label(palette.text_muted, locale.pick("页面版式", "Page Layout"));
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            for (preset, zh, en) in [
                (PageSizePreset::A4, "A4 纵向", "A4 Portrait"),
                (PageSizePreset::Letter, "US Letter", "US Letter"),
                (PageSizePreset::A4Landscape, "A4 横向", "A4 Landscape"),
                (PageSizePreset::FitImage, "自适应图像", "Fit Image"),
            ] {
                if ui
                    .selectable_label(state.page_size == preset, locale.pick(zh, en))
                    .clicked()
                {
                    state.page_size = preset;
                }
            }
        });

        ui.add_space(12.0);
        ui.checkbox(
            &mut state.create_page_numbers,
            locale.pick(
                "多页文档自动生成页码与标题书签目录 (/Outlines)",
                "Add page numbers and heading bookmarks (/Outlines)",
            ),
        );
        ui.checkbox(
            &mut state.create_ocr_images,
            locale.pick(
                "图像 / 扫描件转 PDF 时自动注入隐形 OCR 搜索文字层",
                "Inject invisible searchable OCR layer when converting images/scans",
            ),
        );

        ui.add_space(18.0);
        ui.with_layout(
            egui::Layout::top_down_justified(egui::Align::Center),
            |ui| {
                let doc_btn = egui::Button::new(
                    RichText::new(format!(
                        "{} {}",
                        ph::FILE_TEXT,
                        locale.pick(
                            "选择文档转为 PDF (MD / DOCX / HTML / XLSX / CSV)...",
                            "Convert Document to PDF..."
                        )
                    ))
                    .color(Color32::WHITE)
                    .strong(),
                )
                .fill(palette.accent)
                .min_size(Vec2::new(ui.available_width(), 36.0));
                if ui.add_enabled(!busy, doc_btn).clicked() {
                    *cmd = Some(Cmd::CreatePdfFromDocuments);
                }

                ui.add_space(8.0);
                let img_btn = egui::Button::new(format!(
                    "{} {}",
                    ph::IMAGES,
                    locale.pick(
                        "选择多张图像 / 多页 TIFF / 矢量 SVG 合成 PDF...",
                        "Combine Images / Multi-page TIFF / SVG into PDF..."
                    )
                ))
                .min_size(Vec2::new(ui.available_width(), 36.0));
                if ui.add_enabled(!busy, img_btn).clicked() {
                    *cmd = Some(Cmd::CreatePdfFromImages);
                }
            },
        );

        ui.add_space(14.0);
        ui.separator();
        ui.add_space(8.0);
        ui.colored_label(
            palette.text_muted,
            locale.pick(
                "提示：转换完成后会自动在阅读标签页中打开生成的 PDF，全程离线处理。",
                "Tip: Newly created PDFs automatically open in Read mode; 100% offline.",
            ),
        );
    });
}
