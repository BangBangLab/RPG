//! Asynchronous Direct Content Editing, Form Designer, and External Page Organizer
//! handlers for [`RpgApp`] — strictly zero blocking file I/O or image decoding on UI thread.

use super::RpgApp;
use super::edit_worker::{EditInspectMsg, EditInspectPayload, EditInspectReq};
use super::jobs::{JobOutcome, LoadedImagePayload};
use super::org_ops::load_image_payload_bounded;
use crate::canvas::form_atomic::delete_form_widget_atomic;
use crate::commands::{Cmd, EditTool, FormDesignTool, FormMode, PointerTool, WorkspaceMode};
use crate::tab::SelectedEditObject;
use eframe::egui::{ColorImage, TextureOptions};
use rpg_edit::{
    AddImageCmd, DeleteAnnotationCmd, DeleteImageCmd, DeleteTextBlockCmd, UpdateImageCmd,
};
use rpg_model::{EditableImage, PageIndex, PageRect};
use rpg_pdf::PdfDocument;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};

impl RpgApp {
    /// Dispatch Milestone 6 editing, form designer, shortcut, and organizer commands.
    pub(super) fn apply_m6_cmd(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::SetEditTool(t) => {
                if self.tabs.is_empty() {
                    return;
                }
                self.mode = WorkspaceMode::Edit;
                self.edit_tool = t;
            }
            Cmd::InsertEditImageDialog => self.insert_edit_image_dialog(false),
            Cmd::ReplaceSelectedEditImageDialog => self.insert_edit_image_dialog(true),
            Cmd::DeleteSelectedEditObject => self.delete_selected_edit_object(),
            Cmd::SetFormMode(m) => {
                if self.tabs.is_empty() {
                    return;
                }
                if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                    tab.flush_form_drafts();
                    tab.form_drag = None;
                    tab.form_create_draft = None;
                }
                self.mode = WorkspaceMode::Forms;
                self.form_mode = m;
            }
            Cmd::SetFormDesignTool(t) => {
                if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                    tab.form_create_draft = None;
                }
                self.form_design_tool = t;
            }
            Cmd::DeleteSelectedFormField => self.delete_selected_form_field(),
            Cmd::MoveSelectedOrgPages(to) => self.move_selected_org_pages(to),
            Cmd::DuplicateSelectedOrgPages => self.duplicate_selected_org_pages(),
            Cmd::InvertOrgSelection => self.invert_org_selection(),
            Cmd::OpenSplitModal => self.open_split_modal(),
            Cmd::ConfirmSplitPdf => self.confirm_split_pdf(),
            Cmd::OpenCropModal => self.open_crop_modal(),
            Cmd::ConfirmCropOrgPages => self.apply_org_crop(false),
            Cmd::ResetSelectedOrgCrop => self.apply_org_crop(true),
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
        if self.open_menu.take().is_some() {
            return;
        }
        // Layer 1: dismiss active inline overlays / active drag or draw gestures first.
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            if tab.search.visible {
                tab.search.visible = false;
                return;
            }
            if tab.wysiwyg.is_some() {
                tab.history.seal_coalescing();
                tab.wysiwyg = None;
                return;
            }
            if tab.edit_props_popover_open {
                tab.edit_props_popover_open = false;
                return;
            }
            let had_active_gesture = tab.selection.is_some()
                || tab.annot_drag.is_some()
                || tab.draw_draft.page.is_some()
                || tab.edit_drag.is_some()
                || tab.form_drag.is_some()
                || tab.form_create_draft.is_some()
                || tab.org_drag_from.is_some();
            if had_active_gesture {
                tab.clear_transient_interactions();
                return;
            }
            // Layer 2: deselect currently selected annotation / form field / edit object.
            if tab.selected_annot.take().is_some()
                || tab.selected_form_key.take().is_some()
                || tab.selected_edit.take().is_some()
            {
                tab.flush_form_drafts();
                return;
            }
        }
        // Layer 3: return active authoring tool back to Select before exiting focus mode.
        let mut reset_tool = false;
        if self.tool != PointerTool::Select {
            self.tool = PointerTool::Select;
            reset_tool = true;
        }
        if self.edit_tool != EditTool::Select {
            self.edit_tool = EditTool::Select;
            reset_tool = true;
        }
        if self.form_design_tool != FormDesignTool::Select {
            self.form_design_tool = FormDesignTool::Select;
            reset_tool = true;
        }
        if reset_tool {
            return;
        }
        // Layer 4: exit distraction-free Focus Mode when everything else is already clean.
        if self.focus_mode {
            self.focus_mode = false;
        }
    }

    fn delete_selected_for_active_mode(&mut self) {
        match self.mode {
            WorkspaceMode::Edit => self.delete_selected_edit_object(),
            WorkspaceMode::Forms if self.form_mode == FormMode::Design => {
                self.delete_selected_form_field();
            }
            WorkspaceMode::Organize => self.delete_selected_org_pages(),
            WorkspaceMode::Read | WorkspaceMode::Annotate => {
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
        let epoch = tab.edit_inspect_gen.load(Ordering::Relaxed);
        let req = EditInspectReq::Page {
            doc_weak: Arc::downgrade(&tab.doc),
            gen_counter: Arc::clone(&tab.edit_inspect_gen),
            epoch,
            page,
            limits: self.limits,
        };
        if self.edit_inspect_tx.send(req).is_err() {
            tab.edit_inspect_requested.remove(&page);
        }
    }

    /// Dispatch any replacement-image preview decode requests queued on CPU cache miss.
    pub(super) fn flush_edit_image_decode_queues(&mut self) {
        for tab in &mut self.tabs {
            if tab.edit_image_decode_queue.is_empty() {
                continue;
            }
            let doc_weak = Arc::downgrade(&tab.doc);
            for (id, fp, bytes) in tab.edit_image_decode_queue.drain(..) {
                let req = EditInspectReq::DecodeImagePreview {
                    doc_weak: doc_weak.clone(),
                    id,
                    fp,
                    bytes,
                };
                if self.edit_inspect_tx.send(req).is_err() {
                    tab.edit_image_decode_pending.remove(&(id, fp));
                }
            }
        }
    }

    /// Non-blocking poll installing completed background editable-page snapshots,
    /// perimeter backdrops, and bounded replacement-image previews.
    pub(super) fn poll_edit_inspections(&mut self) {
        self.flush_edit_image_decode_queues();
        while let Ok(msg) = self.edit_inspect_rx.try_recv() {
            match msg {
                EditInspectMsg::Page {
                    doc_weak,
                    epoch,
                    page,
                    result,
                } => self.install_edit_inspect_page(doc_weak, epoch, page, result),
                EditInspectMsg::ImagePreview {
                    doc_weak,
                    id,
                    fp,
                    preview,
                } => {
                    if let Some(tab) = self
                        .tabs
                        .iter_mut()
                        .find(|t| Weak::ptr_eq(&Arc::downgrade(&t.doc), &doc_weak))
                    {
                        tab.edit_image_decode_pending.remove(&(id, fp));
                        tab.edit_image_previews.put((id, fp), preview);
                    }
                }
            }
        }
    }

    fn install_edit_inspect_page(
        &mut self,
        doc_weak: Weak<PdfDocument>,
        epoch: u64,
        page: PageIndex,
        result: Result<EditInspectPayload, String>,
    ) {
        let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|t| Weak::ptr_eq(&Arc::downgrade(&t.doc), &doc_weak))
        else {
            return;
        };
        if epoch != tab.edit_inspect_gen.load(Ordering::Relaxed) {
            return;
        }
        // Clear in-flight marker on completion so clean pages evicted by the 32-page LRU
        // can be re-inspected seamlessly when revisited later.
        tab.edit_inspect_requested.remove(&page);
        match result {
            Ok(payload) => {
                for (id, rgb) in payload.backdrops {
                    tab.edit_backdrop_cache.put(id, rgb);
                }
                let snapshot = payload.snapshot;
                let mut images = Vec::with_capacity(snapshot.images.len());
                for preview in snapshot.images {
                    if preview.width_px > 0 && preview.height_px > 0 {
                        // Store downscaled CPU preview only; GPU texture uploads lazily
                        // when the image is actually modified/moved so browsing clean
                        // pages never evicts actively edited image VRAM textures.
                        let color_img = Arc::new(ColorImage::from_rgb(
                            [preview.width_px as usize, preview.height_px as usize],
                            &preview.rgb,
                        ));
                        tab.cache_edit_image_preview(preview.image.id, None, Some(color_img));
                    }
                    images.push(preview.image);
                }
                tab.overlay
                    .seed_inspected_page(page, snapshot.text_blocks, images);
            }
            Err(err) => {
                self.notify(format!(
                    "{} P.{}: {err}",
                    self.locale.pick("页面编辑分析失败", "Edit inspect failed"),
                    page.to_number()
                ));
            }
        }
    }

    /// Pick an image file and decode/downscale it asynchronously off the UI thread.
    pub(super) fn insert_edit_image_dialog(&mut self, replace_selected: bool) {
        if !self.interactive || !self.ensure_not_busy() {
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
        let color_img = Arc::new(ColorImage::from_rgba_unmultiplied(
            [payload.preview_w as usize, payload.preview_h as usize],
            &payload.preview_rgba,
        ));
        let raw_bytes = payload.raw_bytes;
        if replace_selected
            && let Some(SelectedEditObject::Image(id)) = tab.selected_edit
            && let Some(mut existing) = tab.overlay.editable_image(id).cloned()
        {
            existing.replacement_bytes = Some(Arc::clone(&raw_bytes));
            tab.cache_edit_image_preview(id, Some(&raw_bytes), Some(Arc::clone(&color_img)));
            let tex = self.ctx.load_texture(
                format!("rpg_edit_img_rep_{}_{}", id.0, raw_bytes.len()),
                (*color_img).clone(),
                TextureOptions::LINEAR,
            );
            tab.cache_edit_image_texture(id, Some(&raw_bytes), tex);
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
        tab.cache_edit_image_preview(id, Some(&raw_bytes), Some(Arc::clone(&color_img)));
        let tex = self.ctx.load_texture(
            format!("rpg_edit_img_new_{}", id.0),
            (*color_img).clone(),
            TextureOptions::LINEAR,
        );
        tab.cache_edit_image_texture(id, Some(&raw_bytes), tex);
        let img = EditableImage {
            id,
            page,
            rect: PageRect::new(x0, y0, x0 + dw, y0 + dh),
            orig_rect: None,
            orig_xobj_name: None,
            replacement_bytes: Some(raw_bytes),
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
                tab.wysiwyg = None;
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
        let sec = tab.doc.security_info();
        if !(sec.can_annotate() && sec.can_modify()) {
            self.notify(self.locale.pick(
                "受保护文档禁止删除表单字段",
                "Deleting form fields is restricted by PDF permissions",
            ));
            return;
        }
        if let Some(key) = tab.selected_form_key.take() {
            tab.form_name_draft = None;
            tab.form_export_draft = None;
            tab.form_opts_draft = None;
            delete_form_widget_atomic(tab, key);
        }
    }
}
