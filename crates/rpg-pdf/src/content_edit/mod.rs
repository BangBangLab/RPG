//! Acrobat-grade direct PDF content-stream editing engine (rich text & images).
//!
//! Uses shared [`crate::stream_ops`] to strip replaced/deleted text operators (using
//! tight per-line `orig_line_rects`) and image draws (including per-instance copy-on-write
//! Form XObjects) with zero ghost text, reuses original PDF fonts when safe (Tier 1),
//! embeds compact subsetted Unicode/CJK Type0 fonts (`Identity-H` + `/ToUnicode` CMap,
//! Tier 2), and emits multi-run rich paragraphs and RGB/RGBA/JPEG images across all
//! page rotations (`0°/90°/180°/270°`).

mod cmap;
mod font_embed;
pub mod font_subset;
pub(crate) mod image_ops;
mod orig_font;
mod text_layout;
mod text_wrap;

use crate::content_edit::font_embed::{EmbeddedFont, FontRegistry, FontSlot};
use crate::content_edit::image_ops::emit_image_ops;
use crate::content_edit::orig_font::OriginalFontPool;
use crate::content_edit::text_layout::emit_text_block_ops;
use crate::document::PdfDocument;
use crate::error::PdfError;
use crate::pdf_import::strip_skipped_annots;
use crate::pdf_util::load_lopdf_guarded;
use crate::stream_geom::{
    alloc_unique_resource_name, attach_page_resource, collect_page_resource_keys,
    get_page_content_bounded,
};
use crate::stream_ops::{ImageStripTarget, MAX_CONTENT_STREAM_BYTES, strip_page_stream_with_forms};
use lopdf::{Document as LopdfDoc, Object, ObjectId, Stream, dictionary};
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
    for block in &edits.text_blocks {
        touched_pages.insert(block.page);
        texts_by_page.entry(block.page).or_default().push(block);
    }
    for img in &edits.images {
        touched_pages.insert(img.page);
        imgs_by_page.entry(img.page).or_default().push(img);
    }

    let shared = doc.backing().to_shared_bytes()?;
    let mut ldoc = load_lopdf_guarded(shared.as_bytes(), "content edit")?;
    let pages_map = ldoc.get_pages();

    if !skip_annot_obj_nums.is_empty() {
        let skip_pages: BTreeSet<PageIndex> = skip_annot_obj_nums.iter().map(|&(p, _)| p).collect();
        for sp in skip_pages {
            if let Some(&pid) = pages_map.get(&sp.to_number().get()) {
                strip_skipped_annots(&mut ldoc, pid, sp, skip_annot_obj_nums);
            }
        }
    }

    let mut orig_pools: BTreeMap<PageIndex, OriginalFontPool> = BTreeMap::new();
    let mut existing_font_keys: BTreeSet<Vec<u8>> = BTreeSet::new();
    for &p in &touched_pages {
        if let Some(&pid) = pages_map.get(&p.to_number().get()) {
            existing_font_keys.extend(collect_page_resource_keys(&ldoc, pid, b"Font"));
            orig_pools.insert(p, OriginalFontPool::from_page(&ldoc, pid));
        }
    }
    let mut font_registry = register_tier2_fonts(&edits.text_blocks, &orig_pools);
    let embedded_fonts = font_registry.materialize(&mut ldoc, &mut existing_font_keys)?;

    let mut report = ContentEditReport::default();
    let empty_pool = OriginalFontPool::default();
    for page_idx in touched_pages {
        let Some(&page_id) = pages_map.get(&page_idx.to_number().get()) else {
            return Err(PdfError::PageOutOfRange {
                page: page_idx,
                total: pages_map.len(),
            });
        };
        apply_single_page_edits(
            doc,
            &mut ldoc,
            page_idx,
            page_id,
            texts_by_page.get(&page_idx).map_or(&[][..], Vec::as_slice),
            imgs_by_page.get(&page_idx).map_or(&[][..], Vec::as_slice),
            &mut font_registry,
            &embedded_fonts,
            orig_pools.get(&page_idx).unwrap_or(&empty_pool),
            &mut report,
        )?;
    }

    let _ = ldoc.prune_objects();
    ldoc.renumber_objects();

    let mut out_bytes = Vec::new();
    ldoc.save_to(&mut out_bytes)
        .map_err(|e| PdfError::Invalid(format!("failed to serialize edited PDF: {e}")))?;
    Ok((out_bytes, report))
}

fn register_tier2_fonts(
    blocks: &[EditableTextBlock],
    orig_pools: &BTreeMap<PageIndex, OriginalFontPool>,
) -> FontRegistry {
    let mut font_registry = FontRegistry::new();
    for block in blocks {
        if block.deleted {
            continue;
        }
        let pool = orig_pools.get(&block.page);
        for run in block.effective_runs().iter() {
            if pool.is_some_and(|p| p.match_run(&run.style, &run.text).is_some()) {
                continue;
            }
            font_registry.register_text(
                run.style.family,
                run.style.is_bold(),
                run.style.italic,
                &run.text,
            );
        }
    }
    font_registry
}

#[allow(clippy::too_many_arguments)]
fn apply_single_page_edits(
    doc: &PdfDocument,
    ldoc: &mut LopdfDoc,
    page_idx: PageIndex,
    page_id: ObjectId,
    page_texts: &[&EditableTextBlock],
    page_imgs: &[&EditableImage],
    font_registry: &mut FontRegistry,
    embedded_fonts: &BTreeMap<FontSlot, EmbeddedFont>,
    orig_pool: &OriginalFontPool,
    report: &mut ContentEditReport,
) -> Result<(), PdfError> {
    let metrics = doc.page_metrics(page_idx)?;
    let tf = metrics.transform();
    report.pages_touched += 1;

    let (strip_text_rects, strip_images) = collect_strip_targets(page_texts, page_imgs, &tf)?;
    let raw_content = get_page_content_bounded(ldoc, page_id, MAX_CONTENT_STREAM_BYTES)?;
    // Always run through stream walker to enforce byte limits and balance `q`/`Q`/`BT`/`ET`,
    // even on pure-append pages (preventing unclosed source states from leaking into new ops).
    let strip_out = strip_page_stream_with_forms(
        ldoc,
        page_id,
        &raw_content,
        &strip_text_rects,
        &strip_images,
    )?;
    report.text_ops_stripped += strip_out.stats.text_ops_stripped;
    report.image_ops_stripped += strip_out.stats.image_ops_stripped;
    let mut final_bytes = strip_out.bytes;

    let mut existing_xobjs = collect_page_resource_keys(ldoc, page_id, b"XObject");
    let mut existing_gs = collect_page_resource_keys(ldoc, page_id, b"ExtGState");
    let mut promoted_names: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();
    for (orig_name, obj_id) in strip_out.promoted_images {
        let promoted = alloc_unique_resource_name(&mut existing_xobjs, "RpgFormIm");
        attach_page_resource(ldoc, page_id, b"XObject", promoted.as_bytes(), obj_id);
        promoted_names.insert(orig_name, promoted.into_bytes());
    }

    let mut append_ops = String::from("\nq\n");
    for img in page_imgs {
        if !img.deleted {
            let promoted_img = if img.replacement_bytes.is_none()
                && let Some(orig) = &img.orig_xobj_name
                && let Some(new_name) = promoted_names.get(orig)
            {
                let mut cloned = (*img).clone();
                cloned.orig_xobj_name = Some(new_name.clone());
                Some(cloned)
            } else {
                None
            };
            let target_img = promoted_img.as_ref().unwrap_or(img);
            emit_image_ops(
                ldoc,
                page_id,
                target_img,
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
        if !block.deleted && !block.effective_runs().is_empty() {
            emit_text_block_ops(
                &mut append_ops,
                block,
                &metrics,
                font_registry,
                embedded_fonts,
                orig_pool,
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
                ldoc,
                page_id,
                b"Font",
                emb.resource_name().as_bytes(),
                emb.obj_id(),
            );
        }
    }
    Ok(())
}

fn collect_strip_targets(
    page_texts: &[&EditableTextBlock],
    page_imgs: &[&EditableImage],
    tf: &rpg_model::PageTransform,
) -> Result<(Vec<PdfRect>, Vec<ImageStripTarget>), PdfError> {
    for im in page_imgs {
        if !im.deleted && im.replacement_bytes.is_none() && im.orig_xobj_name.is_none() {
            return Err(PdfError::Invalid(
                "cannot move/resize an image whose PDF XObject name was not resolved".into(),
            ));
        }
    }
    let mut strip_text_rects: Vec<PdfRect> = Vec::new();
    for b in page_texts {
        if !b.orig_line_rects.is_empty() {
            for &lr in &b.orig_line_rects {
                strip_text_rects.push(tf.page_rect_to_pdf(lr));
            }
        } else if let Some(orig) = b.orig_rect {
            strip_text_rects.push(tf.page_rect_to_pdf(orig));
        }
    }
    let strip_images: Vec<ImageStripTarget> = page_imgs
        .iter()
        .filter_map(|im| {
            im.orig_rect.map(|r| ImageStripTarget {
                xobj_name: im.orig_xobj_name.clone(),
                pdf_rect: tf.page_rect_to_pdf(r),
            })
        })
        .collect();
    Ok((strip_text_rects, strip_images))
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
