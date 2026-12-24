//! Page organizer engine: O(1) incremental rotation/crop plus structural page
//! reorder, delete, blank/image/external-PDF insertion, and range split with
//! AcroForm/annotation cleanup and orphaned object GC.

use crate::document::PdfDocument;
use crate::error::PdfError;
use crate::incremental::{PdfObj, clone_hayro_dict_entries};
use crate::pdf_import::{
    ImportedPdfPages, InheritedPageAttrs, add_image_page, import_external_pdf_into,
    materialize_page_attrs, reconcile_acroform_after_rewrite, strip_skipped_annots,
};
use crate::pdf_util::{find_inherited_lopdf, load_lopdf_guarded, pdf_rect_obj, set_dict_key};
use lopdf::{Document as LopdfDoc, Object, ObjectId, Stream, dictionary};
use rpg_io::{FileStamp, atomic_write};
use rpg_model::{PageIndex, PagePlan, PagePlanEntry, PageRangeSpec, Rotation};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Apply rotation and CropBox deltas inside `page_patches` for an O(1) incremental save.
pub(crate) fn apply_rotation_crop_incremental(
    doc: &PdfDocument,
    plan: &PagePlan,
    page_patches: &mut BTreeMap<PageIndex, Vec<(Vec<u8>, PdfObj)>>,
) -> Result<(), PdfError> {
    for entry in plan.entries() {
        let PagePlanEntry::Source {
            source_page,
            extra_rotation,
            crop_override,
        } = entry
        else {
            continue;
        };
        if *extra_rotation == Rotation::Deg0 && crop_override.is_none() {
            continue;
        }
        let metrics = doc.page_metrics(*source_page)?;
        let Some(raw_page) = doc.syntax().pages().get(source_page.as_usize()) else {
            return Err(PdfError::PageOutOfRange {
                page: *source_page,
                total: doc.page_count(),
            });
        };
        let entries = page_patches
            .entry(*source_page)
            .or_insert_with(|| clone_hayro_dict_entries(raw_page.raw()));

        if *extra_rotation != Rotation::Deg0 {
            let total_rot = (i32::from(metrics.rotation.degrees())
                + i32::from(extra_rotation.degrees()))
            .rem_euclid(360);
            set_dict_key(entries, b"Rotate", PdfObj::Int(i64::from(total_rot)));
        }
        if let Some(crop) = crop_override {
            set_dict_key(entries, b"CropBox", pdf_rect_obj(*crop));
        }
    }
    Ok(())
}

/// Produce an in-memory structurally rewritten PDF applying `plan`, preserving inherited
/// page attributes, stripping skipped annotations, cleaning orphaned `/AcroForm` fields
/// from deleted pages, and running full object GC & renumbering.
pub fn rewrite_page_plan_bytes(
    doc: &PdfDocument,
    plan: &PagePlan,
    skip_annot_obj_nums: &BTreeSet<(PageIndex, u32)>,
) -> Result<Vec<u8>, PdfError> {
    if plan.is_empty() {
        return Err(PdfError::Invalid(
            "cannot write a PDF with zero remaining pages".into(),
        ));
    }
    if doc.is_encrypted() {
        return Err(PdfError::Unsupported(
            "structural page reorganization is not yet supported on encrypted PDFs".into(),
        ));
    }
    if !doc.security_info().can_assemble() {
        return Err(PdfError::Unsupported(
            "document permissions disallow structural page reorganization".into(),
        ));
    }
    let shared = doc.backing().to_shared_bytes()?;
    let mut ldoc = load_lopdf_guarded(shared.as_bytes(), "structural page rewrite")?;

    let orig_pages = ldoc.get_pages();
    let pages_root_id = ldoc
        .catalog()
        .and_then(|c| c.get(b"Pages"))
        .and_then(Object::as_reference)
        .map_err(|e| PdfError::Invalid(format!("missing /Pages root: {e}")))?;

    // Snapshot pristine page dicts and inherited attrs BEFORE any in-place mutations
    // so duplicating a page never inherits mutations or double-rotates.
    let mut inherited: BTreeMap<ObjectId, InheritedPageAttrs> = BTreeMap::new();
    let mut pristine_pages: BTreeMap<ObjectId, Object> = BTreeMap::new();
    for &pid in orig_pages.values() {
        if let Ok(obj) = ldoc.get_object(pid) {
            pristine_pages.insert(pid, obj.clone());
        }
        inherited.insert(
            pid,
            (
                find_inherited_lopdf(&ldoc, pid, b"MediaBox"),
                find_inherited_lopdf(&ldoc, pid, b"CropBox"),
                find_inherited_lopdf(&ldoc, pid, b"Resources"),
                find_inherited_lopdf(&ldoc, pid, b"Rotate"),
            ),
        );
    }

    let mut new_kids: Vec<Object> = Vec::with_capacity(plan.len());
    let mut kept_page_ids: BTreeSet<ObjectId> = BTreeSet::new();
    let next_ext_id = ldoc.max_id.saturating_add(1).max(3);
    let mut rewrite = RewriteCtx {
        doc,
        ldoc: &mut ldoc,
        orig_pages: &orig_pages,
        inherited: &inherited,
        pristine_pages: &mut pristine_pages,
        skip_annot_obj_nums,
        pages_root_id,
        used_source_ids: BTreeMap::new(),
        imported_externals: BTreeMap::new(),
        next_ext_id,
    };

    for entry in plan.entries() {
        let page_id = rewrite.materialize_entry(entry)?;
        kept_page_ids.insert(page_id);
        new_kids.push(Object::Reference(page_id));
    }

    let count = new_kids.len() as i64;
    if let Ok(pages_dict) = ldoc.get_dictionary_mut(pages_root_id) {
        pages_dict.set("Kids", Object::Array(new_kids));
        pages_dict.set("Count", Object::Integer(count));
    }

    // Reconcile Catalog `/AcroForm /Fields` & `/Kids` against surviving pages so deleted
    // pages & skipped form widgets cannot leak past `prune_objects()` or leave dangling refs.
    reconcile_acroform_after_rewrite(&mut ldoc, &kept_page_ids);

    let _ = ldoc.prune_objects();
    ldoc.renumber_objects();

    let mut out_bytes = Vec::new();
    ldoc.save_to(&mut out_bytes)
        .map_err(|e| PdfError::Invalid(format!("failed to serialize organized PDF: {e}")))?;
    Ok(out_bytes)
}

/// Apply a structural [`PagePlan`] via full rewrite + object GC, saved atomically to `dst`.
pub fn apply_page_plan_rewrite(
    doc: &PdfDocument,
    plan: &PagePlan,
    dst: &Path,
    expected_stamp: Option<FileStamp>,
) -> Result<FileStamp, PdfError> {
    let out_bytes = rewrite_page_plan_bytes(doc, plan, &BTreeSet::new())?;
    let stamp = atomic_write(dst, expected_stamp, |w| {
        w.write_all(&out_bytes)?;
        Ok(())
    })?;
    Ok(stamp)
}

struct RewriteCtx<'a> {
    doc: &'a PdfDocument,
    ldoc: &'a mut LopdfDoc,
    orig_pages: &'a BTreeMap<u32, ObjectId>,
    inherited: &'a BTreeMap<ObjectId, InheritedPageAttrs>,
    pristine_pages: &'a mut BTreeMap<ObjectId, Object>,
    skip_annot_obj_nums: &'a BTreeSet<(PageIndex, u32)>,
    pages_root_id: ObjectId,
    used_source_ids: BTreeMap<ObjectId, usize>,
    imported_externals: BTreeMap<PathBuf, ImportedPdfPages>,
    next_ext_id: u32,
}

impl RewriteCtx<'_> {
    fn materialize_entry(&mut self, entry: &PagePlanEntry) -> Result<ObjectId, PdfError> {
        match entry {
            PagePlanEntry::Source {
                source_page,
                extra_rotation,
                crop_override,
            } => self.materialize_source_page(*source_page, *extra_rotation, *crop_override),
            PagePlanEntry::Blank {
                width_pt,
                height_pt,
            } => {
                let content_id = self
                    .ldoc
                    .add_object(Stream::new(dictionary! {}, Vec::new()));
                Ok(self.ldoc.add_object(dictionary! {
                    "Type" => "Page",
                    "Parent" => self.pages_root_id,
                    "MediaBox" => vec![
                        Object::Real(0.0),
                        Object::Real(0.0),
                        Object::Real(*width_pt),
                        Object::Real(*height_pt),
                    ],
                    "Resources" => dictionary! {},
                    "Contents" => content_id,
                }))
            }
            PagePlanEntry::InsertedImage {
                width_pt,
                height_pt,
                image_bytes,
            } => add_image_page(
                self.ldoc,
                self.pages_root_id,
                *width_pt,
                *height_pt,
                image_bytes,
            ),
            PagePlanEntry::ExternalPdfPage {
                source_path,
                source_page,
                extra_rotation,
                crop_override,
                ..
            } => self.materialize_external_page(
                source_path,
                *source_page,
                *extra_rotation,
                *crop_override,
            ),
        }
    }

    fn alloc_page_copy(&mut self, orig_id: ObjectId) -> Result<(ObjectId, bool), PdfError> {
        let count = self.used_source_ids.entry(orig_id).or_insert(0);
        let is_dup = *count > 0;
        let page_id = if !is_dup {
            orig_id
        } else {
            let pristine = self
                .pristine_pages
                .get(&orig_id)
                .cloned()
                .ok_or_else(|| PdfError::Invalid("missing pristine page snapshot".into()))?;
            self.ldoc.add_object(pristine)
        };
        *count += 1;
        Ok((page_id, is_dup))
    }

    fn materialize_source_page(
        &mut self,
        source_page: PageIndex,
        extra_rotation: Rotation,
        crop_override: Option<rpg_model::PdfRect>,
    ) -> Result<ObjectId, PdfError> {
        let page_num = source_page.to_number().get();
        let Some(&orig_id) = self.orig_pages.get(&page_num) else {
            return Err(PdfError::PageOutOfRange {
                page: source_page,
                total: self.orig_pages.len(),
            });
        };
        let (page_id, is_dup) = self.alloc_page_copy(orig_id)?;
        if is_dup {
            clone_page_annots_for_duplicate(self.ldoc, page_id);
        }
        if self
            .skip_annot_obj_nums
            .iter()
            .any(|&(p, _)| p == source_page)
        {
            strip_skipped_annots(self.ldoc, page_id, source_page, self.skip_annot_obj_nums);
        }

        let metrics = self.doc.page_metrics(source_page)?;
        materialize_page_attrs(
            self.ldoc,
            page_id,
            self.pages_root_id,
            self.inherited.get(&orig_id),
        );
        if let Ok(dict) = self.ldoc.get_dictionary_mut(page_id) {
            if !dict.has(b"MediaBox") {
                dict.set(
                    "MediaBox",
                    vec![
                        Object::Real(metrics.media_box.x0),
                        Object::Real(metrics.media_box.y0),
                        Object::Real(metrics.media_box.x1),
                        Object::Real(metrics.media_box.y1),
                    ],
                );
            }
            if extra_rotation != Rotation::Deg0 {
                let rot = (i32::from(metrics.rotation.degrees())
                    + i32::from(extra_rotation.degrees()))
                .rem_euclid(360);
                dict.set("Rotate", Object::Integer(i64::from(rot)));
            }
            if let Some(crop) = crop_override {
                dict.set(
                    "CropBox",
                    vec![
                        Object::Real(crop.x0),
                        Object::Real(crop.y0),
                        Object::Real(crop.x1),
                        Object::Real(crop.y1),
                    ],
                );
            }
        }
        Ok(page_id)
    }

    fn materialize_external_page(
        &mut self,
        source_path: &Path,
        source_page: PageIndex,
        extra_rotation: Rotation,
        crop_override: Option<rpg_model::PdfRect>,
    ) -> Result<ObjectId, PdfError> {
        if !self.imported_externals.contains_key(source_path) {
            let imported = import_external_pdf_into(self.ldoc, source_path, &mut self.next_ext_id)?;
            for &pid in imported.pages.values() {
                if let Ok(obj) = self.ldoc.get_object(pid) {
                    self.pristine_pages.insert(pid, obj.clone());
                }
            }
            self.imported_externals
                .insert(source_path.to_path_buf(), imported);
        }
        let imported = self
            .imported_externals
            .get(source_path)
            .ok_or_else(|| PdfError::Invalid("external PDF import cache miss".into()))?;
        let page_num = source_page.to_number().get();
        let Some(&orig_id) = imported.pages.get(&page_num) else {
            return Err(PdfError::PageOutOfRange {
                page: source_page,
                total: imported.pages.len(),
            });
        };
        let attrs = imported.inherited.get(&orig_id).cloned();
        let (page_id, is_dup) = self.alloc_page_copy(orig_id)?;
        if is_dup {
            clone_page_annots_for_duplicate(self.ldoc, page_id);
        }

        materialize_page_attrs(self.ldoc, page_id, self.pages_root_id, attrs.as_ref());

        let base_rot = self
            .ldoc
            .get_dictionary(page_id)
            .ok()
            .and_then(|d| d.get(b"Rotate").ok())
            .and_then(|r| self.ldoc.dereference(r).ok().map(|(_, o)| o))
            .and_then(|o| o.as_i64().ok())
            .unwrap_or(0) as i32;

        if let Ok(dict) = self.ldoc.get_dictionary_mut(page_id) {
            if extra_rotation != Rotation::Deg0 {
                let rot = (base_rot + i32::from(extra_rotation.degrees())).rem_euclid(360);
                dict.set("Rotate", Object::Integer(i64::from(rot)));
            }
            if let Some(crop) = crop_override {
                dict.set(
                    "CropBox",
                    vec![
                        Object::Real(crop.x0),
                        Object::Real(crop.y0),
                        Object::Real(crop.x1),
                        Object::Real(crop.y1),
                    ],
                );
            }
        }
        Ok(page_id)
    }
}

fn clone_page_annots_for_duplicate(ldoc: &mut LopdfDoc, page_id: ObjectId) {
    let Some(arr) = ldoc
        .get_dictionary(page_id)
        .ok()
        .and_then(|d| d.get(b"Annots").ok())
        .and_then(|a| ldoc.dereference(a).ok().map(|(_, o)| o))
        .and_then(|o| o.as_array().ok())
        .cloned()
    else {
        return;
    };
    let mut cloned_refs = Vec::with_capacity(arr.len());
    for item in arr {
        if let Ok(aid) = item.as_reference()
            && let Ok(mut dict) = ldoc.get_dictionary(aid).cloned()
        {
            // Skip Widget annotations on duplicated pages to avoid colliding AcroForm trees.
            if dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Widget") {
                continue;
            }
            dict.set("P", Object::Reference(page_id));
            let new_id = ldoc.add_object(dict);
            cloned_refs.push(Object::Reference(new_id));
        }
    }
    if let Ok(pdict) = ldoc.get_dictionary_mut(page_id) {
        pdict.set("Annots", Object::Array(cloned_refs));
    }
}

/// Validate and sanitize a split output filename prefix, supporting Unicode/CJK
/// names while rejecting path traversal, separators, and forbidden filesystem chars.
pub fn sanitize_split_prefix(prefix: &str) -> Result<String, PdfError> {
    let trimmed = prefix.trim();
    if trimmed.contains("..") || trimmed.contains('/') || trimmed.contains('\\') {
        return Err(PdfError::Invalid(format!(
            "invalid split output filename prefix `{prefix}`"
        )));
    }
    let cleaned: String = trimmed
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
                && (c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ' '))
        })
        .collect();
    let safe = cleaned.trim_matches(|c: char| c == '.' || c.is_whitespace());
    if safe.is_empty() || safe.contains("..") {
        return Err(PdfError::Invalid(format!(
            "invalid split output filename prefix `{prefix}`"
        )));
    }
    Ok(safe.to_owned())
}

/// Split `doc` according to an arbitrary [`PagePlan`] (honoring pending organizer
/// reorder/rotate/crop/insert/delete edits) and `ranges`, pruning unreferenced objects.
pub fn split_page_plan(
    doc: &PdfDocument,
    base_plan: &PagePlan,
    ranges: &[PageRangeSpec],
    out_dir: &Path,
    prefix: &str,
) -> Result<Vec<PathBuf>, PdfError> {
    if ranges.is_empty() {
        return Err(PdfError::Invalid(
            "at least one page range is required for split".into(),
        ));
    }
    let safe_prefix = sanitize_split_prefix(prefix)?;
    std::fs::create_dir_all(out_dir).map_err(|source| rpg_io::IoError::Fs {
        path: out_dir.to_path_buf(),
        source,
    })?;
    let base_entries = base_plan.entries();
    let mut written = Vec::with_capacity(ranges.len());
    for (idx, range) in ranges.iter().enumerate() {
        let mut entries = Vec::with_capacity(range.pages().len());
        for &p in range.pages() {
            let entry = base_entries
                .get(p.as_usize())
                .ok_or(PdfError::PageOutOfRange {
                    page: p,
                    total: base_entries.len(),
                })?;
            entries.push(entry.clone());
        }
        let sub_plan = PagePlan::from_entries(entries);
        let target = out_dir.join(format!("{safe_prefix}-{:03}.pdf", idx + 1));
        apply_page_plan_rewrite(doc, &sub_plan, &target, None)?;
        written.push(target);
    }
    Ok(written)
}

/// Split `doc` into multiple independent PDFs according to `ranges`, pruning unreferenced objects.
pub fn split_pdf(
    doc: &PdfDocument,
    ranges: &[PageRangeSpec],
    out_dir: &Path,
    prefix: &str,
) -> Result<Vec<PathBuf>, PdfError> {
    let identity = PagePlan::identity(doc.page_count());
    split_page_plan(doc, &identity, ranges, out_dir, prefix)
}
