//! Asynchronous Direct Content Editing, Form Designer, and External Page Organizer
//! handlers for [`RpgApp`] — strictly zero blocking file I/O or image decoding on UI thread.

use super::RpgApp;
use super::jobs::{JobOutcome, LoadedImagePayload};
use super::org_ops::load_image_payload_bounded;
use crate::canvas::form_design_ui::sync_radio_group_options;
use crate::commands::{Cmd, EditTool, FormDesignTool, FormMode, WorkspaceMode};
use crate::tab::SelectedEditObject;
use eframe::egui::{ColorImage, TextureOptions};
use rpg_edit::{
    AddImageCmd, DeleteAnnotationCmd, DeleteFormFieldCmd, DeleteImageCmd, DeleteTextBlockCmd,
    UpdateImageCmd,
};
use rpg_model::{EditableImage, FormFieldKind, PageIndex, PageRect, ResourceLimits};
use rpg_pdf::PdfDocument;
use rpg_text::{EditablePageSnapshot, extract_editable_page};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Weak, mpsc};

pub(super) struct EditInspectReq {
    pub doc: Arc<PdfDocument>,
    pub doc_weak: Weak<PdfDocument>,
    pub page: PageIndex,
    pub limits: ResourceLimits,
}

pub(super) type EditInspectMsg = (
    Weak<PdfDocument>,
    PageIndex,
    Result<EditablePageSnapshot, String>,
);

/// Spawn a single persistent bounded worker thread for Edit-mode lazy page inspection.
pub(super) fn spawn_edit_inspect_worker(
    wake_ui: Arc<dyn Fn() + Send + Sync>,
) -> (mpsc::Sender<EditInspectReq>, mpsc::Receiver<EditInspectMsg>) {
    let (req_tx, req_rx) = mpsc::channel::<EditInspectReq>();
    let (res_tx, res_rx) = mpsc::channel::<EditInspectMsg>();
    let _ = std::thread::Builder::new()
        .name("rpg-edit-inspect-worker".into())
        .stack_size(16 * 1024 * 1024)
        .spawn(move || {
            while let Ok(req) = req_rx.recv() {
                if req.doc_weak.upgrade().is_none() {
                    continue;
                }
                let res = catch_unwind(AssertUnwindSafe(|| {
                    extract_editable_page(&req.doc, req.page, &req.limits)
                        .map_err(|e| e.to_string())
                }))
                .unwrap_or_else(|_| Err("editable page inspection panicked".to_owned()));
                if res_tx.send((req.doc_weak, req.page, res)).is_err() {
                    break;
                }
                wake_ui();
            }
        });
    (req_tx, res_rx)
}

impl RpgApp {
    /// Dispatch Milestone 6 editing, form designer, shortcut, and organizer commands.
    pub(super) fn apply_m6_cmd(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::SetEditTool(t) => {
                self.mode = WorkspaceMode::Edit;
                self.edit_tool = t;
            }
            Cmd::InsertEditImageDialog => self.insert_edit_image_dialog(false),
            Cmd::ReplaceSelectedEditImageDialog => self.insert_edit_image_dialog(true),
            Cmd::DeleteSelectedEditObject => self.delete_selected_edit_object(),
            Cmd::SetFormMode(m) => {
                self.mode = WorkspaceMode::Forms;
                self.form_mode = m;
                if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                    tab.form_drag = None;
                }
            }
            Cmd::SetFormDesignTool(t) => self.form_design_tool = t,
            Cmd::DeleteSelectedFormField => self.delete_selected_form_field(),
            Cmd::DeleteSelectedOrgPages => self.delete_selected_org_pages(),
            Cmd::RotateSelectedOrgPages(delta) => self.rotate_selected_org_pages(delta),
            Cmd::DeleteSelectedContext => self.delete_selected_for_active_mode(),
            Cmd::EscapeContext => self.handle_escape_context(),
            Cmd::OpenExternalInsertModal(replace_mode) => {
                if self.tabs.is_empty() {
                    self.notify(
                        self.locale
                            .pick("请先打开一个 PDF 文档", "Open a PDF first"),
                    );
                } else {
                    self.ext_insert_modal.open_with(replace_mode);
                }
            }
            Cmd::PickExternalInsertPdf => self.pick_external_insert_pdf_dialog(),
            Cmd::ConfirmExternalInsertPdf => self.confirm_external_insert_pdf(),
            Cmd::InsertImagePagesDialog => self.insert_image_pages_dialog(),
            _ => {}
        }
    }

    fn handle_escape_context(&mut self) {
        if self.ext_insert_modal.open {
            self.ext_insert_modal.open = false;
            self.ext_insert_modal.source_doc = None;
            return;
        }
        if self.confirm_redact {
            self.confirm_redact = false;
            return;
        }
        if self.confirm_signed_save {
            self.confirm_signed_save = false;
            return;
        }
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            if tab.editing_text_inline.is_some() {
                tab.editing_text_inline = None;
                return;
            }
            tab.clear_transient_interactions();
        }
        self.edit_tool = EditTool::Select;
        self.form_design_tool = FormDesignTool::Select;
    }

    fn delete_selected_for_active_mode(&mut self) {
        match self.mode {
            WorkspaceMode::Edit => self.delete_selected_edit_object(),
            WorkspaceMode::Forms if self.form_mode == FormMode::Design => {
                self.delete_selected_form_field();
            }
            WorkspaceMode::Organize => self.delete_selected_org_pages(),
            WorkspaceMode::Annotate => {
                if let Some(tab) = self.tabs.get_mut(self.active_tab)
                    && let Some(id) = tab.selected_annot.take()
                    && tab.doc.security_info().can_annotate()
                {
                    tab.history
                        .execute(Box::new(DeleteAnnotationCmd::new(id)), &mut tab.overlay);
                }
            }
            _ => {}
        }
    }

    /// Enqueue lazy background inspection onto the single bounded worker thread.
    pub(super) fn request_edit_page_inspection(&mut self, page: PageIndex) {
        let Some(tab) = self.tabs.get_mut(self.active_tab) else {
            return;
        };
        if tab.doc.is_encrypted()
            || tab.overlay.is_edit_page_inspected(page)
            || !tab.edit_inspect_requested.insert(page)
        {
            return;
        }
        let req = EditInspectReq {
            doc: Arc::clone(&tab.doc),
            doc_weak: Arc::downgrade(&tab.doc),
            page,
            limits: self.limits,
        };
        if self.edit_inspect_tx.send(req).is_err() {
            tab.edit_inspect_requested.remove(&page);
        }
    }

    /// Non-blocking poll installing completed background editable-page snapshots.
    pub(super) fn poll_edit_inspections(&mut self) {
        while let Ok((doc_weak, page, res)) = self.edit_inspect_rx.try_recv() {
            let Some(tab) = self
                .tabs
                .iter_mut()
                .find(|t| Weak::ptr_eq(&Arc::downgrade(&t.doc), &doc_weak))
            else {
                continue;
            };
            match res {
                Ok(snapshot) => {
                    let mut images = Vec::with_capacity(snapshot.images.len());
                    for preview in snapshot.images {
                        if preview.width_px > 0 && preview.height_px > 0 {
                            let color_img = ColorImage::from_rgb(
                                [preview.width_px as usize, preview.height_px as usize],
                                &preview.rgb,
                            );
                            let tex = self.ctx.load_texture(
                                format!("rpg_edit_img_{}", preview.image.id.0),
                                color_img,
                                TextureOptions::LINEAR,
                            );
                            tab.cache_edit_image_texture((preview.image.id, None), tex);
                        }
                        images.push(preview.image);
                    }
                    tab.overlay
                        .seed_inspected_page(page, snapshot.text_blocks, images);
                }
                Err(err) => {
                    tab.edit_inspect_requested.remove(&page);
                    self.notify(format!(
                        "{} P.{}: {err}",
                        self.locale.pick("页面编辑分析失败", "Edit inspect failed"),
                        page.to_number()
                    ));
                }
            }
        }
    }

    /// Pick an image file and decode/downscale it asynchronously off the UI thread.
    pub(super) fn insert_edit_image_dialog(&mut self, replace_selected: bool) {
        if !self.interactive {
            return;
        }
        let Some(tab) = self.tabs.get(self.active_tab) else {
            return;
        };
        if tab.doc.is_encrypted() || !tab.doc.security_info().can_modify() {
            self.notify(self.locale.pick(
                "当前文档不可编辑内容（受加密或权限限制）",
                "Cannot edit content (encrypted or restricted permissions)",
            ));
            return;
        }
        let Some(path) = rfd::FileDialog::new()
            .add_filter(
                "Images",
                &["png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff"],
            )
            .pick_file()
        else {
            return;
        };
        let doc_weak = Arc::downgrade(&tab.doc);
        let locale = self.locale;
        let label = locale
            .pick("正在加载图像...", "Loading image...")
            .to_owned();
        if !self.jobs.spawn(label, move |_| {
            match load_image_payload_bounded(&path, 1024) {
                Ok(payload) => JobOutcome {
                    message: locale.pick("已加载图像", "Loaded image").to_owned(),
                    edit_image_loaded: Some((doc_weak, replace_selected, payload)),
                    ..JobOutcome::default()
                },
                Err(err) => JobOutcome {
                    message: format!(
                        "{}: {err}",
                        locale.pick("图像加载失败", "Image load failed")
                    ),
                    ..JobOutcome::default()
                },
            }
        }) {
            self.notify(locale.pick("已有后台任务正在执行", "Another background job is running"));
        }
    }

    /// Commit an asynchronously decoded edit image onto its owning tab.
    pub(super) fn apply_loaded_edit_image(
        &mut self,
        doc_weak: Weak<PdfDocument>,
        replace_selected: bool,
        payload: LoadedImagePayload,
    ) {
        let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|t| Weak::ptr_eq(&Arc::downgrade(&t.doc), &doc_weak))
        else {
            return;
        };
        let color_img = ColorImage::from_rgba_unmultiplied(
            [payload.preview_w as usize, payload.preview_h as usize],
            &payload.preview_rgba,
        );
        let ptr_key = Some(Arc::as_ptr(&payload.raw_bytes) as *const () as usize);

        if replace_selected
            && let Some(SelectedEditObject::Image(id)) = tab.selected_edit
            && let Some(mut existing) = tab.overlay.editable_image(id).cloned()
        {
            existing.replacement_bytes = Some(payload.raw_bytes);
            let tex = self.ctx.load_texture(
                format!("rpg_edit_img_rep_{}_{:?}", id.0, ptr_key),
                color_img,
                TextureOptions::LINEAR,
            );
            tab.cache_edit_image_texture((id, ptr_key), tex);
            tab.history
                .execute(Box::new(UpdateImageCmd::new(existing)), &mut tab.overlay);
            return;
        }

        let page = tab.current_page;
        let (pw, ph) = tab
            .doc
            .page_metrics(page)
            .map_or((595.0, 842.0), |m| (m.width_pt, m.height_pt));
        let max_w = (pw * 0.45).max(80.0);
        let max_h = (ph * 0.45).max(80.0);
        let scale = (max_w / payload.orig_w.max(1) as f32)
            .min(max_h / payload.orig_h.max(1) as f32)
            .min(1.0);
        let dw = (payload.orig_w as f32 * scale).max(32.0);
        let dh = (payload.orig_h as f32 * scale).max(32.0);
        let x0 = ((pw - dw) * 0.5).max(24.0);
        let y0 = ((ph - dh) * 0.35).max(24.0);

        let id = tab.overlay.alloc_content_edit_id();
        let tex = self.ctx.load_texture(
            format!("rpg_edit_img_new_{}", id.0),
            color_img,
            TextureOptions::LINEAR,
        );
        tab.cache_edit_image_texture((id, ptr_key), tex);
        let img = EditableImage {
            id,
            page,
            rect: PageRect::new(x0, y0, x0 + dw, y0 + dh),
            orig_rect: None,
            orig_xobj_name: None,
            replacement_bytes: Some(payload.raw_bytes),
            rotation_deg: 0,
            opacity: 1.0,
            deleted: false,
        };
        tab.history
            .execute(Box::new(AddImageCmd::new(img)), &mut tab.overlay);
        tab.selected_edit = Some(SelectedEditObject::Image(id));
    }

    pub(super) fn delete_selected_edit_object(&mut self) {
        let Some(tab) = self.tabs.get_mut(self.active_tab) else {
            return;
        };
        if tab.doc.is_encrypted() || !tab.doc.security_info().can_modify() {
            self.notify(self.locale.pick(
                "受保护文档禁止删除内容对象",
                "Deleting content is restricted by PDF permissions",
            ));
            return;
        }
        match tab.selected_edit.take() {
            Some(SelectedEditObject::Text(id)) => {
                tab.editing_text_inline = None;
                tab.history
                    .execute(Box::new(DeleteTextBlockCmd::new(id)), &mut tab.overlay);
            }
            Some(SelectedEditObject::Image(id)) => {
                tab.history
                    .execute(Box::new(DeleteImageCmd::new(id)), &mut tab.overlay);
            }
            None => {}
        }
    }

    pub(super) fn delete_selected_form_field(&mut self) {
        let Some(tab) = self.tabs.get_mut(self.active_tab) else {
            return;
        };
        if !tab.doc.security_info().can_annotate() {
            self.notify(self.locale.pick(
                "受保护文档禁止删除表单字段",
                "Deleting form fields is restricted by PDF permissions",
            ));
            return;
        }
        if let Some(key) = tab.selected_form_key.take() {
            let radio_grp = tab.overlay.form_widget(key).and_then(|w| {
                matches!(w.kind, FormFieldKind::Radio { .. }).then(|| w.field_id.0.clone())
            });
            tab.history
                .execute(Box::new(DeleteFormFieldCmd::new(key)), &mut tab.overlay);
            if let Some(grp) = radio_grp {
                sync_radio_group_options(tab, &grp);
            }
        }
    }
}
