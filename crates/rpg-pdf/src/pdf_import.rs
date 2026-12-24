//! Shared external PDF object-graph importer used by both [`crate::merge`] and
//! [`crate::organize`] so inherited page attributes and object renumbering have
//! a single zero-duplication implementation.

use crate::content_edit::image_ops::embed_image_xobject;
use crate::error::PdfError;
use crate::pdf_util::{find_inherited_lopdf, load_lopdf_guarded};
use lopdf::{Document as LopdfDoc, Object, ObjectId, Stream, dictionary};
use rpg_model::PageIndex;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Inherited page dictionary attributes snapshotted before detaching pages from their `/Pages` tree.
pub(crate) type InheritedPageAttrs = (
    Option<Object>,
    Option<Object>,
    Option<Object>,
    Option<Object>,
);

/// Result of importing an external PDF's non-tree objects into a target [`LopdfDoc`].
pub(crate) struct ImportedPdfPages {
    /// Ordered 1-based page number -> renumbered [`ObjectId`] inside `dst`.
    pub pages: BTreeMap<u32, ObjectId>,
    /// Materialized inherited attributes keyed by each page's renumbered [`ObjectId`].
    pub inherited: BTreeMap<ObjectId, InheritedPageAttrs>,
}

/// Safety cap for reading an external PDF into memory during merge/import (512 MiB).
const MAX_IMPORT_PDF_BYTES: u64 = 512 * 1024 * 1024;

/// Load an unencrypted external PDF at `path`, renumber its objects above `dst.max_id`,
/// merge all non-Catalog/non-Pages objects into `dst`, and return its page table with
/// snapshotted inherited attributes.
pub(crate) fn import_external_pdf_into(
    dst: &mut LopdfDoc,
    path: &Path,
    next_id: &mut u32,
) -> Result<ImportedPdfPages, PdfError> {
    let meta = std::fs::metadata(path).map_err(|source| rpg_io::IoError::Fs {
        path: path.to_path_buf(),
        source,
    })?;
    if meta.len() > MAX_IMPORT_PDF_BYTES {
        return Err(PdfError::Invalid(format!(
            "external PDF `{}` ({} bytes) exceeds 512 MiB import limit",
            path.display(),
            meta.len()
        )));
    }
    let bytes = std::fs::read(path).map_err(|source| rpg_io::IoError::Fs {
        path: path.to_path_buf(),
        source,
    })?;
    let mut src = load_lopdf_guarded(&bytes, &format!("import `{}`", path.display()))?;
    if src.is_encrypted() {
        return Err(PdfError::Unsupported(format!(
            "cannot import pages from encrypted PDF `{}`",
            path.display()
        )));
    }
    let start_id = (*next_id).max(dst.max_id.saturating_add(1)).max(3);
    src.renumber_objects_with(start_id);
    *next_id = src.max_id.saturating_add(1);

    let pages = src.get_pages();
    let mut inherited: BTreeMap<ObjectId, InheritedPageAttrs> = BTreeMap::new();
    for &pid in pages.values() {
        inherited.insert(
            pid,
            (
                find_inherited_lopdf(&src, pid, b"MediaBox"),
                find_inherited_lopdf(&src, pid, b"CropBox"),
                find_inherited_lopdf(&src, pid, b"Resources"),
                find_inherited_lopdf(&src, pid, b"Rotate"),
            ),
        );
    }

    let src_catalog = src
        .trailer
        .get(b"Root")
        .ok()
        .and_then(|o| o.as_reference().ok());
    for (obj_id, obj) in src.objects {
        if Some(obj_id) == src_catalog {
            continue;
        }
        if obj
            .as_dict()
            .ok()
            .is_some_and(|d| d.get(b"Type").and_then(Object::as_name).ok() == Some(b"Pages"))
        {
            continue;
        }
        dst.objects.insert(obj_id, obj);
    }
    dst.max_id = dst.max_id.max(next_id.saturating_sub(1));

    Ok(ImportedPdfPages { pages, inherited })
}

/// Apply missing inherited attributes and set `/Parent` on a detached page dictionary.
pub(crate) fn materialize_page_attrs(
    dst: &mut LopdfDoc,
    page_id: ObjectId,
    pages_root_id: ObjectId,
    attrs: Option<&InheritedPageAttrs>,
) {
    if let Ok(dict) = dst.get_dictionary_mut(page_id) {
        dict.set("Parent", Object::Reference(pages_root_id));
        if let Some((mb, cb, res, rot)) = attrs {
            if !dict.has(b"MediaBox")
                && let Some(m) = mb
            {
                dict.set("MediaBox", m.clone());
            }
            if !dict.has(b"CropBox")
                && let Some(c) = cb
            {
                dict.set("CropBox", c.clone());
            }
            if !dict.has(b"Resources")
                && let Some(r) = res
            {
                dict.set("Resources", r.clone());
            }
            if !dict.has(b"Rotate")
                && let Some(rt) = rot
            {
                dict.set("Rotate", rt.clone());
            }
        }
    }
}

/// Remove AcroForm fields whose widgets lived exclusively on pages removed by structural rewrite.
pub(crate) fn reconcile_acroform_after_rewrite(
    ldoc: &mut LopdfDoc,
    kept_pages: &BTreeSet<ObjectId>,
) {
    let mut surviving_annots: BTreeSet<ObjectId> = BTreeSet::new();
    for &pid in kept_pages {
        if let Some(arr) = ldoc
            .get_dictionary(pid)
            .ok()
            .and_then(|d| d.get(b"Annots").ok())
            .and_then(|a| ldoc.dereference(a).ok().map(|(_, o)| o))
            .and_then(|o| o.as_array().ok())
        {
            for item in arr {
                if let Ok(aid) = item.as_reference() {
                    surviving_annots.insert(aid);
                }
            }
        }
    }

    let acro_ref = ldoc
        .catalog()
        .ok()
        .and_then(|c| c.get(b"AcroForm").and_then(Object::as_reference).ok());
    let Some(acro_id) = acro_ref else {
        return;
    };
    let Some(fields) = ldoc
        .get_dictionary(acro_id)
        .ok()
        .and_then(|d| d.get(b"Fields").ok())
        .and_then(|f| ldoc.dereference(f).ok().map(|(_, o)| o))
        .and_then(|o| o.as_array().ok())
        .cloned()
    else {
        return;
    };

    let mut kept_fields = Vec::with_capacity(fields.len());
    for item in fields {
        let Ok(fid) = item.as_reference() else {
            kept_fields.push(item);
            continue;
        };
        if prune_field_tree(ldoc, fid, &surviving_annots, 0) {
            kept_fields.push(Object::Reference(fid));
        }
    }
    if let Ok(acro_dict) = ldoc.get_dictionary_mut(acro_id) {
        acro_dict.set("Fields", Object::Array(kept_fields));
    }
}

fn prune_field_tree(
    ldoc: &mut LopdfDoc,
    field_id: ObjectId,
    surviving_annots: &BTreeSet<ObjectId>,
    depth: usize,
) -> bool {
    if depth > 16 {
        return false;
    }
    let Some(dict) = ldoc.get_dictionary(field_id).ok().cloned() else {
        return false;
    };
    if let Ok(kids_obj) = dict.get(b"Kids")
        && let Ok((_, val)) = ldoc.dereference(kids_obj)
        && let Ok(kids_arr) = val.as_array().cloned()
    {
        let mut kept_kids = Vec::new();
        for kid in kids_arr {
            if let Ok(kid_id) = kid.as_reference()
                && prune_field_tree(ldoc, kid_id, surviving_annots, depth + 1)
            {
                kept_kids.push(Object::Reference(kid_id));
            }
        }
        if kept_kids.is_empty() {
            return false;
        }
        if let Ok(md) = ldoc.get_dictionary_mut(field_id) {
            md.set("Kids", Object::Array(kept_kids));
        }
        return true;
    }
    surviving_annots.contains(&field_id)
}

/// Remove pre-existing annotation references listed in `skip` from `page_id` before renumbering.
pub(crate) fn strip_skipped_annots(
    ldoc: &mut LopdfDoc,
    page_id: ObjectId,
    source_page: PageIndex,
    skip: &BTreeSet<(PageIndex, u32)>,
) {
    let Some(annots_val) = ldoc
        .get_dictionary(page_id)
        .ok()
        .and_then(|d| d.get(b"Annots").ok())
        .cloned()
    else {
        return;
    };
    let Some(arr) = ldoc
        .dereference(&annots_val)
        .ok()
        .and_then(|(_, o)| o.as_array().ok())
        .cloned()
    else {
        return;
    };
    let filtered: Vec<Object> = arr
        .into_iter()
        .filter(|item| {
            !item
                .as_reference()
                .ok()
                .is_some_and(|(num, _)| skip.contains(&(source_page, num)))
        })
        .collect();
    if let Ok(dict) = ldoc.get_dictionary_mut(page_id) {
        dict.set("Annots", Object::Array(filtered));
    }
}

/// Create a new single-image PDF page backed by an embedded Image XObject.
pub(crate) fn add_image_page(
    ldoc: &mut LopdfDoc,
    pages_root_id: ObjectId,
    width_pt: f32,
    height_pt: f32,
    image_bytes: &[u8],
) -> Result<ObjectId, PdfError> {
    let img_id = embed_image_xobject(ldoc, image_bytes)?;
    let draw_ops = format!("q {width_pt:.2} 0 0 {height_pt:.2} 0 0 cm /Im0 Do Q");
    let content_id = ldoc.add_object(Stream::new(dictionary! {}, draw_ops.into_bytes()));
    Ok(ldoc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_root_id,
        "MediaBox" => vec![
            Object::Real(0.0),
            Object::Real(0.0),
            Object::Real(width_pt),
            Object::Real(height_pt),
        ],
        "Resources" => dictionary! {
            "XObject" => dictionary! { "Im0" => img_id }
        },
        "Contents" => content_id,
    }))
}
