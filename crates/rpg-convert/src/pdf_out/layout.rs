//! Pagination and display-list layout engine turning [`DocumentIr`] into positioned PDF pages.

use crate::error::ConvertError;
use crate::ir::{ColumnAlign, DocumentIr, IrBlock, IrInline, inlines_plain_text};
use crate::pdf_out::fonts::{FaceId, PdfFontBank};
use crate::pdf_out::wrap::LineSeg;
use rpg_model::JobToken;

/// A single positioned drawing primitive on a laid-out PDF page (top-down point coordinates).
#[derive(Debug, Clone)]
pub(crate) enum PageOp {
    /// Filled solid rectangle `(x, y, w, h, rgb)`.
    FillRect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        rgb: [u8; 3],
    },
    /// Stroked hairline border rectangle `(x, y, w, h, rgb, width)`.
    StrokeRect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        rgb: [u8; 3],
        line_w: f32,
    },
    /// Horizontal divider line.
    Line {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        rgb: [u8; 3],
        line_w: f32,
    },
    /// Single-face text run drawn at baseline `(x, y)`.
    TextRun {
        x: f32,
        y: f32,
        text: String,
        face: FaceId,
        size_pt: f32,
        italic: bool,
        rgb: [u8; 3],
    },
    /// Clickable external URI link annotation rectangle `(x, y, w, h, url)`.
    LinkRect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        url: String,
    },
    /// Placed image referencing `DocumentIr::assets[asset_idx]`.
    Image {
        asset_idx: usize,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
    },
}

/// Bookmark entry extracted from heading blocks during pagination.
#[derive(Debug, Clone)]
pub(crate) struct OutlineEntry {
    pub level: u8,
    pub title: String,
    pub page_index: usize,
    pub y_pt: f32,
}

/// Complete paginated layout output ready for `krilla` emission.
pub(crate) struct LaidOutDoc {
    pub page_w: f32,
    pub page_h: f32,
    pub margin_pt: f32,
    pub pages: Vec<Vec<PageOp>>,
    pub outlines: Vec<OutlineEntry>,
}

/// Layout configuration passed into [`paginate_ir`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct LayoutSpec {
    pub page_w: f32,
    pub page_h: f32,
    pub margin_pt: f32,
    pub body_pt: f32,
}

pub(crate) const INK_BODY: [u8; 3] = [28, 34, 43];
const INK_HEADING: [u8; 3] = [17, 24, 39];
pub(crate) const INK_LINK: [u8; 3] = [37, 99, 235];
const INK_MUTED: [u8; 3] = [100, 116, 139];
const BG_CODE: [u8; 3] = [244, 246, 249];
pub(crate) const BG_THEAD: [u8; 3] = [241, 245, 249];
pub(crate) const BORDER_LIGHT: [u8; 3] = [203, 213, 225];
const ACCENT_QUOTE: [u8; 3] = [59, 130, 246];

/// Paginate `ir` using true glyph advance measurements from `fonts`.
pub(crate) fn paginate_ir(
    ir: &DocumentIr,
    fonts: &PdfFontBank,
    spec: LayoutSpec,
    token: &JobToken,
) -> Result<LaidOutDoc, ConvertError> {
    let mut ctx = Paginator {
        fonts,
        spec,
        pages: vec![Vec::new()],
        outlines: Vec::new(),
        cursor_y: spec.margin_pt,
    };
    let content_w = (spec.page_w - spec.margin_pt * 2.0).max(72.0);
    for block in &ir.blocks {
        token.check()?;
        ctx.place_block(block, ir, spec.margin_pt, content_w, false, token)?;
    }
    Ok(LaidOutDoc {
        page_w: spec.page_w,
        page_h: spec.page_h,
        margin_pt: spec.margin_pt,
        pages: ctx.pages,
        outlines: ctx.outlines,
    })
}

pub(crate) struct Paginator<'a> {
    pub(crate) fonts: &'a PdfFontBank,
    pub(crate) spec: LayoutSpec,
    pages: Vec<Vec<PageOp>>,
    outlines: Vec<OutlineEntry>,
    pub(crate) cursor_y: f32,
}

impl Paginator<'_> {
    pub(crate) fn bottom_y(&self) -> f32 {
        self.spec.page_h - self.spec.margin_pt
    }

    pub(crate) fn current_ops(&mut self) -> &mut Vec<PageOp> {
        let idx = self.pages.len().saturating_sub(1);
        &mut self.pages[idx]
    }

    pub(crate) fn new_page(&mut self) {
        self.pages.push(Vec::new());
        self.cursor_y = self.spec.margin_pt;
    }

    pub(crate) fn ensure_space(&mut self, needed: f32) {
        if self.cursor_y + needed > self.bottom_y() && self.cursor_y > self.spec.margin_pt + 1.0 {
            self.new_page();
        }
    }

    #[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
    fn place_block(
        &mut self,
        block: &IrBlock,
        ir: &DocumentIr,
        x: f32,
        width: f32,
        in_quote: bool,
        token: &JobToken,
    ) -> Result<(), ConvertError> {
        token.check()?;
        match block {
            IrBlock::Heading { level, inlines } => {
                let scale = match (*level).clamp(1, 6) {
                    1 => 1.80,
                    2 => 1.45,
                    3 => 1.22,
                    4 => 1.08,
                    _ => 1.02,
                };
                let size_pt = self.spec.body_pt * scale;
                let lead = size_pt * 1.35;
                let before = if self.cursor_y > self.spec.margin_pt + 2.0 {
                    size_pt * 0.65
                } else {
                    0.0
                };
                // Keep-with-next guard: reserve room for heading + at least 1 body line.
                self.ensure_space(before + lead + self.spec.body_pt * 1.8);
                // Only add top spacing if still mid-page (never add extra gap at top of a new page).
                if self.cursor_y > self.spec.margin_pt + 2.0 {
                    self.cursor_y += before;
                }
                let title = inlines_plain_text(inlines).trim().to_owned();
                if !title.is_empty() {
                    self.outlines.push(OutlineEntry {
                        level: *level,
                        title,
                        page_index: self.pages.len().saturating_sub(1),
                        y_pt: self.cursor_y,
                    });
                }
                let bold_runs: Vec<IrInline> = inlines
                    .iter()
                    .cloned()
                    .map(|mut r| {
                        r.bold = true;
                        if r.color_rgb.is_none() {
                            r.color_rgb = Some(INK_HEADING);
                        }
                        r
                    })
                    .collect();
                self.draw_wrapped_inlines(&bold_runs, x, width, size_pt, lead, ColumnAlign::Left);
                if *level == 1 {
                    let rule_y = self.cursor_y + 2.0;
                    self.current_ops().push(PageOp::Line {
                        x0: x,
                        y0: rule_y,
                        x1: x + width,
                        y1: rule_y,
                        rgb: BORDER_LIGHT,
                        line_w: 0.7,
                    });
                    self.cursor_y += 6.0;
                }
                self.cursor_y += 4.0;
            }
            IrBlock::Paragraph(inlines) => {
                let size_pt = self.spec.body_pt;
                let lead = size_pt * 1.48;
                let runs = if in_quote {
                    inlines
                        .iter()
                        .cloned()
                        .map(|mut r| {
                            if r.color_rgb.is_none() {
                                r.color_rgb = Some(INK_MUTED);
                            }
                            r
                        })
                        .collect()
                } else {
                    inlines.clone()
                };
                self.draw_wrapped_inlines(&runs, x, width, size_pt, lead, ColumnAlign::Left);
                self.cursor_y += size_pt * 0.55;
            }
            IrBlock::List {
                ordered,
                start,
                items,
            } => {
                let size_pt = self.spec.body_pt;
                let lead = size_pt * 1.45;
                for (idx, item_blocks) in items.iter().enumerate() {
                    token.check()?;
                    let marker = if *ordered {
                        format!("{}.", start.saturating_add(idx as u64))
                    } else {
                        "•".to_owned()
                    };
                    let marker_w = self.fonts.measure_str(&marker, false, false, size_pt);
                    let indent = (marker_w + 8.0).max(18.0);
                    // Reserve space before placing marker so it never strands orphaned at page bottom.
                    self.ensure_space(lead * 1.2);
                    let marker_y = self.cursor_y + size_pt * 0.85;
                    self.emit_styled_line(
                        &[LineSeg {
                            text: marker,
                            bold: false,
                            italic: false,
                            code: false,
                            strike: false,
                            link: None,
                            rgb: INK_BODY,
                            width: marker_w,
                        }],
                        x + 2.0,
                        marker_y,
                        size_pt,
                    );
                    if item_blocks.is_empty() {
                        self.cursor_y += lead;
                    } else {
                        for child in item_blocks {
                            self.place_block(
                                child,
                                ir,
                                x + indent,
                                (width - indent).max(48.0),
                                in_quote,
                                token,
                            )?;
                        }
                    }
                }
                self.cursor_y += 3.0;
            }
            IrBlock::CodeBlock { code, .. } => {
                let size_pt = (self.spec.body_pt * 0.86).max(8.0);
                let lead = size_pt * 1.4;
                let pad = 7.0;
                let inner_w = (width - pad * 2.0).max(48.0);
                let mut wrapped: Vec<String> = Vec::new();
                for raw_line in code.lines() {
                    wrapped.extend(self.wrap_mono_line(raw_line, inner_w, size_pt));
                }
                if wrapped.is_empty() {
                    wrapped.push(String::new());
                }
                let mut start = 0usize;
                while start < wrapped.len() {
                    token.check()?;
                    let avail = self.bottom_y() - self.cursor_y - pad * 2.0;
                    let raw_lines = (avail / lead).floor().max(0.0) as usize;
                    if raw_lines == 0 && self.cursor_y > self.spec.margin_pt + 1.0 {
                        self.new_page();
                        continue;
                    }
                    let max_lines = raw_lines.max(1);
                    let end = (start + max_lines).min(wrapped.len());
                    let chunk = &wrapped[start..end];
                    let box_h = chunk.len() as f32 * lead + pad * 2.0;
                    let top_y = self.cursor_y;
                    self.current_ops().push(PageOp::FillRect {
                        x,
                        y: top_y,
                        w: width,
                        h: box_h,
                        rgb: BG_CODE,
                    });
                    self.current_ops().push(PageOp::StrokeRect {
                        x,
                        y: top_y,
                        w: width,
                        h: box_h,
                        rgb: BORDER_LIGHT,
                        line_w: 0.5,
                    });
                    let mut ly = top_y + pad;
                    for line_str in chunk {
                        self.emit_styled_line(
                            &[LineSeg {
                                text: line_str.clone(),
                                bold: false,
                                italic: false,
                                code: true,
                                strike: false,
                                link: None,
                                rgb: INK_BODY,
                                width: self.fonts.measure_str(line_str, false, true, size_pt),
                            }],
                            x + pad,
                            ly + size_pt * 0.85,
                            size_pt,
                        );
                        ly += lead;
                    }
                    self.cursor_y = top_y + box_h + 6.0;
                    start = end;
                    if start < wrapped.len() {
                        self.new_page();
                    }
                }
            }
            IrBlock::BlockQuote(children) => {
                let indent = 12.0;
                let start_page = self.pages.len().saturating_sub(1);
                let start_y = self.cursor_y;
                for child in children {
                    self.place_block(
                        child,
                        ir,
                        x + indent,
                        (width - indent).max(48.0),
                        true,
                        token,
                    )?;
                }
                let end_page = self.pages.len().saturating_sub(1);
                for p in start_page..=end_page {
                    let y0 = if p == start_page {
                        start_y
                    } else {
                        self.spec.margin_pt
                    };
                    let y1 = if p == end_page {
                        self.cursor_y - 3.0
                    } else {
                        self.bottom_y()
                    };
                    if y1 > y0 + 2.0 {
                        self.pages[p].push(PageOp::FillRect {
                            x,
                            y: y0,
                            w: 3.0,
                            h: (y1 - y0).max(6.0),
                            rgb: ACCENT_QUOTE,
                        });
                    }
                }
            }
            IrBlock::Table(table) => self.place_table(table, x, width, token)?,
            IrBlock::Image {
                asset_idx,
                width_pt,
                ..
            } => {
                if let Some(asset) = ir.assets.get(*asset_idx) {
                    let natural_w = asset.width.max(1) as f32 * 0.75;
                    let natural_h = asset.height.max(1) as f32 * 0.75;
                    let target_w = width_pt.unwrap_or(natural_w).min(width).max(24.0);
                    let mut target_h = target_w * (natural_h / natural_w.max(1.0));
                    let max_h = (self.spec.page_h - self.spec.margin_pt * 2.0) * 0.82;
                    let mut final_w = target_w;
                    if target_h > max_h {
                        let shrink = max_h / target_h;
                        target_h = max_h;
                        final_w *= shrink;
                    }
                    self.ensure_space(target_h + 8.0);
                    let draw_x = x + (width - final_w) * 0.5;
                    let draw_y = self.cursor_y;
                    self.current_ops().push(PageOp::Image {
                        asset_idx: *asset_idx,
                        x: draw_x,
                        y: draw_y,
                        w: final_w,
                        h: target_h,
                    });
                    self.cursor_y += target_h + 10.0;
                }
            }
            IrBlock::Rule => {
                self.ensure_space(12.0);
                let y = self.cursor_y + 5.0;
                self.current_ops().push(PageOp::Line {
                    x0: x,
                    y0: y,
                    x1: x + width,
                    y1: y,
                    rgb: BORDER_LIGHT,
                    line_w: 0.75,
                });
                self.cursor_y += 12.0;
            }
            IrBlock::PageBreak => {
                if self.cursor_y > self.spec.margin_pt + 2.0 {
                    self.new_page();
                }
            }
        }
        Ok(())
    }
}
