//! Acrobat-grade direct PDF content-stream editing engine (text & images).
//!
//! Uses shared [`crate::stream_ops`] to strip replaced/deleted text operators and
//! image draws (including copy-on-write Form XObjects) with zero ghost text,
//! embeds collision-free glyph-subsetted Unicode/CJK Type0 fonts (`Identity-H` +
//! `/ToUnicode` CMap), and emits wrapped text and RGB/RGBA images across all
//! page rotations (`0°/90°/180°/270°`).

mod cmap;
mod font_embed;
pub(crate) mod image_ops;
mod text_layout;

use crate::content_edit::font_embed::{FontRegistry, FontSlot};
use crate::content_edit::image_ops::emit_image_ops;
use crate::content_edit::text_layout::emit_text_block_ops;
use crate::document::PdfDocument;
use crate::error::PdfError;
use crate::pdf_import::strip_skipped_annots;
use crate::pdf_util::load_lopdf_guarded;
use crate::stream_geom::{attach_page_resource, collect_page_resource_keys};
use crate::stream_ops::{ImageStripTarget, strip_page_stream_with_forms};
use lopdf::{Object, Stream, dictionary};
use rpg_io::{FileStamp, atomic_write};
use rpg_model::{EditableImage, EditableTextBlock, PageContentEdits, PageIndex, PdfRect};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Summary metrics returned after applying direct PDF content edits.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ContentEditReport {
    /// Number of pages whose content streams were updated.
    pub pages_touched: usize,
    /// Number of original text-showing operators stripped from touched pages.
    pub text_ops_stripped: usize,
    /// Number of original image `Do` operators stripped from touched pages.
    pub image_ops_stripped: usize,
    /// Number of text blocks written (replaced or newly added).
    pub text_blocks_written: usize,
    /// Number of images written (moved, resized, replaced, or newly added).
    pub images_written: usize,
}

/// Apply direct content edits to `doc` and return the serialized updated PDF bytes
/// plus a [`ContentEditReport`].
pub fn apply_content_edits_bytes(
    doc: &PdfDocument,
    edits: &PageContentEdits,
) -> Result<(Vec<u8>, ContentEditReport), PdfError> {
    apply_content_edits_with_skips_bytes(doc, edits, &BTreeSet::new())
}

/// Apply direct content edits while also stripping pre-existing annotation object numbers
/// in `skip_annot_obj_nums` BEFORE object renumbering (used by composed saves in `rpg-edit`).
pub fn apply_content_edits_with_skips_bytes(
    doc: &PdfDocument,
    edits: &PageContentEdits,
    skip_annot_obj_nums: &BTreeSet<(PageIndex, u32)>,
) -> Result<(Vec<u8>, ContentEditReport), PdfError> {
    if edits.is_empty() {
        return Err(PdfError::Invalid("no content edits provided".into()));
    }
    if doc.is_encrypted() {
        return Err(PdfError::Unsupported(
            "direct content editing is not supported on encrypted PDFs; decrypt first".into(),
        ));
    }
    if !doc.security_info().can_modify() {
        return Err(PdfError::Unsupported(
            "document permissions disallow content modification".into(),
        ));
    }

    let mut texts_by_page: BTreeMap<PageIndex, Vec<&EditableTextBlock>> = BTreeMap::new();
    let mut imgs_by_page: BTreeMap<PageIndex, Vec<&EditableImage>> = BTreeMap::new();
    let mut touched_pages: BTreeSet<PageIndex> = BTreeSet::new();

    let mut font_registry = FontRegistry::new();
    for block in &edits.text_blocks {
        touched_pages.insert(block.page);
        texts_by_page.entry(block.page).or_default().push(block);
        if !block.deleted && !block.text.is_empty() {
            font_registry.register_text(block.style.family, block.style.bold, &block.text);
        }
    }
    for img in &edits.images {
        touched_pages.insert(img.page);
        imgs_by_page.entry(img.page).or_default().push(img);
    }

    let shared = doc.backing().to_shared_bytes()?;
    let mut ldoc = load_lopdf_guarded(shared.as_bytes(), "content edit")?;
    let pages_map = ldoc.get_pages();

    // Strip skipped pre-existing annotations BEFORE renumbering so deleted/modified annotations
    // never resurrect or duplicate on composed saves.
    if !skip_annot_obj_nums.is_empty() {
        let skip_pages: BTreeSet<PageIndex> = skip_annot_obj_nums.iter().map(|&(p, _)| p).collect();
        for sp in skip_pages {
            if let Some(&pid) = pages_map.get(&sp.to_number().get()) {
                strip_skipped_annots(&mut ldoc, pid, sp, skip_annot_obj_nums);
            }
        }
    }

    // Collect existing font resource names across all touched pages to guarantee zero collisions.
    let mut existing_font_keys: BTreeSet<Vec<u8>> = BTreeSet::new();
    for &p in &touched_pages {
        if let Some(&pid) = pages_map.get(&p.to_number().get()) {
            existing_font_keys.extend(collect_page_resource_keys(&ldoc, pid, b"Font"));
        }
    }
    let embedded_fonts = font_registry.materialize(&mut ldoc, &mut existing_font_keys)?;

    let mut report = ContentEditReport::default();

    for page_idx in touched_pages {
        let metrics = doc.page_metrics(page_idx)?;
        let tf = metrics.transform();
        let page_num = page_idx.to_number().get();
        let Some(&page_id) = pages_map.get(&page_num) else {
            return Err(PdfError::PageOutOfRange {
                page: page_idx,
                total: pages_map.len(),
            });
        };
        report.pages_touched += 1;

        let page_texts = texts_by_page
            .get(&page_idx)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let page_imgs = imgs_by_page
            .get(&page_idx)
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        // Validate every non-deleted image can actually be emitted before stripping its original Do.
        for im in page_imgs {
            if !im.deleted && im.replacement_bytes.is_none() && im.orig_xobj_name.is_none() {
                return Err(PdfError::Invalid(
                    "cannot move/resize an image whose PDF XObject name was not resolved".into(),
                ));
            }
        }

        let strip_text_rects: Vec<PdfRect> = page_texts
            .iter()
            .filter_map(|b| b.orig_rect.map(|r| tf.page_rect_to_pdf(r)))
            .collect();
        let strip_images: Vec<ImageStripTarget> = page_imgs
            .iter()
            .filter_map(|im| {
                im.orig_rect.map(|r| ImageStripTarget {
                    xobj_name: im.orig_xobj_name.clone(),
                    pdf_rect: tf.page_rect_to_pdf(r),
                })
            })
            .collect();

        let raw_content = ldoc.get_page_content(page_id).unwrap_or_default();
        let mut final_bytes = if !strip_text_rects.is_empty() || !strip_images.is_empty() {
            let (stripped_bytes, stats) = strip_page_stream_with_forms(
                &mut ldoc,
                page_id,
                &raw_content,
                &strip_text_rects,
                &strip_images,
            )?;
            report.text_ops_stripped += stats.text_ops_stripped;
            report.image_ops_stripped += stats.image_ops_stripped;
            stripped_bytes
        } else {
            raw_content
        };

        let mut existing_xobjs = collect_page_resource_keys(&ldoc, page_id, b"XObject");
        let mut existing_gs = collect_page_resource_keys(&ldoc, page_id, b"ExtGState");

        let mut append_ops = String::from("\nq\n");
        for img in page_imgs {
            if !img.deleted {
                emit_image_ops(
                    &mut ldoc,
                    page_id,
                    img,
                    &metrics,
                    &mut existing_xobjs,
                    &mut existing_gs,
                    &mut append_ops,
                )?;
                report.images_written += 1;
            }
        }

        let mut used_slots: BTreeSet<FontSlot> = BTreeSet::new();
        for block in page_texts {
            if !block.deleted && !block.text.is_empty() {
                emit_text_block_ops(
                    &mut append_ops,
                    block,
                    &metrics,
                    &mut font_registry,
                    &embedded_fonts,
                    &mut used_slots,
                );
                report.text_blocks_written += 1;
            }
        }
        append_ops.push_str("Q\n");

        let mut wrapped = Vec::with_capacity(final_bytes.len() + append_ops.len() + 8);
        wrapped.extend_from_slice(b"q\n");
        wrapped.append(&mut final_bytes);
        wrapped.extend_from_slice(b"\nQ\n");
        wrapped.extend_from_slice(append_ops.as_bytes());

        let mut new_stream = Stream::new(dictionary! {}, wrapped);
        let _ = new_stream.compress();
        let new_content_id = ldoc.add_object(new_stream);

        if let Ok(page_dict) = ldoc.get_dictionary_mut(page_id) {
            page_dict.set("Contents", Object::Reference(new_content_id));
        }
        for slot in used_slots {
            if let Some(emb) = embedded_fonts.get(&slot) {
                attach_page_resource(
                    &mut ldoc,
                    page_id,
                    b"Font",
                    emb.resource_name().as_bytes(),
                    emb.obj_id(),
                );
            }
        }
    }

    let _ = ldoc.prune_objects();
    ldoc.renumber_objects();

    let mut out_bytes = Vec::new();
    ldoc.save_to(&mut out_bytes)
        .map_err(|e| PdfError::Invalid(format!("failed to serialize edited PDF: {e}")))?;
    Ok((out_bytes, report))
}

/// Apply direct content edits to `doc` and atomically write the resulting PDF to `dst`.
pub fn apply_content_edits(
    doc: &PdfDocument,
    edits: &PageContentEdits,
    dst: &Path,
    expected_stamp: Option<FileStamp>,
) -> Result<(ContentEditReport, FileStamp), PdfError> {
    let (bytes, report) = apply_content_edits_bytes(doc, edits)?;
    let stamp = atomic_write(dst, expected_stamp, |w| {
        w.write_all(&bytes)?;
        Ok(())
    })?;
    Ok((report, stamp))
}
