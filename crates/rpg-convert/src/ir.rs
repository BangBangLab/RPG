//! Unified format-neutral Document Intermediate Representation (`DocumentIr`).
//!
//! Every input reader (PDF, Markdown, HTML, DOCX, CSV/XLSX/ODS) produces a
//! `DocumentIr`, and every output writer (Markdown, HTML, DOCX, TXT, CSV/XLSX,
//! or `krilla` PDF) consumes a `DocumentIr` without knowing the source format.

/// Complete format-independent document payload.
#[derive(Debug, Clone, Default)]
pub struct DocumentIr {
    /// Document-level metadata.
    pub meta: IrMeta,
    /// Ordered sequence of block-level elements.
    pub blocks: Vec<IrBlock>,
    /// Embedded binary assets (images/SVGs) referenced by index from [`IrBlock::Image`].
    pub assets: Vec<IrAsset>,
}

impl DocumentIr {
    /// Collect all tables present anywhere in this document (top-level and inside quotes/lists).
    #[must_use]
    pub fn collect_tables(&self) -> Vec<&IrTable> {
        let mut out = Vec::new();
        collect_tables_rec(&self.blocks, &mut out);
        out
    }

    /// Extract plain readable text across all blocks.
    #[must_use]
    pub fn plain_text(&self) -> String {
        let mut out = String::new();
        for block in &self.blocks {
            block.append_plain_text(&mut out);
        }
        out
    }
}

fn collect_tables_rec<'a>(blocks: &'a [IrBlock], out: &mut Vec<&'a IrTable>) {
    for block in blocks {
        match block {
            IrBlock::Table(t) => out.push(t),
            IrBlock::BlockQuote(children) => collect_tables_rec(children, out),
            IrBlock::List { items, .. } => {
                for item in items {
                    collect_tables_rec(item, out);
                }
            }
            _ => {}
        }
    }
}

/// Format-neutral document metadata.
#[derive(Debug, Clone, Default)]
pub struct IrMeta {
    /// Document title (if known).
    pub title: Option<String>,
    /// Document author (if known).
    pub author: Option<String>,
    /// Optional subject or description.
    pub subject: Option<String>,
    /// Original page count when extracted from a PDF.
    pub source_pages: usize,
}

/// Block-level semantic node inside [`DocumentIr`].
#[derive(Debug, Clone)]
pub enum IrBlock {
    /// Section heading (`level` clamped to `1..=6`).
    Heading {
        /// Heading level (`1` = top-level title, `6` = smallest).
        level: u8,
        /// Inline styled runs inside the heading.
        inlines: Vec<IrInline>,
    },
    /// Normal paragraph of inline runs.
    Paragraph(Vec<IrInline>),
    /// Unordered or ordered list of nested block items.
    List {
        /// `true` for numbered lists, `false` for bulleted lists.
        ordered: bool,
        /// Starting ordinal for ordered lists (typically `1`).
        start: u64,
        /// List items, each containing one or more blocks.
        items: Vec<Vec<IrBlock>>,
    },
    /// Monospace preformatted code block.
    CodeBlock {
        /// Optional language fence hint (e.g., `"rust"`).
        lang: Option<String>,
        /// Raw code text.
        code: String,
    },
    /// Indented block quotation.
    BlockQuote(Vec<IrBlock>),
    /// Structured 2D data table.
    Table(IrTable),
    /// Block-level raster or vector figure referencing [`DocumentIr::assets`].
    Image {
        /// Index into [`DocumentIr::assets`].
        asset_idx: usize,
        /// Alternative text / caption.
        alt: String,
        /// Optional preferred display width in PDF points.
        width_pt: Option<f32>,
    },
    /// Horizontal thematic divider.
    Rule,
    /// Explicit page boundary (emitted between PDF pages or DOCX page breaks).
    PageBreak,
}

impl IrBlock {
    fn append_plain_text(&self, out: &mut String) {
        match self {
            Self::Heading { inlines, .. } | Self::Paragraph(inlines) => {
                append_inlines_plain(inlines, out);
                out.push('\n');
            }
            Self::List { items, .. } => {
                for item in items {
                    for b in item {
                        b.append_plain_text(out);
                    }
                }
            }
            Self::CodeBlock { code, .. } => {
                out.push_str(code);
                if !code.ends_with('\n') {
                    out.push('\n');
                }
            }
            Self::BlockQuote(children) => {
                for b in children {
                    b.append_plain_text(out);
                }
            }
            Self::Table(table) => {
                if !table.headers.is_empty() {
                    for (i, cell) in table.headers.iter().enumerate() {
                        if i > 0 {
                            out.push('\t');
                        }
                        append_inlines_plain(cell, out);
                    }
                    out.push('\n');
                }
                for row in &table.rows {
                    for (i, cell) in row.iter().enumerate() {
                        if i > 0 {
                            out.push('\t');
                        }
                        append_inlines_plain(cell, out);
                    }
                    out.push('\n');
                }
            }
            Self::Image { alt, .. } => {
                if !alt.is_empty() {
                    out.push_str(alt);
                    out.push('\n');
                }
            }
            Self::Rule | Self::PageBreak => {}
        }
    }
}

/// Inline styled run within a paragraph, heading, or table cell.
#[derive(Debug, Clone)]
pub struct IrInline {
    /// Text payload (single line or inline text; use `"\n"` for explicit line breaks).
    pub text: String,
    /// Bold emphasis.
    pub bold: bool,
    /// Italic emphasis.
    pub italic: bool,
    /// Inline monospace code style.
    pub code: bool,
    /// Strikethrough decoration.
    pub strike: bool,
    /// Optional clickable hyperlink URL.
    pub link: Option<String>,
    /// Optional explicit foreground RGB color (`None` inherits default body ink).
    pub color_rgb: Option<[u8; 3]>,
}

impl IrInline {
    /// Construct a plain unstyled text run.
    #[must_use]
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            bold: false,
            italic: false,
            code: false,
            strike: false,
            link: None,
            color_rgb: None,
        }
    }

    /// Construct a bold text run.
    #[must_use]
    pub fn bold(text: impl Into<String>) -> Self {
        Self {
            bold: true,
            ..Self::plain(text)
        }
    }
}

/// Concatenate plain text of an inline run slice into `out`.
pub fn append_inlines_plain(inlines: &[IrInline], out: &mut String) {
    for run in inlines {
        out.push_str(&run.text);
    }
}

/// Return plain text for an inline slice.
#[must_use]
pub fn inlines_plain_text(inlines: &[IrInline]) -> String {
    let mut out = String::new();
    append_inlines_plain(inlines, &mut out);
    out
}

/// Column horizontal alignment for [`IrTable`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ColumnAlign {
    /// Left-aligned (default).
    #[default]
    Left,
    /// Centered.
    Center,
    /// Right-aligned.
    Right,
}

/// 2D table with optional header row and body rows.
#[derive(Debug, Clone, Default)]
pub struct IrTable {
    /// Optional sheet or table caption name (used as Excel worksheet tab name).
    pub name: Option<String>,
    /// Header cells (may be empty if table has no explicit header).
    pub headers: Vec<Vec<IrInline>>,
    /// Data rows; each cell holds styled inline runs.
    pub rows: Vec<Vec<Vec<IrInline>>>,
    /// Per-column alignment hints.
    pub alignments: Vec<ColumnAlign>,
}

impl IrTable {
    /// Effective number of columns across headers and body rows.
    #[must_use]
    pub fn col_count(&self) -> usize {
        let h = self.headers.len();
        let r = self.rows.iter().map(Vec::len).max().unwrap_or(0);
        h.max(r)
    }

    /// Plain-text matrix including header row (if present) followed by all body rows.
    #[must_use]
    pub fn plain_matrix(&self) -> Vec<Vec<String>> {
        let cols = self.col_count();
        let mut out = Vec::with_capacity(self.rows.len() + usize::from(!self.headers.is_empty()));
        if !self.headers.is_empty() {
            let mut row = Vec::with_capacity(cols);
            for c in 0..cols {
                row.push(
                    self.headers
                        .get(c)
                        .map_or_else(String::new, |cell| inlines_plain_text(cell)),
                );
            }
            out.push(row);
        }
        for body_row in &self.rows {
            let mut row = Vec::with_capacity(cols);
            for c in 0..cols {
                row.push(
                    body_row
                        .get(c)
                        .map_or_else(String::new, |cell| inlines_plain_text(cell)),
                );
            }
            out.push(row);
        }
        out
    }
}

/// Encoded image or vector asset referenced by [`IrBlock::Image`].
#[derive(Debug, Clone)]
pub struct IrAsset {
    /// Suggested relative filename (e.g., `"page-0001-img-01.png"`).
    pub filename: String,
    /// MIME type (`"image/png"`, `"image/jpeg"`, `"image/webp"`, or `"image/svg+xml"`).
    pub mime: String,
    /// Intrinsic width in pixels (or SVG user units).
    pub width: u32,
    /// Intrinsic height in pixels (or SVG user units).
    pub height: u32,
    /// Encoded file bytes.
    pub bytes: Vec<u8>,
}
