//! Lazy Acrobat-style page content inspector turning a [`StructuredPage`] into
//! editable text paragraph blocks and manipulable embedded image objects.
//!
//! Only invoked on demand when the user opens a page in direct-edit mode, so it
//! adds zero overhead to document open, scrolling, or full-text search.

use crate::error::TextError;
use crate::structured::{ExtractedImage, StyledLine, extract_page_structured};
use rpg_model::{
    AnnotColor, ContentEditId, EditableImage, EditableTextBlock, PageIndex, PageRect,
    ResourceLimits, TextAlign, TextBlockStyle, TextFontFamily,
};
use rpg_pdf::{PdfDocument, list_page_image_placements};

/// Preview raster paired with an [`EditableImage`] for live canvas display during editing.
#[derive(Debug, Clone)]
pub struct EditableImagePreview {
    /// Editable image metadata & PDF XObject reference.
    pub image: EditableImage,
    /// Decoded preview width in pixels.
    pub width_px: u32,
    /// Decoded preview height in pixels.
    pub height_px: u32,
    /// Packed RGB8 preview pixels (`width_px * height_px * 3`).
    pub rgb: Vec<u8>,
}

/// Complete editable snapshot of one PDF page's native text blocks and images.
#[derive(Debug, Clone)]
pub struct EditablePageSnapshot {
    /// Zero-based page index.
    pub page: PageIndex,
    /// Logical paragraph text blocks detected on this page.
    pub text_blocks: Vec<EditableTextBlock>,
    /// Embedded images detected on this page with RGB previews.
    pub images: Vec<EditableImagePreview>,
}

/// Lazily inspect `page` into editable paragraph blocks and image objects.
pub fn extract_editable_page(
    doc: &PdfDocument,
    page: PageIndex,
    limits: &ResourceLimits,
) -> Result<EditablePageSnapshot, TextError> {
    let structured = extract_page_structured(doc, page, true, limits)?;
    let placements = list_page_image_placements(doc, page).unwrap_or_default();

    let id_base = (u64::from(page.0) + 1) << 20;
    let text_blocks =
        group_lines_into_blocks(page, &structured.lines, structured.width_pt, id_base);
    let images = pair_images(page, structured.images, &placements, id_base + 0x8_0000);

    Ok(EditablePageSnapshot {
        page,
        text_blocks,
        images,
    })
}

fn group_lines_into_blocks(
    page: PageIndex,
    lines: &[StyledLine],
    page_w: f32,
    id_base: u64,
) -> Vec<EditableTextBlock> {
    let mut blocks: Vec<EditableTextBlock> = Vec::new();
    let mut current: Vec<&StyledLine> = Vec::new();

    for line in lines {
        if line.is_vertical || line.plain_text().trim().is_empty() {
            continue;
        }
        let should_merge = current
            .last()
            .is_some_and(|prev| can_merge_lines(prev, line));
        if should_merge {
            current.push(line);
        } else {
            if !current.is_empty() {
                blocks.push(finalize_block(
                    page,
                    &current,
                    page_w,
                    ContentEditId(id_base + blocks.len() as u64 + 1),
                ));
                current.clear();
            }
            current.push(line);
        }
    }
    if !current.is_empty() {
        blocks.push(finalize_block(
            page,
            &current,
            page_w,
            ContentEditId(id_base + blocks.len() as u64 + 1),
        ));
    }

    // Give single-line blocks comfortable Acrobat-like editing width when no sibling sits beside them,
    // expanding symmetrically for centered headings and leftward for right-aligned blocks,
    // while keeping `orig_rect` strictly tight for ghost-free content-stream stripping.
    let tight_rects: Vec<PageRect> = blocks.iter().map(|b| b.rect).collect();
    for (idx, block) in blocks.iter_mut().enumerate() {
        if block.text.contains('\n') {
            continue;
        }
        let fs = block.style.font_size_pt;
        let same_row_right_limit = tight_rects
            .iter()
            .enumerate()
            .filter(|&(j, other)| {
                j != idx
                    && other.x0 > block.rect.x1
                    && other.y0 < block.rect.y1
                    && other.y1 > block.rect.y0
            })
            .map(|(_, other)| other.x0 - 8.0)
            .fold((page_w - 24.0).max(block.rect.x1), f32::min);
        let same_row_left_limit = tight_rects
            .iter()
            .enumerate()
            .filter(|&(j, other)| {
                j != idx
                    && other.x1 < block.rect.x0
                    && other.y0 < block.rect.y1
                    && other.y1 > block.rect.y0
            })
            .map(|(_, other)| other.x1 + 8.0)
            .fold(24.0f32.min(block.rect.x0), f32::max);

        let extra = (block.rect.width() * 0.35).max(fs * 3.0);
        match block.style.align {
            TextAlign::Left => {
                block.rect.x1 = (block.rect.x1 + extra)
                    .min(same_row_right_limit)
                    .max(block.rect.x1);
            }
            TextAlign::Right => {
                block.rect.x0 = (block.rect.x0 - extra)
                    .max(same_row_left_limit)
                    .min(block.rect.x0);
            }
            TextAlign::Center => {
                let half = (extra * 0.5)
                    .min((block.rect.x0 - same_row_left_limit).max(0.0))
                    .min((same_row_right_limit - block.rect.x1).max(0.0));
                block.rect.x0 -= half;
                block.rect.x1 += half;
            }
        }
    }
    blocks
}

fn can_merge_lines(prev: &StyledLine, next: &StyledLine) -> bool {
    let fs = prev.font_size_pt.max(next.font_size_pt).max(6.0);
    // Font sizes must be visually close to stay in the same paragraph.
    if (prev.font_size_pt - next.font_size_pt).abs() > (fs * 0.22).max(1.5) {
        return false;
    }
    // Check vertical proximity (must sit right below the previous line, not a new paragraph).
    let dy = next.rect.y0 - prev.rect.y1;
    if dy < -fs * 0.35 || dy > fs * 0.85 {
        return false;
    }
    // Must overlap horizontally or share left margin / center alignment.
    let left_close = (prev.rect.x0 - next.rect.x0).abs() <= fs * 2.2;
    let center_close = ((prev.rect.x0 + prev.rect.x1) * 0.5 - (next.rect.x0 + next.rect.x1) * 0.5)
        .abs()
        <= fs * 1.6;
    if !left_close && !center_close {
        return false;
    }
    // Avoid merging separate table cells that sit on the same row.
    if (next.baseline_y - prev.baseline_y).abs() < fs * 0.55 {
        return false;
    }
    let p_bold = dominant_bold(prev);
    let n_bold = dominant_bold(next);
    p_bold == n_bold
}

fn dominant_bold(line: &StyledLine) -> bool {
    let mut bold_chars = 0usize;
    let mut total_chars = 0usize;
    for s in &line.spans {
        let len = s.text.chars().filter(|c| !c.is_whitespace()).count();
        total_chars += len;
        if s.style.bold {
            bold_chars += len;
        }
    }
    total_chars > 0 && bold_chars * 2 >= total_chars
}

fn finalize_block(
    page: PageIndex,
    lines: &[&StyledLine],
    page_w: f32,
    id: ContentEditId,
) -> EditableTextBlock {
    let mut rect = lines[0].rect;
    for l in &lines[1..] {
        rect = rect.union(l.rect);
    }
    let mut bold_w = 0usize;
    let mut italic_w = 0usize;
    let mut mono_w = 0usize;
    let mut total_w = 0usize;
    let mut color = [0u8, 0, 0];
    let mut max_span_chars = 0usize;
    let mut weighted_size = 0.0f32;

    for l in lines {
        for s in &l.spans {
            let n = s.text.chars().filter(|c| !c.is_whitespace()).count();
            if n == 0 {
                continue;
            }
            total_w += n;
            weighted_size += s.style.font_size_pt * n as f32;
            if s.style.bold {
                bold_w += n;
            }
            if s.style.italic {
                italic_w += n;
            }
            if s.style.monospace {
                mono_w += n;
            }
            if n > max_span_chars {
                max_span_chars = n;
                color = s.style.color_rgb;
            }
        }
    }

    let font_size_pt = if total_w > 0 {
        (weighted_size / total_w as f32).clamp(6.0, 144.0)
    } else {
        lines[0].font_size_pt.clamp(6.0, 144.0)
    };
    let line_height_ratio = if lines.len() >= 2 {
        let step =
            (lines[lines.len() - 1].baseline_y - lines[0].baseline_y) / (lines.len() - 1) as f32;
        (step / font_size_pt.max(1.0)).clamp(1.05, 2.2)
    } else {
        1.25
    };

    let align = infer_alignment(lines, rect, page_w);
    let text = lines
        .iter()
        .map(|l| l.plain_text())
        .collect::<Vec<_>>()
        .join("\n");

    let style = TextBlockStyle {
        family: if mono_w * 2 >= total_w.max(1) {
            TextFontFamily::Mono
        } else {
            TextFontFamily::Sans
        },
        font_size_pt,
        bold: bold_w * 2 >= total_w.max(1),
        italic: italic_w * 2 >= total_w.max(1),
        color: AnnotColor::rgba(color[0], color[1], color[2], 255),
        align,
        line_height_ratio,
    };

    EditableTextBlock {
        id,
        page,
        rect,
        orig_rect: Some(rect),
        text,
        style,
        deleted: false,
    }
}

fn infer_alignment(lines: &[&StyledLine], block_rect: PageRect, page_w: f32) -> TextAlign {
    if lines.len() == 1 {
        let center_x = (block_rect.x0 + block_rect.x1) * 0.5;
        if page_w > 100.0
            && block_rect.width() < page_w * 0.72
            && (center_x - page_w * 0.5).abs() < page_w * 0.06
        {
            return TextAlign::Center;
        }
        return TextAlign::Left;
    }
    let left_spread = lines
        .iter()
        .map(|l| (l.rect.x0 - block_rect.x0).abs())
        .fold(0.0f32, f32::max);
    let right_spread = lines
        .iter()
        .map(|l| (l.rect.x1 - block_rect.x1).abs())
        .fold(0.0f32, f32::max);
    let mid = (block_rect.x0 + block_rect.x1) * 0.5;
    let center_spread = lines
        .iter()
        .map(|l| ((l.rect.x0 + l.rect.x1) * 0.5 - mid).abs())
        .fold(0.0f32, f32::max);

    if center_spread < left_spread * 0.5 && center_spread < 6.0 {
        TextAlign::Center
    } else if right_spread < left_spread * 0.5 && right_spread < 4.0 && left_spread > 8.0 {
        TextAlign::Right
    } else {
        TextAlign::Left
    }
}

fn pair_images(
    page: PageIndex,
    extracted: Vec<ExtractedImage>,
    placements: &[rpg_pdf::PageImagePlacement],
    id_base: u64,
) -> Vec<EditableImagePreview> {
    let mut used_placement = vec![false; placements.len()];
    let mut out = Vec::with_capacity(extracted.len());

    for (idx, img) in extracted.into_iter().enumerate() {
        if img.rect.width() < 4.0 || img.rect.height() < 4.0 {
            continue;
        }
        let best_idx = placements
            .iter()
            .enumerate()
            .filter(|(pi, _)| !used_placement[*pi])
            .map(|(pi, pl)| (pi, rect_iou(img.rect, pl.rect)))
            .filter(|&(_, iou)| iou > 0.25)
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(pi, _)| pi);

        let xobj_name = best_idx.map(|pi| {
            used_placement[pi] = true;
            placements[pi].xobj_name.clone()
        });
        out.push(EditableImagePreview {
            image: EditableImage {
                id: ContentEditId(id_base + idx as u64 + 1),
                page,
                rect: img.rect,
                orig_rect: Some(img.rect),
                orig_xobj_name: xobj_name,
                replacement_bytes: None,
                rotation_deg: 0,
                opacity: 1.0,
                deleted: false,
            },
            width_px: img.width,
            height_px: img.height,
            rgb: img.rgb,
        });
    }
    out
}

fn rect_iou(a: PageRect, b: PageRect) -> f32 {
    let ix0 = a.x0.max(b.x0);
    let iy0 = a.y0.max(b.y0);
    let ix1 = a.x1.min(b.x1);
    let iy1 = a.y1.min(b.y1);
    let ia = (ix1 - ix0).max(0.0) * (iy1 - iy0).max(0.0);
    if ia <= 0.0 {
        return 0.0;
    }
    let union = (a.width() * a.height() + b.width() * b.height() - ia).max(1e-4);
    ia / union
}
