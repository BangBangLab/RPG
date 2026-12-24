//! GitHub-Flavored Markdown (GFM) writer with optional extracted image asset folder.

use crate::error::ConvertError;
use crate::ir::{ColumnAlign, DocumentIr, IrBlock, IrInline, IrTable};
use crate::writers::{ExportFormat, ExportReport, is_safe_url};
use rpg_io::atomic_write;
use rpg_model::JobToken;
use std::fs;
use std::path::{Path, PathBuf};

/// Render `ir` to GitHub-Flavored Markdown and write atomically to `output`.
pub(crate) fn write_markdown(
    ir: &DocumentIr,
    output: &Path,
    token: &JobToken,
) -> Result<ExportReport, ConvertError> {
    token.check()?;
    let mut files_written: Vec<PathBuf> = Vec::new();
    let mut total_bytes = 0u64;

    // Write image assets alongside `<stem>_assets/` when present.
    let asset_dir_name = format!(
        "{}_assets",
        output
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("document")
    );
    let mut asset_rel_paths: Vec<String> = Vec::with_capacity(ir.assets.len());
    if !ir.assets.is_empty() {
        let asset_dir = output
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(&asset_dir_name);
        fs::create_dir_all(&asset_dir)?;
        for (idx, asset) in ir.assets.iter().enumerate() {
            token.check()?;
            let safe_name = Path::new(&asset.filename)
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty() && !s.starts_with('.'))
                .map_or_else(|| format!("asset-{:03}.png", idx + 1), ToOwned::to_owned);
            let dest = asset_dir.join(&safe_name);
            atomic_write(&dest, None, |w| {
                w.write_all(&asset.bytes)?;
                Ok(())
            })?;
            total_bytes = total_bytes.saturating_add(asset.bytes.len() as u64);
            files_written.push(dest);
            asset_rel_paths.push(format!("{asset_dir_name}/{safe_name}"));
        }
    }

    let md = render_markdown_string(ir, &asset_rel_paths);
    atomic_write(output, None, |w| {
        w.write_all(md.as_bytes())?;
        Ok(())
    })?;
    total_bytes = total_bytes.saturating_add(md.len() as u64);
    files_written.insert(0, output.to_path_buf());

    Ok(ExportReport {
        format: ExportFormat::Markdown,
        primary_output: output.to_path_buf(),
        files_written,
        pages_processed: ir.meta.source_pages,
        tables_exported: ir.collect_tables().len(),
        total_bytes,
    })
}

/// Serialize `ir` directly into a GFM Markdown string (useful in tests and previews).
#[must_use]
pub fn render_markdown_string(ir: &DocumentIr, asset_rel_paths: &[String]) -> String {
    let mut out = String::new();
    for (idx, block) in ir.blocks.iter().enumerate() {
        if idx > 0 && !out.ends_with("\n\n") {
            if !out.ends_with('\n') {
                out.push('\n');
            }
            out.push('\n');
        }
        write_block(&mut out, block, asset_rel_paths, 0);
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
fn write_block(out: &mut String, block: &IrBlock, assets: &[String], indent: usize) {
    let pad = " ".repeat(indent);
    match block {
        IrBlock::Heading { level, inlines } => {
            let lvl = usize::from((*level).clamp(1, 6));
            out.push_str(&pad);
            for _ in 0..lvl {
                out.push('#');
            }
            out.push(' ');
            write_inlines(out, inlines);
            out.push('\n');
        }
        IrBlock::Paragraph(inlines) => {
            out.push_str(&pad);
            write_inlines(out, inlines);
            out.push('\n');
        }
        IrBlock::List {
            ordered,
            start,
            items,
        } => {
            for (i, item_blocks) in items.iter().enumerate() {
                let marker = if *ordered {
                    format!("{}. ", start.saturating_add(i as u64))
                } else {
                    "- ".to_owned()
                };
                out.push_str(&pad);
                out.push_str(&marker);
                if item_blocks.is_empty() {
                    out.push('\n');
                }
                for (bi, child) in item_blocks.iter().enumerate() {
                    if bi == 0 {
                        match child {
                            IrBlock::Paragraph(inlines) => {
                                write_inlines(out, inlines);
                                out.push('\n');
                            }
                            other => {
                                out.push('\n');
                                write_block(out, other, assets, indent + marker.len());
                            }
                        }
                    } else {
                        write_block(out, child, assets, indent + marker.len());
                    }
                }
            }
        }
        IrBlock::CodeBlock { lang, code } => {
            let fence = safe_fence(code);
            out.push_str(&pad);
            out.push_str(&fence);
            if let Some(l) = lang {
                out.push_str(l.trim());
            }
            out.push('\n');
            for line in code.lines() {
                out.push_str(&pad);
                out.push_str(line);
                out.push('\n');
            }
            out.push_str(&pad);
            out.push_str(&fence);
            out.push('\n');
        }
        IrBlock::BlockQuote(children) => {
            let mut inner = String::new();
            for (i, child) in children.iter().enumerate() {
                if i > 0 {
                    inner.push('\n');
                }
                write_block(&mut inner, child, assets, 0);
            }
            for line in inner.lines() {
                out.push_str(&pad);
                out.push_str("> ");
                out.push_str(line);
                out.push('\n');
            }
        }
        IrBlock::Table(table) => write_gfm_table(out, table, &pad),
        IrBlock::Image { asset_idx, alt, .. } => {
            if let Some(path) = assets.get(*asset_idx) {
                out.push_str(&pad);
                out.push_str("![");
                out.push_str(&alt.replace(['[', ']'], ""));
                out.push_str("](");
                out.push_str(path);
                out.push_str(")\n");
            }
        }
        IrBlock::Rule | IrBlock::PageBreak => {
            out.push_str(&pad);
            out.push_str("---\n");
        }
    }
}

fn write_gfm_table(out: &mut String, table: &IrTable, pad: &str) {
    let cols = table.col_count();
    if cols == 0 {
        return;
    }
    let write_row = |out: &mut String, cells: &[Vec<IrInline>]| {
        out.push_str(pad);
        out.push('|');
        for c in 0..cols {
            out.push(' ');
            if let Some(inlines) = cells.get(c) {
                let mut cell_md = String::new();
                write_inlines(&mut cell_md, inlines);
                out.push_str(&cell_md.replace('|', "\\|").replace('\n', " "));
            }
            out.push_str(" |");
        }
        out.push('\n');
    };

    if !table.headers.is_empty() {
        write_row(out, &table.headers);
    } else {
        out.push_str(pad);
        out.push('|');
        for _ in 0..cols {
            out.push_str("   |");
        }
        out.push('\n');
    }

    out.push_str(pad);
    out.push('|');
    for c in 0..cols {
        let sep = match table.alignments.get(c).copied().unwrap_or_default() {
            ColumnAlign::Left => " --- |",
            ColumnAlign::Center => " :---: |",
            ColumnAlign::Right => " ---: |",
        };
        out.push_str(sep);
    }
    out.push('\n');

    for row in &table.rows {
        write_row(out, row);
    }
}

fn write_inlines(out: &mut String, inlines: &[IrInline]) {
    for run in inlines {
        if run.text == "\n" {
            out.push_str("  \n");
            continue;
        }
        let body_text = run.text.replace('\n', "  \n");
        let mut piece = if run.code {
            format_inline_code(&body_text)
        } else {
            body_text
        };
        if !run.code {
            if run.strike {
                piece = format!("~~{piece}~~");
            }
            if run.bold && run.italic {
                piece = format!("***{piece}***");
            } else if run.bold {
                piece = format!("**{piece}**");
            } else if run.italic {
                piece = format!("*{piece}*");
            }
        }
        if let Some(url) = &run.link
            && is_safe_url(url)
        {
            let trimmed = url.trim();
            let encoded = trimmed
                .replace(' ', "%20")
                .replace('(', "%28")
                .replace(')', "%29");
            out.push('[');
            out.push_str(&piece);
            out.push_str("](");
            out.push_str(&encoded);
            out.push(')');
        } else {
            out.push_str(&piece);
        }
    }
}

fn format_inline_code(code: &str) -> String {
    let mut max_run = 0usize;
    let mut cur = 0usize;
    for ch in code.chars() {
        if ch == '`' {
            cur += 1;
            max_run = max_run.max(cur);
        } else {
            cur = 0;
        }
    }
    let delim = "`".repeat(max_run + 1);
    let pad = if code.starts_with('`') || code.ends_with('`') {
        " "
    } else {
        ""
    };
    format!("{delim}{pad}{code}{pad}{delim}")
}

fn safe_fence(code: &str) -> String {
    let mut max_run = 0usize;
    let mut cur = 0usize;
    for ch in code.chars() {
        if ch == '`' {
            cur += 1;
            max_run = max_run.max(cur);
        } else {
            cur = 0;
        }
    }
    "`".repeat(max_run.max(2) + 1)
}
