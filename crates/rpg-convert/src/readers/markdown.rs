//! GitHub-Flavored Markdown (`pulldown-cmark 0.13`) reader into [`DocumentIr`].

use crate::error::ConvertError;
use crate::ir::{ColumnAlign, DocumentIr, IrAsset, IrBlock, IrInline, IrMeta, IrTable};
use crate::readers::assets::load_image_asset;
use crate::readers::{decode_text_bytes, read_bounded_bytes};
use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use rpg_model::JobToken;
use std::fs;
use std::path::{Path, PathBuf};

/// Read a Markdown file from disk into [`DocumentIr`], resolving local relative images safely.
pub(crate) fn read_markdown_file(
    path: &Path,
    token: &JobToken,
) -> Result<DocumentIr, ConvertError> {
    token.check()?;
    let bytes = read_bounded_bytes(path)?;
    let text = decode_text_bytes(&bytes);
    let base_dir = path.parent().map(Path::to_path_buf);
    parse_markdown_str(&text, base_dir.as_deref(), token)
}

/// Parse a GFM Markdown string into [`DocumentIr`].
pub fn parse_markdown_str(
    input: &str,
    base_dir: Option<&Path>,
    token: &JobToken,
) -> Result<DocumentIr, ConvertError> {
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_TASKLISTS);

    let parser = Parser::new_ext(input, opts);
    let mut builder = MdBuilder::new(base_dir);
    for (idx, event) in parser.enumerate() {
        if idx % 256 == 0 {
            token.check()?;
        }
        builder.handle(event);
    }
    Ok(builder.finish())
}

#[derive(Default)]
struct InlineStyle {
    bold: usize,
    italic: usize,
    strike: usize,
    link: Option<String>,
}

enum Container {
    Root(Vec<IrBlock>),
    BlockQuote(Vec<IrBlock>),
    List {
        ordered: bool,
        start: u64,
        items: Vec<Vec<IrBlock>>,
    },
    ListItem(Vec<IrBlock>),
    Heading {
        level: u8,
        inlines: Vec<IrInline>,
    },
    Paragraph(Vec<IrInline>),
    CodeBlock {
        lang: Option<String>,
        code: String,
    },
    Table {
        table: IrTable,
        in_head: bool,
        current_row: Vec<Vec<IrInline>>,
    },
    TableCell(Vec<IrInline>),
    Image {
        dest: String,
        alt: String,
    },
}

struct MdBuilder {
    base_dir: Option<PathBuf>,
    stack: Vec<Container>,
    style: InlineStyle,
    assets: Vec<IrAsset>,
    first_h1: Option<String>,
}

impl MdBuilder {
    fn new(base_dir: Option<&Path>) -> Self {
        let canonical_base = base_dir.and_then(|p| {
            let normalized = if p.as_os_str().is_empty() {
                Path::new(".")
            } else {
                p
            };
            fs::canonicalize(normalized).ok()
        });
        Self {
            base_dir: canonical_base,
            stack: vec![Container::Root(Vec::new())],
            style: InlineStyle::default(),
            assets: Vec::new(),
            first_h1: None,
        }
    }

    fn finish(mut self) -> DocumentIr {
        while self.stack.len() > 1 {
            if let Some(top) = self.stack.pop() {
                self.close_container(top);
            }
        }
        let blocks = match self.stack.pop() {
            Some(Container::Root(b)) => b,
            _ => Vec::new(),
        };
        DocumentIr {
            meta: IrMeta {
                title: self.first_h1,
                ..IrMeta::default()
            },
            blocks,
            assets: self.assets,
        }
    }

    fn handle(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start_tag(tag),
            Event::End(tag) => self.end_tag(tag),
            Event::Text(text) => self.push_text(&text, false),
            Event::Code(code) => self.push_text(&code, true),
            Event::SoftBreak => self.push_text(" ", false),
            Event::HardBreak => self.push_text("\n", false),
            Event::Rule => self.push_block(IrBlock::Rule),
            Event::TaskListMarker(checked) => {
                self.push_text(if checked { "[x] " } else { "[ ] " }, false);
            }
            _ => {}
        }
    }

    fn start_tag(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph => self.stack.push(Container::Paragraph(Vec::new())),
            Tag::Heading { level, .. } => {
                let lvl = match level {
                    HeadingLevel::H1 => 1,
                    HeadingLevel::H2 => 2,
                    HeadingLevel::H3 => 3,
                    HeadingLevel::H4 => 4,
                    HeadingLevel::H5 => 5,
                    HeadingLevel::H6 => 6,
                };
                self.stack.push(Container::Heading {
                    level: lvl,
                    inlines: Vec::new(),
                });
            }
            Tag::BlockQuote(_) => self.stack.push(Container::BlockQuote(Vec::new())),
            Tag::CodeBlock(kind) => {
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => {
                        let first = info.split_whitespace().next().unwrap_or("");
                        (!first.is_empty()).then(|| first.to_owned())
                    }
                    CodeBlockKind::Indented => None,
                };
                self.stack.push(Container::CodeBlock {
                    lang,
                    code: String::new(),
                });
            }
            Tag::List(start) => self.stack.push(Container::List {
                ordered: start.is_some(),
                start: start.unwrap_or(1),
                items: Vec::new(),
            }),
            Tag::Item => self.stack.push(Container::ListItem(Vec::new())),
            Tag::Table(aligns) => {
                let alignments = aligns
                    .into_iter()
                    .map(|a| match a {
                        Alignment::Center => ColumnAlign::Center,
                        Alignment::Right => ColumnAlign::Right,
                        Alignment::None | Alignment::Left => ColumnAlign::Left,
                    })
                    .collect();
                self.stack.push(Container::Table {
                    table: IrTable {
                        name: None,
                        headers: Vec::new(),
                        rows: Vec::new(),
                        alignments,
                    },
                    in_head: false,
                    current_row: Vec::new(),
                });
            }
            Tag::TableHead => {
                if let Some(Container::Table {
                    in_head,
                    current_row,
                    ..
                }) = self.stack.last_mut()
                {
                    *in_head = true;
                    current_row.clear();
                }
            }
            Tag::TableRow => {
                if let Some(Container::Table { current_row, .. }) = self.stack.last_mut() {
                    current_row.clear();
                }
            }
            Tag::TableCell => self.stack.push(Container::TableCell(Vec::new())),
            Tag::Emphasis => self.style.italic += 1,
            Tag::Strong => self.style.bold += 1,
            Tag::Strikethrough => self.style.strike += 1,
            Tag::Link { dest_url, .. } => self.style.link = Some(dest_url.into_string()),
            Tag::Image { dest_url, .. } => self.stack.push(Container::Image {
                dest: dest_url.into_string(),
                alt: String::new(),
            }),
            _ => {}
        }
    }

    fn end_tag(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Emphasis => self.style.italic = self.style.italic.saturating_sub(1),
            TagEnd::Strong => self.style.bold = self.style.bold.saturating_sub(1),
            TagEnd::Strikethrough => self.style.strike = self.style.strike.saturating_sub(1),
            TagEnd::Link => self.style.link = None,
            TagEnd::TableHead => {
                if let Some(Container::Table {
                    table,
                    in_head,
                    current_row,
                }) = self.stack.last_mut()
                {
                    if !current_row.is_empty() {
                        table.headers = std::mem::take(current_row);
                    }
                    *in_head = false;
                }
            }
            TagEnd::TableRow => {
                if let Some(Container::Table {
                    table,
                    in_head,
                    current_row,
                }) = self.stack.last_mut()
                    && !current_row.is_empty()
                {
                    let row = std::mem::take(current_row);
                    if *in_head {
                        table.headers = row;
                    } else {
                        table.rows.push(row);
                    }
                }
            }
            TagEnd::Paragraph
            | TagEnd::Heading(_)
            | TagEnd::BlockQuote(_)
            | TagEnd::CodeBlock
            | TagEnd::List(_)
            | TagEnd::Item
            | TagEnd::Table
            | TagEnd::TableCell
            | TagEnd::Image => {
                if let Some(top) = self.stack.pop() {
                    self.close_container(top);
                }
            }
            _ => {}
        }
    }

    fn close_container(&mut self, container: Container) {
        match container {
            Container::Paragraph(inlines) => {
                if !inlines.is_empty() {
                    self.push_block(IrBlock::Paragraph(inlines));
                }
            }
            Container::Heading { level, inlines } => {
                if level == 1 && self.first_h1.is_none() {
                    let t = crate::ir::inlines_plain_text(&inlines);
                    if !t.trim().is_empty() {
                        self.first_h1 = Some(t.trim().to_owned());
                    }
                }
                self.push_block(IrBlock::Heading { level, inlines });
            }
            Container::BlockQuote(children) => self.push_block(IrBlock::BlockQuote(children)),
            Container::CodeBlock { lang, code } => {
                self.push_block(IrBlock::CodeBlock { lang, code })
            }
            Container::List {
                ordered,
                start,
                items,
            } => self.push_block(IrBlock::List {
                ordered,
                start,
                items,
            }),
            Container::ListItem(blocks) => {
                if let Some(Container::List { items, .. }) = self.stack.last_mut() {
                    items.push(blocks);
                }
            }
            Container::Table { table, .. } => self.push_block(IrBlock::Table(table)),
            Container::TableCell(cell) => {
                if let Some(Container::Table { current_row, .. }) = self.stack.last_mut() {
                    current_row.push(cell);
                }
            }
            Container::Image { dest, alt } => {
                // Inside table cells or headings, keep image as inline fallback text rather than lifting to Root.
                let inside_inline_only = matches!(
                    self.stack.last(),
                    Some(Container::TableCell(_) | Container::Heading { .. })
                );
                if !inside_inline_only && let Some(asset_idx) = self.load_image_asset(&dest) {
                    let in_para = matches!(self.stack.last(), Some(Container::Paragraph(_)));
                    if in_para {
                        if let Some(Container::Paragraph(existing)) = self.stack.pop() {
                            if !existing.is_empty() {
                                self.push_block(IrBlock::Paragraph(existing));
                            }
                            self.push_block(IrBlock::Image {
                                asset_idx,
                                alt,
                                width_pt: None,
                            });
                            self.stack.push(Container::Paragraph(Vec::new()));
                        }
                    } else {
                        self.push_block(IrBlock::Image {
                            asset_idx,
                            alt,
                            width_pt: None,
                        });
                    }
                } else if !alt.is_empty() {
                    self.push_text(&format!("[{alt}]"), false);
                }
            }
            Container::Root(_) => {}
        }
    }

    fn push_block(&mut self, block: IrBlock) {
        match self.stack.last_mut() {
            Some(Container::Root(v) | Container::BlockQuote(v) | Container::ListItem(v)) => {
                v.push(block);
            }
            _ => {
                if let Some(Container::Root(v)) = self.stack.first_mut() {
                    v.push(block);
                }
            }
        }
    }

    fn push_text(&mut self, text: &str, is_code: bool) {
        if text.is_empty() {
            return;
        }
        match self.stack.last_mut() {
            Some(Container::CodeBlock { code, .. }) => code.push_str(text),
            Some(Container::Image { alt, .. }) => alt.push_str(text),
            Some(
                Container::Paragraph(inlines)
                | Container::Heading { inlines, .. }
                | Container::TableCell(inlines),
            ) => {
                inlines.push(IrInline {
                    text: text.to_owned(),
                    bold: self.style.bold > 0,
                    italic: self.style.italic > 0,
                    code: is_code,
                    strike: self.style.strike > 0,
                    link: self.style.link.clone(),
                    color_rgb: None,
                });
            }
            Some(Container::ListItem(blocks)) => {
                if let Some(IrBlock::Paragraph(inlines)) = blocks.last_mut() {
                    inlines.push(IrInline {
                        text: text.to_owned(),
                        bold: self.style.bold > 0,
                        italic: self.style.italic > 0,
                        code: is_code,
                        strike: self.style.strike > 0,
                        link: self.style.link.clone(),
                        color_rgb: None,
                    });
                } else {
                    blocks.push(IrBlock::Paragraph(vec![IrInline {
                        text: text.to_owned(),
                        bold: self.style.bold > 0,
                        italic: self.style.italic > 0,
                        code: is_code,
                        strike: self.style.strike > 0,
                        link: self.style.link.clone(),
                        color_rgb: None,
                    }]));
                }
            }
            _ => {}
        }
    }

    fn load_image_asset(&mut self, dest: &str) -> Option<usize> {
        load_image_asset(&mut self.assets, self.base_dir.as_deref(), dest)
    }
}
