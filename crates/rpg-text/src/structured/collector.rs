//! `hayro_interpret::Device` collector capturing styled glyphs (including `3 Tr`
//! invisible OCR text), vector rules, and bounded embedded raster images.

use super::{ExtractedImage, PageRule, SpanStyle};
use hayro_cmap::{BfString, WritingMode};
use hayro_interpret::font::{Glyph, GlyphRun, OutlineGlyph};
use hayro_interpret::{
    BlendMode, ClipPath, Device, DrawMode, DrawProps, Image, ImageData, ImageDrawProps, LumaData,
    Paint, SoftMask,
};
use kurbo::{BezPath, PathEl, Point};
use rpg_model::{PageRect, WritingDirection};
use std::collections::HashMap;

/// Maximum number of embedded raster images extracted per page.
const MAX_IMAGES_PER_PAGE: usize = 32;
/// Maximum raw RGB byte budget per page for extracted images (16 MiB).
const MAX_PAGE_IMAGE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy)]
pub(super) struct CachedFontFlags {
    pub bold: bool,
    pub italic: bool,
    pub monospace: bool,
}

pub(super) struct StyledGlyph {
    pub ch: char,
    pub rect: PageRect,
    pub baseline_x: f32,
    pub baseline_y: f32,
    pub style: SpanStyle,
    pub direction: WritingDirection,
    pub rotation_deg: u16,
}

pub(super) struct StructuredCollector {
    pub page_bounds: PageRect,
    pub extract_images: bool,
    pub max_pixels: u64,
    pub glyphs: Vec<StyledGlyph>,
    pub rules: Vec<PageRule>,
    pub images: Vec<ExtractedImage>,
    pub image_bytes_used: usize,
    pub has_images: bool,
    pub image_area: f32,
    pub font_style_cache: HashMap<u128, CachedFontFlags>,
}

impl StructuredCollector {
    fn font_flags_for(&mut self, glyph: &OutlineGlyph) -> CachedFontFlags {
        let key = glyph.identifier().font_key();
        if let Some(&cached) = self.font_style_cache.get(&key) {
            return cached;
        }
        let flags = if let Some(fd) = glyph.font_data() {
            let lower = fd
                .postscript_name
                .as_deref()
                .unwrap_or("")
                .to_ascii_lowercase();
            let bold = fd.weight.is_some_and(|w| w >= 600)
                || lower.contains("bold")
                || lower.contains("black")
                || lower.contains("heavy")
                || lower.contains("semibold")
                || lower.contains("demi");
            let italic = fd.is_italic || lower.contains("italic") || lower.contains("oblique");
            let monospace = fd.is_monospace
                || lower.contains("mono")
                || lower.contains("courier")
                || lower.contains("consolas")
                || lower.contains("code");
            CachedFontFlags {
                bold,
                italic,
                monospace,
            }
        } else {
            CachedFontFlags {
                bold: false,
                italic: false,
                monospace: false,
            }
        };
        self.font_style_cache.insert(key, flags);
        flags
    }

    fn record_rule(&mut self, rect: PageRect) {
        let w = rect.width();
        let h = rect.height();
        if w >= 12.0 && h <= 4.5 {
            self.rules.push(PageRule {
                rect,
                is_horizontal: true,
            });
        } else if h >= 12.0 && w <= 4.5 {
            self.rules.push(PageRule {
                rect,
                is_horizontal: false,
            });
        }
    }

    fn push_segment_if_axis_aligned(&mut self, a: Point, b: Point, mode: &DrawMode) {
        if !matches!(mode, DrawMode::Stroke(_) | DrawMode::FillAndStroke(_, _)) {
            return;
        }
        if !a.x.is_finite() || !a.y.is_finite() || !b.x.is_finite() || !b.y.is_finite() {
            return;
        }
        let dx = (b.x - a.x).abs();
        let dy = (b.y - a.y).abs();
        if dy <= 1.2 && dx >= 12.0 {
            let y = ((a.y + b.y) * 0.5) as f32;
            self.record_rule(PageRect::new(
                a.x.min(b.x) as f32,
                y - 0.5,
                a.x.max(b.x) as f32,
                y + 0.5,
            ));
        } else if dx <= 1.2 && dy >= 12.0 {
            let x = ((a.x + b.x) * 0.5) as f32;
            self.record_rule(PageRect::new(
                x - 0.5,
                a.y.min(b.y) as f32,
                x + 0.5,
                a.y.max(b.y) as f32,
            ));
        }
    }
}

impl Device<'_> for StructuredCollector {
    fn draw_path(&mut self, path: &BezPath, props: DrawProps<'_>, draw_mode: &DrawMode) {
        if matches!(draw_mode, DrawMode::Invisible) || self.rules.len() >= 2048 {
            return;
        }
        let mut cur: Option<Point> = None;
        let mut sub_start: Option<Point> = None;
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        let mut has_curve = false;

        for el in path.elements() {
            match *el {
                PathEl::MoveTo(p) => {
                    let tp = props.transform * p;
                    cur = Some(tp);
                    sub_start = Some(tp);
                    update_bbox(tp, &mut min_x, &mut min_y, &mut max_x, &mut max_y);
                }
                PathEl::LineTo(p) => {
                    let tp = props.transform * p;
                    if let Some(prev) = cur {
                        self.push_segment_if_axis_aligned(prev, tp, draw_mode);
                    }
                    cur = Some(tp);
                    update_bbox(tp, &mut min_x, &mut min_y, &mut max_x, &mut max_y);
                }
                PathEl::ClosePath => {
                    if let (Some(prev), Some(start)) = (cur, sub_start) {
                        self.push_segment_if_axis_aligned(prev, start, draw_mode);
                    }
                    cur = sub_start;
                }
                PathEl::QuadTo(_, _) | PathEl::CurveTo(_, _, _) => has_curve = true,
            }
        }

        if !has_curve
            && matches!(draw_mode, DrawMode::Fill(_) | DrawMode::FillAndStroke(_, _))
            && min_x.is_finite()
            && max_x.is_finite()
        {
            self.record_rule(PageRect::new(
                min_x as f32,
                min_y as f32,
                max_x as f32,
                max_y as f32,
            ));
        }
    }

    fn push_clip_path(&mut self, _: &ClipPath) {}

    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'_>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
    }

    fn draw_glyph_run(
        &mut self,
        glyph_run: &GlyphRun<'_, '_>,
        props: DrawProps<'_>,
        draw_mode: &DrawMode,
    ) {
        // Keep `DrawMode::Invisible` (`3 Tr`) so searchable OCR layers are extracted!
        let color_rgb = if matches!(draw_mode, DrawMode::Invisible) {
            [0, 0, 0]
        } else {
            match &props.paint {
                Paint::Color(c) => {
                    let rgba = c.to_rgba().to_rgba8();
                    [rgba[0], rgba[1], rgba[2]]
                }
                Paint::Pattern(_) => [0, 0, 0],
            }
        };
        let stroke_bold = matches!(draw_mode, DrawMode::FillAndStroke(_, _));
        let base_dir = match glyph_run.writing_mode() {
            WritingMode::Horizontal => WritingDirection::Horizontal,
            WritingMode::Vertical => WritingDirection::Vertical,
        };

        for positioned in glyph_run.glyphs() {
            let text_str = match positioned.as_unicode() {
                Some(BfString::Char(c)) => c.to_string(),
                Some(BfString::String(s)) => s,
                None => continue,
            };
            if text_str.is_empty() || text_str.chars().all(char::is_control) {
                continue;
            }

            let (advance_units, font_flags) = match &**positioned {
                Glyph::Outline(g) => (
                    g.advance_width().unwrap_or(600.0).clamp(120.0, 2000.0),
                    self.font_flags_for(g),
                ),
                Glyph::Type3(g) => (
                    g.advance_width().unwrap_or(600.0).clamp(120.0, 2000.0),
                    CachedFontFlags {
                        bold: false,
                        italic: false,
                        monospace: false,
                    },
                ),
            };

            let combined = props.transform * positioned.transform();
            let p_bl = combined * Point::new(0.0, 0.0);
            let p_br = combined * Point::new(f64::from(advance_units), 0.0);
            let p_tl = combined * Point::new(0.0, 880.0);
            let p_tr = combined * Point::new(f64::from(advance_units), 880.0);
            let p_desc = combined * Point::new(0.0, -180.0);
            let xs = [p_bl.x, p_br.x, p_tl.x, p_tr.x, p_desc.x];
            let ys = [p_bl.y, p_br.y, p_tl.y, p_tr.y, p_desc.y];
            if !xs.iter().chain(ys.iter()).all(|v| v.is_finite()) {
                continue;
            }
            let x0 = xs.iter().copied().fold(f64::INFINITY, f64::min) as f32;
            let x1 = xs.iter().copied().fold(f64::NEG_INFINITY, f64::max) as f32;
            let y0 = ys.iter().copied().fold(f64::INFINITY, f64::min) as f32;
            let y1 = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max) as f32;
            let font_size_pt =
                ((p_tl.x - p_bl.x).hypot(p_tl.y - p_bl.y) as f32 / 0.88).clamp(2.0, 512.0);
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

            let style = SpanStyle {
                bold: font_flags.bold || stroke_bold,
                italic: font_flags.italic,
                monospace: font_flags.monospace,
                font_size_pt,
                color_rgb,
            };

            let chars: Vec<char> = text_str.chars().filter(|c| !c.is_control()).collect();
            let count = chars.len();
            if count == 0 {
                continue;
            }
            let step_w = (x1 - x0).max(0.5) / count as f32;
            let step_h = (y1 - y0).max(0.5) / count as f32;
            for (idx, ch) in chars.into_iter().enumerate() {
                let rect = if direction == WritingDirection::Vertical {
                    let cy0 = y0 + step_h * idx as f32;
                    PageRect::new(x0, cy0, x1, cy0 + step_h)
                } else {
                    let cx0 = x0 + step_w * idx as f32;
                    PageRect::new(cx0, y0, cx0 + step_w, y1)
                };
                self.glyphs.push(StyledGlyph {
                    ch,
                    rect,
                    baseline_x: p_bl.x as f32,
                    baseline_y: p_bl.y as f32,
                    style,
                    direction,
                    rotation_deg,
                });
            }
        }
    }

    fn draw_image(&mut self, image: Image<'_, '_>, props: ImageDrawProps<'_>) {
        self.has_images = true;
        let iw = image.width();
        let ih = image.height();
        let w = f64::from(iw.max(1));
        let h = f64::from(ih.max(1));
        let corners = [
            props.transform * Point::new(0.0, 0.0),
            props.transform * Point::new(w, 0.0),
            props.transform * Point::new(w, h),
            props.transform * Point::new(0.0, h),
        ];
        if !corners.iter().all(|p| p.x.is_finite() && p.y.is_finite()) {
            return;
        }
        let x0 = corners.iter().map(|p| p.x).fold(f64::INFINITY, f64::min) as f32;
        let y0 = corners.iter().map(|p| p.y).fold(f64::INFINITY, f64::min) as f32;
        let x1 = corners
            .iter()
            .map(|p| p.x)
            .fold(f64::NEG_INFINITY, f64::max) as f32;
        let y1 = corners
            .iter()
            .map(|p| p.y)
            .fold(f64::NEG_INFINITY, f64::max) as f32;
        let rect = PageRect::new(
            x0.clamp(self.page_bounds.x0, self.page_bounds.x1),
            y0.clamp(self.page_bounds.y0, self.page_bounds.y1),
            x1.clamp(self.page_bounds.x0, self.page_bounds.x1),
            y1.clamp(self.page_bounds.y0, self.page_bounds.y1),
        );
        self.image_area += rect.area();

        if !self.extract_images
            || self.images.len() >= MAX_IMAGES_PER_PAGE
            || rect.width() < 16.0
            || rect.height() < 16.0
            || iw < 8
            || ih < 8
        {
            return;
        }

        // Pre-validate declared dimensions BEFORE decoding to block raster decompression bombs.
        let declared_pixels = u64::from(iw).saturating_mul(u64::from(ih));
        let declared_rgb_bytes = (declared_pixels as usize).saturating_mul(3);
        let remaining_bytes = MAX_PAGE_IMAGE_BYTES.saturating_sub(self.image_bytes_used);
        if declared_pixels > self.max_pixels || declared_rgb_bytes > remaining_bytes {
            return;
        }

        if let Image::Raster(raster) = image {
            let max_pixels = self.max_pixels;
            let mut extracted: Option<ExtractedImage> = None;
            raster.with_rgba(
                |img, alpha| {
                    let dw = img.width();
                    let dh = img.height();
                    let pixel_count = u64::from(dw).saturating_mul(u64::from(dh));
                    let rgb_len = (pixel_count as usize).saturating_mul(3);
                    if dw < 8 || dh < 8 || pixel_count > max_pixels || rgb_len > remaining_bytes {
                        return;
                    }
                    let rgb = decode_image_to_rgb(img, alpha);
                    if rgb.len() == rgb_len {
                        extracted = Some(ExtractedImage {
                            rect,
                            width: dw,
                            height: dh,
                            rgb,
                        });
                    }
                },
                None,
            );
            if let Some(ext) = extracted {
                self.image_bytes_used = self.image_bytes_used.saturating_add(ext.rgb.len());
                self.images.push(ext);
            }
        }
    }

    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}
}

fn update_bbox(p: Point, min_x: &mut f64, min_y: &mut f64, max_x: &mut f64, max_y: &mut f64) {
    if p.x.is_finite() && p.y.is_finite() {
        *min_x = min_x.min(p.x);
        *min_y = min_y.min(p.y);
        *max_x = max_x.max(p.x);
        *max_y = max_y.max(p.y);
    }
}

fn decode_image_to_rgb(img: ImageData, alpha: Option<LumaData>) -> Vec<u8> {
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
