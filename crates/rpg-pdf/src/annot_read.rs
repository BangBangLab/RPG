//! Lazy per-page PDF annotation reader backed by `hayro-syntax`.

use crate::pdf_util::{decode_pdf_text_string, hayro_rect_to_pdf};
use hayro_syntax::Pdf;
use hayro_syntax::object::{
    Array, Dict, MaybeRef, Name, Object, Rect as HayroRect, String as PdfString,
};
use rpg_model::{
    AnnotColor, AnnotId, Annotation, AnnotationKind, PageIndex, PageMetrics, PagePoint, PageRect,
    PdfPoint, PdfRect, StampKind,
};

/// Extract existing non-link, non-widget annotations from a single PDF page lazily.
pub(crate) fn extract_page_annotations(
    pdf: &Pdf,
    page: PageIndex,
    metrics: &PageMetrics,
) -> Vec<Annotation> {
    let Some(raw_page) = pdf.pages().get(page.as_usize()) else {
        return Vec::new();
    };
    let Some(annots) = raw_page.raw().get::<Array<'_>>(b"Annots") else {
        return Vec::new();
    };

    let tf = metrics.transform();
    let mut out = Vec::new();
    let mut seq = 1u64;

    for item in annots.raw_iter() {
        let (obj_num, dict) = match item {
            MaybeRef::Ref(r) => match pdf.xref().get::<Dict<'_>>(r.into()) {
                Some(d) => (Some(r.obj_number), d),
                None => continue,
            },
            MaybeRef::NotRef(Object::Dict(d)) => (None, d),
            _ => continue,
        };

        if let Some(annot) = parse_annotation_dict(&dict, page, obj_num, &tf, seq) {
            seq += 1;
            out.push(annot);
        }
    }

    out
}

fn parse_annotation_dict(
    dict: &Dict<'_>,
    page: PageIndex,
    obj_num: Option<u32>,
    tf: &rpg_model::PageTransform,
    seq: u64,
) -> Option<Annotation> {
    let subtype = dict.get::<Name<'_>>(b"Subtype")?;
    let sub_str = subtype.as_str();
    if matches!(sub_str, "Link" | "Widget" | "Popup") {
        return None;
    }
    let raw_rect = dict.get::<HayroRect>(b"Rect")?;
    let rect = tf.pdf_rect_to_page(hayro_rect_to_pdf(raw_rect));
    let color = parse_annot_color(dict, sub_str);
    let contents = read_text_field(dict, b"Contents");
    let author = read_text_field(dict, b"T");
    let modified = read_text_field(dict, b"M");
    let kind = parse_annot_kind(dict, sub_str, &contents, tf, rect)?;

    let id = AnnotId(
        obj_num
            .map(u64::from)
            .unwrap_or_else(|| (1u64 << 62) | ((page.0 as u64 + 1) << 24) | seq),
    );
    Some(Annotation {
        id,
        page,
        rect,
        color,
        contents,
        author,
        modified,
        kind,
        pdf_obj_num: obj_num,
    })
}

fn parse_annot_kind(
    dict: &Dict<'_>,
    sub_str: &str,
    contents: &str,
    tf: &rpg_model::PageTransform,
    rect: PageRect,
) -> Option<AnnotationKind> {
    Some(match sub_str {
        "Highlight" => AnnotationKind::Highlight {
            quads: parse_quad_points(dict, tf, rect),
        },
        "Underline" => AnnotationKind::Underline {
            quads: parse_quad_points(dict, tf, rect),
        },
        "StrikeOut" => AnnotationKind::StrikeOut {
            quads: parse_quad_points(dict, tf, rect),
        },
        "Text" => AnnotationKind::StickyNote,
        "FreeText" => AnnotationKind::FreeText {
            text: contents.to_owned(),
            font_size_pt: 12.0,
        },
        "Ink" => AnnotationKind::Ink {
            strokes: parse_ink_list(dict, tf),
            stroke_width: parse_border_width(dict, 2.0),
        },
        "Square" => AnnotationKind::Rectangle {
            stroke_width: parse_border_width(dict, 1.5),
            fill: parse_interior_color(dict),
        },
        "Circle" => AnnotationKind::Ellipse {
            stroke_width: parse_border_width(dict, 1.5),
            fill: parse_interior_color(dict),
        },
        "Line" => {
            let (start, end) = parse_line_endpoints(dict, tf, rect);
            AnnotationKind::Arrow {
                start,
                end,
                stroke_width: parse_border_width(dict, 1.8),
            }
        }
        "Stamp" => {
            let kind = match dict.get::<Name<'_>>(b"Name").as_ref().map(|n| n.as_str()) {
                Some("Approved") => StampKind::Approved,
                Some("Confidential") => StampKind::Confidential,
                Some("Final") => StampKind::Reviewed,
                Some("Draft") if contents.is_empty() => StampKind::Draft,
                _ if !contents.is_empty() => StampKind::Custom(contents.to_owned()),
                _ => StampKind::Draft,
            };
            AnnotationKind::Stamp { kind }
        }
        "Redact" => {
            let overlay_text = dict
                .get::<PdfString<'_>>(b"OverlayText")
                .map(|s| decode_pdf_text_string(s.as_bytes()))
                .filter(|s| !s.is_empty());
            AnnotationKind::Redaction {
                overlay_text,
                fill_color: parse_interior_color(dict).unwrap_or(AnnotColor::BLACK),
            }
        }
        _ => return None,
    })
}

fn read_text_field(dict: &Dict<'_>, key: &[u8]) -> String {
    dict.get::<PdfString<'_>>(key)
        .map(|s| decode_pdf_text_string(s.as_bytes()))
        .unwrap_or_default()
}

fn parse_annot_color(dict: &Dict<'_>, subtype: &str) -> AnnotColor {
    let alpha = dict
        .get::<f32>(b"CA")
        .map(|a| (a.clamp(0.0, 1.0) * 255.0).round() as u8)
        .unwrap_or(if subtype == "Highlight" { 115 } else { 230 });
    if let Some(arr) = dict.get::<Array<'_>>(b"C") {
        let vals: Vec<f32> = arr.iter::<f32>().collect();
        if vals.len() >= 3 {
            return AnnotColor::rgba(
                (vals[0].clamp(0.0, 1.0) * 255.0).round() as u8,
                (vals[1].clamp(0.0, 1.0) * 255.0).round() as u8,
                (vals[2].clamp(0.0, 1.0) * 255.0).round() as u8,
                alpha,
            );
        }
    }
    match subtype {
        "Highlight" => AnnotColor::HIGHLIGHT_YELLOW,
        "Text" => AnnotColor::NOTE_AMBER,
        "Redact" => AnnotColor::RED,
        _ => AnnotColor::BLUE,
    }
}

fn parse_interior_color(dict: &Dict<'_>) -> Option<AnnotColor> {
    let arr = dict.get::<Array<'_>>(b"IC")?;
    let vals: Vec<f32> = arr.iter::<f32>().collect();
    if vals.len() >= 3 {
        Some(AnnotColor::rgba(
            (vals[0].clamp(0.0, 1.0) * 255.0).round() as u8,
            (vals[1].clamp(0.0, 1.0) * 255.0).round() as u8,
            (vals[2].clamp(0.0, 1.0) * 255.0).round() as u8,
            255,
        ))
    } else {
        None
    }
}

fn parse_border_width(dict: &Dict<'_>, default: f32) -> f32 {
    dict.get::<Dict<'_>>(b"BS")
        .and_then(|bs| bs.get::<f32>(b"W"))
        .filter(|w| w.is_finite() && *w > 0.0)
        .unwrap_or(default)
}

fn parse_quad_points(
    dict: &Dict<'_>,
    tf: &rpg_model::PageTransform,
    fallback: PageRect,
) -> Vec<PageRect> {
    let Some(arr) = dict.get::<Array<'_>>(b"QuadPoints") else {
        return vec![fallback];
    };
    let nums: Vec<f32> = arr.iter::<f32>().collect();
    let mut quads = Vec::new();
    for chunk in nums.as_chunks::<8>().0 {
        let xs = [chunk[0], chunk[2], chunk[4], chunk[6]];
        let ys = [chunk[1], chunk[3], chunk[5], chunk[7]];
        let x0 = xs.into_iter().fold(f32::INFINITY, f32::min);
        let x1 = xs.into_iter().fold(f32::NEG_INFINITY, f32::max);
        let y0 = ys.into_iter().fold(f32::INFINITY, f32::min);
        let y1 = ys.into_iter().fold(f32::NEG_INFINITY, f32::max);
        if x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite() {
            quads.push(tf.pdf_rect_to_page(PdfRect::new(x0, y0, x1, y1)));
        }
    }
    if quads.is_empty() {
        vec![fallback]
    } else {
        quads
    }
}

fn parse_ink_list(dict: &Dict<'_>, tf: &rpg_model::PageTransform) -> Vec<Vec<PagePoint>> {
    let Some(arr) = dict.get::<Array<'_>>(b"InkList") else {
        return Vec::new();
    };
    let mut strokes = Vec::new();
    for list in arr.filter_iter::<Array<'_>>() {
        let nums: Vec<f32> = list.iter::<f32>().collect();
        let pts: Vec<PagePoint> = nums
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[x, y]| tf.pdf_to_page(PdfPoint::new(x, y)))
            .collect();
        if !pts.is_empty() {
            strokes.push(pts);
        }
    }
    strokes
}

fn parse_line_endpoints(
    dict: &Dict<'_>,
    tf: &rpg_model::PageTransform,
    fallback: PageRect,
) -> (PagePoint, PagePoint) {
    if let Some(arr) = dict.get::<Array<'_>>(b"L") {
        let vals: Vec<f32> = arr.iter::<f32>().collect();
        if vals.len() >= 4 {
            return (
                tf.pdf_to_page(PdfPoint::new(vals[0], vals[1])),
                tf.pdf_to_page(PdfPoint::new(vals[2], vals[3])),
            );
        }
    }
    (
        PagePoint::new(fallback.x0, fallback.y1),
        PagePoint::new(fallback.x1, fallback.y0),
    )
}
