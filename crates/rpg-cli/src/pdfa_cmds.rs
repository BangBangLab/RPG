//! CLI subcommands `pdfa-audit` and `pdfa-export` for ISO 19005 archival workflows.

use crate::args::next_arg;
use anyhow::{Context, Result, bail};
use rpg_convert::{PdfAExportOptions, export_pdf_to_pdfa, guess_mime_from_path};
use rpg_io::{OpenPolicy, ResourceLocator};
use rpg_model::{
    JobToken, OcrConfig, PdfAAssociationKind, PdfAAttachment, PdfACheckSeverity,
    PdfAConversionMode, PdfALevel, ResourceLimits,
};
use rpg_ocr::OcrEngine;
use rpg_pdf::{PdfDocument, audit_pdfa};
use std::path::{Path, PathBuf};
use std::time::Instant;
use zeroize::Zeroizing;

pub(crate) fn cmd_pdfa_audit(args: &[String]) -> Result<()> {
    let mut input: Option<PathBuf> = None;
    let mut target = PdfALevel::A2u;
    let mut password = Zeroizing::new(String::new());
    let mut as_json = false;
    let mut policy = OpenPolicy::Auto;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--target" | "--level" => {
                let raw = next_arg(args, &mut i, "--target")?;
                target = PdfALevel::parse(&raw).with_context(|| {
                    format!("invalid PDF/A level `{raw}` (expected 1b|2b|2u|3b|3u|4)")
                })?;
            }
            "--password" => password = Zeroizing::new(next_arg(args, &mut i, "--password")?),
            "--json" => as_json = true,
            "--safe-io" => policy = OpenPolicy::SafePaged,
            s if s.starts_with('-') => bail!("unknown flag `{s}`"),
            s => input = Some(PathBuf::from(s)),
        }
        i += 1;
    }

    let input = input
        .context("usage: rpg-cli pdfa-audit <file.pdf> [--target 1b|2b|2u|3b|3u|4] [--json]")?;
    let limits = ResourceLimits::default();
    let doc = PdfDocument::open(&input, &password, policy, &limits)?;
    let report = audit_pdfa(&doc, target);

    if as_json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!(
            "PDF/A Audit: {} -> target {} | declared: {} | verdict: {} (pass={}, warn={}, fail={})",
            input.display(),
            report.target_level.label(),
            report.declared_level.map_or("None", |l| l.label()),
            if report.compliant {
                "COMPLIANT"
            } else {
                "NON-COMPLIANT"
            },
            report.pass_count,
            report.warning_count,
            report.fail_count
        );
        for item in &report.checks {
            let tag = match item.severity {
                PdfACheckSeverity::Pass => "PASS",
                PdfACheckSeverity::Warning => "WARN",
                PdfACheckSeverity::Fail => "FAIL",
            };
            let loc = item
                .location
                .as_deref()
                .map(|l| format!(" [{l}]"))
                .unwrap_or_default();
            println!(
                "  [{tag}] {} ({}) — {}{loc}",
                item.rule_id, item.category, item.message
            );
        }
    }

    if !report.compliant {
        bail!(
            "{} failed {} compliance ({} failure(s))",
            input.display(),
            target.label(),
            report.fail_count
        );
    }
    Ok(())
}

#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
pub(crate) fn cmd_pdfa_export(args: &[String]) -> Result<()> {
    let mut input: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut opts = PdfAExportOptions::default();
    let mut password = Zeroizing::new(String::new());
    let mut model_dir: Option<PathBuf> = None;
    let mut policy = OpenPolicy::Auto;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" | "-o" => output = Some(PathBuf::from(next_arg(args, &mut i, "--out")?)),
            "--level" | "--target" => {
                let raw = next_arg(args, &mut i, "--level")?;
                opts.level = PdfALevel::parse(&raw).with_context(|| {
                    format!("invalid PDF/A level `{raw}` (expected 1b|2b|2u|3b|3u|4)")
                })?;
            }
            "--mode" => {
                opts.mode = match next_arg(args, &mut i, "--mode")?
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "raster-text" | "raster" | "archival" => PdfAConversionMode::ArchivalRasterText,
                    "vector" | "rebuild" => PdfAConversionMode::VectorRebuild,
                    other => bail!("unknown PDF/A mode `{other}` (expected raster-text|vector)"),
                };
            }
            "--dpi" => {
                opts.dpi = next_arg(args, &mut i, "--dpi")?.parse()?;
                if !opts.dpi.is_finite() || opts.dpi <= 0.0 {
                    bail!("--dpi must be a finite positive number");
                }
            }
            "--no-ocr" => opts.auto_ocr = false,
            "--title" => opts.title = Some(next_arg(args, &mut i, "--title")?),
            "--author" => opts.author = Some(next_arg(args, &mut i, "--author")?),
            "--attach" => {
                let spec = next_arg(args, &mut i, "--attach")?;
                opts.attachments.push(parse_attachment_spec(&spec));
            }
            "--password" => password = Zeroizing::new(next_arg(args, &mut i, "--password")?),
            "--model-dir" => {
                model_dir = Some(PathBuf::from(next_arg(args, &mut i, "--model-dir")?))
            }
            "--safe-io" => policy = OpenPolicy::SafePaged,
            s if s.starts_with('-') => bail!("unknown flag `{s}`"),
            s => input = Some(PathBuf::from(s)),
        }
        i += 1;
    }

    let input = input.context(
        "usage: rpg-cli pdfa-export <in.pdf> --out <out.pdf> [--level 1b|2b|2u|3b|3u|4] [--mode raster-text|vector] [--dpi 200]",
    )?;
    let output = output.context("missing required --out <out.pdf>")?;
    let doc = PdfDocument::open(&input, &password, policy, &opts.limits)?;
    if !doc.security_info().can_copy() {
        bail!("document permissions forbid content extraction / PDF/A export");
    }

    let ocr_engine = if opts.auto_ocr {
        let mut locator = ResourceLocator::new();
        if let Some(dir) = model_dir {
            locator = locator.with_models_dir(dir);
            Some(OcrEngine::load(OcrConfig::default(), &locator)?)
        } else {
            OcrEngine::load(OcrConfig::default(), &locator).ok()
        }
    } else {
        None
    };

    let t0 = Instant::now();
    let report = export_pdf_to_pdfa(&doc, &opts, ocr_engine.as_ref(), &output, &JobToken::new())?;
    println!(
        "Exported {} ({} page(s), {} OCR page(s), {} bytes, audit={}) -> {} in {:.2} ms",
        report.level.label(),
        report.page_count,
        report.ocr_pages,
        report.output_bytes,
        if report.audit.compliant {
            "COMPLIANT"
        } else {
            "NON-COMPLIANT"
        },
        report.output_path.display(),
        t0.elapsed().as_secs_f64() * 1000.0
    );
    if !report.audit.compliant {
        bail!(
            "post-export PDF/A verification reported {} failure(s)",
            report.audit.fail_count
        );
    }
    Ok(())
}

/// Parse `--attach path[|mime[|description]]` (or `path[:mime[:desc]]` when not an existing path).
pub(crate) fn parse_attachment_spec(spec: &str) -> PdfAAttachment {
    let (path, mime_opt, desc_opt) = if spec.contains('|') {
        let mut parts = spec.splitn(3, '|');
        (
            PathBuf::from(parts.next().unwrap_or(spec)),
            parts.next().filter(|s| !s.is_empty()),
            parts.next().filter(|s| !s.is_empty()),
        )
    } else if Path::new(spec).exists() {
        (PathBuf::from(spec), None, None)
    } else {
        let mut parts = spec.splitn(3, ':');
        (
            PathBuf::from(parts.next().unwrap_or(spec)),
            parts.next().filter(|s| !s.is_empty()),
            parts.next().filter(|s| !s.is_empty()),
        )
    };
    let mime = mime_opt
        .map(str::to_owned)
        .unwrap_or_else(|| guess_mime_from_path(&path).to_owned());
    let description = desc_opt.map(str::to_owned).unwrap_or_else(|| {
        path.file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("attachment")
            .to_owned()
    });
    PdfAAttachment {
        path,
        mime_type: mime,
        description,
        relationship: PdfAAssociationKind::Supplement,
    }
}
