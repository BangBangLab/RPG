//! `hayro_interpret::Device` collector capturing styled glyphs aligned with
//! `StreamTextOpMeta` PDF `/Resources /Font` metadata (family, weight, italic,
//! base font, `Tc`, `Ts`, `3 Tr` OCR flag), vector rules, and bounded embedded images.

use super::collector_util::{
    compute_glyph_geom, decode_image_to_rgb, emit_char_glyphs, update_bbox,
};
use super::{ExtractedImage, PageRule, SpanStyle};
use hayro_cmap::{BfString, WritingMode};
use hayro_interpret::font::{Glyph, GlyphRun, OutlineGlyph};
use hayro_interpret::{
    BlendMode, ClipPath, Device, DrawMode, DrawProps, Image, ImageDrawProps, Paint, SoftMask,
};
use kurbo::{BezPath, PathEl, Point};
use rpg_model::{PageRect, TextFontFamily, WritingDirection};
use rpg_pdf::StreamTextOpMeta;
use std::collections::HashMap;

/// Maximum number of embedded raster images extracted per page.
const MAX_IMAGES_PER_PAGE: usize = 32;
/// Maximum raw RGB byte budget per page for extracted images (16 MiB).
const MAX_PAGE_IMAGE_BYTES: usize = 16 * 1024 * 1024;
/// Maximum structured glyphs collected per page (malformed PDF DoS guard).
const MAX_PAGE_GLYPHS: usize = 200_000;

#[derive(Clone, Copy)]
pub(super) struct CachedFontFlags {
    pub family: TextFontFamily,
    pub weight: u16,
    pub bold: bool,
    pub italic: bool,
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

pub(super) struct StructuredCollector<'m> {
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
    pub op_metas: &'m [StreamTextOpMeta],
}

impl StructuredCollector<'_> {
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
            let weight = fd.weight.unwrap_or(400).clamp(100, 900) as u16;
            let bold = weight >= 600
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
            let family = if monospace {
                TextFontFamily::Mono
            } else if lower.contains("serif")
                || lower.contains("times")
                || lower.contains("song")
                || lower.contains("simsun")
                || lower.contains("garamond")
                || lower.contains("georgia")
                || lower.contains("ming")
            {
                TextFontFamily::Serif
            } else {
                TextFontFamily::Sans
            };
            CachedFontFlags {
                family,
                weight: if bold && weight < 600 { 700 } else { weight },
                bold,
                italic,
            }
        } else {
            CachedFontFlags {
                family: TextFontFamily::Sans,
                weight: 400,
                bold: false,
                italic: false,
            }
        };
        self.font_style_cache.insert(key, flags);
        flags
    }

    fn match_stream_meta(
        &mut self,
        glyph_rect: PageRect,
        baseline_y: f32,
        font_size_pt: f32,
        invisible_draw: bool,
    ) -> Option<&StreamTextOpMeta> {
        let tol_y = (font_size_pt * 0.65).max(4.0);
        let gx = (glyph_rect.x0 + glyph_rect.x1) * 0.5;
        // `self.op_metas` is sorted by `(is_invisible_ocr, baseline_pt.y)`, narrowing search
        // strictly to the single baseline band in O(log M + ops_on_line).
        let lo = self.op_metas.partition_point(|m| {
            (m.is_invisible_ocr, m.baseline_pt.y) < (invisible_draw, baseline_y - tol_y)
        });
        let mut best: Option<(u8, f32, usize)> = None;
        for (offset, m) in self.op_metas[lo..].iter().enumerate() {
            if m.is_invisible_ocr != invisible_draw || m.baseline_pt.y > baseline_y + tol_y {
                break;
            }
            let dy = (m.baseline_pt.y - baseline_y).abs();
            if (m.font_size_pt - font_size_pt).abs() > font_size_pt.max(m.font_size_pt) * 0.55 {
                continue;
            }
            let (tier, score) = if gx >= m.rect.x0 - 1.5 && gx <= m.rect.x1 + 1.5 {
                (0u8, dy * 6.0 + (gx - m.rect.x0).max(0.0) * 0.05)
            } else {
                let dx = if gx < m.rect.x0 {
                    m.rect.x0 - gx
                } else {
                    gx - m.rect.x1
                };
                if dx > (font_size_pt * 8.0).max(60.0) {
                    continue;
                }
                (1u8, dy * 4.0 + dx)
            };
            if best.is_none_or(|(bt, bs, _)| (tier, score) < (bt, bs)) {
                best = Some((tier, score, lo + offset));
            }
        }
        let idx = best.map(|(_, _, i)| i)?;
        self.op_metas.get(idx)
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

    fn build_glyph_style(
        &mut self,
        flags: CachedFontFlags,
        stroke_bold: bool,
        invisible_draw: bool,
        color_rgb: [u8; 3],
        geom: &super::collector_util::GlyphGeom,
    ) -> SpanStyle {
        let meta = self.match_stream_meta(
            geom.rect,
            geom.baseline_y,
            geom.font_size_pt,
            invisible_draw,
        );
        let family = meta.map_or(flags.family, |m| {
            if !m.font.base_font.is_empty() || m.font.family != TextFontFamily::Sans {
                m.font.family
            } else {
                flags.family
            }
        });
        let weight = meta.map_or(flags.weight, |m| m.font.weight.max(flags.weight));
        let bold = weight >= 600 || flags.bold || stroke_bold;
        let italic = flags.italic || meta.is_some_and(|m| m.font.italic);
        let source_font_key = meta
            .filter(|m| !m.font.from_form_xobject && !m.font.resource_key.is_empty())
            .map(|m| m.font.resource_key.clone());
        let source_base_font = meta
            .filter(|m| !m.font.base_font.is_empty())
            .map(|m| m.font.base_font.clone());
        SpanStyle {
            family,
            weight: if bold && weight < 600 { 700 } else { weight },
            bold,
            italic,
            monospace: family == TextFontFamily::Mono,
            font_size_pt: geom.font_size_pt,
            color_rgb,
            source_font_key,
            source_base_font,
            char_spacing_pt: meta.map_or(0.0, |m| m.char_spacing_pt),
            baseline_shift_pt: meta.map_or(0.0, |m| m.baseline_shift_pt),
            is_invisible_ocr: invisible_draw || meta.is_some_and(|m| m.is_invisible_ocr),
        }
    }
}

impl Device<'_> for StructuredCollector<'_> {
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
        let invisible_draw = matches!(draw_mode, DrawMode::Invisible);
        let color_rgb = if invisible_draw {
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
            if self.glyphs.len() >= MAX_PAGE_GLYPHS {
                break;
            }
            let text_str = match positioned.as_unicode() {
                Some(BfString::Char(c)) => c.to_string(),
                Some(BfString::String(s)) => s,
                None => continue,
            };
            let chars: Vec<char> = text_str.chars().filter(|c| !c.is_control()).collect();
            if chars.is_empty() {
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
                        family: TextFontFamily::Sans,
                        weight: 400,
                        bold: false,
                        italic: false,
                    },
                ),
            };
            let Some(geom) = compute_glyph_geom(
                props.transform * positioned.transform(),
                advance_units,
                base_dir,
            ) else {
                continue;
            };
            let style =
                self.build_glyph_style(font_flags, stroke_bold, invisible_draw, color_rgb, &geom);
            emit_char_glyphs(&mut self.glyphs, &chars, geom, style);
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
