//! Modal dialog for Acrobat-style external PDF page insertion & in-place replacement
//! inside the Page Organizer (supports page range selection, session generation isolation,
//! and exact insert location).

use crate::commands::Cmd;
use crate::i18n::Locale;
use crate::theme::{Palette, bold, dialog_button, styled_modal};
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
    pub session_gen: u64,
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
        self.session_gen = self.session_gen.wrapping_add(1);
        self.open = true;
        self.replace_mode = replace_mode;
        self.error = None;
        if self.range_expr.is_empty() && self.source_page_count > 0 {
            self.range_expr = format!("1-{}", self.source_page_count);
        }
    }

    /// Install an asynchronously probed external PDF only if the modal is still open
    /// and matches the originating `session_gen` (prevents stale loads after cancel/reopen).
    pub fn set_loaded_source_for_session(
        &mut self,
        session_gen: u64,
        path: PathBuf,
        doc: Arc<PdfDocument>,
    ) -> bool {
        if !self.open || self.session_gen != session_gen {
            return false;
        }
        self.source_page_count = doc.page_count();
        self.range_expr = if self.source_page_count <= 1 {
            "1".to_owned()
        } else {
            format!("1-{}", self.source_page_count)
        };
        self.source_path = Some(path);
        self.source_doc = Some(doc);
        self.error = None;
        true
    }

    /// Install an error message from a failed external PDF probe if the session still matches.
    pub fn set_load_error_for_session(&mut self, session_gen: u64, err: String) {
        if self.open && self.session_gen == session_gen {
            self.error = Some(err);
        }
    }

    /// Close/reset the modal and clear all previously selected external PDF state.
    pub fn cancel(&mut self) {
        self.session_gen = self.session_gen.wrapping_add(1);
        self.open = false;
        self.source_doc = None;
        self.source_path = None;
        self.source_page_count = 0;
        self.range_expr.clear();
        self.error = None;
    }

    /// Draw the modal window and return any triggered command (`esc_dismiss` handled by caller).
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        locale: Locale,
        palette: Palette,
        selected_count: usize,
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
        let title = if self.replace_mode {
            locale.pick("从外部 PDF 替换选中页", "Replace Selected Pages from PDF")
        } else {
            locale.pick("从外部 PDF 插入页面", "Insert Pages from External PDF")
        };

        let resp = styled_modal("rpg_ext_insert_modal", palette).show(ctx, |ui| {
            ui.set_width(440.0_f32.min(ui.ctx().content_rect().width() - 48.0));
            ui.label(
                egui::RichText::new(title)
                    .font(bold(17.5))
                    .color(palette.ink),
            );
            ui.add_space(8.0);
            self.show_source_picker_and_range(ui, locale, &mut cmd);
            self.show_location_or_replace_note(ui, locale, palette, selected_count);
            self.show_footer_actions(ui, locale, palette, &mut cmd);
        });
        if resp.backdrop_response.clicked() {
            self.cancel();
        }

        cmd
    }

    fn show_source_picker_and_range(
        &mut self,
        ui: &mut egui::Ui,
        locale: Locale,
        cmd: &mut Option<Cmd>,
    ) {
        ui.horizontal(|ui| {
            if ui
                .button(format!(
                    "{} {}",
                    ph::FOLDER_OPEN,
                    locale.pick("选择源 PDF...", "Choose Source PDF...")
                ))
                .clicked()
            {
                *cmd = Some(Cmd::PickExternalInsertPdf);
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
    }

    fn show_location_or_replace_note(
        &mut self,
        ui: &mut egui::Ui,
        locale: Locale,
        palette: Palette,
        selected_count: usize,
    ) {
        ui.add_space(6.0);
        if !self.replace_mode {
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
            ui.label(match locale {
                Locale::ZhCn => format!("将原地替换当前选中的 {selected_count} 页"),
                Locale::En => format!("Will replace {selected_count} selected page(s)"),
            });
        }
        if let Some(err) = &self.error {
            ui.add_space(6.0);
            ui.colored_label(palette.error, err);
        }
    }

    fn show_footer_actions(
        &mut self,
        ui: &mut egui::Ui,
        locale: Locale,
        palette: Palette,
        cmd: &mut Option<Cmd>,
    ) {
        ui.add_space(12.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let ready = self.source_doc.is_some() && !self.range_expr.trim().is_empty();
            let confirm_label = if self.replace_mode {
                locale.pick("确认替换", "Replace Pages")
            } else {
                locale.pick("确认插入", "Insert Pages")
            };
            let btn = dialog_button(ui, palette, confirm_label, true, ready)
                .on_disabled_hover_text(locale.pick(
                    "请先选择外部 PDF 文件并填写有效页码范围",
                    "Choose a source PDF and enter a page range first",
                ));
            if btn.clicked() {
                *cmd = Some(Cmd::ConfirmExternalInsertPdf);
            }
            if dialog_button(ui, palette, locale.pick("取消", "Cancel"), false, true).clicked() {
                self.cancel();
            }
        });
    }
}
