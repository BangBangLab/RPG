//! `hayro_interpret::Device` implementation extracting positioned Unicode glyphs
//! and image coverage for a single PDF page without loading the whole file.

use crate::error::TextError;
use crate::layout::{RawGlyph, assemble_lines};
use hayro_cmap::{BfString, WritingMode};
use hayro_interpret::font::{Glyph, GlyphRun};
use hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
    InterpreterCache, InterpreterSettings, RenderContent, SoftMask, interpret_page,
};
use kurbo::{Affine, BezPath, Point, Rect};
use rpg_model::{PageIndex, PageRect, PageTextLayer, TextSource, WritingDirection};
use rpg_pdf::PdfDocument;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

/// Extract normalized [`PageTextLayer`] for a single page lazily via `hayro-interpret`.
pub fn extract_page_text(doc: &PdfDocument, page: PageIndex) -> Result<PageTextLayer, TextError> {
    let metrics = doc.page_metrics(page)?;
    let pdf = doc.syntax();
    let Some(raw_page) = pdf.pages().get(page.as_usize()) else {
        return Err(TextError::Pdf(rpg_pdf::PdfError::PageOutOfRange {
            page,
            total: doc.page_count(),
        }));
    };

    let (glyphs, has_images, image_area) = catch_unwind(AssertUnwindSafe(|| {
        let settings = InterpreterSettings {
            render_content: RenderContent::PAGE,
            cmap_resolver: Arc::new(hayro_cmap::load_embedded),
            ..InterpreterSettings::default()
        };
        let cache = InterpreterCache::new();
        let init = raw_page.initial_transform(true);
        let [a, b, c, d, e, f] = init.as_coeffs();
        let initial_transform = Affine::new([a, b, c, d, e, f]);
        let target = Rect::new(
            0.0,
            0.0,
            f64::from(metrics.width_pt.max(1.0)),
            f64::from(metrics.height_pt.max(1.0)),
        );
        let mut context = Context::new(initial_transform, target, &cache, pdf.xref(), settings);
        let mut collector = TextCollectorDevice {
            page_bounds: PageRect::new(0.0, 0.0, metrics.width_pt, metrics.height_pt),
            glyphs: Vec::new(),
            has_images: false,
            image_area: 0.0,
        };
        interpret_page(raw_page, &mut context, &mut collector);
        (collector.glyphs, collector.has_images, collector.image_area)
    }))
    .map_err(|_| TextError::PagePanic(page))?;

    let page_area = (metrics.width_pt * metrics.height_pt).max(1.0);
    let image_coverage = (image_area / page_area).clamp(0.0, 1.0);
    let lines = assemble_lines(glyphs);

    Ok(PageTextLayer {
        page,
        source: TextSource::Native,
        lines,
        has_images,
        image_coverage,
    })
}

struct TextCollectorDevice {
    page_bounds: PageRect,
    glyphs: Vec<RawGlyph>,
    has_images: bool,
    image_area: f32,
}

impl Device<'_> for TextCollectorDevice {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'_>, _: &DrawMode) {}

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

    fn draw_glyph_run(&mut self, glyph_run: &GlyphRun<'_, '_>, props: DrawProps<'_>, _: &DrawMode) {
        let direction = match glyph_run.writing_mode() {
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

            let advance_units = match &**positioned {
                Glyph::Outline(g) => g.advance_width().unwrap_or(600.0),
                Glyph::Type3(g) => g.advance_width().unwrap_or(600.0),
            }
            .clamp(120.0, 2000.0);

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
            let (eff_direction, rotation_deg) = if direction == WritingDirection::Vertical {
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

            let chars: Vec<char> = text_str.chars().filter(|c| !c.is_control()).collect();
            let count = chars.len();
            if count == 0 {
                continue;
            }

            let step_w = (x1 - x0).max(0.5) / count as f32;
            let step_h = (y1 - y0).max(0.5) / count as f32;
            for (idx, ch) in chars.into_iter().enumerate() {
                let rect = if eff_direction == WritingDirection::Vertical {
                    let cy0 = y0 + step_h * idx as f32;
                    PageRect::new(x0, cy0, x1, cy0 + step_h)
                } else {
                    let cx0 = x0 + step_w * idx as f32;
                    PageRect::new(cx0, y0, cx0 + step_w, y1)
                };
                self.glyphs.push(RawGlyph {
                    ch,
                    rect,
                    baseline_x: p_bl.x as f32,
                    baseline_y: p_bl.y as f32,
                    font_size_pt,
                    direction: eff_direction,
                    rotation_deg,
                });
            }
        }
    }

    fn draw_image(&mut self, image: Image<'_, '_>, props: ImageDrawProps<'_>) {
        self.has_images = true;
        let w = f64::from(image.width().max(1));
        let h = f64::from(image.height().max(1));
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
        let clamped = PageRect::new(
            x0.clamp(self.page_bounds.x0, self.page_bounds.x1),
            y0.clamp(self.page_bounds.y0, self.page_bounds.y1),
            x1.clamp(self.page_bounds.x0, self.page_bounds.x1),
            y1.clamp(self.page_bounds.y0, self.page_bounds.y1),
        );
        self.image_area += clamped.area();
    }

    fn pop_clip(&mut self) {}

    fn pop_transparency_group(&mut self) {}
}
