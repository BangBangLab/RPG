//! Central workspace router rendering Convert/PDF-A, Security, Diff, Batch,
//! Organizer, Reader/Annotator/Edit/Form Canvas, optional banners & right inspector,
//! and centered Welcome screen strictly inside the shell's allocated `area`.

use super::RpgApp;
use crate::canvas::annot_interact::AnnotToolSpec;
use crate::canvas::render::RenderEnv;
use crate::canvas::{CanvasContext, show_canvas};
use crate::chrome::{
    ConvertStudioContext, DiffStudioContext, EDIT_GUARD_BANNER_HEIGHT, EXTERNAL_BANNER_HEIGHT,
    FIND_BAR_HEIGHT, SIG_BANNER_HEIGHT, SecurityStudioContext, should_show_edit_guard_banner,
    should_show_external_banner, should_show_sig_banner, show_batch_studio, show_convert_studio,
    show_diff_studio, show_edit_guard_banner, show_external_change_banner, show_find_bar,
    show_form_inspector, show_organizer, show_security_studio, show_signature_banner, show_welcome,
};
use crate::commands::{Cmd, FormMode, WorkspaceMode};
use crate::theme::{Palette, bounds, divider_v};
use eframe::egui::{self, Rect, UiBuilder};

const INSPECTOR_WIDTH: f32 = 256.0;

impl RpgApp {
    pub(super) fn render_central_workspace(
        &mut self,
        ui: &mut egui::Ui,
        area: Rect,
        palette: Palette,
    ) -> Option<Cmd> {
        ui.painter().rect_filled(area, 0u8, palette.canvas);

        if self.mode.is_toolbox() {
            return self.render_toolbox_studio(ui, area, palette);
        }
        if self.tabs.is_empty() {
            return show_welcome(
                ui,
                area,
                &self.prefs.data.recent_files,
                self.locale,
                palette,
            );
        }

        self.render_document_workspace(ui, area, palette)
    }

    fn render_toolbox_studio(
        &mut self,
        ui: &mut egui::Ui,
        area: Rect,
        palette: Palette,
    ) -> Option<Cmd> {
        let mut cmd = None;
        if self.mode == WorkspaceMode::Diff {
            self.request_diff_slot_preview();
        }
        ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
            ui.set_clip_rect(area);
            match self.mode {
                WorkspaceMode::Convert => {
                    let active = self.tabs.get(self.active_tab);
                    let studio_ctx = ConvertStudioContext {
                        active_doc_id: active.map(|t| t.doc.doc_id()),
                        active_doc_title: active.map(|t| t.title.as_str()),
                        active_doc_pages: active.map_or(0, |t| t.doc.page_count()),
                        active_doc_pdfa: active.and_then(|t| t.doc.declared_pdfa_level()),
                        locale: self.locale,
                        palette,
                        active_job: self.jobs.status_label(),
                    };
                    cmd = show_convert_studio(ui, &mut self.convert_state, &studio_ctx);
                }
                WorkspaceMode::Diff => {
                    let diff_ctx = DiffStudioContext {
                        has_active_tab: !self.tabs.is_empty(),
                        locale: self.locale,
                        palette,
                        active_job: self.jobs.status_label(),
                    };
                    cmd = show_diff_studio(ui, &mut self.diff_state, &diff_ctx);
                }
                WorkspaceMode::Batch => {
                    let p12_ref = self.security_state.p12_path.as_ref();
                    cmd =
                        show_batch_studio(ui, &mut self.batch_state, self.locale, palette, p12_ref);
                }
                WorkspaceMode::Security => {
                    let active = self.tabs.get(self.active_tab);
                    let unsigned_sig_fields = active
                        .map(|t| {
                            t.overlay
                                .form_widgets()
                                .filter(|w| {
                                    matches!(
                                        w.kind,
                                        rpg_model::FormFieldKind::SignaturePlaceholder {
                                            signed: false
                                        }
                                    )
                                })
                                .map(|w| (w.field_id.0.clone(), w.page))
                                .collect()
                        })
                        .unwrap_or_default();
                    let sec_ctx = SecurityStudioContext {
                        active_doc_title: active.map(|t| t.title.as_str()),
                        active_doc_pages: active.map_or(0, |t| t.doc.page_count()),
                        security_info: active.map(|t| t.doc.security_info()),
                        signatures: active.and_then(|t| t.signatures.as_deref()),
                        unsigned_sig_fields,
                        trust_anchor_count: self.trust_anchor_count,
                        locale: self.locale,
                        palette,
                        active_job: self.jobs.status_label(),
                    };
                    cmd = show_security_studio(ui, &mut self.security_state, &sec_ctx);
                }
                _ => {}
            }
        });
        if self.mode == WorkspaceMode::Diff {
            self.request_diff_slot_preview();
        }
        cmd
    }

    fn request_visible_edit_inspections(&mut self) {
        if self.mode != WorkspaceMode::Edit {
            return;
        }
        let mut pages = self.tabs[self.active_tab].visible_pages_snapshot.clone();
        let cur_p = self.tabs[self.active_tab].current_page;
        if !pages.contains(&cur_p) {
            pages.push(cur_p);
        }
        for p in pages {
            self.request_edit_page_inspection(p);
        }
    }

    fn render_document_workspace(
        &mut self,
        ui: &mut egui::Ui,
        area: Rect,
        palette: Palette,
    ) -> Option<Cmd> {
        self.request_visible_edit_inspections();

        let mut cmd = None;
        let mut top_y = area.top();
        let tab = &mut self.tabs[self.active_tab];

        if should_show_sig_banner(tab) {
            let sig_r = bounds(area.left(), top_y, area.width(), SIG_BANNER_HEIGHT);
            cmd = show_signature_banner(ui, sig_r, tab, self.locale, palette).or(cmd);
            top_y = sig_r.bottom();
        }
        if should_show_external_banner(tab) {
            let ext_r = bounds(area.left(), top_y, area.width(), EXTERNAL_BANNER_HEIGHT);
            cmd = show_external_change_banner(ui, ext_r, tab, self.locale, palette).or(cmd);
            top_y = ext_r.bottom();
        }
        if should_show_edit_guard_banner(tab, self.mode) {
            let guard_r = bounds(area.left(), top_y, area.width(), EDIT_GUARD_BANNER_HEIGHT);
            cmd = show_edit_guard_banner(ui, guard_r, tab, self.locale, palette).or(cmd);
            top_y = guard_r.bottom();
        }
        if self.mode != WorkspaceMode::Organize && tab.search.visible {
            let find_r = bounds(area.left(), top_y, area.width(), FIND_BAR_HEIGHT);
            cmd = show_find_bar(ui, find_r, tab, self.locale, palette).or(cmd);
            top_y = find_r.bottom();
        }

        let body_h = (area.bottom() - top_y).max(0.0);
        let has_inspector = self.mode == WorkspaceMode::Forms
            && self.form_mode == FormMode::Design
            && area.width() >= 560.0;
        let insp_w = if has_inspector {
            INSPECTOR_WIDTH.min(area.width() * 0.34)
        } else {
            0.0
        };
        let main_r = bounds(area.left(), top_y, (area.width() - insp_w).max(0.0), body_h);

        if has_inspector {
            let insp_r = bounds(main_r.right(), top_y, insp_w, body_h);
            cmd = render_right_inspector(ui, insp_r, tab, self.locale, palette).or(cmd);
        }

        ui.scope_builder(UiBuilder::new().max_rect(main_r), |ui| {
            ui.set_clip_rect(main_r);
            let mut env = RenderEnv {
                locale: self.locale,
                palette,
                render_theme: self.render_theme,
                scheduler: &self.scheduler,
                textures: &mut self.textures,
            };
            if self.mode == WorkspaceMode::Organize {
                if let Some(c) = show_organizer(ui, tab, &mut env) {
                    cmd = Some(c);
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
                        locale: self.locale,
                    },
                    auto_ocr: self.auto_ocr,
                    show_ocr_overlay: self.show_ocr_overlay,
                    ocr_scheduler: &self.ocr_scheduler,
                };
                if let Some(c) = show_canvas(ui, tab, &mut canvas_ctx) {
                    cmd = Some(c);
                }
            }
        });
        cmd
    }

    pub(super) fn trigger_ocr_current_page(&mut self) {
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            let page = tab.current_page;
            let sec = tab.doc.security_info();
            let can_save = sec.can_annotate()
                || sec.can_fill_forms()
                || sec.can_assemble()
                || sec.can_modify();
            if can_save && tab.promote_session_ocr_page(page) {
                self.notify(format!(
                    "{} P.{}",
                    self.locale.pick(
                        "已嵌入本页离线 OCR 文字层：",
                        "Embedded page OCR text layer:"
                    ),
                    page.to_number()
                ));
                return;
            }
            tab.ocr_failed.remove(&page);
            tab.ocr_requested.insert(page);
            if can_save {
                tab.ocr_explicit_pages.insert(page);
            }
            self.ocr_scheduler.enqueue(&tab.doc, page, true);
            self.notify(format!(
                "{} P.{}",
                self.locale.pick("已提交离线 OCR：", "Queued offline OCR:"),
                page.to_number()
            ));
        }
    }

    pub(super) fn trigger_ocr_whole_document(&mut self) {
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            let sec = tab.doc.security_info();
            let can_save = sec.can_annotate()
                || sec.can_fill_forms()
                || sec.can_assemble()
                || sec.can_modify();
            if can_save {
                tab.promote_session_ocr_to_overlay();
            }
            let cur = tab.current_page;
            let total = tab.doc.page_count().min(512);
            if !tab.ocr_completed.contains(&cur) {
                tab.ocr_requested.insert(cur);
                if can_save {
                    tab.ocr_explicit_pages.insert(cur);
                }
                self.ocr_scheduler.enqueue(&tab.doc, cur, true);
            }
            for i in 0..total {
                let p = rpg_model::PageIndex(i as u32);
                if p != cur && !tab.ocr_completed.contains(&p) {
                    tab.ocr_requested.insert(p);
                    if can_save {
                        tab.ocr_explicit_pages.insert(p);
                    }
                    self.ocr_scheduler.enqueue(&tab.doc, p, false);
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

fn render_right_inspector(
    ui: &mut egui::Ui,
    insp_r: Rect,
    tab: &mut crate::tab::DocumentTab,
    locale: crate::i18n::Locale,
    palette: Palette,
) -> Option<Cmd> {
    ui.painter().rect_filled(insp_r, 0u8, palette.panel);
    divider_v(
        ui.painter(),
        insp_r.left() + 0.5,
        insp_r.top(),
        insp_r.height(),
        palette.border,
    );
    let inner = insp_r.shrink2(egui::Vec2::new(12.0, 10.0));
    let mut cmd = None;
    ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
        ui.set_clip_rect(inner);
        if let Some(c) = show_form_inspector(ui, tab, locale, palette) {
            cmd = Some(c);
        }
    });
    cmd
}
