//! Embedded raster-image pixel scrubbing, annotation removal, and resource
//! patching helpers for [`crate::redact`].

use crate::pdf_util::decode_image_bounded;
use crate::stream_geom::{attach_page_resource, ctm_unit_bbox, num, resolve_page_xobject_id};
use lopdf::{Document as LopdfDoc, Object, ObjectId, Stream, dictionary};
use rpg_model::{AnnotColor, PdfRect};

const MAX_SCRUB_IMAGE_PIXELS: u64 = 36_000_000;

pub(crate) fn scrub_page_image_xobject(
    ldoc: &mut LopdfDoc,
    page_id: ObjectId,
    xobj_name: &[u8],
    hits: &[(PdfRect, AnnotColor, [f64; 6])],
) -> bool {
    let Some(img_id) = resolve_page_xobject_id(ldoc, page_id, xobj_name) else {
        return false;
    };
    let Ok(stream) = ldoc.get_object(img_id).and_then(Object::as_stream) else {
        return false;
    };
    if stream.dict.get(b"Subtype").and_then(Object::as_name).ok() != Some(b"Image") {
        return false;
    }
    let Ok(w) = stream.dict.get(b"Width").and_then(Object::as_i64) else {
        return false;
    };
    let Ok(h) = stream.dict.get(b"Height").and_then(Object::as_i64) else {
        return false;
    };
    if !(1..=16_384).contains(&w)
        || !(1..=16_384).contains(&h)
        || (w as u64).saturating_mul(h as u64) > MAX_SCRUB_IMAGE_PIXELS
    {
        return false;
    }
    let (w_u, h_u) = (w as usize, h as usize);
    let Some(mut rgb) = decode_image_to_rgb(stream, w_u, h_u) else {
        return false;
    };

    let mut modified = false;
    for &(red_rect, fill, ctm) in hits {
        let img_rect = ctm_unit_bbox(ctm);
        let inter = img_rect.intersect(red_rect);
        if inter.width() <= 0.0 || inter.height() <= 0.0 {
            continue;
        }
        let img_w = img_rect.width().max(1e-4);
        let img_h = img_rect.height().max(1e-4);
        let px0 = (((inter.x0 - img_rect.x0) / img_w) * w_u as f32)
            .floor()
            .clamp(0.0, w_u as f32) as usize;
        let px1 = (((inter.x1 - img_rect.x0) / img_w) * w_u as f32)
            .ceil()
            .clamp(0.0, w_u as f32) as usize;
        // PDF Y grows bottom-to-top while raster rows are top-to-bottom.
        let py0 = (((img_rect.y1 - inter.y1) / img_h) * h_u as f32)
            .floor()
            .clamp(0.0, h_u as f32) as usize;
        let py1 = (((img_rect.y1 - inter.y0) / img_h) * h_u as f32)
            .ceil()
            .clamp(0.0, h_u as f32) as usize;

        for y in py0..py1 {
            for x in px0..px1 {
                let off = (y * w_u + x) * 3;
                if off + 2 < rgb.len() {
                    rgb[off] = fill.r;
                    rgb[off + 1] = fill.g;
                    rgb[off + 2] = fill.b;
                    modified = true;
                }
            }
        }
    }

    if !modified {
        return false;
    }

    let mut new_stream = Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => w,
            "Height" => h,
            "ColorSpace" => "DeviceRGB",
            "BitsPerComponent" => 8,
        },
        rgb,
    );
    let _ = new_stream.compress();
    let new_img_id = ldoc.add_object(new_stream);
    attach_page_resource(ldoc, page_id, b"XObject", xobj_name, new_img_id);
    true
}

fn decode_image_to_rgb(stream: &Stream, w: usize, h: usize) -> Option<Vec<u8>> {
    let filter = stream.dict.get(b"Filter").and_then(Object::as_name).ok();
    if filter == Some(b"DCTDecode") {
        let decoded = decode_image_bounded(&stream.content, MAX_SCRUB_IMAGE_PIXELS)
            .ok()?
            .to_rgb8();
        if decoded.width() as usize == w && decoded.height() as usize == h {
            return Some(decoded.into_raw());
        }
        return None;
    }
    let raw = stream
        .decompressed_content()
        .unwrap_or_else(|_| stream.content.clone());
    if raw.len() == w * h * 3 {
        return Some(raw);
    }
    if raw.len() == w * h {
        let mut rgb = Vec::with_capacity(w * h * 3);
        for g in raw {
            rgb.extend_from_slice(&[g, g, g]);
        }
        return Some(rgb);
    }
    None
}

pub(crate) fn scrub_page_annotations(
    ldoc: &mut LopdfDoc,
    page_id: ObjectId,
    pdf_rects: &[PdfRect],
) -> usize {
    let Some(annots_val) = ldoc
        .get_dictionary(page_id)
        .ok()
        .and_then(|d| d.get(b"Annots").ok())
        .cloned()
    else {
        return 0;
    };
    let Some(arr) = ldoc
        .dereference(&annots_val)
        .ok()
        .and_then(|(_, o)| o.as_array().ok())
        .cloned()
    else {
        return 0;
    };

    let mut kept = Vec::with_capacity(arr.len());
    let mut removed = 0usize;
    for item in arr {
        let should_drop = ldoc
            .dereference(&item)
            .ok()
            .and_then(|(_, o)| o.as_dict().ok())
            .is_some_and(|d| {
                if d.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Redact") {
                    return true;
                }
                if let Ok(r_arr) = d
                    .get(b"Rect")
                    .and_then(|r| ldoc.dereference(r))
                    .and_then(|(_, o)| o.as_array())
                    && r_arr.len() >= 4
                {
                    let r = PdfRect::new(
                        num(&r_arr[0]) as f32,
                        num(&r_arr[1]) as f32,
                        num(&r_arr[2]) as f32,
                        num(&r_arr[3]) as f32,
                    );
                    return pdf_rects.iter().any(|&pr| r.intersects(pr));
                }
                false
            });
        if should_drop {
            removed += 1;
        } else {
            kept.push(item);
        }
    }

    if removed > 0
        && let Ok(page_dict) = ldoc.get_dictionary_mut(page_id)
    {
        page_dict.set("Annots", Object::Array(kept));
    }
    removed
}
