//! Unified atomic save orchestration for [`DocumentOverlay`].
//!
//! Automatically selects the fastest spec-compliant write path:
//! - **O(1) incremental update** for OCR layers, annotations, form fills, form
//!   design (new/moved/deleted fields), and page rotate/crop deltas;
//! - **Single-write composed pipeline** when direct content-stream edits and/or
//!   structural page reorganization (reorder/delete/insert/external pages) are
//!   present, preserving 1-to-1 widget identities across renumbering and stripping
//!   deleted/replaced pre-existing annotations before renumbering.

use crate::error::EditError;
use crate::overlay::{DocumentOverlay, OrigWidgetKey, SaveOutcome, quantize_rect};
use rpg_io::{FileStamp, atomic_write};
use rpg_model::{
    Annotation, AnnotationKind, FormFieldKind, FormWidget, OcrPageResult, PageIndex, PagePlan,
    PagePlanEntry, PageRect, PageTransform, PlanSaveKind, ResourceLimits, Rotation,
};
use rpg_pdf::{
    IncrementalBundle, PdfDocument, RedactionReport, RedactionSpec,
    apply_content_edits_with_skips_bytes, apply_redactions, rewrite_page_plan_bytes,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

impl DocumentOverlay {
    /// Backward-compatible M1 helper committing pending edits via [`Self::commit_save`].
    pub fn commit_incremental(
        &mut self,
        doc: &PdfDocument,
        destination: &Path,
        expected_stamp: Option<FileStamp>,
    ) -> Result<FileStamp, EditError> {
        Ok(self.commit_save(doc, destination, expected_stamp)?.stamp())
    }

    /// Persist all pending edits atomically using the fastest spec-compliant write path.
    pub fn commit_save(
        &mut self,
        doc: &PdfDocument,
        destination: &Path,
        expected_stamp: Option<FileStamp>,
    ) -> Result<SaveOutcome, EditError> {
        let plan_kind = self
            .page_plan
            .as_ref()
            .map_or(PlanSaveKind::Unchanged, PagePlan::save_kind);
        let content_edits = self.pending_content_edits();
        let has_overlay_edits = !self.ocr_pages.is_empty()
            || !self.modified_annot_ids.is_empty()
            || !self.deleted_pdf_annots.is_empty()
            || !self.dirty_form_widgets.is_empty()
            || !self.deleted_form_widgets.is_empty();

        if content_edits.is_empty() && !has_overlay_edits && plan_kind == PlanSaveKind::Unchanged {
            return Err(EditError::NothingToSave);
        }

        if !content_edits.is_empty() || plan_kind == PlanSaveKind::StructuralRewrite {
            let stamp = self.commit_composed_rewrite(
                doc,
                &content_edits,
                plan_kind,
                destination,
                expected_stamp,
            )?;
            self.dirty = false;
            return Ok(SaveOutcome::StructuralRewrite(stamp));
        }

        let ocr_list: Vec<OcrPageResult> = self.ocr_pages.values().cloned().collect();
        let annot_list: Vec<Annotation> = self
            .modified_annot_ids
            .iter()
            .filter_map(|id| self.annotations.get(id).cloned())
            .collect();
        let (existing_forms, new_forms) = self.partition_dirty_forms();

        let bundle = IncrementalBundle {
            ocr_pages: &ocr_list,
            annotations: &annot_list,
            deleted_pdf_annots: Some(&self.deleted_pdf_annots),
            form_updates: &existing_forms,
            new_form_widgets: &new_forms,
            deleted_form_widgets: Some(&self.deleted_form_widgets),
            page_plan: (plan_kind == PlanSaveKind::IncrementalOnly)
                .then_some(self.page_plan.as_ref())
                .flatten(),
        };
        let stamp = bundle.save_to(doc, destination, expected_stamp)?;
        self.dirty = false;
        Ok(SaveOutcome::Incremental(stamp))
    }

    /// Permanently apply all pending redaction markers in this overlay.
    pub fn commit_redactions(
        &mut self,
        doc: &PdfDocument,
        destination: &Path,
        expected_stamp: Option<FileStamp>,
    ) -> Result<(RedactionReport, FileStamp), EditError> {
        self.ensure_all_page_annotations(doc);
        let specs: Vec<RedactionSpec> = self
            .annotations
            .values()
            .filter_map(|a| {
                let AnnotationKind::Redaction {
                    overlay_text,
                    fill_color,
                } = &a.kind
                else {
                    return None;
                };
                Some(RedactionSpec {
                    page: a.page,
                    rect: a.rect,
                    overlay_text: overlay_text.clone(),
                    fill_color: *fill_color,
                })
            })
            .collect();
        if specs.is_empty() {
            return Err(EditError::NothingToSave);
        }
        let (report, stamp) = apply_redactions(doc, &specs, destination, expected_stamp)?;
        self.annotations.retain(|_, a| !a.is_redaction());
        self.modified_annot_ids
            .retain(|id| self.annotations.contains_key(id));
        self.recompute_dirty();
        Ok((report, stamp))
    }

    fn partition_dirty_forms(&self) -> (Vec<FormWidget>, Vec<FormWidget>) {
        let mut existing = Vec::new();
        let mut created = Vec::new();
        for key in &self.dirty_form_widgets {
            if let Some(w) = self.form_widgets.get(key) {
                if w.is_new() {
                    created.push(w.clone());
                } else {
                    existing.push(w.clone());
                }
            }
        }
        (existing, created)
    }

    /// Collect pre-existing annotation object numbers (deleted + replaced) to strip
    /// BEFORE any `lopdf` object renumbering occurs.
    fn collect_orig_skip_annots(&self, include_deleted_forms: bool) -> BTreeSet<(PageIndex, u32)> {
        let mut skip = self.deleted_pdf_annots.clone();
        if include_deleted_forms {
            for &(p, obj) in &self.deleted_form_widgets {
                skip.insert((p, obj));
            }
        }
        for id in &self.modified_annot_ids {
            if let Some(a) = self.annotations.get(id)
                && let Some(obj_num) = a.pdf_obj_num
            {
                skip.insert((a.page, obj_num));
            }
        }
        skip
    }

    /// Compose direct content edits, optional structural page-plan rewrite, and any
    /// remaining OCR/annotation/form overlays into one atomic output write.
    fn commit_composed_rewrite(
        &self,
        doc: &PdfDocument,
        content_edits: &rpg_model::PageContentEdits,
        plan_kind: PlanSaveKind,
        destination: &Path,
        expected_stamp: Option<FileStamp>,
    ) -> Result<FileStamp, EditError> {
        let mut limits = ResourceLimits::default();
        let target_pages = self
            .page_plan
            .as_ref()
            .map_or(doc.page_count(), PagePlan::len);
        limits.max_pages = limits.max_pages.max(target_pages.saturating_add(16));

        // Step 1: Apply direct text/image content-stream edits on original source pages first,
        // stripping deleted/modified pre-existing annotations BEFORE object renumbering.
        let mut intermediate_doc: Option<PdfDocument> = None;
        let mut stripped_annots_in_step1 = false;
        if !content_edits.is_empty() {
            let skip_annots = self.collect_orig_skip_annots(false);
            let (edited_bytes, _) =
                apply_content_edits_with_skips_bytes(doc, content_edits, &skip_annots)?;
            intermediate_doc = Some(PdfDocument::from_bytes(edited_bytes, "", &limits)?);
            stripped_annots_in_step1 = true;
        }

        // Step 2: Apply structural PagePlan rewrite if pages were reordered/deleted/inserted.
        let mut page_map: BTreeMap<PageIndex, (PageIndex, bool)> = BTreeMap::new();
        if plan_kind == PlanSaveKind::StructuralRewrite
            && let Some(plan) = &self.page_plan
        {
            let active = intermediate_doc.as_ref().unwrap_or(doc);
            let skip_annots = if stripped_annots_in_step1 {
                // Annotations were already stripped in Step 1; match deleted form widgets by OrigWidgetKey.
                self.match_deleted_form_objs(doc, active)
            } else {
                self.collect_orig_skip_annots(true)
            };
            let rewritten_bytes = rewrite_page_plan_bytes(active, plan, &skip_annots)?;
            intermediate_doc = Some(PdfDocument::from_bytes(rewritten_bytes, "", &limits)?);

            for (new_idx, entry) in plan.entries().iter().enumerate() {
                if let PagePlanEntry::Source {
                    source_page,
                    extra_rotation,
                    crop_override,
                } = entry
                {
                    let tf_changed = *extra_rotation != Rotation::Deg0 || crop_override.is_some();
                    page_map
                        .entry(*source_page)
                        .or_insert((PageIndex(new_idx as u32), tf_changed));
                }
            }
        } else {
            for i in 0..doc.page_count() {
                let p = PageIndex(i as u32);
                page_map.insert(p, (p, false));
            }
        }

        let Some(working_doc) = intermediate_doc else {
            return Err(EditError::NothingToSave);
        };

        // Step 3: Remap pending OCR, annotations, form fills/designs, and deletions 1-to-1.
        let remapped_ocr = self.remap_ocr_pages(doc, &working_doc, &page_map);
        let remapped_annots = self.remap_annotations(doc, &working_doc, &page_map);
        let (remapped_existing_forms, remapped_new_forms, remapped_deleted_forms) =
            self.remap_forms(doc, &working_doc, &page_map);
        let inc_plan = (plan_kind == PlanSaveKind::IncrementalOnly)
            .then_some(self.page_plan.as_ref())
            .flatten();

        let has_tail = !remapped_ocr.is_empty()
            || !remapped_annots.is_empty()
            || !remapped_existing_forms.is_empty()
            || !remapped_new_forms.is_empty()
            || !remapped_deleted_forms.is_empty()
            || inc_plan.is_some();

        if !has_tail {
            let raw = working_doc.backing().to_shared_bytes()?;
            return Ok(atomic_write(destination, expected_stamp, |w| {
                w.write_all(raw.as_bytes())?;
                Ok(())
            })?);
        }

        let bundle = IncrementalBundle {
            ocr_pages: &remapped_ocr,
            annotations: &remapped_annots,
            deleted_pdf_annots: None,
            form_updates: &remapped_existing_forms,
            new_form_widgets: &remapped_new_forms,
            deleted_form_widgets: Some(&remapped_deleted_forms),
            page_plan: inc_plan,
        };
        Ok(bundle.save_to(&working_doc, destination, expected_stamp)?)
    }

    fn match_deleted_form_objs(
        &self,
        _old_doc: &PdfDocument,
        active_doc: &PdfDocument,
    ) -> BTreeSet<(PageIndex, u32)> {
        let mut skip = BTreeSet::new();
        if self.deleted_orig_widgets.is_empty() {
            return skip;
        }
        for fresh in active_doc.form_widgets() {
            let fkey = OrigWidgetKey::from_widget(&fresh);
            if self.deleted_orig_widgets.contains(&fkey) {
                skip.insert((fresh.page, fresh.widget_obj_num));
            }
        }
        skip
    }

    fn remap_ocr_pages(
        &self,
        old_doc: &PdfDocument,
        new_doc: &PdfDocument,
        page_map: &BTreeMap<PageIndex, (PageIndex, bool)>,
    ) -> Vec<OcrPageResult> {
        self.ocr_pages
            .values()
            .filter_map(|res| {
                let &(new_page, tf_changed) = page_map.get(&res.page)?;
                let mut cloned = res.clone();
                if tf_changed
                    && let (Ok(om), Ok(nm)) = (
                        old_doc.page_metrics(res.page),
                        new_doc.page_metrics(new_page),
                    )
                {
                    let (otf, ntf) = (om.transform(), nm.transform());
                    for line in &mut cloned.layer.lines {
                        line.rect = remap_rect(line.rect, &otf, &ntf);
                        for ch in &mut line.chars {
                            ch.rect = remap_rect(ch.rect, &otf, &ntf);
                        }
                    }
                }
                cloned.page = new_page;
                cloned.layer.page = new_page;
                Some(cloned)
            })
            .collect()
    }

    fn remap_annotations(
        &self,
        old_doc: &PdfDocument,
        new_doc: &PdfDocument,
        page_map: &BTreeMap<PageIndex, (PageIndex, bool)>,
    ) -> Vec<Annotation> {
        self.modified_annot_ids
            .iter()
            .filter_map(|id| self.annotations.get(id))
            .filter_map(|a| {
                let &(new_page, tf_changed) = page_map.get(&a.page)?;
                let mut cloned = a.clone();
                if tf_changed
                    && let (Ok(om), Ok(nm)) =
                        (old_doc.page_metrics(a.page), new_doc.page_metrics(new_page))
                {
                    reproject_annotation(&mut cloned, &om.transform(), &nm.transform());
                }
                cloned.page = new_page;
                cloned.pdf_obj_num = None;
                Some(cloned)
            })
            .collect()
    }

    fn remap_forms(
        &self,
        old_doc: &PdfDocument,
        new_doc: &PdfDocument,
        page_map: &BTreeMap<PageIndex, (PageIndex, bool)>,
    ) -> (Vec<FormWidget>, Vec<FormWidget>, BTreeSet<(PageIndex, u32)>) {
        let mut dirty_existing: Vec<(&OrigWidgetKey, &FormWidget, PageIndex, bool)> = Vec::new();
        let mut remapped_new = Vec::new();

        for key in &self.dirty_form_widgets {
            let Some(w) = self.form_widgets.get(key) else {
                continue;
            };
            let Some(&(new_page, tf_changed)) = page_map.get(&w.page) else {
                continue;
            };
            if w.is_new() {
                let mut cloned = w.clone();
                if tf_changed
                    && let (Ok(om), Ok(nm)) =
                        (old_doc.page_metrics(w.page), new_doc.page_metrics(new_page))
                {
                    cloned.rect = remap_rect(cloned.rect, &om.transform(), &nm.transform());
                }
                cloned.page = new_page;
                remapped_new.push(cloned);
            } else if let Some(orig_key) = self.orig_widget_keys.get(key) {
                dirty_existing.push((orig_key, w, new_page, tf_changed));
            }
        }

        let remapped_deleted_keys: Vec<(&OrigWidgetKey, PageIndex, bool)> = self
            .deleted_orig_widgets
            .iter()
            .filter_map(|ok| {
                let &(new_page, tf_changed) = page_map.get(&ok.orig_page)?;
                Some((ok, new_page, tf_changed))
            })
            .collect();

        let mut remapped_existing = Vec::new();
        let mut remapped_deleted = BTreeSet::new();
        if !dirty_existing.is_empty() || !remapped_deleted_keys.is_empty() {
            for mut fresh in new_doc.form_widgets() {
                let fresh_opt = match &fresh.kind {
                    FormFieldKind::Radio { option_value, .. } => Some(option_value.as_str()),
                    _ => None,
                };
                let matches_orig =
                    |ok: &OrigWidgetKey, new_page: PageIndex, tf_changed: bool| -> bool {
                        if fresh.page != new_page
                            || fresh.field_id.0 != ok.orig_field_id
                            || fresh_opt != ok.orig_option_value.as_deref()
                        {
                            return false;
                        }
                        let expected_rect = if tf_changed
                            && let (Ok(om), Ok(nm)) = (
                                old_doc.page_metrics(ok.orig_page),
                                new_doc.page_metrics(new_page),
                            ) {
                            let r = PageRect::new(
                                ok.orig_rect_tenths[0] as f32 / 10.0,
                                ok.orig_rect_tenths[1] as f32 / 10.0,
                                ok.orig_rect_tenths[2] as f32 / 10.0,
                                ok.orig_rect_tenths[3] as f32 / 10.0,
                            );
                            quantize_rect(remap_rect(r, &om.transform(), &nm.transform()))
                        } else {
                            ok.orig_rect_tenths
                        };
                        let fq = quantize_rect(fresh.rect);
                        (0..4).all(|k| (fq[k] - expected_rect[k]).abs() <= 15)
                    };

                if remapped_deleted_keys
                    .iter()
                    .any(|&(ok, np, tfc)| matches_orig(ok, np, tfc))
                {
                    remapped_deleted.insert((fresh.page, fresh.widget_obj_num));
                    continue;
                }
                if let Some(&(_, edited, _, tf_changed)) = dirty_existing
                    .iter()
                    .find(|&&(ok, _, np, tfc)| matches_orig(ok, np, tfc))
                {
                    fresh.field_id = edited.field_id.clone();
                    fresh.label = edited.label.clone();
                    fresh.read_only = edited.read_only;
                    fresh.required = edited.required;
                    match (&mut fresh.kind, &edited.kind) {
                        (
                            FormFieldKind::Radio { selected: dst, .. },
                            FormFieldKind::Radio { selected: src, .. },
                        ) => *dst = src.clone(),
                        _ => fresh.kind = edited.kind.clone(),
                    }
                    if tf_changed
                        && let (Ok(om), Ok(nm)) = (
                            old_doc.page_metrics(edited.page),
                            new_doc.page_metrics(fresh.page),
                        )
                    {
                        fresh.rect = remap_rect(edited.rect, &om.transform(), &nm.transform());
                    } else {
                        fresh.rect = edited.rect;
                    }
                    remapped_existing.push(fresh);
                }
            }
        }

        (remapped_existing, remapped_new, remapped_deleted)
    }
}

fn remap_rect(r: PageRect, old_tf: &PageTransform, new_tf: &PageTransform) -> PageRect {
    new_tf.pdf_rect_to_page(old_tf.page_rect_to_pdf(r))
}

fn reproject_annotation(a: &mut Annotation, old_tf: &PageTransform, new_tf: &PageTransform) {
    a.rect = remap_rect(a.rect, old_tf, new_tf);
    match &mut a.kind {
        AnnotationKind::Highlight { quads }
        | AnnotationKind::Underline { quads }
        | AnnotationKind::StrikeOut { quads } => {
            for q in quads {
                *q = remap_rect(*q, old_tf, new_tf);
            }
        }
        AnnotationKind::Ink { strokes, .. } => {
            for stroke in strokes {
                for pt in stroke {
                    *pt = new_tf.pdf_to_page(old_tf.page_to_pdf(*pt));
                }
            }
        }
        AnnotationKind::Arrow { start, end, .. } => {
            *start = new_tf.pdf_to_page(old_tf.page_to_pdf(*start));
            *end = new_tf.pdf_to_page(old_tf.page_to_pdf(*end));
        }
        _ => {}
    }
}
