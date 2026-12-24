//! CLI subcommands `export` (PDF -> MD/HTML/DOCX/TXT/CSV/XLSX/PNG/JPG/WebP/TIFF)
//! and `create` (MD/HTML/DOCX/CSV/XLSX/ODS/TXT/Images/TIFF/SVG -> PDF).

use crate::args::next_arg;
use crate::pdfa_cmds::parse_attachment_spec;
use anyhow::{Context, Result, bail};
use rpg_convert::{
    CreateOptions, ExportFormat, ExportOptions, PageSizePreset, create_pdf, export_pdf,
};
use rpg_io::{OpenPolicy, ResourceLocator};
use rpg_model::{JobToken, OcrConfig, PdfALevel, ResourceLimits};
use rpg_ocr::OcrEngine;
use rpg_pdf::PdfDocument;
use rpg_render::RenderTheme;
use std::path::PathBuf;
use std::time::Instant;

pub(crate) fn cmd_export(args: &[String]) -> Result<()> {
    let mut input: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut format: Option<ExportFormat> = None;
    let mut pages = String::new();
    let mut dpi = 150.0f32;
    let mut jpeg_quality = 88u8;
    let mut theme = RenderTheme::Normal;
    let mut auto_ocr = true;
    let mut extract_images = true;
    let mut model_dir: Option<PathBuf> = None;
    let mut password = String::new();
    let mut policy = OpenPolicy::Auto;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" | "-o" => output = Some(PathBuf::from(next_arg(args, &mut i, "--out")?)),
            "--to" | "--format" | "-f" => {
                format = Some(ExportFormat::parse(&next_arg(args, &mut i, "--to")?)?);
            }
            "--pages" => pages = next_arg(args, &mut i, "--pages")?,
            "--dpi" => {
                dpi = next_arg(args, &mut i, "--dpi")?.parse()?;
                if !dpi.is_finite() || dpi <= 0.0 {
                    bail!("--dpi must be a finite positive number");
                }
            }
            "--quality" => jpeg_quality = next_arg(args, &mut i, "--quality")?.parse()?,
            "--theme" => {
                theme = match next_arg(args, &mut i, "--theme")?.as_str() {
                    "normal" => RenderTheme::Normal,
                    "sepia" => RenderTheme::Sepia,
                    "dark" => RenderTheme::DarkInvert,
                    other => bail!("unknown theme `{other}` (expected normal|sepia|dark)"),
                };
            }
            "--no-ocr" => auto_ocr = false,
            "--no-images" => extract_images = false,
            "--model-dir" => {
                model_dir = Some(PathBuf::from(next_arg(args, &mut i, "--model-dir")?));
            }
            "--password" => password = next_arg(args, &mut i, "--password")?,
            "--safe-io" => policy = OpenPolicy::SafePaged,
            s if s.starts_with('-') => bail!("unknown flag `{s}`"),
            s => input = Some(PathBuf::from(s)),
        }
        i += 1;
    }

    let input = input.context(
        "usage: rpg-cli export <file.pdf> --out <out|dir> [--to md|html|docx|txt|csv|xlsx|png|jpg|webp|tiff]",
    )?;
    let output = output.context("missing required --out <path|dir>")?;
    let format = format
        .or_else(|| ExportFormat::from_path(&output))
        .context("cannot infer export format from --out; pass --to md|html|docx|txt|csv|xlsx|png|jpg|webp|tiff")?;

    let limits = ResourceLimits::default();
    let doc = PdfDocument::open(&input, &password, policy, &limits)?;
    if !doc.security_info().can_copy() {
        bail!("document permissions forbid exporting or extracting content");
    }

    let ocr_engine = if auto_ocr && !format.is_image_format() {
        load_export_ocr_engine(model_dir)?
    } else {
        None
    };

    let mut opts = ExportOptions::new(format);
    opts.pages = pages;
    opts.dpi = dpi;
    opts.jpeg_quality = jpeg_quality;
    opts.theme = theme;
    opts.extract_images = extract_images;
    opts.auto_ocr = auto_ocr;
    opts.limits = limits;

    let t0 = Instant::now();
    let report = export_pdf(&doc, &opts, ocr_engine.as_ref(), &output, &JobToken::new())?;
    println!(
        "Exported {:?} ({} page(s), {} file(s), {} table(s), {} bytes) -> {} in {:.2} ms",
        report.format,
        report.pages_processed,
        report.files_written.len(),
        report.tables_exported,
        report.total_bytes,
        report.primary_output.display(),
        t0.elapsed().as_secs_f64() * 1000.0
    );
    Ok(())
}

pub(crate) fn cmd_create(args: &[String]) -> Result<()> {
    let mut inputs: Vec<PathBuf> = Vec::new();
    let mut output: Option<PathBuf> = None;
    let mut opts = CreateOptions::default();
    let mut model_dir: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" | "-o" => output = Some(PathBuf::from(next_arg(args, &mut i, "--out")?)),
            "--page-size" => {
                opts.page_size = PageSizePreset::parse(&next_arg(args, &mut i, "--page-size")?)?;
            }
            "--margin" => {
                opts.margin_pt = next_arg(args, &mut i, "--margin")?.parse()?;
                if !opts.margin_pt.is_finite() || opts.margin_pt < 0.0 {
                    bail!("--margin must be a finite non-negative number");
                }
            }
            "--font-size" => {
                opts.body_font_pt = next_arg(args, &mut i, "--font-size")?.parse()?;
                if !opts.body_font_pt.is_finite() || opts.body_font_pt <= 0.0 {
                    bail!("--font-size must be a finite positive number");
                }
            }
            "--title" => opts.title = Some(next_arg(args, &mut i, "--title")?),
            "--no-page-numbers" => opts.page_numbers = false,
            "--ocr" => opts.ocr_images = true,
            "--pdfa" => {
                let raw = next_arg(args, &mut i, "--pdfa")?;
                opts.pdfa_level = Some(PdfALevel::parse(&raw).with_context(|| {
                    format!("invalid --pdfa level `{raw}` (expected 1b|2b|2u|3b|3u|4)")
                })?);
            }
            "--embed-source" => opts.embed_source_in_pdfa3 = true,
            "--attach" => {
                let spec = next_arg(args, &mut i, "--attach")?;
                opts.pdfa_attachments.push(parse_attachment_spec(&spec));
            }
            "--model-dir" => {
                model_dir = Some(PathBuf::from(next_arg(args, &mut i, "--model-dir")?));
            }
            s if s.starts_with('-') => bail!("unknown flag `{s}`"),
            s => inputs.push(PathBuf::from(s)),
        }
        i += 1;
    }

    if inputs.is_empty() {
        bail!(
            "usage: rpg-cli create <input1> [input2...] --out <out.pdf> [--page-size a4|letter|a4-landscape|fit] [--ocr]"
        );
    }
    let output = output.context("missing required --out <out.pdf>")?;
    let ocr_engine = if opts.ocr_images {
        let mut locator = ResourceLocator::new();
        if let Some(dir) = model_dir {
            locator = locator.with_models_dir(dir);
        }
        Some(OcrEngine::load(OcrConfig::default(), &locator)?)
    } else {
        None
    };

    let t0 = Instant::now();
    let report = create_pdf(
        &inputs,
        &opts,
        ocr_engine.as_ref(),
        &output,
        &JobToken::new(),
    )?;
    println!(
        "Created PDF {} ({} page(s), {} OCR layer(s), {} bytes) in {:.2} ms",
        report.output_path.display(),
        report.page_count,
        report.ocr_pages_baked,
        report.output_bytes,
        t0.elapsed().as_secs_f64() * 1000.0
    );
    Ok(())
}

fn load_export_ocr_engine(model_dir: Option<PathBuf>) -> Result<Option<OcrEngine>> {
    if let Some(dir) = model_dir {
        let locator = ResourceLocator::new().with_models_dir(dir);
        return Ok(Some(OcrEngine::load(OcrConfig::default(), &locator)?));
    }
    Ok(OcrEngine::load(OcrConfig::default(), &ResourceLocator::new()).ok())
}
