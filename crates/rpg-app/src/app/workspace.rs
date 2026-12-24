//! Central workspace panel router dispatching Convert/PDF-A, Security, Diff, Batch,
//! Organizer, Reader/Annotator Canvas, and Empty State views cleanly.

use super::RpgApp;
use crate::canvas::annot_interact::AnnotToolSpec;
use crate::canvas::render::RenderEnv;
use crate::canvas::{CanvasContext, show_canvas};
use crate::chrome::{
    ConvertStudioContext, DiffStudioContext, SecurityStudioContext, show_batch_studio,
    show_convert_studio, show_diff_studio, show_edit_inspector, show_find_bar, show_form_inspector,
    show_organizer, show_security_studio, show_sidebar, show_signature_banner,
};
use crate::commands::{Cmd, FormMode, WorkspaceMode};
use crate::theme::Palette;
use eframe::egui;

impl RpgApp {
    pub(super) fn render_central_workspace(
        &mut self,
        ui: &mut egui::Ui,
        palette: Palette,
    ) -> Option<Cmd> {
        let mut deferred_cmd: Option<Cmd> = None;

        if self.mode == WorkspaceMode::Convert {
            let active_title = self.tabs.get(self.active_tab).map(|t| t.title.as_str());
            let active_pages = self
                .tabs
                .get(self.active_tab)
                .map_or(0, |t| t.doc.page_count());
            let active_pdfa = self
                .tabs
                .get(self.active_tab)
                .and_then(|t| t.doc.declared_pdfa_level());
            let studio_ctx = ConvertStudioContext {
                active_doc_title: active_title,
                active_doc_pages: active_pages,
                active_doc_pdfa: active_pdfa,
                locale: self.locale,
                palette,
                active_job: self.jobs.status_label(),
            };
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(palette.canvas_bg))
                .show(ui, |ui| {
                    deferred_cmd = show_convert_studio(ui, &mut self.convert_state, &studio_ctx);
                });
        } else if self.mode == WorkspaceMode::Diff {
            self.request_diff_slot_preview();
            let diff_ctx = DiffStudioContext {
                has_active_tab: !self.tabs.is_empty(),
                locale: self.locale,
                palette,
                active_job: self.jobs.status_label(),
            };
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(palette.canvas_bg))
                .show(ui, |ui| {
                    deferred_cmd = show_diff_studio(ui, &mut self.diff_state, &diff_ctx);
                });
            self.request_diff_slot_preview();
        } else if self.mode == WorkspaceMode::Batch {
            let p12_ref = self.security_state.p12_path.as_ref();
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(palette.canvas_bg))
                .show(ui, |ui| {
                    deferred_cmd =
                        show_batch_studio(ui, &mut self.batch_state, self.locale, palette, p12_ref);
                });
        } else if self.mode == WorkspaceMode::Security {
            let active_title = self.tabs.get(self.active_tab).map(|t| t.title.as_str());
            let active_pages = self
                .tabs
                .get(self.active_tab)
                .map_or(0, |t| t.doc.page_count());
            let sec_info = self
                .tabs
                .get(self.active_tab)
                .map(|t| t.doc.security_info());
            let sigs = self
                .tabs
                .get(self.active_tab)
                .and_then(|t| t.signatures.as_deref());
            let sec_ctx = SecurityStudioContext {
                active_doc_title: active_title,
                active_doc_pages: active_pages,
                security_info: sec_info,
                signatures: sigs,
                trust_anchor_count: self.trust_anchor_count,
                locale: self.locale,
                palette,
                active_job: self.jobs.status_label(),
            };
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(palette.canvas_bg))
                .show(ui, |ui| {
                    deferred_cmd = show_security_studio(ui, &mut self.security_state, &sec_ctx);
                });
        } else if !self.tabs.is_empty() {
            if self.mode == WorkspaceMode::Edit {
                let mut pages_to_inspect =
                    self.tabs[self.active_tab].visible_pages_snapshot.clone();
                let cur_p = self.tabs[self.active_tab].current_page;
                if !pages_to_inspect.contains(&cur_p) {
                    pages_to_inspect.push(cur_p);
                }
                for p in pages_to_inspect {
                    self.request_edit_page_inspection(p);
                }
            }
            let tab = &mut self.tabs[self.active_tab];
            if let Some(c) = show_signature_banner(ui, tab, self.locale, palette) {
                deferred_cmd = Some(c);
            }
            if self.mode != WorkspaceMode::Organize {
                if let Some(c) = show_find_bar(ui, tab, self.locale, palette) {
                    deferred_cmd = Some(c);
                }
                if self.sidebar_open {
                    let mut env = RenderEnv {
                        locale: self.locale,
                        palette,
                        render_theme: self.render_theme,
                        scheduler: &self.scheduler,
                        textures: &mut self.textures,
                    };
                    if let Some(c) = show_sidebar(ui, tab, self.sidebar_tab, &mut env) {
                        deferred_cmd = Some(c);
                    }
                }
                if self.mode == WorkspaceMode::Edit {
                    if let Some(c) = show_edit_inspector(ui, tab, self.locale, palette) {
                        deferred_cmd = Some(c);
                    }
                } else if self.mode == WorkspaceMode::Forms
                    && self.form_mode == FormMode::Design
                    && let Some(c) = show_form_inspector(ui, tab, self.locale, palette)
                {
                    deferred_cmd = Some(c);
                }
            }
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(palette.canvas_bg))
                .show(ui, |ui| {
                    let mut env = RenderEnv {
                        locale: self.locale,
                        palette,
                        render_theme: self.render_theme,
                        scheduler: &self.scheduler,
                        textures: &mut self.textures,
                    };
                    if self.mode == WorkspaceMode::Organize {
                        if let Some(c) = show_organizer(ui, tab, &mut env) {
                            deferred_cmd = Some(c);
                        }
                    } else {
                        let mut canvas_ctx = CanvasContext {
                            env,
                            mode: self.mode,
                            edit_tool: self.edit_tool,
                            form_mode: self.form_mode,
                            form_design_tool: self.form_design_tool,
                            annot_spec: AnnotToolSpec {
                                tool: self.tool,
                                color: self.annot_color,
                                stamp_kind: &self.stamp_kind,
                            },
                            auto_ocr: self.auto_ocr,
                            show_ocr_overlay: self.show_ocr_overlay,
                            ocr_scheduler: &self.ocr_scheduler,
                        };
                        if let Some(c) = show_canvas(ui, tab, &mut canvas_ctx) {
                            deferred_cmd = Some(c);
                        }
                    }
                });
        } else {
            deferred_cmd = self.show_empty_state(ui, palette);
        }

        deferred_cmd
    }

    fn show_empty_state(&self, ui: &mut egui::Ui, palette: Palette) -> Option<Cmd> {
        let mut cmd = None;
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(palette.canvas_bg))
            .show(ui, |ui| {
                ui.centered_and_justified(|ui| {
                    ui.vertical_centered(|ui| {
                        ui.add_space(120.0);
                        ui.heading("RPG — Rust PDF Glyph");
                        ui.add_space(8.0);
                        ui.colored_label(
                            palette.text_muted,
                            self.locale.pick(
                                "拖入 PDF 文件，或按 Ctrl+O 打开文档（支持大文件秒开与离线流式 OCR）",
                                "Drop a PDF here or press Ctrl+O to open (huge-PDF mmap & offline streaming OCR)",
                            ),
                        );
                        ui.add_space(16.0);
                        ui.horizontal(|ui| {
                            if ui
                                .button(self.locale.pick("打开 PDF 文档", "Open PDF Document"))
                                .clicked()
                            {
                                cmd = Some(Cmd::OpenDialog);
                            }
                            if ui
                                .button(self.locale.pick("格式转换工作台", "Convert Studio"))
                                .clicked()
                            {
                                cmd = Some(Cmd::SetWorkspaceMode(WorkspaceMode::Convert));
                            }
                        });
                    });
                });
            });
        cmd
    }

    pub(super) fn trigger_ocr_current_page(&mut self) {
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            let page = tab.current_page;
            tab.ocr_failed.remove(&page);
            tab.ocr_requested.insert(page);
            self.ocr_scheduler
                .enqueue(std::sync::Arc::clone(&tab.doc), page, true);
            self.notify(format!(
                "{} P.{}",
                self.locale.pick("已提交离线 OCR：", "Queued offline OCR:"),
                page.to_number()
            ));
        }
    }

    pub(super) fn trigger_ocr_whole_document(&mut self) {
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            let cur = tab.current_page;
            let total = tab.doc.page_count().min(512);
            tab.ocr_requested.insert(cur);
            self.ocr_scheduler
                .enqueue(std::sync::Arc::clone(&tab.doc), cur, true);
            for i in 0..total {
                let p = rpg_model::PageIndex(i as u32);
                if p != cur && !tab.ocr_completed.contains(&p) {
                    tab.ocr_requested.insert(p);
                    self.ocr_scheduler
                        .enqueue(std::sync::Arc::clone(&tab.doc), p, false);
                }
            }
            self.notify(format!(
                "{} ({total} {})",
                self.locale
                    .pick("已启动后台流式 OCR", "Started streaming background OCR"),
                self.locale.pick("页", "pages")
            ));
        }
    }
}
