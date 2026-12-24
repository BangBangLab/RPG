//! Modal dialog for Acrobat-style external PDF page insertion & in-place replacement
//! inside the Page Organizer (supports page range selection and exact insert location).

use crate::commands::Cmd;
use crate::i18n::Locale;
use eframe::egui;
use egui_phosphor::regular as ph;
use rpg_pdf::PdfDocument;
use std::path::PathBuf;
use std::sync::Arc;

/// Target position when inserting external PDF pages into the active document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum InsertLocation {
    /// Immediately before the currently selected organizer card.
    BeforeSelected,
    /// Immediately after the currently selected organizer card (default).
    #[default]
    AfterSelected,
    /// At the very beginning of the document (before page 1).
    Beginning,
    /// At the end of the document (after the last page).
    End,
}

/// Interactive state for the external PDF insert/replace modal dialog.
#[derive(Default)]
pub(crate) struct ExternalInsertModal {
    pub open: bool,
    pub replace_mode: bool,
    pub source_path: Option<PathBuf>,
    pub source_doc: Option<Arc<PdfDocument>>,
    pub source_page_count: usize,
    pub range_expr: String,
    pub location: InsertLocation,
    pub error: Option<String>,
}

impl ExternalInsertModal {
    /// Open the modal in either Insert (`replace_mode = false`) or Replace (`true`) mode.
    pub fn open_with(&mut self, replace_mode: bool) {
        self.open = true;
        self.replace_mode = replace_mode;
        self.error = None;
        if self.range_expr.is_empty() && self.source_page_count > 0 {
            self.range_expr = format!("1-{}", self.source_page_count);
        }
    }

    /// Install an asynchronously probed external PDF document into this modal.
    pub fn set_loaded_source(&mut self, path: PathBuf, doc: Arc<PdfDocument>) {
        self.source_page_count = doc.page_count();
        self.range_expr = if self.source_page_count <= 1 {
            "1".to_owned()
        } else {
            format!("1-{}", self.source_page_count)
        };
        self.source_path = Some(path);
        self.source_doc = Some(doc);
        self.error = None;
    }

    /// Draw the modal window and return any triggered command.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        locale: Locale,
        selected_count: usize,
    ) -> Option<Cmd> {
        if !self.open {
            return None;
        }
        let mut cmd = None;
        let title = if self.replace_mode {
            locale.pick("从外部 PDF 替换选中页", "Replace Selected Pages from PDF")
        } else {
            locale.pick("从外部 PDF 插入页面", "Insert Pages from External PDF")
        };

        egui::Window::new(title)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_min_width(420.0);
                ui.horizontal(|ui| {
                    if ui
                        .button(format!(
                            "{} {}",
                            ph::FOLDER_OPEN,
                            locale.pick("选择源 PDF...", "Choose Source PDF...")
                        ))
                        .clicked()
                    {
                        cmd = Some(Cmd::PickExternalInsertPdf);
                    }
                    if let Some(p) = &self.source_path {
                        let name = p
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        ui.strong(format!(
                            "{name} ({} {})",
                            self.source_page_count,
                            locale.pick("页", "pages")
                        ));
                    } else {
                        ui.label(locale.pick("尚未选择外部 PDF 文件", "No external PDF selected"));
                    }
                });

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label(locale.pick("源页码范围:", "Source Page Range:"));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.range_expr)
                            .desired_width(180.0)
                            .hint_text("1-3, 5"),
                    );
                });

                if !self.replace_mode {
                    ui.add_space(6.0);
                    ui.label(locale.pick("插入位置:", "Insert Location:"));
                    ui.horizontal_wrapped(|ui| {
                        for (loc, zh, en) in [
                            (
                                InsertLocation::BeforeSelected,
                                "选中页之前",
                                "Before Selected",
                            ),
                            (
                                InsertLocation::AfterSelected,
                                "选中页之后",
                                "After Selected",
                            ),
                            (InsertLocation::Beginning, "文档开头", "Beginning"),
                            (InsertLocation::End, "文档末尾", "End"),
                        ] {
                            ui.radio_value(&mut self.location, loc, locale.pick(zh, en));
                        }
                    });
                } else {
                    ui.add_space(6.0);
                    ui.label(format!(
                        "{}: {selected_count} {}",
                        locale.pick("将原地替换当前选中的", "Will replace selected"),
                        locale.pick("页", "page(s)")
                    ));
                }

                if let Some(err) = &self.error {
                    ui.add_space(6.0);
                    ui.colored_label(egui::Color32::from_rgb(205, 44, 44), err);
                }

                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    let ready = self.source_doc.is_some() && !self.range_expr.trim().is_empty();
                    let confirm_label = if self.replace_mode {
                        locale.pick("确认替换", "Replace Pages")
                    } else {
                        locale.pick("确认插入", "Insert Pages")
                    };
                    if ui
                        .add_enabled(ready, egui::Button::new(confirm_label))
                        .clicked()
                    {
                        cmd = Some(Cmd::ConfirmExternalInsertPdf);
                    }
                    if ui.button(locale.pick("取消", "Cancel")).clicked() {
                        self.open = false;
                        self.source_doc = None;
                    }
                });
            });

        cmd
    }
}
