//! Command implementations for `info`, `render`, `text`, `search`, `ocr`, and `devices`.

use crate::args::next_arg;
use anyhow::{Context, Result, bail};
use image::{ColorType, ImageEncoder};
use rpg_io::{OpenPolicy, ResourceLocator};
use rpg_model::{
    JobToken, OcrConfig, OcrPreset, OcrTier, PageRangeSpec, ResourceLimits, SearchOptions,
};
use rpg_ocr::{OcrEngine, recognize_pages_pipelined};
use rpg_pdf::{PdfDocument, bake_ocr_layers};
use rpg_render::{RenderTheme, rasterize_page};
use rpg_text::{TextIndex, extract_page_text};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

pub(crate) fn cmd_info(args: &[String]) -> Result<()> {
    let mut path: Option<PathBuf> = None;
    let mut password = String::new();
    let mut policy = OpenPolicy::Auto;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--password" => {
                password = next_arg(args, &mut i, "--password")?;
            }
            "--safe-io" => policy = OpenPolicy::SafePaged,
            "--mmap" => policy = OpenPolicy::ForceMmap,
            s if s.starts_with('-') => bail!("unknown flag `{s}`"),
            s => path = Some(PathBuf::from(s)),
        }
        i += 1;
    }
    let path = path.context("usage: rpg-cli info <file.pdf> [--password PW] [--safe-io]")?;
    let limits = ResourceLimits::default();
    let t0 = Instant::now();
    let doc = PdfDocument::open(&path, &password, policy, &limits)?;
    let open_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let meta = doc.metadata();

    println!("File:       {}", path.display());
    println!("PDF Ver:    {}", meta.pdf_version);
    println!("Pages:      {}", meta.page_count);
    println!("Size:       {} bytes", meta.file_size_bytes);
    println!("IO Mode:    {:?}", doc.backing_mode());
    println!("Encrypted:  {}", meta.encrypted);
    println!("Outline:    {} top-level entries", doc.outline().len());
    if let Some(t) = &meta.title {
        println!("Title:      {t}");
    }
    if let Some(a) = &meta.author {
        println!("Author:     {a}");
    }
    if let Ok(p0) = doc.page_metrics(rpg_model::PageIndex(0)) {
        println!(
            "Page 1:     {:.1} x {:.1} pt (rot {}°)",
            p0.width_pt,
            p0.height_pt,
            p0.rotation.degrees()
        );
    }
    println!("Open time:  {open_ms:.2} ms");
    Ok(())
}

pub(crate) fn cmd_render(args: &[String]) -> Result<()> {
    let mut path: Option<PathBuf> = None;
    let mut out_dir: Option<PathBuf> = None;
    let mut pages_expr = String::new();
    let mut dpi: f32 = 150.0;
    let mut theme = RenderTheme::Normal;
    let mut password = String::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" | "-o" => out_dir = Some(PathBuf::from(next_arg(args, &mut i, "--out")?)),
            "--pages" => pages_expr = next_arg(args, &mut i, "--pages")?,
            "--dpi" => dpi = next_arg(args, &mut i, "--dpi")?.parse()?,
            "--password" => password = next_arg(args, &mut i, "--password")?,
            "--theme" => {
                theme = match next_arg(args, &mut i, "--theme")?.as_str() {
                    "normal" => RenderTheme::Normal,
                    "sepia" => RenderTheme::Sepia,
                    "dark" => RenderTheme::DarkInvert,
                    other => bail!("unknown theme `{other}` (expected normal|sepia|dark)"),
                };
            }
            s if s.starts_with('-') => bail!("unknown flag `{s}`"),
            s => path = Some(PathBuf::from(s)),
        }
        i += 1;
    }

    let path = path.context("usage: rpg-cli render <file.pdf> --out <dir> [--pages RANGE]")?;
    let out_dir = out_dir.context("missing required --out <dir>")?;
    fs::create_dir_all(&out_dir)?;

    let limits = ResourceLimits::default();
    let doc = PdfDocument::open(&path, &password, OpenPolicy::Auto, &limits)?;
    let selected = PageRangeSpec::parse(&pages_expr, doc.page_count())?;
    let scale = (dpi.clamp(36.0, 600.0)) / 72.0;

    for &page in selected.pages() {
        let bmp = rasterize_page(&doc, page, scale, theme, true, &limits)?;
        let out_path = out_dir.join(format!("page-{:04}.png", page.to_number().get()));
        let straight = bmp.to_straight_rgba8();
        let mut png_bytes = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png_bytes).write_image(
            &straight,
            bmp.width,
            bmp.height,
            ColorType::Rgba8.into(),
        )?;
        fs::write(&out_path, png_bytes)?;
        println!(
            "Rendered page {} -> {} ({}x{})",
            page.to_number(),
            out_path.display(),
            bmp.width,
            bmp.height
        );
    }
    Ok(())
}

pub(crate) fn cmd_text(args: &[String]) -> Result<()> {
    let mut path: Option<PathBuf> = None;
    let mut pages_expr = String::new();
    let mut as_json = false;
    let mut password = String::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--pages" => pages_expr = next_arg(args, &mut i, "--pages")?,
            "--json" => as_json = true,
            "--password" => password = next_arg(args, &mut i, "--password")?,
            s if s.starts_with('-') => bail!("unknown flag `{s}`"),
            s => path = Some(PathBuf::from(s)),
        }
        i += 1;
    }

    let path = path.context("usage: rpg-cli text <file.pdf> [--pages RANGE] [--json]")?;
    let limits = ResourceLimits::default();
    let doc = PdfDocument::open(&path, &password, OpenPolicy::Auto, &limits)?;
    let selected = PageRangeSpec::parse(&pages_expr, doc.page_count())?;

    let mut layers = Vec::with_capacity(selected.pages().len());
    for &page in selected.pages() {
        layers.push(extract_page_text(&doc, page)?);
    }

    if as_json {
        println!("{}", serde_json::to_string_pretty(&layers)?);
    } else {
        for layer in &layers {
            println!(
                "=== Page {} ({:?}) ===",
                layer.page.to_number(),
                layer.source
            );
            println!("{}", layer.plain_text());
        }
    }
    Ok(())
}

pub(crate) fn cmd_search(args: &[String]) -> Result<()> {
    let mut positional = Vec::new();
    let mut opts = SearchOptions::default();
    let mut password = String::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--case-sensitive" | "-s" => opts.case_sensitive = true,
            "--regex" | "-r" => opts.regex = true,
            "--whole-word" | "-w" => opts.whole_word = true,
            "--password" => password = next_arg(args, &mut i, "--password")?,
            s if s.starts_with('-') => bail!("unknown flag `{s}`"),
            s => positional.push(s.to_owned()),
        }
        i += 1;
    }
    if positional.len() < 2 {
        bail!(
            "usage: rpg-cli search <file.pdf> <query> [--case-sensitive] [--regex] [--whole-word]"
        );
    }
    let path = PathBuf::from(&positional[0]);
    let query = &positional[1];
    let limits = ResourceLimits::default();
    let doc = Arc::new(PdfDocument::open(
        &path,
        &password,
        OpenPolicy::Auto,
        &limits,
    )?);
    let index = TextIndex::new(&doc, &limits);
    let t0 = Instant::now();
    let res = index.search_document(query, opts, &JobToken::new())?;
    for hit in &res.hits {
        println!("p.{:<5} {}", hit.page.to_number(), hit.snippet);
    }
    eprintln!(
        "Found {} hit(s) across {} page(s) in {:.2} ms",
        res.hits.len(),
        res.pages_scanned,
        t0.elapsed().as_secs_f64() * 1000.0
    );
    Ok(())
}

#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
pub(crate) fn cmd_ocr(args: &[String]) -> Result<()> {
    let mut path: Option<PathBuf> = None;
    let mut out_pdf: Option<PathBuf> = None;
    let mut text_out: Option<PathBuf> = None;
    let mut pages_expr = String::new();
    let mut model_dir: Option<PathBuf> = None;
    let mut config = OcrConfig::default();
    let mut force = false;
    let mut password = String::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" | "-o" => out_pdf = Some(PathBuf::from(next_arg(args, &mut i, "--out")?)),
            "--text-out" => text_out = Some(PathBuf::from(next_arg(args, &mut i, "--text-out")?)),
            "--pages" => pages_expr = next_arg(args, &mut i, "--pages")?,
            "--model-dir" => {
                model_dir = Some(PathBuf::from(next_arg(args, &mut i, "--model-dir")?))
            }
            "--password" => password = next_arg(args, &mut i, "--password")?,
            "--force" => force = true,
            "--tier" => {
                config.tier = match next_arg(args, &mut i, "--tier")?.as_str() {
                    "small" => OcrTier::Small,
                    "tiny" => OcrTier::Tiny,
                    other => bail!("unknown tier `{other}` (expected small|tiny)"),
                };
            }
            "--preset" => {
                config.preset = match next_arg(args, &mut i, "--preset")?.as_str() {
                    "speed" => OcrPreset::Speed,
                    "balanced" => OcrPreset::Balanced,
                    "accuracy" => OcrPreset::Accuracy,
                    other => bail!("unknown preset `{other}` (expected speed|balanced|accuracy)"),
                };
            }
            "--dpi" => config.render_dpi = next_arg(args, &mut i, "--dpi")?.parse()?,
            s if s.starts_with('-') => bail!("unknown flag `{s}`"),
            s => path = Some(PathBuf::from(s)),
        }
        i += 1;
    }

    let path =
        path.context("usage: rpg-cli ocr <file.pdf> [--out searchable.pdf] [--text-out out.txt]")?;
    let limits = ResourceLimits::default();
    let doc = Arc::new(PdfDocument::open(
        &path,
        &password,
        OpenPolicy::Auto,
        &limits,
    )?);
    let selected = PageRangeSpec::parse(&pages_expr, doc.page_count())?;

    let mut target_pages = Vec::new();
    for &p in selected.pages() {
        if force {
            target_pages.push(p);
        } else {
            let native = extract_page_text(&doc, p)?;
            if native.non_whitespace_chars() < 12 {
                target_pages.push(p);
            }
        }
    }
    if target_pages.is_empty() {
        eprintln!("All selected pages already contain native text (pass --force to re-OCR).");
        return Ok(());
    }

    let mut locator = ResourceLocator::new();
    if let Some(dir) = model_dir {
        locator = locator.with_models_dir(dir);
    }
    let engine = Arc::new(OcrEngine::load(config, &locator)?);
    eprintln!(
        "Running offline PP-OCRv6 ({}) on {} page(s)...",
        engine.device_summary(),
        target_pages.len()
    );

    let t0 = Instant::now();
    let results = recognize_pages_pipelined(
        engine,
        Arc::clone(&doc),
        &target_pages,
        limits,
        &JobToken::new(),
        |res| {
            eprintln!(
                "  page {}: {} line(s), mean conf {:.1}%, {} ms",
                res.page.to_number(),
                res.layer.lines.len(),
                res.mean_confidence * 100.0,
                res.elapsed_ms
            );
        },
    )?;

    if let Some(txt_path) = text_out {
        let mut combined = String::new();
        for res in &results {
            combined.push_str(&format!("=== Page {} ===\n", res.page.to_number()));
            combined.push_str(&res.layer.plain_text());
            combined.push_str("\n\n");
        }
        fs::write(&txt_path, combined)?;
        println!("Wrote OCR text to {}", txt_path.display());
    }

    if let Some(pdf_out) = out_pdf {
        let t_save = Instant::now();
        bake_ocr_layers(&doc, &results, &pdf_out, None)?;
        let out_size = fs::metadata(&pdf_out)?.len();
        let delta = out_size.saturating_sub(doc.backing().len());
        println!(
            "Saved searchable PDF {} (+{} bytes incremental delta in {:.2} ms)",
            pdf_out.display(),
            delta,
            t_save.elapsed().as_secs_f64() * 1000.0
        );
    } else if results.iter().any(|r| !r.layer.lines.is_empty()) {
        for res in &results {
            println!("=== Page {} ===", res.page.to_number());
            println!("{}", res.layer.plain_text());
        }
    }

    eprintln!(
        "Total OCR time: {:.2} s ({:.2} pages/s)",
        t0.elapsed().as_secs_f64(),
        results.len() as f64 / t0.elapsed().as_secs_f64().max(1e-6)
    );
    Ok(())
}

pub(crate) fn cmd_devices() -> Result<()> {
    for dev in OcrEngine::available_devices() {
        println!("{dev}");
    }
    Ok(())
}
