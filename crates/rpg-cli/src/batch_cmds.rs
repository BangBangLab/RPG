//! CLI subcommand `batch` driving the headless `rpg-batch` workflow engine.

use crate::args::next_arg;
use anyhow::{Context, Result, bail};
use rpg_batch::{
    load_recipe_json, run_batch, save_recipe_json, write_batch_report_csv, write_batch_report_json,
};
use rpg_model::{
    BatchEvent, BatchExportFormat, BatchItemStatus, BatchRecipe, BatchStep, EncryptionAlgorithm,
    JobToken, OcrPreset, PdfAConversionMode, PdfALevel, PdfPermissions, SignatureSubFilter,
    WatermarkSpec,
};
use std::path::PathBuf;
use zeroize::Zeroizing;

#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
pub(crate) fn cmd_batch(args: &[String]) -> Result<()> {
    let mut inputs: Vec<PathBuf> = Vec::new();
    let mut out_dir: Option<PathBuf> = None;
    let mut recipe_path: Option<PathBuf> = None;
    let mut dump_recipe: Option<PathBuf> = None;
    let mut glob_pattern: Option<String> = None;
    let mut op: Option<String> = None;
    let mut jobs: usize = 0;
    let mut dry_run = false;
    let mut mirror = false;
    let mut continue_override: Option<bool> = None;
    let mut report_json: Option<PathBuf> = None;
    let mut report_csv: Option<PathBuf> = None;

    // Single-op convenience flags:
    let mut pdfa_level = PdfALevel::A2u;
    let mut explicit_pdfa_level: Option<PdfALevel> = None;
    let mut export_fmt = BatchExportFormat::Markdown;
    let mut dpi = 200.0f32;
    let mut user_pw = Zeroizing::new(String::new());
    let mut owner_pw = Zeroizing::new(String::new());
    let mut p12_path: Option<PathBuf> = None;
    let mut p12_pw = Zeroizing::new(String::new());
    let mut trust_dir: Option<PathBuf> = None;
    let mut redact_terms: Vec<String> = Vec::new();
    let mut watermark_text = "CONFIDENTIAL".to_owned();
    let mut merge_name = "merged.pdf".to_owned();
    let mut input_pw = Zeroizing::new(String::new());

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--in" | "-i" => inputs.push(PathBuf::from(next_arg(args, &mut i, "--in")?)),
            "--out-dir" | "-o" => {
                out_dir = Some(PathBuf::from(next_arg(args, &mut i, "--out-dir")?))
            }
            "--recipe" => recipe_path = Some(PathBuf::from(next_arg(args, &mut i, "--recipe")?)),
            "--dump-recipe" => {
                dump_recipe = Some(PathBuf::from(next_arg(args, &mut i, "--dump-recipe")?))
            }
            "--glob" => glob_pattern = Some(next_arg(args, &mut i, "--glob")?),
            "--op" => op = Some(next_arg(args, &mut i, "--op")?),
            "--jobs" | "-j" => jobs = next_arg(args, &mut i, "--jobs")?.parse()?,
            "--dry-run" => dry_run = true,
            "--mirror" => mirror = true,
            "--fail-fast" => continue_override = Some(false),
            "--continue-on-error" => continue_override = Some(true),
            "--report-json" => {
                report_json = Some(PathBuf::from(next_arg(args, &mut i, "--report-json")?))
            }
            "--report-csv" => {
                report_csv = Some(PathBuf::from(next_arg(args, &mut i, "--report-csv")?))
            }
            "--level" => {
                let raw = next_arg(args, &mut i, "--level")?;
                pdfa_level = PdfALevel::parse(&raw)
                    .with_context(|| format!("invalid PDF/A level `{raw}`"))?;
                explicit_pdfa_level = Some(pdfa_level);
            }
            "--to" => {
                let raw = next_arg(args, &mut i, "--to")?;
                export_fmt = BatchExportFormat::parse(&raw)
                    .with_context(|| format!("invalid export format `{raw}`"))?;
            }
            "--dpi" => {
                dpi = next_arg(args, &mut i, "--dpi")?.parse()?;
                if !dpi.is_finite() || dpi <= 0.0 {
                    bail!("--dpi must be a finite positive number");
                }
            }
            "--user-password" => {
                user_pw = Zeroizing::new(next_arg(args, &mut i, "--user-password")?)
            }
            "--owner-password" => {
                owner_pw = Zeroizing::new(next_arg(args, &mut i, "--owner-password")?)
            }
            "--password" => input_pw = Zeroizing::new(next_arg(args, &mut i, "--password")?),
            "--p12" => p12_path = Some(PathBuf::from(next_arg(args, &mut i, "--p12")?)),
            "--p12-password" => p12_pw = Zeroizing::new(next_arg(args, &mut i, "--p12-password")?),
            "--trust-dir" => {
                trust_dir = Some(PathBuf::from(next_arg(args, &mut i, "--trust-dir")?))
            }
            "--match" => redact_terms.push(next_arg(args, &mut i, "--match")?),
            "--watermark-text" => watermark_text = next_arg(args, &mut i, "--watermark-text")?,
            "--merge-name" => merge_name = next_arg(args, &mut i, "--merge-name")?,
            s if s.starts_with('-') => bail!("unknown flag `{s}`"),
            s => inputs.push(PathBuf::from(s)),
        }
        i += 1;
    }

    if let Some(sample_path) = dump_recipe {
        let sample = BatchRecipe::new(
            "Enterprise Archive & Sign Pipeline",
            vec![
                BatchStep::Watermark {
                    spec: WatermarkSpec::default(),
                },
                BatchStep::ConvertToPdfA {
                    level: PdfALevel::A2u,
                    mode: PdfAConversionMode::ArchivalRasterText,
                    dpi: 200.0,
                    auto_ocr: true,
                },
                BatchStep::AuditPdfA {
                    target_level: PdfALevel::A2u,
                    fail_non_compliant: true,
                },
            ],
        );
        save_recipe_json(&sample, &sample_path)?;
        println!("Wrote sample batch recipe to {}", sample_path.display());
        return Ok(());
    }

    let mut recipe = if let Some(path) = recipe_path {
        load_recipe_json(&path)?
    } else if let Some(op_name) = op {
        let params = SingleOpParams {
            pdfa_level,
            explicit_pdfa_level,
            export_fmt,
            dpi,
            user_pw: &user_pw,
            owner_pw: &owner_pw,
            p12_path,
            p12_pw: &p12_pw,
            trust_dir,
            redact_terms,
            watermark_text: &watermark_text,
            merge_name: &merge_name,
        };
        let step = build_single_op_step(&op_name, params)?;
        BatchRecipe::new(format!("CLI Batch: {op_name}"), vec![step])
    } else {
        bail!(
            "usage: rpg-cli batch --in <dir|file>... --out-dir <dir> (--recipe <pipeline.json> | --op ocr|pdfa|audit-pdfa|export|create|encrypt|unlock|sign|verify|redact|merge|watermark)"
        );
    };

    if jobs > 0 {
        recipe.concurrency = jobs;
    }
    if dry_run {
        recipe.dry_run = true;
    }
    if mirror {
        recipe.mirror_subdirs = true;
    }
    if let Some(cont) = continue_override {
        recipe.continue_on_error = cont;
    }
    if !input_pw.is_empty() {
        recipe.input_password = input_pw.as_str().to_owned();
    }

    if inputs.is_empty() {
        bail!("batch requires at least one --in <file|dir> path");
    }
    let out_dir = out_dir.context("batch requires --out-dir <dir>")?;

    let summary = run_batch(
        &inputs,
        &out_dir,
        glob_pattern.as_deref(),
        &recipe,
        |evt| {
            if let BatchEvent::ItemFinished { result } = evt {
                let tag = match &result.status {
                    BatchItemStatus::Succeeded => "OK",
                    BatchItemStatus::Skipped => "SKIP",
                    BatchItemStatus::Failed(_) => "FAIL",
                    _ => "...",
                };
                println!(
                    "  [{tag}] {} ({} ms) — {}",
                    result.input_path.display(),
                    result.elapsed_ms,
                    result.detail
                );
            }
        },
        &JobToken::new(),
    )?;

    println!(
        "Batch `{}` finished in {} ms: {} succeeded, {} skipped, {} failed (total={})",
        summary.recipe_name,
        summary.elapsed_ms,
        summary.succeeded,
        summary.skipped,
        summary.failed,
        summary.total_items
    );

    if let Some(p) = report_json {
        write_batch_report_json(&summary, &p)?;
    }
    if let Some(p) = report_csv {
        write_batch_report_csv(&summary, &p)?;
    }
    if summary.failed > 0 && !recipe.continue_on_error {
        bail!("batch failed on {} file(s)", summary.failed);
    }
    Ok(())
}

struct SingleOpParams<'a> {
    pdfa_level: PdfALevel,
    explicit_pdfa_level: Option<PdfALevel>,
    export_fmt: BatchExportFormat,
    dpi: f32,
    user_pw: &'a str,
    owner_pw: &'a str,
    p12_path: Option<PathBuf>,
    p12_pw: &'a str,
    trust_dir: Option<PathBuf>,
    redact_terms: Vec<String>,
    watermark_text: &'a str,
    merge_name: &'a str,
}

fn build_single_op_step(op_name: &str, p: SingleOpParams<'_>) -> Result<BatchStep> {
    match op_name.trim().to_ascii_lowercase().as_str() {
        "ocr" => Ok(BatchStep::Ocr {
            force: false,
            preset: OcrPreset::Balanced,
            dpi: p.dpi,
        }),
        "pdfa" | "pdfa-export" => Ok(BatchStep::ConvertToPdfA {
            level: p.pdfa_level,
            mode: PdfAConversionMode::ArchivalRasterText,
            dpi: p.dpi,
            auto_ocr: true,
        }),
        "audit-pdfa" | "pdfa-audit" => Ok(BatchStep::AuditPdfA {
            target_level: p.pdfa_level,
            fail_non_compliant: true,
        }),
        "export" => Ok(BatchStep::Export {
            format: p.export_fmt,
            dpi: p.dpi,
        }),
        "create" => Ok(BatchStep::CreatePdf {
            pdfa_level: p.explicit_pdfa_level,
            embed_source: false,
        }),
        "encrypt" => {
            if p.owner_pw.is_empty() {
                bail!("--op encrypt requires --owner-password <pw>");
            }
            Ok(BatchStep::Encrypt {
                user_password: p.user_pw.to_owned(),
                owner_password: p.owner_pw.to_owned(),
                algorithm: EncryptionAlgorithm::Aes256,
                permissions: PdfPermissions::all(),
            })
        }
        "unlock" => {
            if p.owner_pw.is_empty() {
                bail!("--op unlock requires --owner-password <pw>");
            }
            Ok(BatchStep::Unlock {
                password: p.owner_pw.to_owned(),
            })
        }
        "sign" => {
            let p12 = p.p12_path.context("--op sign requires --p12 <cert.p12>")?;
            Ok(BatchStep::Sign {
                p12_path: p12,
                p12_password: p.p12_pw.to_owned(),
                subfilter: SignatureSubFilter::EtsiCadesDetached,
                reason: Some("Batch signed by RPG".into()),
                location: None,
                visible_stamp: true,
            })
        }
        "verify" => {
            let require_trusted = p.trust_dir.is_some();
            Ok(BatchStep::VerifySignatures {
                trust_dir: p.trust_dir,
                require_trusted,
            })
        }
        "redact" => {
            if p.redact_terms.is_empty() {
                bail!("--op redact requires at least one --match <term>");
            }
            Ok(BatchStep::RedactText {
                terms: p.redact_terms,
                case_sensitive: false,
                whole_word: false,
            })
        }
        "merge" => Ok(BatchStep::MergeAll {
            output_name: p.merge_name.to_owned(),
        }),
        "watermark" => Ok(BatchStep::Watermark {
            spec: WatermarkSpec {
                text: p.watermark_text.to_owned(),
                ..WatermarkSpec::default()
            },
        }),
        other => bail!(
            "unknown --op `{other}` (expected ocr|pdfa|audit-pdfa|export|create|encrypt|unlock|sign|verify|redact|merge|watermark)"
        ),
    }
}
