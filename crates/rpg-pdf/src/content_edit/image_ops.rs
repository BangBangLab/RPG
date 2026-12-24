//! Bounded image XObject insertion/replacement (with RGBA `/SMask` transparency),
//! collision-free resource allocation, escaped XObject names, lossless repositioning,
//! rotation fitted cleanly inside `img.rect`, and opacity via `/ExtGState`.

use crate::error::PdfError;
use crate::pdf_util::{decode_image_bounded, pdf_name_escaped};
use crate::stream_geom::{alloc_unique_resource_name, attach_page_resource};
use lopdf::{Document as LopdfDoc, ObjectId, Stream, dictionary};
use rpg_model::{EditableImage, PageMetrics, PagePoint};
use std::collections::BTreeSet;
use std::fmt::Write as _;

const MAX_EDIT_IMAGE_PIXELS: u64 = 36_000_000;

/// Embed an image (PNG/JPEG/WebP/BMP/TIFF) into `ldoc` with strict pixel bounds,
/// emitting an alpha `/SMask` stream automatically when transparent pixels are present.
pub(crate) fn embed_image_xobject(
    ldoc: &mut LopdfDoc,
    image_bytes: &[u8],
) -> Result<ObjectId, PdfError> {
    let decoded = decode_image_bounded(image_bytes, MAX_EDIT_IMAGE_PIXELS)?;
    let rgba = decoded.to_rgba8();
    let (w, h) = (rgba.width(), rgba.height());

    let pixel_count = (w as usize) * (h as usize);
    let mut rgb = Vec::with_capacity(pixel_count * 3);
    let mut alpha = Vec::with_capacity(pixel_count);
    let mut has_transparency = false;

    for px in rgba.pixels() {
        rgb.extend_from_slice(&[px[0], px[1], px[2]]);
        alpha.push(px[3]);
        if px[3] < 255 {
            has_transparency = true;
        }
    }

    let mut dict = dictionary! {
        "Type" => "XObject",
        "Subtype" => "Image",
        "Width" => i64::from(w),
        "Height" => i64::from(h),
        "ColorSpace" => "DeviceRGB",
        "BitsPerComponent" => 8_i64,
    };

    if has_transparency {
        let mut smask = Stream::new(
            dictionary! {
                "Type" => "XObject",
                "Subtype" => "Image",
                "Width" => i64::from(w),
                "Height" => i64::from(h),
                "ColorSpace" => "DeviceGray",
                "BitsPerComponent" => 8_i64,
            },
            alpha,
        );
        let _ = smask.compress();
        let smask_id = ldoc.add_object(smask);
        dict.set("SMask", smask_id);
    }

    let mut img_stream = Stream::new(dict, rgb);
    let _ = img_stream.compress();
    Ok(ldoc.add_object(img_stream))
}

/// Emit PDF content-stream operators drawing `img` fitted cleanly inside `img.rect`.
pub(crate) fn emit_image_ops(
    ldoc: &mut LopdfDoc,
    page_id: ObjectId,
    img: &EditableImage,
    metrics: &PageMetrics,
    existing_xobjs: &mut BTreeSet<Vec<u8>>,
    existing_gs: &mut BTreeSet<Vec<u8>>,
    out: &mut String,
) -> Result<(), PdfError> {
    if img.deleted {
        return Ok(());
    }
    let r = img.rect;
    if !(r.x0.is_finite() && r.y0.is_finite() && r.x1.is_finite() && r.y1.is_finite()) {
        return Err(PdfError::Invalid("non-finite image rect".into()));
    }

    let escaped_name = if let Some(bytes) = &img.replacement_bytes {
        let obj_id = embed_image_xobject(ldoc, bytes)?;
        let name = alloc_unique_resource_name(existing_xobjs, "RpgEditIm");
        attach_page_resource(ldoc, page_id, b"XObject", name.as_bytes(), obj_id);
        name
    } else if let Some(orig_name) = &img.orig_xobj_name {
        pdf_name_escaped(orig_name)
    } else {
        return Err(PdfError::Invalid(
            "cannot re-emit edited image lacking both original XObject name and replacement bytes"
                .into(),
        ));
    };

    let opacity = if img.opacity.is_finite() {
        img.opacity.clamp(0.05, 1.0)
    } else {
        1.0
    };
    let gs_name = if opacity < 0.995 {
        let gs_id = ldoc.add_object(dictionary! {
            "Type" => "ExtGState",
            "ca" => opacity,
            "CA" => opacity,
        });
        let name = alloc_unique_resource_name(existing_gs, "RpgEditGs");
        attach_page_resource(ldoc, page_id, b"ExtGState", name.as_bytes(), gs_id);
        Some(name)
    } else {
        None
    };

    // Map corners of `img.rect` cleanly for 0°/90°/180°/270° clockwise image rotations
    // so rotated non-square images stay strictly inside `img.rect` (matching canvas UV rotation).
    let (bl, br, tl) = match img.rotation_deg.rem_euclid(360) {
        90 => (
            PagePoint::new(r.x0, r.y0),
            PagePoint::new(r.x0, r.y1),
            PagePoint::new(r.x1, r.y0),
        ),
        180 => (
            PagePoint::new(r.x1, r.y0),
            PagePoint::new(r.x0, r.y0),
            PagePoint::new(r.x1, r.y1),
        ),
        270 => (
            PagePoint::new(r.x1, r.y1),
            PagePoint::new(r.x1, r.y0),
            PagePoint::new(r.x0, r.y1),
        ),
        _ => (
            PagePoint::new(r.x0, r.y1),
            PagePoint::new(r.x1, r.y1),
            PagePoint::new(r.x0, r.y0),
        ),
    };

    let tf = metrics.transform();
    let o = tf.page_to_pdf(bl);
    let p_br = tf.page_to_pdf(br);
    let p_tl = tf.page_to_pdf(tl);

    let vx = (f64::from(p_br.x - o.x), f64::from(p_br.y - o.y));
    let vy = (f64::from(p_tl.x - o.x), f64::from(p_tl.y - o.y));

    out.push_str("q\n");
    if let Some(gs) = gs_name {
        let _ = writeln!(out, "/{gs} gs");
    }
    let _ = writeln!(
        out,
        "{:.4} {:.4} {:.4} {:.4} {:.3} {:.3} cm /{escaped_name} Do",
        vx.0, vx.1, vy.0, vy.1, o.x, o.y
    );
    out.push_str("Q\n");
    Ok(())
}
