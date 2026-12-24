//! Pure-Rust OOXML Microsoft Word (`.docx`) generator via `zip`.
//!
//! Emits a standards-compliant WordprocessingML package readable by Microsoft Word,
//! LibreOffice Writer, WPS Office, Apple Pages, and `docxleaf`.

use crate::error::ConvertError;
use crate::ir::{ColumnAlign, DocumentIr, IrAsset, IrBlock, IrInline, IrTable};
use crate::writers::{ExportFormat, ExportReport, escape_xml, is_safe_external_uri};
use image::{ColorType, ImageEncoder};
use rpg_io::atomic_write;
use rpg_model::JobToken;
use std::io::{Cursor, Write};
use std::path::Path;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

const RELS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#;

const STYLES_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:docDefaults>
    <w:rPrDefault><w:rPr>
      <w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:eastAsia="Noto Sans CJK SC"/>
      <w:sz w:val="22"/><w:szCs w:val="22"/>
    </w:rPr></w:rPrDefault>
  </w:docDefaults>
  <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
    <w:name w:val="Normal"/><w:pPr><w:spacing w:after="120" w:line="276" w:lineRule="auto"/></w:pPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading1">
    <w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:pPr><w:keepNext/><w:spacing w:before="280" w:after="120"/></w:pPr>
    <w:rPr><w:b/><w:color w:val="111827"/><w:sz w:val="36"/><w:szCs w:val="36"/></w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading2">
    <w:name w:val="heading 2"/><w:basedOn w:val="Normal"/><w:pPr><w:keepNext/><w:spacing w:before="240" w:after="100"/></w:pPr>
    <w:rPr><w:b/><w:color w:val="1F2937"/><w:sz w:val="30"/><w:szCs w:val="30"/></w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading3">
    <w:name w:val="heading 3"/><w:basedOn w:val="Normal"/><w:pPr><w:keepNext/><w:spacing w:before="200" w:after="80"/></w:pPr>
    <w:rPr><w:b/><w:color w:val="374151"/><w:sz w:val="26"/><w:szCs w:val="26"/></w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading4">
    <w:name w:val="heading 4"/><w:basedOn w:val="Normal"/><w:pPr><w:keepNext/><w:spacing w:before="160" w:after="60"/></w:pPr>
    <w:rPr><w:b/><w:color w:val="374151"/><w:sz w:val="23"/><w:szCs w:val="23"/></w:rPr>
  </w:style>
</w:styles>"#;

/// Serialize `ir` as a valid OOXML `.docx` package and write atomically to `output`.
pub(crate) fn write_docx(
    ir: &DocumentIr,
    output: &Path,
    token: &JobToken,
) -> Result<ExportReport, ConvertError> {
    token.check()?;
    let bytes = build_docx_bytes(ir, token)?;
    atomic_write(output, None, |w| {
        w.write_all(&bytes)?;
        Ok(())
    })?;
    Ok(ExportReport {
        format: ExportFormat::Docx,
        primary_output: output.to_path_buf(),
        files_written: vec![output.to_path_buf()],
        pages_processed: ir.meta.source_pages,
        tables_exported: ir.collect_tables().len(),
        total_bytes: bytes.len() as u64,
    })
}

/// Build an in-memory `.docx` ZIP package from `ir`.
pub(crate) fn build_docx_bytes(ir: &DocumentIr, token: &JobToken) -> Result<Vec<u8>, ConvertError> {
    let mut rels = DocxRels::new();
    let mut body = String::with_capacity(4096);
    for block in &ir.blocks {
        token.check()?;
        write_block(&mut body, block, &ir.assets, &mut rels, 0);
    }

    let document_xml = format!(
        concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
            "<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" ",
            "xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" ",
            "xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\" ",
            "xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" ",
            "xmlns:pic=\"http://schemas.openxmlformats.org/drawingml/2006/picture\">",
            "<w:body>{body}",
            "<w:sectPr><w:pgSz w:w=\"11906\" w:h=\"16838\"/>",
            "<w:pgMar w:top=\"1134\" w:right=\"1134\" w:bottom=\"1134\" w:left=\"1134\"/></w:sectPr>",
            "</w:body></w:document>"
        ),
        body = body
    );

    let content_types = build_content_types(&rels.media);
    let doc_rels = rels.to_xml();

    let mut cursor = Cursor::new(Vec::new());
    {
        let mut zip = ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        write_zip_entry(
            &mut zip,
            "[Content_Types].xml",
            content_types.as_bytes(),
            opts,
        )?;
        write_zip_entry(&mut zip, "_rels/.rels", RELS_XML.as_bytes(), opts)?;
        write_zip_entry(&mut zip, "word/styles.xml", STYLES_XML.as_bytes(), opts)?;
        write_zip_entry(
            &mut zip,
            "word/_rels/document.xml.rels",
            doc_rels.as_bytes(),
            opts,
        )?;
        write_zip_entry(&mut zip, "word/document.xml", document_xml.as_bytes(), opts)?;
        for media in &rels.media {
            write_zip_entry(
                &mut zip,
                &format!("word/{}", media.target),
                &media.bytes,
                opts,
            )?;
        }
        zip.finish()
            .map_err(|e| ConvertError::Format(format!("docx zip finalize failed: {e}")))?;
    }
    Ok(cursor.into_inner())
}

fn write_zip_entry<W: Write + std::io::Seek>(
    zip: &mut ZipWriter<W>,
    name: &str,
    data: &[u8],
    opts: SimpleFileOptions,
) -> Result<(), ConvertError> {
    zip.start_file(name, opts)
        .map_err(|e| ConvertError::Format(format!("zip entry `{name}` failed: {e}")))?;
    zip.write_all(data)?;
    Ok(())
}

struct MediaPart {
    target: String,
    ext: &'static str,
    bytes: Vec<u8>,
}

struct DocxRels {
    next_id: usize,
    entries: Vec<(String, &'static str, String, bool)>,
    media: Vec<MediaPart>,
    drawing_seq: usize,
}

impl DocxRels {
    fn new() -> Self {
        Self {
            next_id: 2,
            entries: vec![(
                "rId1".into(),
                "http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles",
                "styles.xml".into(),
                false,
            )],
            media: Vec::new(),
            drawing_seq: 1,
        }
    }

    fn add_hyperlink(&mut self, url: &str) -> String {
        let id = format!("rId{}", self.next_id);
        self.next_id += 1;
        self.entries.push((
            id.clone(),
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink",
            url.to_owned(),
            true,
        ));
        id
    }

    fn add_image(&mut self, asset: &IrAsset) -> Option<String> {
        let (ext, bytes) = match asset.mime.as_str() {
            "image/jpeg" => ("jpeg", asset.bytes.clone()),
            "image/png" => ("png", asset.bytes.clone()),
            // Transcode WebP/other raster formats to PNG for universal Word compatibility; skip raw SVG.
            "image/svg+xml" => return None,
            _ => {
                let dyn_img = image::load_from_memory(&asset.bytes).ok()?;
                let rgba = dyn_img.to_rgba8();
                let mut png_buf = Vec::new();
                image::codecs::png::PngEncoder::new(&mut png_buf)
                    .write_image(&rgba, rgba.width(), rgba.height(), ColorType::Rgba8.into())
                    .ok()?;
                ("png", png_buf)
            }
        };
        let id = format!("rId{}", self.next_id);
        self.next_id += 1;
        let target = format!("media/image{}.{ext}", self.media.len() + 1);
        self.media.push(MediaPart {
            target: target.clone(),
            ext,
            bytes,
        });
        self.entries.push((
            id.clone(),
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships/image",
            target,
            false,
        ));
        Some(id)
    }

    fn to_xml(&self) -> String {
        let mut out = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
             <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
        );
        for (id, rel_type, target, external) in &self.entries {
            let mode = if *external {
                " TargetMode=\"External\""
            } else {
                ""
            };
            out.push_str(&format!(
                "<Relationship Id=\"{id}\" Type=\"{rel_type}\" Target=\"{}\"{mode}/>",
                escape_xml(target)
            ));
        }
        out.push_str("</Relationships>");
        out
    }
}

fn build_content_types(media: &[MediaPart]) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
         <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
         <Default Extension=\"xml\" ContentType=\"application/xml\"/>",
    );
    if media.iter().any(|m| m.ext == "png") {
        out.push_str("<Default Extension=\"png\" ContentType=\"image/png\"/>");
    }
    if media.iter().any(|m| m.ext == "jpeg") {
        out.push_str("<Default Extension=\"jpeg\" ContentType=\"image/jpeg\"/>");
    }
    out.push_str(
        "<Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/>\
         <Override PartName=\"/word/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml\"/>\
         </Types>",
    );
    out
}

#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
fn write_block(
    out: &mut String,
    block: &IrBlock,
    assets: &[IrAsset],
    rels: &mut DocxRels,
    indent_twips: u32,
) {
    match block {
        IrBlock::Heading { level, inlines } => {
            let style = match (*level).clamp(1, 4) {
                1 => "Heading1",
                2 => "Heading2",
                3 => "Heading3",
                _ => "Heading4",
            };
            out.push_str(&format!(
                "<w:p><w:pPr><w:pStyle w:val=\"{style}\"/></w:pPr>"
            ));
            write_inlines(out, inlines, rels);
            out.push_str("</w:p>");
        }
        IrBlock::Paragraph(inlines) => {
            out.push_str("<w:p>");
            if indent_twips > 0 {
                out.push_str(&format!(
                    "<w:pPr><w:ind w:left=\"{indent_twips}\"/></w:pPr>"
                ));
            }
            write_inlines(out, inlines, rels);
            out.push_str("</w:p>");
        }
        IrBlock::List {
            ordered,
            start,
            items,
        } => {
            for (i, item) in items.iter().enumerate() {
                let prefix = if *ordered {
                    format!("{}. ", start.saturating_add(i as u64))
                } else {
                    "• ".to_owned()
                };
                for (bi, child) in item.iter().enumerate() {
                    if bi == 0
                        && let IrBlock::Paragraph(inlines) = child
                    {
                        out.push_str(&format!(
                            "<w:p><w:pPr><w:ind w:left=\"{}\"/></w:pPr>",
                            indent_twips + 360
                        ));
                        let mut prefixed = Vec::with_capacity(inlines.len() + 1);
                        prefixed.push(IrInline::plain(prefix.clone()));
                        prefixed.extend(inlines.iter().cloned());
                        write_inlines(out, &prefixed, rels);
                        out.push_str("</w:p>");
                    } else {
                        if bi == 0 {
                            out.push_str(&format!(
                                "<w:p><w:pPr><w:ind w:left=\"{}\"/></w:pPr><w:r><w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>",
                                indent_twips + 360,
                                escape_xml(&prefix)
                            ));
                        }
                        write_block(out, child, assets, rels, indent_twips + 360);
                    }
                }
            }
        }
        IrBlock::CodeBlock { code, .. } => {
            for line in code.lines() {
                out.push_str(
                    "<w:p><w:pPr><w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"F3F4F6\"/>\
                     <w:spacing w:after=\"0\" w:line=\"240\" w:lineRule=\"auto\"/></w:pPr>\
                     <w:r><w:rPr><w:rFonts w:ascii=\"Consolas\" w:hAnsi=\"Consolas\"/><w:sz w:val=\"19\"/></w:rPr>\
                     <w:t xml:space=\"preserve\">",
                );
                out.push_str(&escape_xml(line));
                out.push_str("</w:t></w:r></w:p>");
            }
        }
        IrBlock::BlockQuote(children) => {
            for child in children {
                write_block(out, child, assets, rels, indent_twips + 480);
            }
        }
        IrBlock::Table(table) => write_table(out, table, rels),
        IrBlock::Image {
            asset_idx,
            alt,
            width_pt,
        } => {
            if let Some(asset) = assets.get(*asset_idx)
                && let Some(rid) = rels.add_image(asset)
            {
                let mut w_pt = width_pt
                    .unwrap_or_else(|| (asset.width as f32 * 0.75).clamp(72.0, 440.0))
                    .clamp(48.0, 460.0);
                let aspect = asset.height.max(1) as f32 / asset.width.max(1) as f32;
                let mut h_pt = (w_pt * aspect).max(24.0);
                if h_pt > 620.0 {
                    let shrink = 620.0 / h_pt;
                    h_pt = 620.0;
                    w_pt = (w_pt * shrink).max(24.0);
                }
                let cx = (w_pt * 12_700.0).round() as u64;
                let cy = (h_pt * 12_700.0).round() as u64;
                let doc_id = rels.drawing_seq;
                rels.drawing_seq += 1;
                out.push_str(&format!(
                    "<w:p><w:r><w:drawing><wp:inline distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\">\
                     <wp:extent cx=\"{cx}\" cy=\"{cy}\"/>\
                     <wp:docPr id=\"{doc_id}\" name=\"Picture {doc_id}\" descr=\"{}\"/>\
                     <a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\">\
                     <pic:pic><pic:nvPicPr><pic:cNvPr id=\"{doc_id}\" name=\"Picture {doc_id}\"/><pic:cNvPicPr/></pic:nvPicPr>\
                     <pic:blipFill><a:blip r:embed=\"{rid}\"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>\
                     <pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm>\
                     <a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr>\
                     </pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>",
                    escape_xml(alt)
                ));
            }
        }
        IrBlock::Rule => {
            out.push_str(
                "<w:p><w:pPr><w:pBdr><w:bottom w:val=\"single\" w:sz=\"6\" w:space=\"1\" w:color=\"CBD5E1\"/></w:pBdr></w:pPr></w:p>",
            );
        }
        IrBlock::PageBreak => {
            out.push_str("<w:p><w:r><w:br w:type=\"page\"/></w:r></w:p>");
        }
    }
}

fn write_table(out: &mut String, table: &IrTable, rels: &mut DocxRels) {
    let cols = table.col_count();
    if cols == 0 {
        return;
    }
    let total_w = 9638usize;
    let col_w = (total_w / cols.max(1)).max(180);
    let actual_tbl_w = col_w.saturating_mul(cols);
    out.push_str(&format!(
        "<w:tbl><w:tblPr><w:tblW w:w=\"{actual_tbl_w}\" w:type=\"dxa\"/>\
         <w:tblBorders>\
         <w:top w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"CBD5E1\"/>\
         <w:left w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"CBD5E1\"/>\
         <w:bottom w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"CBD5E1\"/>\
         <w:right w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"CBD5E1\"/>\
         <w:insideH w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"E2E8F0\"/>\
         <w:insideV w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"E2E8F0\"/>\
         </w:tblBorders></w:tblPr><w:tblGrid>"
    ));
    for _ in 0..cols {
        out.push_str(&format!("<w:gridCol w:w=\"{col_w}\"/>"));
    }
    out.push_str("</w:tblGrid>");
    if !table.headers.is_empty() {
        write_table_row(
            out,
            &table.headers,
            cols,
            col_w,
            true,
            &table.alignments,
            rels,
        );
    }
    for row in &table.rows {
        write_table_row(out, row, cols, col_w, false, &table.alignments, rels);
    }
    out.push_str("</w:tbl>");
}

fn write_table_row(
    out: &mut String,
    cells: &[Vec<IrInline>],
    cols: usize,
    col_w: usize,
    is_header: bool,
    alignments: &[ColumnAlign],
    rels: &mut DocxRels,
) {
    out.push_str("<w:tr>");
    for c in 0..cols {
        out.push_str(&format!(
            "<w:tc><w:tcPr><w:tcW w:w=\"{col_w}\" w:type=\"dxa\"/>"
        ));
        if is_header {
            out.push_str("<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"F1F5F9\"/>");
        }
        out.push_str("</w:tcPr><w:p>");
        let jc = match alignments.get(c).copied().unwrap_or_default() {
            ColumnAlign::Left => "left",
            ColumnAlign::Center => "center",
            ColumnAlign::Right => "right",
        };
        // Strict ECMA-376 CT_PPr order: spacing before jc.
        out.push_str(&format!(
            "<w:pPr><w:spacing w:after=\"40\"/><w:jc w:val=\"{jc}\"/></w:pPr>"
        ));
        if let Some(inlines) = cells.get(c) {
            if is_header {
                let bold_runs: Vec<IrInline> = inlines
                    .iter()
                    .cloned()
                    .map(|mut r| {
                        r.bold = true;
                        r
                    })
                    .collect();
                write_inlines(out, &bold_runs, rels);
            } else {
                write_inlines(out, inlines, rels);
            }
        }
        out.push_str("</w:p></w:tc>");
    }
    out.push_str("</w:tr>");
}

fn write_inlines(out: &mut String, inlines: &[IrInline], rels: &mut DocxRels) {
    for run in inlines {
        if run.text == "\n" {
            out.push_str("<w:r><w:br/></w:r>");
            continue;
        }
        let link_rid = run
            .link
            .as_deref()
            .filter(|u| is_safe_external_uri(u))
            .map(|u| rels.add_hyperlink(u.trim()));

        if let Some(rid) = &link_rid {
            out.push_str(&format!("<w:hyperlink r:id=\"{rid}\">"));
        }
        // Strict ECMA-376 CT_RPr order: rFonts -> b -> i -> strike -> color -> u.
        out.push_str("<w:r><w:rPr>");
        if run.code {
            out.push_str("<w:rFonts w:ascii=\"Consolas\" w:hAnsi=\"Consolas\"/>");
        }
        if run.bold {
            out.push_str("<w:b/>");
        }
        if run.italic {
            out.push_str("<w:i/>");
        }
        if run.strike {
            out.push_str("<w:strike/>");
        }
        if link_rid.is_some() {
            out.push_str("<w:color w:val=\"2563EB\"/><w:u w:val=\"single\"/>");
        } else if let Some([r, g, b]) = run.color_rgb {
            out.push_str(&format!("<w:color w:val=\"{r:02X}{g:02X}{b:02X}\"/>"));
        }
        out.push_str("</w:rPr>");
        for (li, piece) in run.text.split('\n').enumerate() {
            if li > 0 {
                out.push_str("<w:br/>");
            }
            out.push_str("<w:t xml:space=\"preserve\">");
            out.push_str(&escape_xml(piece));
            out.push_str("</w:t>");
        }
        out.push_str("</w:r>");
        if link_rid.is_some() {
            out.push_str("</w:hyperlink>");
        }
    }
}
