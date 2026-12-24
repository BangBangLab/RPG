//! Clean UTF-8 plain text (`.txt`) export writer.

use crate::error::ConvertError;
use crate::ir::{DocumentIr, IrBlock, append_inlines_plain};
use crate::writers::{ExportFormat, ExportReport};
use rpg_io::atomic_write;
use rpg_model::JobToken;
use std::path::Path;

/// Export `ir` as clean UTF-8 plain text atomically to `output`.
pub(crate) fn write_text(
    ir: &DocumentIr,
    output: &Path,
    token: &JobToken,
) -> Result<ExportReport, ConvertError> {
    token.check()?;
    let txt = render_plain_text(ir);
    atomic_write(output, None, |w| {
        w.write_all(txt.as_bytes())?;
        Ok(())
    })?;
    Ok(ExportReport {
        format: ExportFormat::Text,
        primary_output: output.to_path_buf(),
        files_written: vec![output.to_path_buf()],
        pages_processed: ir.meta.source_pages,
        tables_exported: ir.collect_tables().len(),
        total_bytes: txt.len() as u64,
    })
}

/// Format `ir` into clean readable plain text with page separators.
#[must_use]
pub fn render_plain_text(ir: &DocumentIr) -> String {
    let mut out = String::new();
    let mut page_num = 1usize;
    for block in &ir.blocks {
        match block {
            IrBlock::PageBreak => {
                page_num += 1;
                if !out.ends_with("\n\n") {
                    out.push('\n');
                }
                out.push_str(&format!("--- Page {page_num} ---\n\n"));
            }
            IrBlock::Rule => {
                out.push_str("----------------------------------------\n\n");
            }
            other => {
                write_block(&mut out, other, 0);
                out.push('\n');
            }
        }
    }
    out
}

fn write_block(out: &mut String, block: &IrBlock, indent: usize) {
    let pad = " ".repeat(indent);
    match block {
        IrBlock::Heading { inlines, .. } | IrBlock::Paragraph(inlines) => {
            out.push_str(&pad);
            append_inlines_plain(inlines, out);
            out.push('\n');
        }
        IrBlock::List {
            ordered,
            start,
            items,
        } => {
            for (i, item) in items.iter().enumerate() {
                let marker = if *ordered {
                    format!("{}. ", start.saturating_add(i as u64))
                } else {
                    "- ".to_owned()
                };
                out.push_str(&pad);
                out.push_str(&marker);
                for (bi, child) in item.iter().enumerate() {
                    if bi == 0
                        && let IrBlock::Paragraph(inlines) = child
                    {
                        append_inlines_plain(inlines, out);
                        out.push('\n');
                    } else {
                        write_block(out, child, indent + marker.len());
                    }
                }
            }
        }
        IrBlock::CodeBlock { code, .. } => {
            for line in code.lines() {
                out.push_str(&pad);
                out.push_str("    ");
                out.push_str(line);
                out.push('\n');
            }
        }
        IrBlock::BlockQuote(children) => {
            for child in children {
                write_block(out, child, indent + 2);
            }
        }
        IrBlock::Table(table) => {
            for row in table.plain_matrix() {
                out.push_str(&pad);
                out.push_str(&row.join("\t"));
                out.push('\n');
            }
        }
        IrBlock::Image { alt, .. } => {
            if !alt.is_empty() {
                out.push_str(&pad);
                out.push_str("[Image: ");
                out.push_str(alt);
                out.push_str("]\n");
            }
        }
        IrBlock::Rule | IrBlock::PageBreak => {}
    }
}
