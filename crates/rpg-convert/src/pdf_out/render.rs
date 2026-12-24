//! `krilla 0.8.2` + `krilla-svg 0.8.1` PDF emission backend.

use crate::error::ConvertError;
use crate::ir::{DocumentIr, IrAsset};
use crate::pdf_out::CreateOptions;
use crate::pdf_out::fonts::PdfFontBank;
use crate::pdf_out::layout::{LaidOutDoc, OutlineEntry, PageOp};
use crate::pdf_out::pdfa_doc::{
    build_krilla_pdfa_document, encode_opaque_rgb_png, jpeg_is_cmyk, rasterize_svg_opaque_png,
    sanitize_pdfa_text,
};
use krilla::action::LinkAction;
use krilla::annotation::{Annotation, LinkAnnotation, Target};
use krilla::color::rgb;
use krilla::destination::XyzDestination;
use krilla::geom::{PathBuilder, Point, Rect, Size, Transform};
use krilla::image::Image;
use krilla::outline::{Outline, OutlineNode};
use krilla::page::PageSettings;
use krilla::paint::{Fill, Stroke};
use krilla::surface::Surface;
use krilla::text::TextDirection;
use krilla_svg::{SurfaceExt, SvgSettings};
use rpg_model::{JobToken, PdfALevel};

/// Serialize a paginated [`LaidOutDoc`] into PDF bytes via `krilla`.
pub(crate) fn emit_pdf_bytes(
    laid_out: &LaidOutDoc,
    ir: &DocumentIr,
    fonts: &PdfFontBank,
    opts: &CreateOptions,
    token: &JobToken,
) -> Result<Vec<u8>, ConvertError> {
    let mut doc = build_krilla_pdfa_document(
        opts.pdfa_level,
        ir.meta.title.as_deref(),
        ir.meta.author.as_deref(),
        &opts.pdfa_attachments,
    )?;

    if !laid_out.outlines.is_empty() {
        doc.set_outline(build_outline(&laid_out.outlines));
    }

    let settings = PageSettings::from_wh(laid_out.page_w, laid_out.page_h)
        .ok_or_else(|| ConvertError::Format("invalid PDF page dimensions".into()))?;
    let total_pages = laid_out.pages.len();
    let pdfa_level = opts.pdfa_level;

    for (page_idx, ops) in laid_out.pages.iter().enumerate() {
        token.check()?;
        let mut page = doc.start_page_with(settings.clone());

        // Add link annotations before starting the drawing surface.
        for op in ops {
            if let PageOp::LinkRect { x, y, w, h, url } = op
                && let Some(rect) = Rect::from_xywh(*x, *y, *w, *h)
            {
                let target = Target::Action(LinkAction::new(url.clone()).into());
                page.add_annotation(Annotation::new_link(
                    LinkAnnotation::new(rect, target),
                    Some(url.clone()),
                ));
            }
        }

        let mut surface = page.surface();
        for op in ops {
            draw_op(&mut surface, op, &ir.assets, fonts, pdfa_level);
        }

        if opts.page_numbers && total_pages > 1 {
            draw_page_number(&mut surface, laid_out, fonts, page_idx, total_pages);
        }

        surface.finish();
        page.finish();
    }

    doc.finish()
        .map_err(|e| ConvertError::Format(format!("krilla PDF serialization failed: {e:?}")))
}

fn fill_rgb([r, g, b]: [u8; 3]) -> Option<Fill> {
    Some(Fill {
        paint: rgb::Color::new(r, g, b).into(),
        ..Default::default()
    })
}

fn stroke_rgb([r, g, b]: [u8; 3], width: f32) -> Option<Stroke> {
    Some(Stroke {
        paint: rgb::Color::new(r, g, b).into(),
        width,
        ..Default::default()
    })
}

#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
fn draw_op(
    surface: &mut Surface<'_>,
    op: &PageOp,
    assets: &[IrAsset],
    fonts: &PdfFontBank,
    pdfa_level: Option<PdfALevel>,
) {
    match op {
        PageOp::FillRect { x, y, w, h, rgb } => {
            if let Some(rect) = Rect::from_xywh(*x, *y, *w, *h) {
                let mut pb = PathBuilder::new();
                pb.push_rect(rect);
                if let Some(path) = pb.finish() {
                    surface.set_stroke(None);
                    surface.set_fill(fill_rgb(*rgb));
                    surface.draw_path(&path);
                }
            }
        }
        PageOp::StrokeRect {
            x,
            y,
            w,
            h,
            rgb,
            line_w,
        } => {
            if let Some(rect) = Rect::from_xywh(*x, *y, *w, *h) {
                let mut pb = PathBuilder::new();
                pb.push_rect(rect);
                if let Some(path) = pb.finish() {
                    surface.set_fill(None);
                    surface.set_stroke(stroke_rgb(*rgb, *line_w));
                    surface.draw_path(&path);
                }
            }
        }
        PageOp::Line {
            x0,
            y0,
            x1,
            y1,
            rgb,
            line_w,
        } => {
            let mut pb = PathBuilder::new();
            pb.move_to(*x0, *y0);
            pb.line_to(*x1, *y1);
            if let Some(path) = pb.finish() {
                surface.set_fill(None);
                surface.set_stroke(stroke_rgb(*rgb, *line_w));
                surface.draw_path(&path);
            }
        }
        PageOp::TextRun {
            x,
            y,
            text,
            face,
            size_pt,
            italic,
            rgb,
        } => {
            surface.set_stroke(None);
            surface.set_fill(fill_rgb(*rgb));
            let font = fonts.krilla_font(*face);
            let sanitized;
            let text_to_draw = if pdfa_level.is_some() {
                sanitized = sanitize_pdfa_text(text, fonts, *face);
                if sanitized.is_empty() {
                    return;
                }
                sanitized.as_str()
            } else {
                text.as_str()
            };
            if *italic {
                surface.push_transform(&Transform::from_row(1.0, 0.0, -0.18, 1.0, *x, *y));
                surface.draw_text(
                    Point::from_xy(0.0, 0.0),
                    font,
                    *size_pt,
                    text_to_draw,
                    false,
                    TextDirection::Auto,
                );
                surface.pop();
            } else {
                surface.draw_text(
                    Point::from_xy(*x, *y),
                    font,
                    *size_pt,
                    text_to_draw,
                    false,
                    TextDirection::Auto,
                );
            }
        }
        PageOp::Image {
            asset_idx,
            x,
            y,
            w,
            h,
        } => {
            if let Some(asset) = assets.get(*asset_idx)
                && let Some(size) = Size::from_wh(*w, *h)
            {
                draw_asset(surface, asset, *x, *y, size, pdfa_level);
            }
        }
        PageOp::LinkRect { .. } => {}
    }
}

pub(crate) fn draw_asset(
    surface: &mut Surface<'_>,
    asset: &IrAsset,
    x: f32,
    y: f32,
    size: Size,
    pdfa_level: Option<PdfALevel>,
) {
    surface.push_transform(&Transform::from_translate(x, y));
    if asset.mime == "image/svg+xml" {
        if let Ok(tree) =
            resvg::usvg::Tree::from_data(&asset.bytes, &crate::svg_util::safe_usvg_options())
        {
            if pdfa_level.is_some_and(|l| !l.allows_transparency()) {
                // Flatten SVG onto opaque white RGB PNG for PDF/A-1b (transparency forbidden).
                if let Some(png) = rasterize_svg_opaque_png(&tree, size.width(), size.height())
                    && let Ok(img) = Image::from_png(png.into(), false)
                {
                    surface.draw_image(img, size);
                }
            } else {
                let _ = surface.draw_svg(&tree, size, SvgSettings::default());
            }
        }
    } else if let Some(img) = decode_krilla_image(asset, pdfa_level) {
        surface.draw_image(img, size);
    }
    surface.pop();
}

fn decode_krilla_image(asset: &IrAsset, pdfa_level: Option<PdfALevel>) -> Option<Image> {
    let interpolate = pdfa_level.is_none();
    let forbid_alpha = pdfa_level.is_some_and(|l| !l.allows_transparency());
    let forbid_cmyk = pdfa_level.is_some();
    if !forbid_alpha {
        let data: krilla::Data = asset.bytes.clone().into();
        let fast = match asset.mime.as_str() {
            "image/png" => Image::from_png(data, interpolate).ok(),
            "image/jpeg" if !forbid_cmyk || !jpeg_is_cmyk(&asset.bytes) => {
                Image::from_jpeg(data, interpolate).ok()
            }
            "image/webp" => Image::from_webp(data, interpolate).ok(),
            _ => None,
        };
        if fast.is_some() {
            return fast;
        }
    }
    let dyn_img = image::load_from_memory(&asset.bytes).ok()?;
    let rgba = dyn_img.to_rgba8();
    if pdfa_level.is_some() {
        let png = encode_opaque_rgb_png(rgba.as_raw(), rgba.width(), rgba.height()).ok()?;
        return Image::from_png(png.into(), false).ok();
    }
    Some(Image::from_rgba8(
        rgba.to_vec(),
        rgba.width(),
        rgba.height(),
    ))
}

fn draw_page_number(
    surface: &mut Surface<'_>,
    doc: &LaidOutDoc,
    fonts: &PdfFontBank,
    idx: usize,
    total: usize,
) {
    let label = format!("{} / {total}", idx + 1);
    let size = 8.5f32;
    let w = fonts.measure_str(&label, false, false, size);
    let x = (doc.page_w - w) * 0.5;
    let y = doc.page_h - doc.margin_pt * 0.45;
    surface.set_stroke(None);
    surface.set_fill(fill_rgb([120, 130, 145]));
    surface.draw_text(
        Point::from_xy(x, y),
        fonts.krilla_font(fonts.body_face()),
        size,
        &label,
        false,
        TextDirection::Auto,
    );
}

fn build_outline(entries: &[OutlineEntry]) -> Outline {
    // Build nested outline hierarchy respecting heading levels (H1 -> H2 -> H3 ...).
    let mut root_nodes: Vec<OutlineNode> = Vec::new();
    let mut stack: Vec<(u8, OutlineNode)> = Vec::new();

    for entry in entries {
        let dest = XyzDestination::new(entry.page_index, Point::from_xy(0.0, entry.y_pt));
        let node = OutlineNode::new(entry.title.clone(), dest).with_open(entry.level <= 2);
        while let Some(&(top_lvl, _)) = stack.last() {
            if top_lvl >= entry.level {
                if let Some((_, finished)) = stack.pop() {
                    if let Some((_, parent)) = stack.last_mut() {
                        parent.push_child(finished);
                    } else {
                        root_nodes.push(finished);
                    }
                }
            } else {
                break;
            }
        }
        stack.push((entry.level, node));
    }

    while let Some((_, finished)) = stack.pop() {
        if let Some((_, parent)) = stack.last_mut() {
            parent.push_child(finished);
        } else {
            root_nodes.push(finished);
        }
    }

    let mut outline = Outline::new();
    for node in root_nodes {
        outline.push_child(node);
    }
    outline
}
