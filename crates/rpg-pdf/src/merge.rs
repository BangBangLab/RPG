//! Multi-PDF merger preserving inherited page attributes and building top-level bookmarks.

use crate::error::PdfError;
use crate::pdf_import::{import_external_pdf_into, materialize_page_attrs};
use crate::pdf_util::encode_utf16be;
use lopdf::{Document as LopdfDoc, Object, ObjectId, StringFormat, dictionary};
use rpg_io::{FileStamp, atomic_write};
use std::path::Path;

/// Merge two or more PDF files in order into a single valid PDF with top-level
/// document bookmarks pointing to each merged file's opening page.
pub fn merge_pdfs(inputs: &[&Path], dst: &Path) -> Result<FileStamp, PdfError> {
    if inputs.is_empty() {
        return Err(PdfError::Invalid(
            "at least one input PDF is required for merge".into(),
        ));
    }

    let mut merged = LopdfDoc::with_version("1.7");
    let pages_root_id = merged.new_object_id();
    let catalog_id = merged.new_object_id();
    let mut all_page_ids: Vec<Object> = Vec::new();
    let mut bookmark_entries: Vec<(String, ObjectId)> = Vec::new();

    // Reserve object IDs 1 and 2 for Pages root and Catalog.
    let mut next_id = merged.max_id.saturating_add(1).max(3);

    for path in inputs {
        let imported = import_external_pdf_into(&mut merged, path, &mut next_id)?;
        let mut first_page_of_src: Option<ObjectId> = None;
        for &pid in imported.pages.values() {
            if first_page_of_src.is_none() {
                first_page_of_src = Some(pid);
            }
            materialize_page_attrs(
                &mut merged,
                pid,
                pages_root_id,
                imported.inherited.get(&pid),
            );
            all_page_ids.push(Object::Reference(pid));
        }

        if let Some(first_pid) = first_page_of_src {
            let label = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Document".to_owned());
            bookmark_entries.push((label, first_pid));
        }
    }

    let total_pages = all_page_ids.len() as i64;
    merged.objects.insert(
        pages_root_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => all_page_ids,
            "Count" => total_pages,
        }),
    );

    let mut catalog = dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_root_id,
    };

    merged.max_id = next_id.saturating_sub(1).max(merged.max_id);
    if !bookmark_entries.is_empty() {
        attach_merged_bookmarks(&mut merged, &mut catalog, bookmark_entries);
    }

    merged
        .objects
        .insert(catalog_id, Object::Dictionary(catalog));
    merged.trailer.set("Root", catalog_id);
    merged.max_id = merged.objects.keys().map(|(id, _)| *id).max().unwrap_or(1);
    let _ = merged.prune_objects();
    merged.renumber_objects();

    let mut out = Vec::new();
    merged
        .save_to(&mut out)
        .map_err(|e| PdfError::Invalid(format!("failed to serialize merged PDF: {e}")))?;
    let stamp = atomic_write(dst, None, |w| {
        w.write_all(&out)?;
        Ok(())
    })?;
    Ok(stamp)
}

fn attach_merged_bookmarks(
    merged: &mut LopdfDoc,
    catalog: &mut lopdf::Dictionary,
    entries: Vec<(String, ObjectId)>,
) {
    let outlines_id = merged.new_object_id();
    let item_ids: Vec<ObjectId> = (0..entries.len()).map(|_| merged.new_object_id()).collect();
    for (idx, (title, page_id)) in entries.into_iter().enumerate() {
        let mut item = dictionary! {
            "Title" => Object::String(encode_utf16be(&title), StringFormat::Hexadecimal),
            "Parent" => outlines_id,
            "Dest" => vec![Object::Reference(page_id), Object::Name(b"Fit".to_vec())],
        };
        if idx > 0 {
            item.set("Prev", Object::Reference(item_ids[idx - 1]));
        }
        if idx + 1 < item_ids.len() {
            item.set("Next", Object::Reference(item_ids[idx + 1]));
        }
        merged
            .objects
            .insert(item_ids[idx], Object::Dictionary(item));
    }
    if let (Some(&first), Some(&last)) = (item_ids.first(), item_ids.last()) {
        merged.objects.insert(
            outlines_id,
            Object::Dictionary(dictionary! {
                "Type" => "Outlines",
                "First" => first,
                "Last" => last,
                "Count" => item_ids.len() as i64,
            }),
        );
        catalog.set("Outlines", Object::Reference(outlines_id));
    }
}
