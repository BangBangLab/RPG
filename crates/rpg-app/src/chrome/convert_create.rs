//! Right-hand "Create PDF From Files" card for Convert Studio.

use crate::chrome::convert::ConvertState;
use crate::chrome::studio_ui::{studio_card_frame, studio_cta_button, studio_secondary_cta};
use crate::commands::Cmd;
use crate::i18n::Locale;
use crate::theme::Palette;
use eframe::egui::{self, RichText};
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
    studio_card_frame(palette).show(ui, |ui| {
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
            palette.muted,
            locale.pick(
                "支持 Markdown · Word (.docx/.doc) · HTML · Excel/ODS · CSV · TXT · 图像/多页 TIFF/SVG",
                "Markdown · Word (.docx/.doc) · HTML · Excel/ODS · CSV · TXT · Images / Multi-page TIFF / SVG",
            ),
        );
        ui.add_space(10.0);
        ui.separator();
        ui.add_space(8.0);
        show_create_layout_options(ui, state, locale, palette);
        ui.add_space(18.0);
        show_create_action_buttons(ui, locale, palette, busy, cmd);
        ui.add_space(14.0);
        ui.separator();
        ui.add_space(8.0);
        ui.colored_label(
            palette.muted,
            locale.pick(
                "提示：转换完成后会自动在阅读标签页中打开生成的 PDF，全程离线处理。",
                "Tip: Newly created PDFs automatically open in Read mode; 100% offline.",
            ),
        );
    });
}

fn show_create_layout_options(
    ui: &mut egui::Ui,
    state: &mut ConvertState,
    locale: Locale,
    palette: Palette,
) {
    ui.colored_label(palette.muted, locale.pick("页面版式", "Page Layout"));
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
            "多页文档自动生成页码与标题书签目录",
            "Add page numbers and heading bookmarks",
        ),
    );
    ui.checkbox(
        &mut state.create_ocr_images,
        locale.pick(
            "图像 / 扫描件转 PDF 时自动注入隐形 OCR 搜索文字层",
            "Inject invisible searchable OCR layer when converting images/scans",
        ),
    );
}

fn show_create_action_buttons(
    ui: &mut egui::Ui,
    locale: Locale,
    palette: Palette,
    busy: bool,
    cmd: &mut Option<Cmd>,
) {
    let busy_tip = locale.pick(
        "当前有后台任务正在执行，请稍候",
        "Wait for active background task to finish",
    );
    let doc_lbl = format!(
        "{} {}",
        ph::FILE_TEXT,
        locale.pick(
            "选择文档转为 PDF (MD / DOCX / HTML / XLSX / CSV)...",
            "Convert Document to PDF..."
        )
    );
    if studio_cta_button(ui, palette, !busy, 36.0, &doc_lbl, busy_tip).clicked() {
        *cmd = Some(Cmd::CreatePdfFromDocuments);
    }
    ui.add_space(8.0);
    let img_lbl = format!(
        "{} {}",
        ph::IMAGES,
        locale.pick(
            "选择多张图像 / 多页 TIFF / 矢量 SVG 合成 PDF...",
            "Combine Images / Multi-page TIFF / SVG into PDF..."
        )
    );
    if studio_secondary_cta(ui, palette, !busy, 36.0, &img_lbl, busy_tip).clicked() {
        *cmd = Some(Cmd::CreatePdfFromImages);
    }
}
