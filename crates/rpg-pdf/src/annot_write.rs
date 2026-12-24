//! ISO 32000 O(1) incremental PDF annotation serializer with `/AP /N` appearances.

use crate::annot_ap::build_appearance_xobject;
use crate::document::PdfDocument;
use crate::error::PdfError;
use crate::incremental::{IncrementalWriter, PdfObj};
use crate::pdf_util::{encode_utf16be, patch_page_annots, pdf_rect_obj};
use rpg_model::{Annotation, AnnotationKind, PageIndex, PageMetrics};
use std::collections::{BTreeMap, BTreeSet};

/// Emit added/updated annotations and remove deleted annotation references into `writer`
/// and `page_patches` (so multiple edits to the same Page dictionary compose cleanly).
pub(crate) fn emit_annotations_incremental(
    doc: &PdfDocument,
    writer: &mut IncrementalWriter,
    annots: &[Annotation],
    deleted_pdf_annots: &BTreeSet<(PageIndex, u32)>,
    helv_font_id: u32,
    page_patches: &mut BTreeMap<PageIndex, Vec<(Vec<u8>, PdfObj)>>,
) -> Result<(), PdfError> {
    let mut by_page: BTreeMap<PageIndex, Vec<&Annotation>> = BTreeMap::new();
    for a in annots {
        by_page.entry(a.page).or_default().push(a);
    }
    let mut touched_pages: BTreeSet<PageIndex> = by_page.keys().copied().collect();
    for &(page, _) in deleted_pdf_annots {
        touched_pages.insert(page);
    }
    if touched_pages.is_empty() {
        return Ok(());
    }

    for page in touched_pages {
        let metrics = doc.page_metrics(page)?;
        let Some(raw_page) = doc.syntax().pages().get(page.as_usize()) else {
            return Err(PdfError::PageOutOfRange {
                page,
                total: doc.page_count(),
            });
        };

        let page_annots = by_page.get(&page).map(Vec::as_slice).unwrap_or(&[]);
        let mut remove_objs: BTreeSet<u32> =
            page_annots.iter().filter_map(|a| a.pdf_obj_num).collect();
        for &(del_page, obj_num) in deleted_pdf_annots {
            if del_page == page {
                remove_objs.insert(obj_num);
            }
        }

        let page_obj_ref = raw_page
            .raw()
            .obj_id()
            .map(|id| PdfObj::Ref(id.obj_number, id.gen_number as u16));

        let mut added_refs = Vec::with_capacity(page_annots.len());
        for annot in page_annots {
            let new_id =
                emit_single_annotation(writer, annot, &metrics, helv_font_id, page_obj_ref.clone());
            added_refs.push(PdfObj::Ref(new_id, 0));
        }

        patch_page_annots(
            raw_page.raw(),
            page,
            page_patches,
            &remove_objs,
            &added_refs,
        );
    }

    Ok(())
}

fn emit_single_annotation(
    writer: &mut IncrementalWriter,
    annot: &Annotation,
    metrics: &PageMetrics,
    helv_font_id: u32,
    page_ref: Option<PdfObj>,
) -> u32 {
    let tf = metrics.transform();
    let pdf_rect = tf.page_rect_to_pdf(annot.rect);
    let w = pdf_rect.width().max(2.0);
    let h = pdf_rect.height().max(2.0);

    let ap_id = build_appearance_xobject(writer, annot, pdf_rect, w, h, &tf, helv_font_id);
    let [r, g, b] = annot.color.rgb_f32();
    let subtype = annot_pdf_subtype(&annot.kind);

    let mut dict: Vec<(Vec<u8>, PdfObj)> = vec![
        (b"Type".to_vec(), PdfObj::name("Annot")),
        (b"Subtype".to_vec(), PdfObj::name(subtype)),
        (b"Rect".to_vec(), pdf_rect_obj(pdf_rect)),
        (b"F".to_vec(), PdfObj::Int(4)),
        (
            b"C".to_vec(),
            PdfObj::Array(vec![
                PdfObj::Real(f64::from(r)),
                PdfObj::Real(f64::from(g)),
                PdfObj::Real(f64::from(b)),
            ]),
        ),
        (
            b"CA".to_vec(),
            PdfObj::Real(f64::from(annot.color.alpha_f32())),
        ),
        (
            b"AP".to_vec(),
            PdfObj::dict(vec![("N", PdfObj::Ref(ap_id, 0))]),
        ),
    ];

    if let Some(p_ref) = page_ref {
        dict.push((b"P".to_vec(), p_ref));
    }
    let body_text = match &annot.kind {
        AnnotationKind::FreeText { text, .. } if annot.contents.is_empty() => text.as_str(),
        AnnotationKind::Stamp { kind } if annot.contents.is_empty() => kind.label(),
        _ => annot.contents.as_str(),
    };
    if !body_text.is_empty() {
        dict.push((
            b"Contents".to_vec(),
            PdfObj::String(encode_utf16be(body_text)),
        ));
    }
    if !annot.author.is_empty() {
        dict.push((b"T".to_vec(), PdfObj::String(encode_utf16be(&annot.author))));
    }
    if !annot.modified.is_empty() {
        dict.push((
            b"M".to_vec(),
            PdfObj::String(annot.modified.as_bytes().to_vec()),
        ));
    }

    append_kind_entries(&mut dict, &annot.kind, &tf, [r, g, b]);
    writer.add_object(PdfObj::Dict(dict))
}

fn annot_pdf_subtype(kind: &AnnotationKind) -> &'static str {
    match kind {
        AnnotationKind::Highlight { .. } => "Highlight",
        AnnotationKind::Underline { .. } => "Underline",
        AnnotationKind::StrikeOut { .. } => "StrikeOut",
        AnnotationKind::StickyNote => "Text",
        AnnotationKind::FreeText { .. } => "FreeText",
        AnnotationKind::Ink { .. } => "Ink",
        AnnotationKind::Rectangle { .. } => "Square",
        AnnotationKind::Ellipse { .. } => "Circle",
        AnnotationKind::Arrow { .. } => "Line",
        AnnotationKind::Stamp { .. } => "Stamp",
        AnnotationKind::Redaction { .. } => "Redact",
    }
}

fn append_kind_entries(
    dict: &mut Vec<(Vec<u8>, PdfObj)>,
    kind: &AnnotationKind,
    tf: &rpg_model::PageTransform,
    [r, g, b]: [f32; 3],
) {
    match kind {
        AnnotationKind::Highlight { quads }
        | AnnotationKind::Underline { quads }
        | AnnotationKind::StrikeOut { quads } => {
            let mut qp = Vec::with_capacity(quads.len() * 8);
            for &q in quads {
                let pr = tf.page_rect_to_pdf(q);
                for v in [pr.x0, pr.y1, pr.x1, pr.y1, pr.x0, pr.y0, pr.x1, pr.y0] {
                    qp.push(PdfObj::Real(f64::from(v)));
                }
            }
            if !qp.is_empty() {
                dict.push((b"QuadPoints".to_vec(), PdfObj::Array(qp)));
            }
        }
        AnnotationKind::StickyNote => {
            dict.push((b"Name".to_vec(), PdfObj::name("Comment")));
        }
        AnnotationKind::FreeText { font_size_pt, .. } => {
            let da = format!("/Helv {font_size_pt:.1} Tf {r:.3} {g:.3} {b:.3} rg");
            dict.push((b"DA".to_vec(), PdfObj::String(da.into_bytes())));
        }
        AnnotationKind::Ink {
            strokes,
            stroke_width,
        } => {
            let lists: Vec<PdfObj> = strokes
                .iter()
                .filter(|s| !s.is_empty())
                .map(|stroke| {
                    let mut coords = Vec::with_capacity(stroke.len() * 2);
                    for &pt in stroke {
                        let p = tf.page_to_pdf(pt);
                        coords.push(PdfObj::Real(f64::from(p.x)));
                        coords.push(PdfObj::Real(f64::from(p.y)));
                    }
                    PdfObj::Array(coords)
                })
                .collect();
            dict.push((b"InkList".to_vec(), PdfObj::Array(lists)));
            dict.push((
                b"BS".to_vec(),
                PdfObj::dict(vec![("W", PdfObj::Real(f64::from(*stroke_width)))]),
            ));
        }
        AnnotationKind::Rectangle { stroke_width, fill }
        | AnnotationKind::Ellipse { stroke_width, fill } => {
            dict.push((
                b"BS".to_vec(),
                PdfObj::dict(vec![("W", PdfObj::Real(f64::from(*stroke_width)))]),
            ));
            if let Some(fc) = fill {
                let [fr, fg, fb] = fc.rgb_f32();
                dict.push((
                    b"IC".to_vec(),
                    PdfObj::Array(vec![
                        PdfObj::Real(f64::from(fr)),
                        PdfObj::Real(f64::from(fg)),
                        PdfObj::Real(f64::from(fb)),
                    ]),
                ));
            }
        }
        AnnotationKind::Arrow {
            start,
            end,
            stroke_width,
        } => {
            let ps = tf.page_to_pdf(*start);
            let pe = tf.page_to_pdf(*end);
            dict.push((
                b"L".to_vec(),
                PdfObj::Array(vec![
                    PdfObj::Real(f64::from(ps.x)),
                    PdfObj::Real(f64::from(ps.y)),
                    PdfObj::Real(f64::from(pe.x)),
                    PdfObj::Real(f64::from(pe.y)),
                ]),
            ));
            dict.push((
                b"LE".to_vec(),
                PdfObj::Array(vec![PdfObj::name("None"), PdfObj::name("OpenArrow")]),
            ));
            dict.push((
                b"BS".to_vec(),
                PdfObj::dict(vec![("W", PdfObj::Real(f64::from(*stroke_width)))]),
            ));
        }
        AnnotationKind::Stamp { kind } => {
            dict.push((b"Name".to_vec(), PdfObj::name(kind.pdf_name())));
        }
        AnnotationKind::Redaction {
            overlay_text,
            fill_color,
        } => {
            let [fr, fg, fb] = fill_color.rgb_f32();
            dict.push((
                b"IC".to_vec(),
                PdfObj::Array(vec![
                    PdfObj::Real(f64::from(fr)),
                    PdfObj::Real(f64::from(fg)),
                    PdfObj::Real(f64::from(fb)),
                ]),
            ));
            if let Some(ot) = overlay_text {
                dict.push((b"OverlayText".to_vec(), PdfObj::String(encode_utf16be(ot))));
            }
        }
    }
}
