//! Geometry and raster decoding helpers extracted from [`super::collector`].

use super::SpanStyle;
use super::collector::StyledGlyph;
use hayro_interpret::{ImageData, LumaData};
use kurbo::{Affine, Point};
use rpg_model::{PageRect, WritingDirection};

pub(super) struct GlyphGeom {
    pub rect: PageRect,
    pub baseline_x: f32,
    pub baseline_y: f32,
    pub font_size_pt: f32,
    pub direction: WritingDirection,
    pub rotation_deg: u16,
}

pub(super) fn compute_glyph_geom(
    combined: Affine,
    advance_units: f32,
    base_dir: WritingDirection,
) -> Option<GlyphGeom> {
    let p_bl = combined * Point::new(0.0, 0.0);
    let p_br = combined * Point::new(f64::from(advance_units), 0.0);
    let p_tl = combined * Point::new(0.0, 880.0);
    let p_tr = combined * Point::new(f64::from(advance_units), 880.0);
    let p_desc = combined * Point::new(0.0, -180.0);
    let xs = [p_bl.x, p_br.x, p_tl.x, p_tr.x, p_desc.x];
    let ys = [p_bl.y, p_br.y, p_tl.y, p_tr.y, p_desc.y];
    if !xs.iter().chain(ys.iter()).all(|v| v.is_finite()) {
        return None;
    }
    let rect = PageRect::new(
        xs.iter().copied().fold(f64::INFINITY, f64::min) as f32,
        ys.iter().copied().fold(f64::INFINITY, f64::min) as f32,
        xs.iter().copied().fold(f64::NEG_INFINITY, f64::max) as f32,
        ys.iter().copied().fold(f64::NEG_INFINITY, f64::max) as f32,
    );
    let font_size_pt = ((p_tl.x - p_bl.x).hypot(p_tl.y - p_bl.y) as f32 / 0.88).clamp(2.0, 512.0);
    let adv_dx = p_br.x - p_bl.x;
    let adv_dy = p_br.y - p_bl.y;
    let (direction, rotation_deg) = if base_dir == WritingDirection::Vertical {
        (WritingDirection::Vertical, 90u16)
    } else if adv_dy.abs() > adv_dx.abs() {
        (
            WritingDirection::Vertical,
            if adv_dy >= 0.0 { 90u16 } else { 270u16 },
        )
    } else if adv_dx < 0.0 {
        (WritingDirection::Horizontal, 180u16)
    } else {
        (WritingDirection::Horizontal, 0u16)
    };
    Some(GlyphGeom {
        rect,
        baseline_x: p_bl.x as f32,
        baseline_y: p_bl.y as f32,
        font_size_pt,
        direction,
        rotation_deg,
    })
}

pub(super) fn emit_char_glyphs(
    out: &mut Vec<StyledGlyph>,
    chars: &[char],
    geom: GlyphGeom,
    style: SpanStyle,
) {
    let count = chars.len();
    let step_w = geom.rect.width().max(0.5) / count as f32;
    let step_h = geom.rect.height().max(0.5) / count as f32;
    for (idx, &ch) in chars.iter().enumerate() {
        let rect = if geom.direction == WritingDirection::Vertical {
            let cy0 = geom.rect.y0 + step_h * idx as f32;
            PageRect::new(geom.rect.x0, cy0, geom.rect.x1, cy0 + step_h)
        } else {
            let cx0 = geom.rect.x0 + step_w * idx as f32;
            PageRect::new(cx0, geom.rect.y0, cx0 + step_w, geom.rect.y1)
        };
        out.push(StyledGlyph {
            ch,
            rect,
            baseline_x: geom.baseline_x,
            baseline_y: geom.baseline_y,
            style: style.clone(),
            direction: geom.direction,
            rotation_deg: geom.rotation_deg,
        });
    }
}

pub(super) fn update_bbox(
    p: Point,
    min_x: &mut f64,
    min_y: &mut f64,
    max_x: &mut f64,
    max_y: &mut f64,
) {
    if p.x.is_finite() && p.y.is_finite() {
        *min_x = min_x.min(p.x);
        *min_y = min_y.min(p.y);
        *max_x = max_x.max(p.x);
        *max_y = max_y.max(p.y);
    }
}

pub(super) fn decode_image_to_rgb(img: ImageData, alpha: Option<LumaData>) -> Vec<u8> {
    let pixel_count = (img.width() as usize).saturating_mul(img.height() as usize);
    let alpha_buf = alpha.filter(|a| a.data.len() == pixel_count);
    let mut rgb = Vec::with_capacity(pixel_count.saturating_mul(3));

    match img {
        ImageData::Rgb(data) => {
            for (idx, px) in data.data.as_chunks::<3>().0.iter().enumerate() {
                let a = alpha_buf
                    .as_ref()
                    .map_or(255u16, |ab| u16::from(ab.data[idx]));
                if a == 255 {
                    rgb.extend_from_slice(px);
                } else {
                    let inv = 255u16.saturating_sub(a);
                    rgb.push(((u16::from(px[0]) * a + 255 * inv) / 255) as u8);
                    rgb.push(((u16::from(px[1]) * a + 255 * inv) / 255) as u8);
                    rgb.push(((u16::from(px[2]) * a + 255 * inv) / 255) as u8);
                }
            }
        }
        ImageData::Luma(data) => {
            for (idx, &v) in data.data.iter().enumerate() {
                let a = alpha_buf
                    .as_ref()
                    .map_or(255u16, |ab| u16::from(ab.data[idx]));
                let c = if a == 255 {
                    v
                } else {
                    let inv = 255u16.saturating_sub(a);
                    ((u16::from(v) * a + 255 * inv) / 255) as u8
                };
                rgb.extend_from_slice(&[c, c, c]);
            }
        }
    }
    rgb
}
