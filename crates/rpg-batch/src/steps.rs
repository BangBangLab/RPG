//! Per-document multi-step pipeline execution enforcing permissions, streaming writes,
//! and password zeroization.

use crate::discover::DiscoveredInput;
use crate::error::BatchError;
use crate::resources::{PlannedOutputs, SharedResources};
use rpg_convert::{
    CreateOptions, ExportFormat, ExportOptions, PdfAExportOptions, create_pdf, export_pdf,
    export_pdf_to_pdfa,
};
use rpg_io::{OpenPolicy, atomic_write};
use rpg_model::{
    AnnotColor, BatchExportFormat, BatchItemResult, BatchItemStatus, BatchRecipe, BatchStep,
    EncryptPolicy, IntegrityStatus, JobToken, PageIndex, PageRangeSpec, ResourceLimits,
    SearchOptions, SignatureAppearance, TrustStatus,
};
use rpg_pdf::{
    PdfDocument, RedactionSpec, apply_redactions, apply_watermark_incremental, audit_pdfa,
    bake_ocr_layers, split_pdf,
};
use rpg_render::{RenderTheme, rasterize_page};
use rpg_security::{SignOptions, decrypt_pdf, encrypt_pdf, sign_pdf, verify_signatures};
use rpg_text::{extract_page_text, search_page};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use zeroize::Zeroizing;

/// Execute the complete ordered step pipeline for one input file.
pub(crate) fn execute_item_pipeline(ctx: &StepExecCtx<'_>, index: usize) -> BatchItemResult {
    let start = Instant::now();
    match run_steps_inner(ctx) {
        Ok((output_paths, steps_completed, detail)) => BatchItemResult {
            index,
            input_path: ctx.input.path.clone(),
            output_paths,
            status: BatchItemStatus::Succeeded,
            steps_completed,
            elapsed_ms: start.elapsed().as_millis() as u64,
            detail,
        },
        Err(err) => BatchItemResult {
            index,
            input_path: ctx.input.path.clone(),
            output_paths: Vec::new(),
            status: BatchItemStatus::Failed(err.to_string()),
            steps_completed: 0,
            elapsed_ms: start.elapsed().as_millis() as u64,
            detail: err.to_string(),
        },
    }
}

pub(crate) struct StepExecCtx<'a> {
    pub input: &'a DiscoveredInput,
    pub out_dir: &'a Path,
    pub planned: &'a PlannedOutputs,
    pub recipe: &'a BatchRecipe,
    pub shared: &'a SharedResources,
    pub on_step: &'a dyn Fn(usize, &str),
    pub token: &'a JobToken,
}

#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
fn run_steps_inner(ctx: &StepExecCtx<'_>) -> Result<(Vec<PathBuf>, usize, String), BatchError> {
    let tmp_dir = tempfile::tempdir()?;
    let mut current_pdf = ctx.input.path.clone();
    let mut current_pw = Zeroizing::new(ctx.recipe.input_password.clone());
    let mut should_emit_pdf = false;
    let mut emitted_outputs: Vec<PathBuf> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let mut steps_done = 0usize;

    for (step_idx, step) in ctx.recipe.steps.iter().enumerate() {
        ctx.token.check()?;
        (ctx.on_step)(step_idx, &step.display_name());
        let next_tmp = tmp_dir.path().join(format!("step_{step_idx}.pdf"));

        match step {
            BatchStep::CreatePdf {
                pdfa_level,
                embed_source,
            } => {
                let opts = CreateOptions {
                    pdfa_level: *pdfa_level,
                    embed_source_in_pdfa3: *embed_source,
                    ..CreateOptions::default()
                };
                let report = create_pdf(
                    std::slice::from_ref(&current_pdf),
                    &opts,
                    ctx.shared.ocr.as_deref(),
                    &next_tmp,
                    ctx.token,
                )?;
                current_pdf = next_tmp;
                current_pw = Zeroizing::new(String::new());
                should_emit_pdf = true;
                notes.push(format!("Created {}p PDF", report.page_count));
            }
            BatchStep::Ocr { force, dpi, .. } => {
                let doc = open_pdf(&current_pdf, &current_pw, &ctx.shared.limits)?;
                ensure_can_modify(&doc, "OCR")?;
                let engine = ctx.shared.ocr.as_deref().ok_or_else(|| {
                    BatchError::InvalidRecipe("OCR engine not initialized".into())
                })?;
                let mut ocr_results = Vec::new();
                for p in 0..doc.page_count() {
                    ctx.token.check()?;
                    let page = PageIndex(p as u32);
                    if !*force && !extract_page_text(&doc, page)?.lines.is_empty() {
                        continue;
                    }
                    let metrics = doc.page_metrics(page)?;
                    let rast = rasterize_page(
                        &doc,
                        page,
                        dpi.clamp(120.0, 300.0) / 72.0,
                        RenderTheme::Normal,
                        true,
                        &ctx.shared.limits,
                    )?;
                    let rgb = rgba_to_rgb(&rast.rgba);
                    let res = engine.recognize_image_rgb(
                        page,
                        rast.width,
                        rast.height,
                        rgb,
                        metrics.width_pt,
                        metrics.height_pt,
                    )?;
                    if !res.layer.lines.is_empty() {
                        ocr_results.push(res);
                    }
                }
                should_emit_pdf = true;
                if ocr_results.is_empty() {
                    notes.push("OCR: 0 scanned pages (passthrough)".into());
                } else {
                    let baked = ocr_results.len();
                    bake_ocr_layers(&doc, &ocr_results, &next_tmp, None)?;
                    current_pdf = next_tmp;
                    notes.push(format!("OCR: {baked} page(s)"));
                }
            }
            BatchStep::ConvertToPdfA {
                level,
                mode,
                dpi,
                auto_ocr,
            } => {
                let doc = open_pdf(&current_pdf, &current_pw, &ctx.shared.limits)?;
                ensure_can_copy(&doc, "PDF/A export")?;
                let opts = PdfAExportOptions {
                    level: *level,
                    mode: *mode,
                    dpi: *dpi,
                    auto_ocr: *auto_ocr,
                    limits: ctx.shared.limits,
                    ..PdfAExportOptions::default()
                };
                let rep = export_pdf_to_pdfa(
                    &doc,
                    &opts,
                    ctx.shared.ocr.as_deref(),
                    &next_tmp,
                    ctx.token,
                )?;
                current_pdf = next_tmp;
                current_pw = Zeroizing::new(String::new());
                should_emit_pdf = true;
                notes.push(format!(
                    "{} ({} pass, {} fail)",
                    level.label(),
                    rep.audit.pass_count,
                    rep.audit.fail_count
                ));
            }
            BatchStep::AuditPdfA {
                target_level,
                fail_non_compliant,
            } => {
                let doc = open_pdf(&current_pdf, &current_pw, &ctx.shared.limits)?;
                let rep = audit_pdfa(&doc, *target_level);
                if !rep.compliant && *fail_non_compliant {
                    return Err(BatchError::InvalidRecipe(format!(
                        "{} audit failed ({} fail, {} warn)",
                        target_level.label(),
                        rep.fail_count,
                        rep.warning_count
                    )));
                }
                notes.push(format!(
                    "{} audit: {}",
                    target_level.label(),
                    if rep.compliant {
                        "PASS"
                    } else {
                        "NON-COMPLIANT"
                    }
                ));
            }
            BatchStep::Export { format, dpi } => {
                let doc = open_pdf(&current_pdf, &current_pw, &ctx.shared.limits)?;
                ensure_can_copy(&doc, "export")?;
                let dst =
                    ctx.planned.primary.as_ref().ok_or_else(|| {
                        BatchError::UnsafePath("missing planned export path".into())
                    })?;
                ensure_parent_dir(dst)?;
                let mut opts = ExportOptions::new(map_export_format(*format));
                opts.dpi = *dpi;
                opts.limits = ctx.shared.limits;
                let rep = export_pdf(&doc, &opts, ctx.shared.ocr.as_deref(), dst, ctx.token)?;
                emitted_outputs.extend(rep.files_written);
                should_emit_pdf = false;
                notes.push(format!("Exported {}", format.extension().to_uppercase()));
            }
            BatchStep::Encrypt {
                user_password,
                owner_password,
                algorithm,
                permissions,
            } => {
                let doc = open_pdf(&current_pdf, &current_pw, &ctx.shared.limits)?;
                let policy = EncryptPolicy {
                    user_password: user_password.clone(),
                    owner_password: owner_password.clone(),
                    algorithm: *algorithm,
                    permissions: *permissions,
                    encrypt_metadata: true,
                };
                encrypt_pdf(&doc, &policy, None, &next_tmp, None)?;
                current_pdf = next_tmp;
                current_pw = Zeroizing::new(owner_password.clone());
                should_emit_pdf = true;
                notes.push(format!("Encrypted ({})", algorithm.label()));
            }
            BatchStep::Unlock { password } => {
                let doc = open_pdf(&current_pdf, password, &ctx.shared.limits)?;
                decrypt_pdf(&doc, password, &next_tmp, None)?;
                current_pdf = next_tmp;
                current_pw = Zeroizing::new(String::new());
                should_emit_pdf = true;
                notes.push("Unlocked".into());
            }
            BatchStep::Sign {
                p12_path,
                subfilter,
                reason,
                location,
                visible_stamp,
                ..
            } => {
                let doc = open_pdf(&current_pdf, &current_pw, &ctx.shared.limits)?;
                let identity = ctx.shared.sign_identities.get(p12_path).ok_or_else(|| {
                    BatchError::InvalidRecipe(format!(
                        "signing identity not preloaded: {}",
                        p12_path.display()
                    ))
                })?;
                let appearance = SignatureAppearance {
                    visible: *visible_stamp,
                    reason: reason.clone(),
                    location: location.clone(),
                    ..SignatureAppearance::default()
                };
                let opts = SignOptions {
                    sub_filter: subfilter.clone(),
                    appearance,
                    ..SignOptions::default()
                };
                sign_pdf(&doc, identity, &opts, &next_tmp, None)?;
                current_pdf = next_tmp;
                should_emit_pdf = true;
                notes.push(format!("Signed ({})", subfilter.as_pdf_name()));
            }
            BatchStep::VerifySignatures {
                trust_dir,
                require_trusted,
            } => {
                let doc = open_pdf(&current_pdf, &current_pw, &ctx.shared.limits)?;
                let store = ctx
                    .shared
                    .trust_stores
                    .get(trust_dir)
                    .map(Arc::as_ref)
                    .ok_or_else(|| BatchError::InvalidRecipe("trust store not preloaded".into()))?;
                let sigs = verify_signatures(&doc, store)?;
                if sigs.is_empty() {
                    if *require_trusted {
                        return Err(BatchError::InvalidRecipe(
                            "document contains zero digital signatures".into(),
                        ));
                    }
                    notes.push("0 signatures".into());
                } else {
                    let all_intact = sigs.iter().all(|s| s.integrity == IntegrityStatus::Valid);
                    let all_trusted = sigs
                        .iter()
                        .all(|s| matches!(s.trust, TrustStatus::TrustedByStore));
                    if !all_intact || (*require_trusted && !all_trusted) {
                        return Err(BatchError::InvalidRecipe(format!(
                            "signature verification failed ({} sigs, intact={all_intact}, trusted={all_trusted})",
                            sigs.len()
                        )));
                    }
                    notes.push(format!("{} signature(s) verified", sigs.len()));
                }
            }
            BatchStep::RedactText {
                terms,
                case_sensitive,
                whole_word,
            } => {
                let doc = open_pdf(&current_pdf, &current_pw, &ctx.shared.limits)?;
                ensure_can_modify(&doc, "redaction")?;
                let mut specs = Vec::new();
                let s_opts = SearchOptions {
                    case_sensitive: *case_sensitive,
                    whole_word: *whole_word,
                    regex: false,
                };
                for p in 0..doc.page_count() {
                    ctx.token.check()?;
                    let page = PageIndex(p as u32);
                    let layer = extract_page_text(&doc, page)?;
                    for term in terms {
                        if term.trim().is_empty() {
                            continue;
                        }
                        for hit in search_page(&layer, term, s_opts)? {
                            for rect in hit.rects {
                                specs.push(RedactionSpec {
                                    page,
                                    rect,
                                    overlay_text: Some("REDACTED".into()),
                                    fill_color: AnnotColor::rgba(0, 0, 0, 255),
                                });
                            }
                        }
                    }
                }
                should_emit_pdf = true;
                if specs.is_empty() {
                    notes.push("Redact: 0 hits (passthrough)".into());
                } else {
                    let (rep, _) = apply_redactions(&doc, &specs, &next_tmp, None)?;
                    current_pdf = next_tmp;
                    notes.push(format!("Redacted {} ops", rep.text_ops_redacted));
                }
            }
            BatchStep::Split { ranges } => {
                let doc = open_pdf(&current_pdf, &current_pw, &ctx.shared.limits)?;
                if !doc.security_info().can_assemble() {
                    return Err(BatchError::InvalidRecipe(
                        "document permissions forbid page assembly / split".into(),
                    ));
                }
                let mut parsed_ranges = Vec::new();
                for expr in ranges {
                    parsed_ranges.push(PageRangeSpec::parse(expr, doc.page_count())?);
                }
                let split_dir =
                    if ctx.recipe.mirror_subdirs && !ctx.input.rel_subdir.as_os_str().is_empty() {
                        ctx.out_dir.join(&ctx.input.rel_subdir)
                    } else {
                        ctx.out_dir.to_path_buf()
                    };
                std::fs::create_dir_all(&split_dir)?;
                let files = split_pdf(&doc, &parsed_ranges, &split_dir, &ctx.planned.split_stem)?;
                let n_files = files.len();
                emitted_outputs.extend(files);
                should_emit_pdf = false;
                notes.push(format!("Split into {n_files} files"));
            }
            BatchStep::Watermark { spec } => {
                let doc = open_pdf(&current_pdf, &current_pw, &ctx.shared.limits)?;
                ensure_can_modify(&doc, "watermark")?;
                apply_watermark_incremental(&doc, spec, &next_tmp, None)?;
                current_pdf = next_tmp;
                should_emit_pdf = true;
                notes.push("Watermarked".into());
            }
            BatchStep::MergeAll { .. } => {}
        }
        steps_done += 1;
    }

    if should_emit_pdf && let Some(final_dst) = &ctx.planned.primary {
        ensure_parent_dir(final_dst)?;
        let mut src = File::open(&current_pdf)?;
        atomic_write(final_dst, None, |w| {
            std::io::copy(&mut src, w)?;
            Ok(())
        })?;
        emitted_outputs.push(final_dst.clone());
    }

    Ok((emitted_outputs, steps_done, notes.join(" · ")))
}

fn ensure_can_copy(doc: &PdfDocument, action: &str) -> Result<(), BatchError> {
    if !doc.security_info().can_copy() {
        return Err(BatchError::InvalidRecipe(format!(
            "document permissions forbid content extraction ({action})"
        )));
    }
    Ok(())
}

fn ensure_can_modify(doc: &PdfDocument, action: &str) -> Result<(), BatchError> {
    if !doc.security_info().can_modify() {
        return Err(BatchError::InvalidRecipe(format!(
            "document permissions forbid modifying document ({action})"
        )));
    }
    Ok(())
}

fn open_pdf(path: &Path, pw: &str, limits: &ResourceLimits) -> Result<PdfDocument, BatchError> {
    Ok(PdfDocument::open(path, pw, OpenPolicy::Auto, limits)?)
}

fn ensure_parent_dir(path: &Path) -> Result<(), BatchError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    Ok(())
}

fn map_export_format(fmt: BatchExportFormat) -> ExportFormat {
    match fmt {
        BatchExportFormat::Markdown => ExportFormat::Markdown,
        BatchExportFormat::Html => ExportFormat::Html,
        BatchExportFormat::Text => ExportFormat::Text,
        BatchExportFormat::Docx => ExportFormat::Docx,
        BatchExportFormat::Csv => ExportFormat::Csv,
        BatchExportFormat::Xlsx => ExportFormat::Xlsx,
        BatchExportFormat::Png => ExportFormat::Png,
        BatchExportFormat::Jpeg => ExportFormat::Jpeg,
        BatchExportFormat::Webp => ExportFormat::Webp,
        BatchExportFormat::Tiff => ExportFormat::Tiff,
    }
}

fn rgba_to_rgb(rgba: &[u8]) -> Vec<u8> {
    let mut rgb = Vec::with_capacity((rgba.len() / 4).saturating_mul(3));
    for px in rgba.as_chunks::<4>().0 {
        rgb.extend_from_slice(&px[..3]);
    }
    rgb
}
