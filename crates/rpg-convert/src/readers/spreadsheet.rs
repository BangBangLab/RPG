//! Pure-Rust spreadsheet & CSV readers (`csv 1.4` + `calamine 0.40`) into [`DocumentIr`].

use crate::error::ConvertError;
use crate::ir::{ColumnAlign, DocumentIr, IrBlock, IrInline, IrMeta, IrTable};
use crate::readers::{decode_text_bytes, read_bounded_bytes};
use calamine::{Data, Reader, open_workbook_auto_from_rs};
use rpg_model::JobToken;
use std::io::Cursor;
use std::path::Path;

/// Maximum cells accepted across all sheets of a spreadsheet input (anti-bomb guard).
const MAX_CELLS: usize = 500_000;
/// Maximum columns displayed per sheet table.
const MAX_COLS: usize = 64;
/// Maximum total uncompressed XML bytes inside a ZIP-based workbook (`.xlsx`/`.ods`/`.xlsb`).
const MAX_WORKBOOK_UNCOMPRESSED_BYTES: u64 = 128 * 1024 * 1024;
/// Maximum ZIP entry count allowed in a workbook archive.
const MAX_WORKBOOK_ENTRIES: usize = 4_096;

/// Read a CSV file into a single-table [`DocumentIr`].
pub(crate) fn read_csv_file(path: &Path, token: &JobToken) -> Result<DocumentIr, ConvertError> {
    token.check()?;
    let bytes = read_bounded_bytes(path)?;
    let text = decode_text_bytes(&bytes);
    let mut rdr = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(text.as_bytes());

    let mut all_rows: Vec<Vec<Vec<IrInline>>> = Vec::new();
    let mut cell_count = 0usize;
    let mut max_cols = 0usize;

    for (idx, record) in rdr.records().enumerate() {
        if idx % 256 == 0 {
            token.check()?;
        }
        let rec = record.map_err(|e| ConvertError::Format(format!("csv parse error: {e}")))?;
        let cols = rec.len().min(MAX_COLS);
        max_cols = max_cols.max(cols);
        cell_count = cell_count.saturating_add(cols);
        if cell_count > MAX_CELLS {
            return Err(ConvertError::InputLimit(format!(
                "CSV exceeded cell limit of {MAX_CELLS}"
            )));
        }
        let row = rec
            .iter()
            .take(MAX_COLS)
            .map(|field| vec![IrInline::plain(field.trim().to_owned())])
            .collect();
        all_rows.push(row);
    }

    let mut blocks = Vec::new();
    if !all_rows.is_empty() {
        let headers = all_rows.remove(0);
        blocks.push(IrBlock::Table(IrTable {
            name: path
                .file_stem()
                .and_then(|s| s.to_str())
                .map(ToOwned::to_owned),
            headers,
            rows: all_rows,
            alignments: vec![ColumnAlign::Left; max_cols],
        }));
    }

    Ok(DocumentIr {
        meta: IrMeta::default(),
        blocks,
        assets: Vec::new(),
    })
}

/// Read an `.xlsx`, `.xls`, `.ods`, or `.xlsb` workbook into [`DocumentIr`] (one heading + table per sheet).
pub(crate) fn read_workbook_file(
    path: &Path,
    token: &JobToken,
) -> Result<DocumentIr, ConvertError> {
    token.check()?;
    let bytes = read_bounded_bytes(path)?;
    // Pre-scan ZIP-based workbooks (.xlsx/.ods/.xlsb) before `calamine` inflates entries (anti-ZIP-bomb).
    if bytes.starts_with(b"PK\x03\x04") {
        verify_zip_uncompressed_budget(&bytes)?;
    }

    let mut workbook = open_workbook_auto_from_rs(Cursor::new(bytes))
        .map_err(|e| ConvertError::Format(format!("spreadsheet open failed: {e}")))?;
    let sheet_names = workbook.sheet_names();
    let mut blocks = Vec::new();
    let mut total_cells = 0usize;

    for (si, name) in sheet_names.iter().enumerate() {
        token.check()?;
        let Ok(range) = workbook.worksheet_range(name) else {
            continue;
        };
        let (height, width) = range.get_size();
        if height == 0 || width == 0 {
            continue;
        }
        let cols = width.min(MAX_COLS);
        let sheet_cells = height.saturating_mul(cols);
        total_cells = total_cells.saturating_add(sheet_cells);
        if total_cells > MAX_CELLS {
            return Err(ConvertError::InputLimit(format!(
                "spreadsheet exceeded total cell limit of {MAX_CELLS}"
            )));
        }

        let mut rows: Vec<Vec<Vec<IrInline>>> = Vec::with_capacity(height);
        for (ri, raw_row) in range.rows().enumerate() {
            if ri % 256 == 0 {
                token.check()?;
            }
            let cells: Vec<Vec<IrInline>> = raw_row
                .iter()
                .take(cols)
                .map(|cell| vec![IrInline::plain(format_cell(cell))])
                .collect();
            if cells.iter().any(|c| c.iter().any(|r| !r.text.is_empty())) {
                rows.push(cells);
            }
        }
        if rows.is_empty() {
            continue;
        }
        if si > 0 && !blocks.is_empty() {
            blocks.push(IrBlock::PageBreak);
        }
        blocks.push(IrBlock::Heading {
            level: 2,
            inlines: vec![IrInline::bold(name.clone())],
        });
        let headers = rows.remove(0);
        blocks.push(IrBlock::Table(IrTable {
            name: Some(name.clone()),
            headers,
            rows,
            alignments: vec![ColumnAlign::Left; cols],
        }));
    }

    Ok(DocumentIr {
        meta: IrMeta::default(),
        blocks,
        assets: Vec::new(),
    })
}

fn verify_zip_uncompressed_budget(bytes: &[u8]) -> Result<(), ConvertError> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| ConvertError::Format(format!("invalid workbook zip archive: {e}")))?;
    if archive.len() > MAX_WORKBOOK_ENTRIES {
        return Err(ConvertError::InputLimit(format!(
            "workbook contains {} entries (max {MAX_WORKBOOK_ENTRIES})",
            archive.len()
        )));
    }
    let mut total = 0u64;
    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| ConvertError::Format(format!("workbook entry read failed: {e}")))?;
        total = total.saturating_add(entry.size());
        if total > MAX_WORKBOOK_UNCOMPRESSED_BYTES {
            return Err(ConvertError::InputLimit(format!(
                "workbook decompressed size exceeds {} MiB limit",
                MAX_WORKBOOK_UNCOMPRESSED_BYTES / (1024 * 1024)
            )));
        }
    }
    Ok(())
}

fn format_cell(cell: &Data) -> String {
    match cell {
        Data::Empty => String::new(),
        Data::String(s) => s.trim().to_owned(),
        Data::Int(i) => i.to_string(),
        Data::Float(f) => {
            if f.fract().abs() < 1e-9 && f.abs() < 1e15 {
                format!("{f:.0}")
            } else {
                format!("{f}")
            }
        }
        Data::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_owned(),
        Data::DateTime(dt) => format!("{dt}"),
        Data::DateTimeIso(s) | Data::DurationIso(s) => s.clone(),
        Data::Error(e) => format!("#{e:?}"),
    }
}
