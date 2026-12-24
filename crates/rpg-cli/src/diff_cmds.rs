//! CLI subcommand `diff` for pairwise and multi-document PDF comparison.

use crate::args::next_arg;
use anyhow::{Context, Result, bail};
use rpg_diff::{
    ReportRenderContext, compare_pdfs, write_diff_report_html, write_diff_report_json,
    write_diff_report_markdown, write_diff_report_pdf,
};
use rpg_io::{OpenPolicy, ResourceLocator};
use rpg_model::{DiffOptions, JobToken, OcrConfig, PageAlignMode, PageDiffStatus};
use rpg_ocr::OcrEngine;
use rpg_pdf::PdfDocument;
use std::path::{Path, PathBuf};
use std::time::Instant;
use zeroize::Zeroizing;

#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
pub(crate) fn cmd_diff(args: &[String]) -> Result<()> {
    let mut files: Vec<PathBuf> = Vec::new();
    let mut opts = DiffOptions::default();
    let mut pw_a = Zeroizing::new(String::new());
    let mut pw_b = Zeroizing::new(String::new());
    let mut html_out: Option<PathBuf> = None;
    let mut json_out: Option<PathBuf> = None;
    let mut md_out: Option<PathBuf> = None;
    let mut pdf_out: Option<PathBuf> = None;
    let mut fail_on_diff = false;
    let mut policy = OpenPolicy::Auto;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--align" => {
                opts.align_mode = match next_arg(args, &mut i, "--align")?
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "smart" | "content" => PageAlignMode::SmartContent,
                    "positional" | "pos" | "1:1" => PageAlignMode::Positional,
                    other => bail!("unknown --align mode `{other}` (expected smart|positional)"),
                };
            }
            "--ignore-whitespace" => opts.ignore_whitespace = true,
            "--strict-whitespace" => opts.ignore_whitespace = false,
            "--ignore-case" => opts.ignore_case = true,
            "--no-visual" => opts.visual_diff = false,
            "--dpi" => {
                opts.visual_dpi = next_arg(args, &mut i, "--dpi")?.parse()?;
                if !opts.visual_dpi.is_finite() || opts.visual_dpi <= 0.0 {
                    bail!("--dpi must be a finite positive number");
                }
            }
            "--threshold" => {
                opts.pixel_threshold = next_arg(args, &mut i, "--threshold")?.parse()?;
            }
            "--ocr" => opts.auto_ocr = true,
            "--html" => html_out = Some(PathBuf::from(next_arg(args, &mut i, "--html")?)),
            "--json" => json_out = Some(PathBuf::from(next_arg(args, &mut i, "--json")?)),
            "--md" => md_out = Some(PathBuf::from(next_arg(args, &mut i, "--md")?)),
            "--pdf" => pdf_out = Some(PathBuf::from(next_arg(args, &mut i, "--pdf")?)),
            "--fail-on-diff" => fail_on_diff = true,
            "--password-a" => pw_a = Zeroizing::new(next_arg(args, &mut i, "--password-a")?),
            "--password-b" => pw_b = Zeroizing::new(next_arg(args, &mut i, "--password-b")?),
            "--safe-io" => policy = OpenPolicy::SafePaged,
            s if s.starts_with('-') => bail!("unknown flag `{s}`"),
            s => files.push(PathBuf::from(s)),
        }
        i += 1;
    }

    if files.len() < 2 {
        bail!(
            "usage: rpg-cli diff <base.pdf> <target1.pdf> [target2.pdf...] [--align smart|positional] [--html out.html] [--json out.json] [--md out.md] [--pdf out.pdf] [--fail-on-diff]"
        );
    }

    let ocr_engine = if opts.auto_ocr {
        OcrEngine::load(OcrConfig::default(), &ResourceLocator::new()).ok()
    } else {
        None
    };

    let base_doc = PdfDocument::open(&files[0], &pw_a, policy, &opts.limits)?;
    let mut any_diff = false;
    let token = JobToken::new();

    for (rev_idx, target_path) in files[1..].iter().enumerate() {
        let t0 = Instant::now();
        let target_doc = PdfDocument::open(target_path, &pw_b, policy, &opts.limits)?;
        let report = compare_pdfs(&base_doc, &target_doc, &opts, ocr_engine.as_ref(), &token)?;
        any_diff |= report.summary.has_differences;

        let sim = report
            .summary
            .overall_visual_similarity
            .map_or_else(|| "N/A".to_owned(), |s| format!("{s:.2}%"));
        println!(
            "Diff {} vs {} ({:.2} ms): identical={}, modified={}, +{} added, -{} removed, {} text hunks, {} visual regions, {} metadata diffs, visual similarity={sim}",
            report.doc_a_label,
            report.doc_b_label,
            t0.elapsed().as_secs_f64() * 1000.0,
            report.summary.identical_pages,
            report.summary.modified_pages,
            report.summary.added_pages,
            report.summary.removed_pages,
            report.summary.total_text_hunks,
            report.summary.total_visual_regions,
            report.summary.metadata_changes,
        );

        for p in report
            .pages
            .iter()
            .filter(|p| p.status != PageDiffStatus::Identical)
        {
            println!(
                "  [Slot {}] A={:?} B={:?} status={:?} hunks={} visual_regions={}",
                p.pair_index + 1,
                p.page_a.map(|x| x.to_number().get()),
                p.page_b.map(|x| x.to_number().get()),
                p.status,
                p.text_hunks.len(),
                p.visual_regions.len()
            );
        }

        let suffix = if files.len() > 2 {
            Some(format!("_rev{}", rev_idx + 1))
        } else {
            None
        };
        let render_ctx = ReportRenderContext {
            doc_a: Some(&base_doc),
            doc_b: Some(&target_doc),
            dpi: opts.visual_dpi,
            pixel_threshold: opts.pixel_threshold,
            limits: opts.limits,
            token: token.clone(),
        };

        if let Some(p) = &json_out {
            let out = with_optional_suffix(p, suffix.as_deref());
            write_diff_report_json(&report, &out)
                .with_context(|| format!("failed writing JSON report {}", out.display()))?;
        }
        if let Some(p) = &md_out {
            let out = with_optional_suffix(p, suffix.as_deref());
            write_diff_report_markdown(&report, &out)
                .with_context(|| format!("failed writing Markdown report {}", out.display()))?;
        }
        if let Some(p) = &html_out {
            let out = with_optional_suffix(p, suffix.as_deref());
            write_diff_report_html(&report, &render_ctx, &out)
                .with_context(|| format!("failed writing HTML report {}", out.display()))?;
        }
        if let Some(p) = &pdf_out {
            let out = with_optional_suffix(p, suffix.as_deref());
            write_diff_report_pdf(&report, &render_ctx, &out)
                .with_context(|| format!("failed writing Diff PDF report {}", out.display()))?;
        }
    }

    if fail_on_diff && any_diff {
        bail!("differences detected between compared PDF documents");
    }
    Ok(())
}

fn with_optional_suffix(path: &Path, suffix: Option<&str>) -> PathBuf {
    let Some(suf) = suffix else {
        return path.to_path_buf();
    };
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("diff");
    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
    let name = if ext.is_empty() {
        format!("{stem}{suf}")
    } else {
        format!("{stem}{suf}.{ext}")
    };
    path.with_file_name(name)
}
