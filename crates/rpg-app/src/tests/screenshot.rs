//! Pure-Rust offscreen `egui` software mesh rasterizer enabling deterministic
//! full-window PNG screenshots without a display server or GPU driver.

use crate::app::RpgApp;
use eframe::egui::{
    ColorImage, Context, FullOutput, ImageData, Pos2, RawInput, Rect, TextureId, Vec2, epaint,
    pos2, vec2,
};
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

/// Software texture atlas & triangle rasterizer over `egui::Context::tessellate`.
#[derive(Default)]
pub(super) struct SoftwareCanvas {
    textures: HashMap<TextureId, ColorImage>,
}

impl SoftwareCanvas {
    /// Apply incremental texture uploads/patches emitted by `egui` for this frame.
    pub(super) fn update(&mut self, out: &FullOutput) {
        for (id, deltas) in &out.textures_delta.set {
            for delta in deltas {
                let ImageData::Color(data) = &delta.image;
                if let Some([left, top]) = delta.pos {
                    if let Some(dest) = self.textures.get_mut(id) {
                        let w = dest.width();
                        for (y, src) in data.pixels().chunks(data.width()).enumerate() {
                            let i = (y + top) * w + left;
                            if i + src.len() <= dest.pixels_mut().len() {
                                dest.pixels_mut()[i..i + src.len()].copy_from_slice(src);
                            }
                        }
                    }
                } else {
                    self.textures.insert(*id, (**data).clone());
                }
            }
        }
    }

    /// Software-rasterize the tessellated `egui` shapes into an RGBA image.
    pub(super) fn raster(
        &self,
        ctx: &Context,
        out: FullOutput,
        size: [usize; 2],
    ) -> image::RgbaImage {
        let [w, h] = size;
        let mut pixels = vec![255u8; w * h * 4];
        for clipped in ctx.tessellate(out.shapes, out.pixels_per_point) {
            let epaint::Primitive::Mesh(mesh) = clipped.primitive else {
                continue;
            };
            let clip = clipped
                .clip_rect
                .intersect(Rect::from_min_size(Pos2::ZERO, vec2(w as f32, h as f32)));
            if !clip.is_positive() {
                continue;
            }
            let Some(tex) = self.textures.get(&mesh.texture_id) else {
                continue;
            };
            let tw = tex.width();
            let th = tex.height();
            if tw == 0 || th == 0 {
                continue;
            }
            let cross = |a: Vec2, b: Vec2| a.x * b.y - a.y * b.x;
            for tri in mesh.indices.as_chunks::<3>().0 {
                let [a, b, c] = tri.map(|i| mesh.vertices[i as usize]);
                let area = cross(b.pos - a.pos, c.pos - a.pos);
                if area.abs() < 1e-5 {
                    continue;
                }
                let min = clip.min.max(a.pos.min(b.pos).min(c.pos));
                let max = clip.max.min(a.pos.max(b.pos).max(c.pos));
                let x0 = (min.x.floor().max(0.0) as usize).min(w);
                let x1 = (max.x.ceil().max(0.0) as usize).min(w);
                let y0 = (min.y.floor().max(0.0) as usize).min(h);
                let y1 = (max.y.ceil().max(0.0) as usize).min(h);
                for y in y0..y1 {
                    for x in x0..x1 {
                        let rel = pos2(x as f32 + 0.5003, y as f32 + 0.5001) - a.pos;
                        let t = cross(rel, c.pos - a.pos) / area;
                        let u = cross(b.pos - a.pos, rel) / area;
                        let s = 1.0 - t - u;
                        if t < 0.0 || u < 0.0 || s < 0.0 {
                            continue;
                        }
                        let uv = a.uv.to_vec2() * s + b.uv.to_vec2() * t + c.uv.to_vec2() * u;
                        let tx = (uv.x * tw as f32 - 0.5).clamp(0.0, (tw - 1) as f32);
                        let ty = (uv.y * th as f32 - 0.5).clamp(0.0, (th - 1) as f32);
                        let (ix, iy) = (tx as usize, ty as usize);
                        let (fx, fy) = (tx.fract(), ty.fract());
                        let at = |dx: usize, dy: usize| {
                            tex.pixels()[(iy + dy).min(th - 1) * tw + (ix + dx).min(tw - 1)]
                        };
                        let [aa, bb, cc, dd] = [at(0, 0), at(1, 0), at(0, 1), at(1, 1)];
                        let channel = |k: usize| {
                            let color = a.color[k] as f32 * s
                                + b.color[k] as f32 * t
                                + c.color[k] as f32 * u;
                            let upper = aa[k] as f32 * (1.0 - fx) + bb[k] as f32 * fx;
                            let lower = cc[k] as f32 * (1.0 - fx) + dd[k] as f32 * fx;
                            color * (upper * (1.0 - fy) + lower * fy) / 255.0
                        };
                        let inv = 1.0 - channel(3) / 255.0;
                        let i = (y * w + x) * 4;
                        for k in 0..3 {
                            pixels[i + k] = (channel(k) + pixels[i + k] as f32 * inv)
                                .round()
                                .clamp(0.0, 255.0)
                                as u8;
                        }
                    }
                }
            }
        }
        image::RgbaImage::from_raw(w as u32, h as u32, pixels).unwrap()
    }
}

/// Drive `app` until async tile renders settle (up to 60 frames) and optionally
/// save a PNG screenshot when `RPG_SCREENSHOT_DIR` is configured.
pub(super) fn capture_scenario(
    ctx: &Context,
    app: &mut RpgApp,
    canvas: &mut SoftwareCanvas,
    size: [usize; 2],
    name: &str,
) {
    let [w, h] = size;
    let mut out = FullOutput::default();
    let mut stable_idle = 0u32;

    for frame in 0..80 {
        let input = RawInput {
            time: Some(ctx.input(|i| i.time) + 0.05),
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(w as f32, h as f32))),
            max_texture_side: Some(8192),
            ..Default::default()
        };
        out = ctx.run_ui(input, |ui| app.frame(ui));
        canvas.update(&out);

        if frame >= 4 && app.is_render_idle() {
            stable_idle += 1;
            if stable_idle >= 3 {
                break;
            }
        } else {
            stable_idle = 0;
        }
        out.textures_delta.clear();
        std::thread::sleep(Duration::from_millis(20));
    }

    assert!(
        !out.shapes.is_empty(),
        "scenario `{name}` produced empty egui shapes"
    );

    if let Some(dir) = std::env::var_os("RPG_SCREENSHOT_DIR") {
        let out_dir = Path::new(&dir);
        std::fs::create_dir_all(out_dir).unwrap();
        let img = canvas.raster(ctx, out, size);
        img.save(out_dir.join(format!("{name}.png"))).unwrap();
    }
}
