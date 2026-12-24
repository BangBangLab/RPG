//! Unified O(1) incremental update bundler combining OCR layers, annotations,
//! AcroForm updates, and page rotation/crop deltas into a single PDF revision.

use crate::annot_write::emit_annotations_incremental;
use crate::ap_font::ApFontSet;
use crate::document::PdfDocument;
use crate::error::PdfError;
use crate::form_design::emit_form_design_incremental;
use crate::form_design_catalog::clear_need_appearances_if_all_have_ap;
use crate::forms::emit_form_updates_incremental;
use crate::incremental::{IncrementalWriter, PdfObj};
use crate::ocr_layer::emit_ocr_layers_into;
use crate::organize::apply_rotation_crop_incremental;
use rpg_io::{FileStamp, atomic_append_copy};
use rpg_model::{Annotation, FormWidget, OcrPageResult, PageIndex, PagePlan, PlanSaveKind};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Batched non-structural edits committed in one O(1) incremental PDF revision.
#[derive(Debug, Default)]
pub struct IncrementalBundle<'a> {
    /// OCR invisible `3 Tr` text layers to attach.
    pub ocr_pages: &'a [OcrPageResult],
    /// Added or updated annotations (with auto-generated `/AP /N` appearance streams).
    pub annotations: &'a [Annotation],
    /// Existing PDF annotation object numbers deleted by the user.
    pub deleted_pdf_annots: Option<&'a BTreeSet<(PageIndex, u32)>>,
    /// Updated pre-existing AcroForm widgets (`/V`, `/AS`, `/Rect`, `/AP /N`).
    pub form_updates: &'a [FormWidget],
    /// Newly designed AcroForm widgets created in the Form Designer.
    pub new_form_widgets: &'a [FormWidget],
    /// Existing AcroForm widget object numbers deleted in the Form Designer.
    pub deleted_form_widgets: Option<&'a BTreeSet<(PageIndex, u32)>>,
    /// Optional page plan carrying incremental rotation/crop deltas only.
    pub page_plan: Option<&'a PagePlan>,
}

impl IncrementalBundle<'_> {
    fn check_permissions(
        &self,
        doc: &PdfDocument,
        deleted: &BTreeSet<(PageIndex, u32)>,
        deleted_forms: &BTreeSet<(PageIndex, u32)>,
    ) -> Result<(), PdfError> {
        let sec = doc.security_info();
        if !self.ocr_pages.is_empty() && !sec.can_modify() {
            return Err(PdfError::Unsupported(
                "document permissions disallow embedding OCR text layers".into(),
            ));
        }
        if (!self.annotations.is_empty() || !deleted.is_empty()) && !sec.can_annotate() {
            return Err(PdfError::Unsupported(
                "document permissions disallow creating, modifying, or deleting annotations".into(),
            ));
        }
        if (!self.new_form_widgets.is_empty() || !deleted_forms.is_empty())
            && !(sec.can_annotate() && sec.can_modify())
        {
            return Err(PdfError::Unsupported(
                "document permissions disallow creating or deleting form fields".into(),
            ));
        }
        if !self.form_updates.is_empty() && !sec.can_fill_forms() {
            return Err(PdfError::Unsupported(
                "document permissions disallow filling or updating form fields".into(),
            ));
        }
        if self
            .page_plan
            .as_ref()
            .is_some_and(|p| p.save_kind() != PlanSaveKind::Unchanged)
            && !sec.can_assemble()
        {
            return Err(PdfError::Unsupported(
                "document permissions disallow page rotation or cropping".into(),
            ));
        }
        Ok(())
    }

    /// Serialize the combined incremental tail bytes ready to append to `doc`.
    pub fn build_tail(&self, doc: &PdfDocument) -> Result<Vec<u8>, PdfError> {
        let empty_del = BTreeSet::new();
        let deleted = self.deleted_pdf_annots.unwrap_or(&empty_del);
        let deleted_forms = self.deleted_form_widgets.unwrap_or(&empty_del);
        self.check_permissions(doc, deleted, deleted_forms)?;

        let mut writer = IncrementalWriter::for_document(doc)?;
        let mut page_patches: BTreeMap<PageIndex, Vec<(Vec<u8>, PdfObj)>> = BTreeMap::new();
        let mut parent_patches: BTreeMap<u32, Vec<(Vec<u8>, PdfObj)>> = BTreeMap::new();

        if !self.ocr_pages.is_empty() {
            emit_ocr_layers_into(doc, &mut writer, self.ocr_pages, &mut page_patches)?;
        }

        let ap_fonts = ApFontSet::build_for_bundle(
            &mut writer,
            self.annotations,
            self.form_updates,
            self.new_form_widgets,
            !deleted_forms.is_empty(),
        );

        if !self.annotations.is_empty() || !deleted.is_empty() {
            emit_annotations_incremental(
                doc,
                &mut writer,
                self.annotations,
                deleted,
                &ap_fonts,
                &mut page_patches,
            )?;
        }
        if !self.form_updates.is_empty() {
            emit_form_updates_incremental(
                doc,
                &mut writer,
                self.form_updates,
                &ap_fonts,
                &mut parent_patches,
            )?;
        }
        let updated_ap_objs: BTreeSet<u32> = self
            .form_updates
            .iter()
            .filter(|w| {
                !w.is_new()
                    && !matches!(
                        w.kind,
                        rpg_model::FormFieldKind::SignaturePlaceholder { signed: true }
                    )
            })
            .map(|w| w.widget_obj_num)
            .collect();
        if !self.new_form_widgets.is_empty() || !deleted_forms.is_empty() {
            emit_form_design_incremental(
                doc,
                &mut writer,
                self.new_form_widgets,
                deleted_forms,
                &updated_ap_objs,
                &ap_fonts,
                &mut page_patches,
                &mut parent_patches,
            )?;
        } else if !self.form_updates.is_empty() {
            clear_need_appearances_if_all_have_ap(doc, &mut writer, &updated_ap_objs);
        }
        for (parent_num, entries) in parent_patches {
            writer.update_object(parent_num, 0, PdfObj::Dict(entries));
        }
        if let Some(plan) = self.page_plan {
            apply_rotation_crop_incremental(doc, plan, &mut page_patches)?;
        }

        for (page, entries) in page_patches {
            let Some(raw_page) = doc.syntax().pages().get(page.as_usize()) else {
                continue;
            };
            let Some(page_obj_id) = raw_page.raw().obj_id() else {
                return Err(PdfError::Invalid(format!(
                    "page {} dictionary is not an indirect object",
                    page.to_number()
                )));
            };
            writer.update_object(
                page_obj_id.obj_number,
                page_obj_id.gen_number as u16,
                PdfObj::Dict(entries),
            );
        }

        writer.finish_tail()
    }

    /// Atomically persist all edits in this bundle via O(1) streaming copy + incremental append.
    pub fn save_to(
        &self,
        doc: &PdfDocument,
        destination: &Path,
        expected_stamp: Option<FileStamp>,
    ) -> Result<FileStamp, PdfError> {
        let tail = self.build_tail(doc)?;
        let stamp = atomic_append_copy(doc.backing(), destination, expected_stamp, &tail)?;
        Ok(stamp)
    }
}

/// Build the incremental PDF tail injecting invisible `3 Tr` text layers for `pages`.
pub fn build_ocr_incremental_tail(
    doc: &PdfDocument,
    pages: &[OcrPageResult],
) -> Result<Vec<u8>, PdfError> {
    if pages.is_empty() {
        return Ok(Vec::new());
    }
    IncrementalBundle {
        ocr_pages: pages,
        ..Default::default()
    }
    .build_tail(doc)
}

/// Atomically save a new searchable PDF containing the base PDF plus incremental OCR text layers.
pub fn bake_ocr_layers(
    doc: &PdfDocument,
    pages: &[OcrPageResult],
    destination: &Path,
    expected_stamp: Option<FileStamp>,
) -> Result<FileStamp, PdfError> {
    let tail = build_ocr_incremental_tail(doc, pages)?;
    let stamp = atomic_append_copy(doc.backing(), destination, expected_stamp, &tail)?;
    Ok(stamp)
}
