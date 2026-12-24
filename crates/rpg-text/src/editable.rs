//! Lazy Acrobat-style page content inspector turning a [`StructuredPage`] into
//! rich-text editable paragraph blocks (preserving mixed inline styles, real font
//! families, soft-wrap reflow, tight per-line strip rects, and exact first-line
//! baselines) and manipulable embedded image objects.

use crate::editable_layout::{
    LineSegment, build_rich_runs_with_reflow, can_merge_segments, segment_lines,
};
use crate::error::TextError;
use crate::structured::{ExtractedImage, PageRule, extract_page_structured};
use rpg_model::{
    ContentEditId, EditableImage, EditableTextBlock, PageIndex, PageRect, ResourceLimits,
    TextAlign, TextBlockStyle,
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

/// Complete editable snapshot of one PDF page's native rich-text blocks and images.
#[derive(Debug, Clone)]
pub struct EditablePageSnapshot {
    /// Zero-based page index.
    pub page: PageIndex,
    /// Logical rich-text paragraph blocks detected on this page.
    pub text_blocks: Vec<EditableTextBlock>,
    /// Embedded images detected on this page with RGB previews.
    pub images: Vec<EditableImagePreview>,
}

/// Lazily inspect `page` into editable rich-text paragraph blocks and image objects.
pub fn extract_editable_page(
    doc: &PdfDocument,
    page: PageIndex,
    limits: &ResourceLimits,
) -> Result<EditablePageSnapshot, TextError> {
    let structured = extract_page_structured(doc, page, true, limits)?;
    let placements = list_page_image_placements(doc, page).unwrap_or_default();

    let id_base = (u64::from(page.0) + 1) << 20;
    let segments = segment_lines(&structured.lines, &structured.rules);
    let text_blocks = group_segments_into_blocks(
        page,
        &segments,
        &structured.rules,
        &structured.images,
        structured.width_pt,
        id_base,
    );
    let images = pair_images(page, structured.images, &placements, id_base + 0x8_0000);

    Ok(EditablePageSnapshot {
        page,
        text_blocks,
        images,
    })
}

fn group_segments_into_blocks(
    page: PageIndex,
    segments: &[LineSegment],
    rules: &[PageRule],
    images: &[ExtractedImage],
    page_w: f32,
    id_base: u64,
) -> Vec<EditableTextBlock> {
    let mut h_rules: Vec<PageRect> = rules
        .iter()
        .filter(|r| r.is_horizontal)
        .map(|r| r.rect)
        .collect();
    h_rules.sort_by(|a, b| a.y0.total_cmp(&b.y0));

    // Maintain open column groups so interleaved 2-column lines group per-column without mixing.
    let mut open_groups: Vec<Vec<&LineSegment>> = Vec::new();
    let mut closed_groups: Vec<Vec<&LineSegment>> = Vec::new();

    for seg in segments {
        let best_idx = open_groups
            .iter()
            .enumerate()
            .filter(|(_, grp)| {
                grp.last()
                    .is_some_and(|prev| can_merge_segments(prev, seg, &h_rules))
            })
            .min_by(|(_, a), (_, b)| {
                let da = (a.last().map_or(0.0, |l| l.rect.x0) - seg.rect.x0).abs();
                let db = (b.last().map_or(0.0, |l| l.rect.x0) - seg.rect.x0).abs();
                da.total_cmp(&db)
            })
            .map(|(idx, _)| idx);

        if let Some(idx) = best_idx {
            open_groups[idx].push(seg);
        } else {
            open_groups.push(vec![seg]);
        }

        // Flush finished groups far above the current baseline to keep open_groups tiny.
        let cur_y = seg.rect.y0;
        let mut i = 0;
        while i < open_groups.len() {
            let stale = open_groups[i]
                .last()
                .is_some_and(|last| cur_y - last.rect.y1 > last.font_size_pt * 1.5);
            if stale {
                closed_groups.push(open_groups.remove(i));
            } else {
                i += 1;
            }
        }
    }
    closed_groups.extend(open_groups);
    closed_groups.sort_by(|a, b| {
        let ra = a.first().map_or(0.0, |l| l.rect.y0);
        let rb = b.first().map_or(0.0, |l| l.rect.y0);
        ra.total_cmp(&rb).then_with(|| {
            let xa = a.first().map_or(0.0, |l| l.rect.x0);
            let xb = b.first().map_or(0.0, |l| l.rect.x0);
            xa.total_cmp(&xb)
        })
    });

    let mut blocks: Vec<EditableTextBlock> = closed_groups
        .into_iter()
        .enumerate()
        .map(|(i, grp)| {
            finalize_block(
                page,
                &grp,
                rules,
                images,
                page_w,
                ContentEditId(id_base + i as u64 + 1),
            )
        })
        .collect();

    expand_single_line_widths(&mut blocks, page_w);
    blocks
}

fn finalize_block(
    page: PageIndex,
    lines: &[&LineSegment],
    rules: &[PageRule],
    images: &[ExtractedImage],
    page_w: f32,
    id: ContentEditId,
) -> EditableTextBlock {
    let mut rect = lines[0].rect;
    for l in &lines[1..] {
        rect = rect.union(l.rect);
    }
    let orig_line_rects: Vec<PageRect> = lines.iter().map(|l| l.rect).collect();
    let first_baseline_y = Some(lines[0].baseline_y);

    let runs = build_rich_runs_with_reflow(lines, rect, lines[0].font_size_pt.clamp(6.0, 144.0));

    let mut block = EditableTextBlock {
        id,
        page,
        rect,
        orig_rect: Some(rect),
        text: String::new(),
        style: TextBlockStyle::default(),
        runs,
        first_baseline_y,
        first_line_indent_pt: 0.0,
        orig_line_rects,
        has_embedded_non_text: detect_embedded_non_text(rect, rules, images),
        deleted: false,
    };
    block.sync_from_runs();

    let fs = block.style.font_size_pt.max(6.0);
    let line_height_ratio = if lines.len() >= 2 {
        let step =
            (lines[lines.len() - 1].baseline_y - lines[0].baseline_y) / (lines.len() - 1) as f32;
        (step / fs).clamp(1.05, 2.2)
    } else {
        1.25
    };
    block.style.line_height_ratio = line_height_ratio;
    block.style.align = infer_alignment(lines, rect, page_w);

    if lines.len() >= 2 && block.style.align != TextAlign::Center {
        let body_left = lines[1..]
            .iter()
            .map(|l| l.rect.x0)
            .fold(f32::INFINITY, f32::min);
        let indent = lines[0].rect.x0 - body_left;
        if indent > fs * 0.6 && indent < fs * 4.5 {
            block.first_line_indent_pt = indent;
        }
    }
    block
}

fn detect_embedded_non_text(rect: PageRect, rules: &[PageRule], images: &[ExtractedImage]) -> bool {
    let inner = PageRect::new(
        rect.x0 + 2.0,
        rect.y0 + 2.0,
        (rect.x1 - 2.0).max(rect.x0 + 2.0),
        (rect.y1 - 2.0).max(rect.y0 + 2.0),
    );
    let has_inner_rule = rules.iter().any(|r| {
        r.rect.x0 >= inner.x0
            && r.rect.x1 <= inner.x1
            && r.rect.y0 >= inner.y0
            && r.rect.y1 <= inner.y1
            && r.rect.width().max(r.rect.height()) <= rect.width() * 0.85
    });
    let has_small_img = images.iter().any(|im| {
        im.rect.intersects(inner)
            && im.rect.width() <= rect.width() * 0.45
            && im.rect.height() <= rect.height() * 0.8
    });
    has_inner_rule || has_small_img
}

fn expand_single_line_widths(blocks: &mut [EditableTextBlock], page_w: f32) {
    // `blocks` is sorted by `y0`; collect tight rects for fast local window scanning.
    let tight_rects: Vec<PageRect> = blocks.iter().map(|b| b.rect).collect();
    for (idx, block) in blocks.iter_mut().enumerate() {
        if block.orig_line_rects.len() > 1 || block.text.contains('\n') {
            continue;
        }
        let fs = block.style.font_size_pt;
        // Respect symmetric page margins for left-half single-line blocks so banners/headings
        // don't protrude into the right margin.
        let base_right_cap = if block.rect.x0 < page_w * 0.5 && block.rect.x0 > 24.0 {
            (page_w - block.rect.x0).max(block.rect.x1)
        } else {
            (page_w - 24.0).max(block.rect.x1)
        };
        let mut same_row_right_limit = base_right_cap;
        let mut same_row_left_limit = 24.0f32.min(block.rect.x0);

        // Scan only neighboring blocks whose y-ranges can overlap (`tight_rects` sorted by `y0`).
        let mut j = idx;
        while j > 0 {
            j -= 1;
            let other = tight_rects[j];
            if block.rect.y0 - other.y0 > 180.0 && other.y1 <= block.rect.y0 {
                break;
            }
            if other.y0 < block.rect.y1 && other.y1 > block.rect.y0 {
                if other.x0 > block.rect.x1 {
                    same_row_right_limit = same_row_right_limit.min(other.x0 - 8.0);
                } else if other.x1 < block.rect.x0 {
                    same_row_left_limit = same_row_left_limit.max(other.x1 + 8.0);
                }
            }
        }
        for other in &tight_rects[(idx + 1)..] {
            if other.y0 >= block.rect.y1 {
                break;
            }
            if other.y1 > block.rect.y0 {
                if other.x0 > block.rect.x1 {
                    same_row_right_limit = same_row_right_limit.min(other.x0 - 8.0);
                } else if other.x1 < block.rect.x0 {
                    same_row_left_limit = same_row_left_limit.max(other.x1 + 8.0);
                }
            }
        }

        let extra = (block.rect.width() * 0.35).max(fs * 3.0);
        match block.style.align {
            TextAlign::Left | TextAlign::Justify => {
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
}

fn infer_alignment(lines: &[&LineSegment], block_rect: PageRect, page_w: f32) -> TextAlign {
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
    let right_spread_all = lines
        .iter()
        .map(|l| (l.rect.x1 - block_rect.x1).abs())
        .fold(0.0f32, f32::max);
    let mid = (block_rect.x0 + block_rect.x1) * 0.5;
    let center_spread = lines
        .iter()
        .map(|l| ((l.rect.x0 + l.rect.x1) * 0.5 - mid).abs())
        .fold(0.0f32, f32::max);

    // Check Justify: non-final lines align tightly on BOTH left and right edges.
    if lines.len() >= 3 {
        let non_final = &lines[..lines.len() - 1];
        let body_left_spread = non_final[1..]
            .iter()
            .map(|l| (l.rect.x0 - block_rect.x0).abs())
            .fold(0.0f32, f32::max);
        let non_final_right_spread = non_final
            .iter()
            .map(|l| (l.rect.x1 - block_rect.x1).abs())
            .fold(0.0f32, f32::max);
        if body_left_spread <= 3.5 && non_final_right_spread <= 4.0 && block_rect.width() > 140.0 {
            return TextAlign::Justify;
        }
    }

    if center_spread < left_spread * 0.5 && center_spread < 6.0 {
        TextAlign::Center
    } else if right_spread_all < left_spread * 0.5 && right_spread_all < 4.0 && left_spread > 8.0 {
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
