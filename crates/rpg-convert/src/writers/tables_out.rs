//! Extracted table export writers for RFC 4180 CSV (`.csv`) and pure-Rust OOXML Excel (`.xlsx`).

use crate::error::ConvertError;
use crate::ir::{DocumentIr, IrTable};
use crate::writers::{ExportFormat, ExportReport, escape_xml};
use rpg_io::atomic_write;
use rpg_model::JobToken;
use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Write};
use std::path::Path;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

const XLSX_ROOT_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#;

const XLSX_STYLES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <fonts count="2">
    <font><sz val="11"/><name val="Calibri"/></font>
    <font><b/><sz val="11"/><name val="Calibri"/></font>
  </fonts>
  <fills count="3">
    <fill><patternFill patternType="none"/></fill>
    <fill><patternFill patternType="gray125"/></fill>
    <fill><patternFill patternType="solid"><fgColor rgb="FFF1F5F9"/></patternFill></fill>
  </fills>
  <borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders>
  <cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs>
  <cellXfs count="2">
    <xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/>
    <xf numFmtId="0" fontId="1" fillId="2" borderId="0" xfId="0" applyFont="1" applyFill="1"/>
  </cellXfs>
</styleSheet>"#;

/// Export extracted tables from `ir` to RFC 4180 CSV atomically.
pub(crate) fn write_csv(
    ir: &DocumentIr,
    output: &Path,
    token: &JobToken,
) -> Result<ExportReport, ConvertError> {
    token.check()?;
    let tables = ir.collect_tables();
    let mut buf = Vec::new();
    {
        let mut wtr = csv::WriterBuilder::new()
            .flexible(true)
            .from_writer(&mut buf);
        if tables.is_empty() {
            // Fallback: export non-empty text lines as single-column CSV so output is never empty/corrupt.
            for line in ir.plain_text().lines().filter(|l| !l.trim().is_empty()) {
                let safe = sanitize_csv_cell(line);
                wtr.write_record([safe.as_ref()])
                    .map_err(|e| ConvertError::Format(format!("csv write failed: {e}")))?;
            }
        } else {
            let max_cols = tables
                .iter()
                .map(|t| t.col_count())
                .max()
                .unwrap_or(1)
                .max(1);
            for (ti, table) in tables.iter().enumerate() {
                token.check()?;
                if ti > 0 {
                    let blank = vec![""; max_cols];
                    wtr.write_record(&blank)
                        .map_err(|e| ConvertError::Format(format!("csv write failed: {e}")))?;
                }
                for mut row in table.plain_matrix() {
                    row.resize(max_cols, String::new());
                    let safe_row: Vec<std::borrow::Cow<'_, str>> =
                        row.iter().map(|c| sanitize_csv_cell(c)).collect();
                    wtr.write_record(safe_row.iter().map(AsRef::as_ref))
                        .map_err(|e| ConvertError::Format(format!("csv write failed: {e}")))?;
                }
            }
        }
        wtr.flush()?;
    }

    atomic_write(output, None, |w| {
        w.write_all(&buf)?;
        Ok(())
    })?;
    Ok(ExportReport {
        format: ExportFormat::Csv,
        primary_output: output.to_path_buf(),
        files_written: vec![output.to_path_buf()],
        pages_processed: ir.meta.source_pages,
        tables_exported: tables.len(),
        total_bytes: buf.len() as u64,
    })
}

/// Export extracted tables from `ir` as a multi-worksheet pure-Rust OOXML `.xlsx` workbook.
pub(crate) fn write_xlsx(
    ir: &DocumentIr,
    output: &Path,
    token: &JobToken,
) -> Result<ExportReport, ConvertError> {
    token.check()?;
    let tables = ir.collect_tables();
    let fallback_table;
    let sheets: Vec<(&IrTable, bool)> = if tables.is_empty() {
        fallback_table = text_fallback_table(ir);
        vec![(&fallback_table, false)]
    } else {
        tables.iter().map(|&t| (t, !t.headers.is_empty())).collect()
    };

    let bytes = build_xlsx_bytes(&sheets, token)?;
    atomic_write(output, None, |w| {
        w.write_all(&bytes)?;
        Ok(())
    })?;
    Ok(ExportReport {
        format: ExportFormat::Xlsx,
        primary_output: output.to_path_buf(),
        files_written: vec![output.to_path_buf()],
        pages_processed: ir.meta.source_pages,
        tables_exported: tables.len(),
        total_bytes: bytes.len() as u64,
    })
}

fn text_fallback_table(ir: &DocumentIr) -> IrTable {
    let rows = ir
        .plain_text()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| vec![vec![crate::ir::IrInline::plain(l.to_owned())]])
        .collect();
    IrTable {
        name: Some("Content".into()),
        headers: Vec::new(),
        rows,
        alignments: Vec::new(),
    }
}

#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
fn build_xlsx_bytes(
    sheets: &[(&IrTable, bool)],
    token: &JobToken,
) -> Result<Vec<u8>, ConvertError> {
    let mut sst = SharedStrings::default();
    let mut sheet_xmls = Vec::with_capacity(sheets.len());
    let mut sheet_names = Vec::with_capacity(sheets.len());
    let mut used_names = HashSet::new();

    for (idx, &(table, has_header)) in sheets.iter().enumerate() {
        token.check()?;
        let base_name = table
            .name
            .as_deref()
            .unwrap_or("Table")
            .chars()
            .filter(|c| !c.is_control() && !matches!(c, '[' | ']' | '*' | '?' | '/' | '\\' | ':'))
            .collect::<String>();
        let trimmed = base_name.trim().trim_matches('\'');
        let truncated: String = trimmed.chars().take(26).collect();
        let clean = if truncated.is_empty() || truncated.eq_ignore_ascii_case("history") {
            format!("Table_{}", idx + 1)
        } else {
            truncated
        };
        let mut unique = clean.clone();
        let mut suffix = 2usize;
        while !used_names.insert(unique.to_ascii_lowercase()) {
            unique = format!("{clean}_{suffix}");
            suffix += 1;
        }
        sheet_names.push(unique);
        sheet_xmls.push(build_worksheet_xml(table, has_header, &mut sst));
    }

    let mut content_types = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
         <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
         <Default Extension=\"xml\" ContentType=\"application/xml\"/>\
         <Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>\
         <Override PartName=\"/xl/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml\"/>\
         <Override PartName=\"/xl/sharedStrings.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml\"/>",
    );
    let mut workbook_xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" \
         xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><sheets>",
    );
    let mut wb_rels = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
         <Relationship Id=\"rIdStyles\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/>\
         <Relationship Id=\"rIdStrings\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings\" Target=\"sharedStrings.xml\"/>",
    );

    for (idx, name) in sheet_names.iter().enumerate() {
        let num = idx + 1;
        content_types.push_str(&format!(
            "<Override PartName=\"/xl/worksheets/sheet{num}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>"
        ));
        workbook_xml.push_str(&format!(
            "<sheet name=\"{}\" sheetId=\"{num}\" r:id=\"rId{num}\"/>",
            escape_xml(name)
        ));
        wb_rels.push_str(&format!(
            "<Relationship Id=\"rId{num}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet{num}.xml\"/>"
        ));
    }
    content_types.push_str("</Types>");
    workbook_xml.push_str("</sheets></workbook>");
    wb_rels.push_str("</Relationships>");
    let shared_strings_xml = sst.to_xml();

    let mut cursor = Cursor::new(Vec::new());
    {
        let mut zip = ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        write_entry(
            &mut zip,
            "[Content_Types].xml",
            content_types.as_bytes(),
            opts,
        )?;
        write_entry(&mut zip, "_rels/.rels", XLSX_ROOT_RELS.as_bytes(), opts)?;
        write_entry(&mut zip, "xl/workbook.xml", workbook_xml.as_bytes(), opts)?;
        write_entry(
            &mut zip,
            "xl/_rels/workbook.xml.rels",
            wb_rels.as_bytes(),
            opts,
        )?;
        write_entry(&mut zip, "xl/styles.xml", XLSX_STYLES.as_bytes(), opts)?;
        write_entry(
            &mut zip,
            "xl/sharedStrings.xml",
            shared_strings_xml.as_bytes(),
            opts,
        )?;
        for (idx, xml) in sheet_xmls.iter().enumerate() {
            write_entry(
                &mut zip,
                &format!("xl/worksheets/sheet{}.xml", idx + 1),
                xml.as_bytes(),
                opts,
            )?;
        }
        zip.finish()
            .map_err(|e| ConvertError::Format(format!("xlsx zip finalize failed: {e}")))?;
    }
    Ok(cursor.into_inner())
}

fn write_entry<W: Write + std::io::Seek>(
    zip: &mut ZipWriter<W>,
    name: &str,
    data: &[u8],
    opts: SimpleFileOptions,
) -> Result<(), ConvertError> {
    zip.start_file(name, opts)
        .map_err(|e| ConvertError::Format(format!("xlsx entry `{name}` failed: {e}")))?;
    zip.write_all(data)?;
    Ok(())
}

fn build_worksheet_xml(table: &IrTable, has_header: bool, sst: &mut SharedStrings) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData>",
    );
    let matrix = table.plain_matrix();
    for (r_idx, row) in matrix.iter().enumerate() {
        let row_num = r_idx + 1;
        let is_hdr = has_header && r_idx == 0;
        let style_attr = if is_hdr { " s=\"1\"" } else { "" };
        out.push_str(&format!("<row r=\"{row_num}\">"));
        for (c_idx, raw_val) in row.iter().enumerate() {
            let trimmed = raw_val.trim();
            if trimmed.is_empty() {
                continue;
            }
            let cell_ref = format!("{}{row_num}", excel_col_name(c_idx));
            if !is_hdr && let Some(num) = parse_clean_number(trimmed) {
                out.push_str(&format!("<c r=\"{cell_ref}\"{style_attr}><v>{num}</v></c>"));
            } else {
                let s_idx = sst.intern(trimmed);
                out.push_str(&format!(
                    "<c r=\"{cell_ref}\" t=\"s\"{style_attr}><v>{s_idx}</v></c>"
                ));
            }
        }
        out.push_str("</row>");
    }
    out.push_str("</sheetData></worksheet>");
    out
}

fn sanitize_csv_cell(s: &str) -> std::borrow::Cow<'_, str> {
    let trimmed = s.trim_start();
    let dangerous = match trimmed.as_bytes().first() {
        Some(b'=' | b'@' | b'\t' | b'\r') => true,
        Some(b'+' | b'-') => parse_clean_number(trimmed).is_none(),
        _ => false,
    };
    if dangerous {
        std::borrow::Cow::Owned(format!("'{s}"))
    } else {
        std::borrow::Cow::Borrowed(s)
    }
}

fn parse_clean_number(s: &str) -> Option<f64> {
    // Preserve phone numbers (`+...`), leading-zero IDs (`007`, `-007`), and >15-digit identifiers as text.
    if s.starts_with('+') {
        return None;
    }
    let unsigned = s.strip_prefix('-').unwrap_or(s);
    if unsigned.len() > 1 && unsigned.starts_with('0') && !unsigned.starts_with("0.") {
        return None;
    }
    let sig_digits = unsigned.bytes().filter(u8::is_ascii_digit).count();
    if sig_digits == 0 || sig_digits > 15 {
        return None;
    }
    let val = s.parse::<f64>().ok()?;
    val.is_finite().then_some(val)
}

fn excel_col_name(mut col_zero: usize) -> String {
    let mut chars = Vec::new();
    loop {
        chars.push((b'A' + (col_zero % 26) as u8) as char);
        if col_zero < 26 {
            break;
        }
        col_zero = col_zero / 26 - 1;
    }
    chars.into_iter().rev().collect()
}

#[derive(Default)]
struct SharedStrings {
    list: Vec<String>,
    index: HashMap<String, usize>,
    total_refs: usize,
}

impl SharedStrings {
    fn intern(&mut self, value: &str) -> usize {
        self.total_refs = self.total_refs.saturating_add(1);
        if let Some(&idx) = self.index.get(value) {
            return idx;
        }
        let idx = self.list.len();
        self.list.push(value.to_owned());
        self.index.insert(value.to_owned(), idx);
        idx
    }

    fn to_xml(&self) -> String {
        let unique = self.list.len();
        let total = self.total_refs;
        let mut out = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
             <sst xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" count=\"{total}\" uniqueCount=\"{unique}\">"
        );
        for s in &self.list {
            out.push_str("<si><t xml:space=\"preserve\">");
            out.push_str(&escape_xml(s));
            out.push_str("</t></si>");
        }
        out.push_str("</sst>");
        out
    }
}
