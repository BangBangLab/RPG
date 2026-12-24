//! Comprehensive end-to-end conversion tests for `rpg-convert` with independent
//! cross-engine Oracles (`hayro` + `lopdf`, `docxleaf` + `roxmltree`, `calamine`,
//! `csv`, `tiff`, `image`) and security/regression assertions from Review Gate 2.
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![allow(clippy::too_many_lines)]
use calamine::{Data, Reader, open_workbook_auto};
use image::{ColorType, ImageEncoder};
use rpg_convert::ir::{ColumnAlign, DocumentIr, IrBlock, IrInline, IrMeta, IrTable};
use rpg_convert::readers::markdown::parse_markdown_str;
use rpg_convert::writers::html::render_html_string;
use rpg_convert::{
    ConvertError, CreateOptions, ExportFormat, ExportOptions, PageSizePreset, create_pdf,
    export_pdf, ir_to_pdf,
};
use rpg_io::{FontRole, OpenPolicy, ResourceLocator, shared_font_ref};
use rpg_model::{JobToken, OcrConfig, PageIndex, ResourceLimits};
use rpg_ocr::OcrEngine;
use rpg_pdf::PdfDocument;
use rpg_render::{RenderTheme, rasterize_page};
use rpg_text::{extract_page_structured, extract_page_text};
use std::fs;
use std::io::{Cursor, Read};
use std::path::Path;
use tempfile::tempdir;
use tiff::decoder::Decoder;

fn write_test_png(path: &Path, w: u32, h: u32, rgb: [u8; 3]) {
    let mut pixels = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        for x in 0..w {
            if (x + y) % 16 < 8 {
                pixels.extend_from_slice(&rgb);
            } else {
                pixels.extend_from_slice(&[240, 244, 248]);
            }
        }
    }
    let mut buf = Vec::new();
    image::codecs::png::PngEncoder::new(&mut buf)
        .write_image(&pixels, w, h, ColorType::Rgb8.into())
        .unwrap();
    fs::write(path, buf).unwrap();
}

fn count_non_white_pixels(doc: &PdfDocument, page: PageIndex) -> usize {
    let bmp = rasterize_page(
        doc,
        page,
        1.0,
        RenderTheme::Normal,
        true,
        &ResourceLimits::default(),
    )
    .unwrap();
    bmp.to_rgb8()
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|px| px[0] < 245 || px[1] < 245 || px[2] < 245)
        .count()
}

#[test]
fn markdown_html_csv_to_pdf_dual_engine_and_outline_validation() {
    let dir = tempdir().unwrap();
    let img_path = dir.path().join("chart.png");
    write_test_png(&img_path, 160, 80, [37, 99, 235]);

    // 1. Rich bilingual Markdown -> PDF
    let md_path = dir.path().join("report.md");
    let md = "\
# RPG 架构报告 Architecture Report

欢迎使用 **RPG (Rust PDF Glyph)** — 一款 *纯 Rust*、零外部运行时的 PDF 引擎。访问 [项目主页](https://example.org/rpg)。

## 核心指标 Key Metrics

| 模块 | 耗时 ms | 状态 |
| --- | ---: | :---: |
| Open 2000p | 5.4 | PASS |
| OCR Pipeline | 120.5 | PASS |
| Table Export | 8.2 | PASS |

### 代码示例 Code Sample

```rust
fn hello_rpg() -> &'static str {
    \"pure-rust-pdf\"
}
```

> 引用：所有格式转换均通过统一 DocumentIr 完成。

- 支持 Markdown / Word / HTML / Excel / CSV
- 支持多页 TIFF 与矢量 SVG

![架构示意](chart.png)
";
    fs::write(&md_path, md).unwrap();

    let md_pdf = dir.path().join("from_md.pdf");
    let rep = create_pdf(
        &[md_path],
        &CreateOptions::default(),
        None,
        &md_pdf,
        &JobToken::new(),
    )
    .unwrap();
    assert!(rep.page_count >= 1);
    assert!(rep.output_bytes > 1024);

    // Dual-engine verification: hayro (`PdfDocument`) + `lopdf`
    let limits = ResourceLimits::default();
    let doc = PdfDocument::open(&md_pdf, "", OpenPolicy::Auto, &limits).unwrap();
    assert_eq!(doc.page_count(), rep.page_count);
    assert!(
        !doc.outline().is_empty(),
        "expected /Outlines bookmarks generated from Markdown headings"
    );
    let mut full_text = String::new();
    for p in 0..doc.page_count() {
        full_text.push_str(
            &extract_page_text(&doc, PageIndex(p as u32))
                .unwrap()
                .plain_text(),
        );
        full_text.push('\n');
    }
    assert!(
        full_text.contains("Architecture Report"),
        "missing English heading: {full_text}"
    );
    if shared_font_ref(FontRole::CjkRegular).is_some() {
        assert!(
            full_text.contains("架构报告"),
            "missing Chinese heading: {full_text}"
        );
    }
    assert!(
        full_text.contains("Open 2000p"),
        "missing table content: {full_text}"
    );
    assert!(
        full_text.contains("pure-rust-pdf"),
        "missing code block: {full_text}"
    );
    assert!(count_non_white_pixels(&doc, PageIndex(0)) > 500);

    let lo = lopdf::Document::load(&md_pdf).unwrap();
    assert_eq!(lo.get_pages().len(), rep.page_count);

    // 2. HTML5 -> PDF (must strip <script> & block javascript: links)
    let html_path = dir.path().join("page.html");
    fs::write(
        &html_path,
        "<!doctype html><html><head><title>Spec &amp; Guide</title>\
         <style>body{color:red}</style><script>alert('XSS_PAYLOAD')</script></head>\
         <body><h1>HTML Title</h1><p>Clean body text and <a href=\"javascript:evil()\">BadLink</a>.</p>\
         <table><tr><th>Item</th><th>Qty</th></tr><tr><td>Rust</td><td>42</td></tr></table>\
         </body></html>",
    )
    .unwrap();
    let html_pdf = dir.path().join("from_html.pdf");
    create_pdf(
        &[html_path],
        &CreateOptions::default(),
        None,
        &html_pdf,
        &JobToken::new(),
    )
    .unwrap();
    let hdoc = PdfDocument::open(&html_pdf, "", OpenPolicy::Auto, &limits).unwrap();
    let htxt = extract_page_text(&hdoc, PageIndex(0)).unwrap().plain_text();
    assert!(htxt.contains("HTML Title") && htxt.contains("Clean body text"));
    assert!(
        !htxt.contains("XSS_PAYLOAD"),
        "script body leaked into PDF: {htxt}"
    );

    // 3. CSV -> PDF
    let csv_path = dir.path().join("metrics.csv");
    fs::write(
        &csv_path,
        "Engine,LatencyMs,Score\nRPG,5.2,99.5\nLegacy,850.0,-12.5\n",
    )
    .unwrap();
    let csv_pdf = dir.path().join("from_csv.pdf");
    create_pdf(
        &[csv_path],
        &CreateOptions::default(),
        None,
        &csv_pdf,
        &JobToken::new(),
    )
    .unwrap();
    let cdoc = PdfDocument::open(&csv_pdf, "", OpenPolicy::Auto, &limits).unwrap();
    let ctxt = extract_page_text(&cdoc, PageIndex(0)).unwrap().plain_text();
    assert!(ctxt.contains("RPG") && ctxt.contains("5.2") && ctxt.contains("-12.5"));
}

#[test]
fn pdf_export_all_structured_formats_and_cross_engine_roundtrips() {
    let dir = tempdir().unwrap();
    let limits = ResourceLimits::default();

    // Build a deterministic 2-page PDF with headings, body text, and a bordered 3-column table.
    let ir = DocumentIr {
        meta: IrMeta {
            title: Some("Quarterly Financial Summary".into()),
            author: Some("RPG Suite".into()),
            ..IrMeta::default()
        },
        blocks: vec![
            IrBlock::Heading {
                level: 1,
                inlines: vec![IrInline::bold("Quarterly Financial Summary")],
            },
            IrBlock::Paragraph(vec![IrInline::plain(
                "This report summarizes pure-Rust conversion accuracy across every output format.",
            )]),
            IrBlock::Table(IrTable {
                name: Some("Revenue".into()),
                headers: vec![
                    vec![IrInline::bold("Quarter")],
                    vec![IrInline::bold("Revenue")],
                    vec![IrInline::bold("Notes")],
                ],
                rows: vec![
                    vec![
                        vec![IrInline::plain("Q1")],
                        vec![IrInline::plain("1250.5")],
                        vec![IrInline::plain("Stable")],
                    ],
                    vec![
                        vec![IrInline::plain("Q2")],
                        vec![IrInline::plain("1840")],
                        vec![IrInline::plain("=SUM(B2:B2)")],
                    ],
                ],
                alignments: vec![ColumnAlign::Left, ColumnAlign::Right, ColumnAlign::Left],
            }),
            IrBlock::PageBreak,
            IrBlock::Heading {
                level: 2,
                inlines: vec![IrInline::bold("Appendix Section")],
            },
            IrBlock::Paragraph(vec![IrInline::plain(
                "Second page content verified across Markdown, HTML, DOCX, TXT, CSV, and XLSX.",
            )]),
        ],
        assets: Vec::new(),
    };

    let src_pdf = dir.path().join("source.pdf");
    ir_to_pdf(&ir, &CreateOptions::default(), &src_pdf, &JobToken::new()).unwrap();
    let doc = PdfDocument::open(&src_pdf, "", OpenPolicy::Auto, &limits).unwrap();
    assert_eq!(doc.page_count(), 2);

    // 1. Export -> Markdown
    let out_md = dir.path().join("out.md");
    let rep_md = export_pdf(
        &doc,
        &ExportOptions::new(ExportFormat::Markdown),
        None,
        &out_md,
        &JobToken::new(),
    )
    .unwrap();
    assert_eq!(rep_md.pages_processed, 2);
    assert!(
        rep_md.tables_exported >= 1,
        "expected table detected in PDF"
    );
    let md_str = fs::read_to_string(&out_md).unwrap();
    assert!(md_str.contains("Quarterly Financial Summary"));
    assert!(md_str.contains("1250.5") && md_str.contains('|'));
    assert!(md_str.contains("Appendix Section"));

    // 2. Export -> HTML5
    let out_html = dir.path().join("out.html");
    export_pdf(
        &doc,
        &ExportOptions::new(ExportFormat::Html),
        None,
        &out_html,
        &JobToken::new(),
    )
    .unwrap();
    let html_str = fs::read_to_string(&out_html).unwrap();
    assert!(html_str.contains("<!DOCTYPE html>") && html_str.contains("<table>"));
    assert!(html_str.contains("1250.5"));

    // 3. Export -> TXT
    let out_txt = dir.path().join("out.txt");
    export_pdf(
        &doc,
        &ExportOptions::new(ExportFormat::Text),
        None,
        &out_txt,
        &JobToken::new(),
    )
    .unwrap();
    let txt_str = fs::read_to_string(&out_txt).unwrap();
    assert!(txt_str.contains("Quarterly Financial Summary") && txt_str.contains("--- Page 2 ---"));

    // 4. Export -> DOCX + Independent Oracles (`zip` + `roxmltree` + `docxleaf` + roundtrip back to PDF!)
    let out_docx = dir.path().join("out.docx");
    export_pdf(
        &doc,
        &ExportOptions::new(ExportFormat::Docx),
        None,
        &out_docx,
        &JobToken::new(),
    )
    .unwrap();
    let docx_bytes = fs::read(&out_docx).unwrap();
    {
        let mut archive = zip::ZipArchive::new(Cursor::new(&docx_bytes)).unwrap();
        let mut doc_xml = String::new();
        for name in [
            "[Content_Types].xml",
            "_rels/.rels",
            "word/styles.xml",
            "word/_rels/document.xml.rels",
            "word/document.xml",
        ] {
            let mut f = archive.by_name(name).unwrap();
            let mut xml = String::new();
            f.read_to_string(&mut xml).unwrap();
            roxmltree::Document::parse(&xml)
                .unwrap_or_else(|e| panic!("invalid XML in {name}: {e}"));
            if name == "word/document.xml" {
                doc_xml = xml;
            }
        }
        assert!(
            doc_xml.contains("<w:tblGrid>"),
            "missing required OOXML <w:tblGrid>"
        );
    }
    let docx_md = docxleaf::to_markdown(&docx_bytes).unwrap();
    assert!(
        docx_md.contains("Quarterly Financial Summary"),
        "docxleaf output: {docx_md}"
    );
    assert!(
        docx_md.contains("1250.5"),
        "docxleaf missing table cell: {docx_md}"
    );

    let roundtrip_docx_pdf = dir.path().join("docx_roundtrip.pdf");
    create_pdf(
        &[out_docx],
        &CreateOptions::default(),
        None,
        &roundtrip_docx_pdf,
        &JobToken::new(),
    )
    .unwrap();
    let rt_doc = PdfDocument::open(&roundtrip_docx_pdf, "", OpenPolicy::Auto, &limits).unwrap();
    assert!(rt_doc.page_count() >= 1);

    // 5. Export -> CSV + formula-injection neutralization check
    let out_csv = dir.path().join("out.csv");
    export_pdf(
        &doc,
        &ExportOptions::new(ExportFormat::Csv),
        None,
        &out_csv,
        &JobToken::new(),
    )
    .unwrap();
    let mut rdr = csv::ReaderBuilder::new()
        .has_headers(false)
        .from_path(&out_csv)
        .unwrap();
    let csv_rows: Vec<Vec<String>> = rdr
        .records()
        .map(|r| r.unwrap().iter().map(ToOwned::to_owned).collect())
        .collect();
    assert!(
        csv_rows.len() >= 3,
        "expected header + 2 data rows: {csv_rows:?}"
    );
    assert!(
        csv_rows.iter().any(|r| r.iter().any(|c| c == "1250.5")),
        "expected cell == \"1250.5\" in csv_rows: {csv_rows:?}"
    );
    // Verify formula cell `=SUM(B2:B2)` was neutralized with leading `'`
    assert!(
        csv_rows
            .iter()
            .any(|r| r.iter().any(|c| c.starts_with("'=SUM"))),
        "expected formula cell neutralized in CSV: {csv_rows:?}"
    );

    // 6. Export -> XLSX + Independent Oracle `calamine` + roundtrip back to PDF!
    let out_xlsx = dir.path().join("out.xlsx");
    export_pdf(
        &doc,
        &ExportOptions::new(ExportFormat::Xlsx),
        None,
        &out_xlsx,
        &JobToken::new(),
    )
    .unwrap();
    let mut wb = open_workbook_auto(&out_xlsx).unwrap();
    let sheets = wb.sheet_names();
    assert!(!sheets.is_empty());
    let range = wb.worksheet_range(&sheets[0]).unwrap();
    assert!(range.height() >= 3 && range.width() >= 3);
    let has_numeric_1250 = range
        .rows()
        .flat_map(|r| r.iter())
        .any(|cell| matches!(cell, Data::Float(v) if (*v - 1250.5).abs() < 1e-6));
    assert!(
        has_numeric_1250,
        "expected numeric 1250.5 preserved in XLSX"
    );

    let roundtrip_xlsx_pdf = dir.path().join("xlsx_roundtrip.pdf");
    create_pdf(
        &[out_xlsx],
        &CreateOptions::default(),
        None,
        &roundtrip_xlsx_pdf,
        &JobToken::new(),
    )
    .unwrap();
    let xdoc = PdfDocument::open(&roundtrip_xlsx_pdf, "", OpenPolicy::Auto, &limits).unwrap();
    let xtxt = extract_page_text(&xdoc, PageIndex(0)).unwrap().plain_text();
    assert!(xtxt.contains("1250.5") && xtxt.contains("Quarter"));
}

#[test]
fn pdf_image_exports_multipage_tiff_and_svg_to_pdf_roundtrip() {
    let dir = tempdir().unwrap();
    let limits = ResourceLimits::default();

    let ir = DocumentIr {
        meta: IrMeta::default(),
        blocks: vec![
            IrBlock::Heading {
                level: 1,
                inlines: vec![IrInline::bold("Page One Image Export")],
            },
            IrBlock::PageBreak,
            IrBlock::Heading {
                level: 1,
                inlines: vec![IrInline::bold("Page Two Image Export")],
            },
        ],
        assets: Vec::new(),
    };
    let src_pdf = dir.path().join("two_pages.pdf");
    ir_to_pdf(&ir, &CreateOptions::default(), &src_pdf, &JobToken::new()).unwrap();
    let doc = PdfDocument::open(&src_pdf, "", OpenPolicy::Auto, &limits).unwrap();

    // Multi-page PNG via filename stem (Review Gate 2 P0-10 regression check!)
    let png_target = dir.path().join("slides.png");
    let mut png_opts = ExportOptions::new(ExportFormat::Png);
    png_opts.dpi = 72.0;
    let rep_png = export_pdf(&doc, &png_opts, None, &png_target, &JobToken::new()).unwrap();
    assert_eq!(rep_png.files_written.len(), 2);
    assert!(dir.path().join("slides-0001.png").is_file());
    assert!(dir.path().join("slides-0002.png").is_file());
    assert!(
        !png_target.is_dir(),
        "must NOT create a directory named slides.png/"
    );

    // JPEG & WebP export into directories
    for (fmt, sub) in [(ExportFormat::Jpeg, "jpgs"), (ExportFormat::Webp, "webps")] {
        let out_dir = dir.path().join(sub);
        let mut opts = ExportOptions::new(fmt);
        opts.dpi = 72.0;
        let rep = export_pdf(&doc, &opts, None, &out_dir, &JobToken::new()).unwrap();
        assert_eq!(rep.files_written.len(), 2);
        for f in &rep.files_written {
            let img = image::open(f).unwrap();
            assert!(img.width() > 100 && img.height() > 100);
        }
    }

    // Multi-page TIFF export -> verify exact 2 IFD frames!
    let tiff_path = dir.path().join("archive.tif");
    let mut tiff_opts = ExportOptions::new(ExportFormat::Tiff);
    tiff_opts.dpi = 72.0;
    let rep_tiff = export_pdf(&doc, &tiff_opts, None, &tiff_path, &JobToken::new()).unwrap();
    assert_eq!(rep_tiff.files_written.len(), 1);
    {
        let mut dec = Decoder::new(Cursor::new(fs::read(&tiff_path).unwrap())).unwrap();
        let mut frames = 1usize;
        while dec.more_images() {
            dec.next_image().unwrap();
            frames += 1;
        }
        assert_eq!(frames, 2, "expected 2 frames in multi-page TIFF");
    }

    // Vector SVG (with malicious `<image href="/etc/hosts"/>` that MUST be blocked safely!)
    let svg_path = dir.path().join("diagram.svg");
    fs::write(
        &svg_path,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"240\" height=\"120\">\
         <rect x=\"10\" y=\"10\" width=\"220\" height=\"100\" fill=\"#2563eb\" rx=\"8\"/>\
         <circle cx=\"120\" cy=\"60\" r=\"30\" fill=\"#facc15\"/>\
         <image href=\"/etc/hosts\" x=\"0\" y=\"0\" width=\"40\" height=\"40\"/>\
         </svg>",
    )
    .unwrap();

    // Combine 2-frame TIFF + 1 SVG -> 3-page PDF via `FitImage`!
    let combined_pdf = dir.path().join("tiff_and_svg.pdf");
    let create_opts = CreateOptions {
        page_size: PageSizePreset::FitImage,
        ..CreateOptions::default()
    };
    let crep = create_pdf(
        &[tiff_path, svg_path],
        &create_opts,
        None,
        &combined_pdf,
        &JobToken::new(),
    )
    .unwrap();
    assert_eq!(crep.page_count, 3);
    let cdoc = PdfDocument::open(&combined_pdf, "", OpenPolicy::Auto, &limits).unwrap();
    assert_eq!(cdoc.page_count(), 3);
    for p in 0..3 {
        assert!(
            count_non_white_pixels(&cdoc, PageIndex(p)) > 200,
            "page {} rendered blank",
            p + 1
        );
    }
}

#[test]
fn image_to_searchable_ocr_pdf_and_structured_3tr_extraction() {
    let locator = ResourceLocator::new();
    let Ok(engine) = OcrEngine::load(OcrConfig::default(), &locator) else {
        eprintln!("skipping OCR image-to-PDF test: offline models not found");
        return;
    };

    let dir = tempdir().unwrap();
    let limits = ResourceLimits::default();

    // Synthesize a clean high-contrast PDF, rasterize to PNG (pure image, no text), then image -> OCR PDF!
    let ir = DocumentIr {
        meta: IrMeta::default(),
        blocks: vec![IrBlock::Heading {
            level: 1,
            inlines: vec![IrInline::bold("RPG OFFLINE OCR 2026")],
        }],
        assets: Vec::new(),
    };
    let temp_pdf = dir.path().join("seed.pdf");
    ir_to_pdf(&ir, &CreateOptions::default(), &temp_pdf, &JobToken::new()).unwrap();
    let seed_doc = PdfDocument::open(&temp_pdf, "", OpenPolicy::Auto, &limits).unwrap();

    let scan_png = dir.path().join("scan.png");
    let mut exp = ExportOptions::new(ExportFormat::Png);
    exp.dpi = 200.0;
    export_pdf(&seed_doc, &exp, None, &scan_png, &JobToken::new()).unwrap();

    let searchable_pdf = dir.path().join("searchable.pdf");
    let copts = CreateOptions {
        ocr_images: true,
        ..CreateOptions::default()
    };
    let crep = create_pdf(
        &[scan_png],
        &copts,
        Some(&engine),
        &searchable_pdf,
        &JobToken::new(),
    )
    .unwrap();
    assert_eq!(crep.page_count, 1);
    assert_eq!(crep.ocr_pages_baked, 1);

    // Verify native text extraction, `extract_page_structured` (`3 Tr` regression check!), and MD export
    let sdoc = PdfDocument::open(&searchable_pdf, "", OpenPolicy::Auto, &limits).unwrap();
    let native_txt = extract_page_text(&sdoc, PageIndex(0)).unwrap().plain_text();
    assert!(
        native_txt.to_ascii_uppercase().contains("OCR") || native_txt.contains("2026"),
        "expected OCR text in searchable PDF: {native_txt}"
    );
    let structured = extract_page_structured(&sdoc, PageIndex(0), false, &limits).unwrap();
    assert!(
        !structured.lines.is_empty(),
        "extract_page_structured must preserve 3 Tr invisible OCR text!"
    );

    let exported_md = dir.path().join("from_ocr.md");
    let mut no_ocr = ExportOptions::new(ExportFormat::Markdown);
    no_ocr.auto_ocr = false;
    export_pdf(&sdoc, &no_ocr, None, &exported_md, &JobToken::new()).unwrap();
    let md = fs::read_to_string(&exported_md).unwrap();
    assert!(
        md.to_ascii_uppercase().contains("OCR") || md.contains("2026"),
        "expected exported MD from searchable PDF to contain OCR text: {md}"
    );
}

#[test]
fn security_path_traversal_unsafe_urls_cancellation_and_1bit_tiff() {
    let dir = tempdir().unwrap();

    // 1. Path traversal & empty base_dir regression check (Review Gate 2 P0-1)
    let md_attack = "![abs](/etc/hosts)\n![rel](../../../../etc/hosts)\n![ok](missing.png)\n";
    let ir_empty_base =
        parse_markdown_str(md_attack, Some(Path::new("")), &JobToken::new()).unwrap();
    assert!(
        ir_empty_base.assets.is_empty(),
        "empty base_dir must NEVER load arbitrary local files"
    );

    // 2. Unsafe URL schemes (`javascript:`, UNC `//attacker/share`) stripped from HTML
    let ir_links = parse_markdown_str(
        "[bad1](javascript:alert(1)) [bad2](//attacker/share) [good](https://example.org)",
        None,
        &JobToken::new(),
    )
    .unwrap();
    let html = render_html_string(&ir_links);
    assert!(!html.contains("javascript:"));
    assert!(!html.contains("//attacker/share"));
    assert!(html.contains("https://example.org"));

    // 3. Cooperative cancellation via `JobToken::cancel()`
    let token = JobToken::new();
    token.cancel();
    let out = dir.path().join("cancelled.pdf");
    let err = ir_to_pdf(&ir_links, &CreateOptions::default(), &out, &token).unwrap_err();
    assert!(
        matches!(err, ConvertError::Cancelled),
        "expected Cancelled error, got: {err:?}"
    );
    assert!(!out.exists());

    // 4. 1-bit bilevel TIFF unpacking regression check (Review Gate 2 P0-7)
    // Construct a minimal valid little-endian 16x8 1-bit TIFF (BlackIsZero):
    // top 4 rows = 0x00 (black), bottom 4 rows = 0xFF (white).
    let tif_1bit = dir.path().join("bilevel.tif");
    fs::write(&tif_1bit, build_minimal_1bit_tiff_16x8()).unwrap();
    let bilevel_pdf = dir.path().join("bilevel.pdf");
    let copts = CreateOptions {
        page_size: PageSizePreset::FitImage,
        ..CreateOptions::default()
    };
    create_pdf(&[tif_1bit], &copts, None, &bilevel_pdf, &JobToken::new()).unwrap();
    let bdoc = PdfDocument::open(
        &bilevel_pdf,
        "",
        OpenPolicy::Auto,
        &ResourceLimits::default(),
    )
    .unwrap();
    let bmp = rasterize_page(
        &bdoc,
        PageIndex(0),
        1.0,
        RenderTheme::Normal,
        true,
        &ResourceLimits::default(),
    )
    .unwrap();
    let rgb = bmp.to_rgb8();
    let dark_pixels = rgb
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|px| px[0] < 40 && px[1] < 40 && px[2] < 40)
        .count();
    let total_pixels = (bmp.width * bmp.height) as usize;
    // Roughly half the image is black (top 4 of 8 rows); previously 1-bit corruption produced <15% dark!
    assert!(
        dark_pixels * 10 > total_pixels * 3,
        "1-bit TIFF expected ~50% dark pixels, got {dark_pixels}/{total_pixels}"
    );
}

fn build_minimal_1bit_tiff_16x8() -> Vec<u8> {
    // Little-endian TIFF: 8-byte header, IFD at offset 8 (7 entries = 2 + 84 + 4 = 90 bytes),
    // pixel strip at offset 98 (16 bytes: 8 rows * 2 packed bytes/row).
    let mut b = Vec::new();
    b.extend_from_slice(b"II"); // little-endian
    b.extend_from_slice(&42u16.to_le_bytes());
    b.extend_from_slice(&8u32.to_le_bytes()); // IFD offset
    let entry = |b: &mut Vec<u8>, tag: u16, ty: u16, count: u32, val: u32| {
        b.extend_from_slice(&tag.to_le_bytes());
        b.extend_from_slice(&ty.to_le_bytes());
        b.extend_from_slice(&count.to_le_bytes());
        b.extend_from_slice(&val.to_le_bytes());
    };
    b.extend_from_slice(&7u16.to_le_bytes()); // 7 tags sorted by tag ID
    entry(&mut b, 256, 3, 1, 16); // ImageWidth = 16
    entry(&mut b, 257, 3, 1, 8); // ImageLength = 8
    entry(&mut b, 258, 3, 1, 1); // BitsPerSample = 1
    entry(&mut b, 259, 3, 1, 1); // Compression = None
    entry(&mut b, 262, 3, 1, 1); // PhotometricInterpretation = BlackIsZero
    entry(&mut b, 273, 4, 1, 98); // StripOffsets = 98
    entry(&mut b, 279, 4, 1, 16); // StripByteCounts = 16
    b.extend_from_slice(&0u32.to_le_bytes()); // next IFD = 0
    assert_eq!(b.len(), 98);
    b.extend_from_slice(&[0x00u8; 8]); // top 4 rows: all black
    b.extend_from_slice(&[0xFFu8; 8]); // bottom 4 rows: all white
    b
}
