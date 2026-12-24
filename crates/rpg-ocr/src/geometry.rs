//! Map `qppocr` per-line and per-character pixel quads into normalized display
//! `PageTextLayer` geometry in logical reading order.

use qppocr::OcrResult;
use rpg_model::{
    CharBox, PageIndex, PageRect, PageTextLayer, TextLine, TextSource, WritingDirection,
};

/// Convert raw [`OcrResult`] pixel polygons into a unified [`PageTextLayer`] and mean confidence.
#[must_use]
pub fn ocr_result_to_layer(
    page: PageIndex,
    result: &OcrResult,
    scale: f32,
    min_confidence: f32,
) -> (PageTextLayer, f32) {
    ocr_result_to_layer_xy(page, result, scale, scale, min_confidence)
}

/// Convert raw [`OcrResult`] pixel polygons using independent X/Y pixels-per-point scales.
#[must_use]
pub fn ocr_result_to_layer_xy(
    page: PageIndex,
    result: &OcrResult,
    scale_x: f32,
    scale_y: f32,
    min_confidence: f32,
) -> (PageTextLayer, f32) {
    let inv_x = if scale_x > 0.0 { 1.0 / scale_x } else { 1.0 };
    let inv_y = if scale_y > 0.0 { 1.0 / scale_y } else { 1.0 };
    let mut lines = Vec::with_capacity(result.lines.len());
    let mut conf_sum = 0.0f32;
    let mut conf_count = 0usize;

    for raw in &result.lines {
        let trimmed = raw.text.trim();
        let conf = raw.confidence;
        if trimmed.is_empty() || !conf.is_finite() || conf < min_confidence {
            continue;
        }
        let line_rect = quad_to_page_rect(raw.pts, inv_x, inv_y);
        if line_rect.width() < 0.5 || line_rect.height() < 0.5 {
            continue;
        }

        let direction =
            if line_rect.height() > line_rect.width() * 1.6 && trimmed.chars().count() > 2 {
                WritingDirection::Vertical
            } else {
                WritingDirection::Horizontal
            };

        let chars = build_char_boxes(raw, line_rect, direction, inv_x, inv_y, conf);
        if chars.is_empty() {
            continue;
        }
        let text: String = chars.iter().map(|c| c.ch).collect();
        let font_size_pt = match direction {
            WritingDirection::Horizontal => line_rect.height().clamp(4.0, 256.0),
            WritingDirection::Vertical => line_rect.width().clamp(4.0, 256.0),
        };

        conf_sum += conf;
        conf_count += 1;
        lines.push(TextLine {
            text,
            rect: line_rect,
            chars,
            font_size_pt,
            direction,
            rotation_deg: raw.rotation as u16,
            confidence: Some(conf),
        });
    }

    // Sort into natural top-to-bottom, left-to-right reading order.
    lines.sort_by(|a, b| {
        let row_tol = a.font_size_pt.min(b.font_size_pt) * 0.45;
        if (a.rect.y0 - b.rect.y0).abs() <= row_tol {
            a.rect.x0.total_cmp(&b.rect.x0)
        } else {
            a.rect.y0.total_cmp(&b.rect.y0)
        }
    });

    let mean_conf = if conf_count > 0 {
        conf_sum / conf_count as f32
    } else {
        0.0
    };

    let layer = PageTextLayer {
        page,
        source: TextSource::Ocr,
        lines,
        has_images: true,
        image_coverage: 1.0,
    };
    (layer, mean_conf)
}

fn build_char_boxes(
    raw: &qppocr::TextLine,
    line_rect: PageRect,
    direction: WritingDirection,
    inv_x: f32,
    inv_y: f32,
    conf: f32,
) -> Vec<CharBox> {
    let raw_chars: Vec<char> = raw.text.chars().collect();
    if !raw.chars.is_empty() && raw.chars.len() == raw_chars.len() {
        let mut out = Vec::with_capacity(raw.chars.len());
        for (span, ch) in raw.chars.iter().zip(raw_chars) {
            if ch.is_control() {
                continue;
            }
            let rect = quad_to_page_rect(span.pts, inv_x, inv_y);
            out.push(CharBox {
                ch,
                rect,
                confidence: Some(conf),
            });
        }
        // Trim leading/trailing whitespace consistently with trimmed line text.
        while out.first().is_some_and(|c| c.ch.is_whitespace()) {
            out.remove(0);
        }
        while out.last().is_some_and(|c| c.ch.is_whitespace()) {
            out.pop();
        }
        if !out.is_empty() {
            return out;
        }
    }

    // Proportional fallback when detector does not supply matching per-character spans.
    let kept: Vec<char> = raw
        .text
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    let n = kept.len();
    if n == 0 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(n);
    for (i, ch) in kept.into_iter().enumerate() {
        let t0 = i as f32 / n as f32;
        let t1 = (i + 1) as f32 / n as f32;
        let rect = match direction {
            WritingDirection::Horizontal => PageRect::new(
                line_rect.x0 + line_rect.width() * t0,
                line_rect.y0,
                line_rect.x0 + line_rect.width() * t1,
                line_rect.y1,
            ),
            WritingDirection::Vertical => PageRect::new(
                line_rect.x0,
                line_rect.y0 + line_rect.height() * t0,
                line_rect.x1,
                line_rect.y0 + line_rect.height() * t1,
            ),
        };
        out.push(CharBox {
            ch,
            rect,
            confidence: Some(conf),
        });
    }
    out
}

fn quad_to_page_rect(pts: [[f32; 2]; 4], inv_x: f32, inv_y: f32) -> PageRect {
    let x0 = pts.iter().map(|p| p[0]).fold(f32::INFINITY, f32::min) * inv_x;
    let y0 = pts.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min) * inv_y;
    let x1 = pts.iter().map(|p| p[0]).fold(f32::NEG_INFINITY, f32::max) * inv_x;
    let y1 = pts.iter().map(|p| p[1]).fold(f32::NEG_INFINITY, f32::max) * inv_y;
    PageRect::new(x0, y0, x1, y1)
}
