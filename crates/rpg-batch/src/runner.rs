//! Bounded parallel batch runner, `MergeAll` orchestrator, and JSON/CSV audit report writers.

use crate::discover::{
    DiscoveredInput, discover_inputs, paths_refer_to_same_file, safe_child_path,
};
use crate::error::BatchError;
use crate::resources::{PlannedOutputs, SharedResources, plan_all_outputs, validate_recipe_steps};
use crate::steps::{StepExecCtx, execute_item_pipeline};
use rpg_io::atomic_write;
use rpg_model::{
    BatchEvent, BatchItemResult, BatchItemStatus, BatchRecipe, BatchStep, BatchSummaryReport,
    JobToken,
};
use rpg_pdf::merge_pdfs;
use std::collections::VecDeque;
use std::fs::File;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

/// Compute default bounded concurrency (`min(cpus / 2, 4)`, clamped to `1..=8`).
#[must_use]
pub fn effective_concurrency(requested: usize) -> usize {
    if requested > 0 {
        return requested.clamp(1, 8);
    }
    let cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(2);
    (cpus / 2).clamp(1, 4)
}

/// Execute a batch workflow across all discovered inputs with bounded worker parallelism,
/// cooperative cancellation, live progress streaming, and panic isolation.
#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
pub fn run_batch<F>(
    raw_inputs: &[PathBuf],
    out_dir: &Path,
    glob_pattern: Option<&str>,
    recipe: &BatchRecipe,
    on_event: F,
    token: &JobToken,
) -> Result<BatchSummaryReport, BatchError>
where
    F: Fn(BatchEvent) + Sync,
{
    validate_recipe_steps(recipe)?;

    let discovered = discover_inputs(raw_inputs, glob_pattern)?;
    if discovered.is_empty() {
        return Err(BatchError::InvalidRecipe(
            "no matching input files discovered".into(),
        ));
    }

    let started_at = Instant::now();

    if let Some(BatchStep::MergeAll { output_name }) = recipe.steps.first() {
        on_event(BatchEvent::Started { total_items: 1 });
        return run_merge_all_batch(
            &discovered,
            out_dir,
            output_name,
            recipe,
            &on_event,
            token,
            started_at,
        );
    }

    let planned = plan_all_outputs(&discovered, out_dir, recipe)?;
    on_event(BatchEvent::Started {
        total_items: discovered.len(),
    });

    if recipe.dry_run {
        return run_dry_preview(&discovered, &planned, recipe, &on_event, started_at);
    }

    std::fs::create_dir_all(out_dir)?;
    let shared = SharedResources::load_for_recipe(recipe)?;
    let total = discovered.len();
    let workers = effective_concurrency(recipe.concurrency).min(total).max(1);

    let queue: Mutex<VecDeque<(usize, DiscoveredInput, PlannedOutputs)>> = Mutex::new(
        discovered
            .into_iter()
            .zip(planned)
            .enumerate()
            .map(|(i, (d, p))| (i, d, p))
            .collect(),
    );
    let results: Mutex<Vec<Option<BatchItemResult>>> = Mutex::new(vec![None; total]);
    let halt_flag = AtomicBool::new(false);

    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let next_task = {
                        let Ok(mut q) = queue.lock() else {
                            break;
                        };
                        q.pop_front()
                    };
                    let Some((idx, item, plan)) = next_task else {
                        break;
                    };

                    if token.is_cancelled() || halt_flag.load(Ordering::Relaxed) {
                        let skipped = BatchItemResult {
                            index: idx,
                            input_path: item.path.clone(),
                            output_paths: Vec::new(),
                            status: BatchItemStatus::Skipped,
                            steps_completed: 0,
                            elapsed_ms: 0,
                            detail: if token.is_cancelled() {
                                "Cancelled".into()
                            } else {
                                "Skipped after prior error".into()
                            },
                        };
                        on_event(BatchEvent::ItemFinished {
                            result: skipped.clone(),
                        });
                        if let Ok(mut guard) = results.lock() {
                            guard[idx] = Some(skipped);
                        }
                        continue;
                    }

                    on_event(BatchEvent::ItemStarted {
                        index: idx,
                        input_path: item.path.clone(),
                    });

                    let on_step = |step_idx: usize, step_name: &str| {
                        on_event(BatchEvent::ItemStepProgress {
                            index: idx,
                            step_index: step_idx,
                            step_name: step_name.to_owned(),
                        });
                    };

                    let res = catch_unwind(AssertUnwindSafe(|| {
                        let exec_ctx = StepExecCtx {
                            input: &item,
                            out_dir,
                            planned: &plan,
                            recipe,
                            shared: &shared,
                            on_step: &on_step,
                            token,
                        };
                        execute_item_pipeline(&exec_ctx, idx)
                    }))
                    .unwrap_or_else(|_| BatchItemResult {
                        index: idx,
                        input_path: item.path.clone(),
                        output_paths: Vec::new(),
                        status: BatchItemStatus::Failed("worker panicked unexpectedly".into()),
                        steps_completed: 0,
                        elapsed_ms: 0,
                        detail: "worker panicked unexpectedly".into(),
                    });

                    if matches!(res.status, BatchItemStatus::Failed(_)) && !recipe.continue_on_error
                    {
                        halt_flag.store(true, Ordering::Relaxed);
                    }

                    on_event(BatchEvent::ItemFinished {
                        result: res.clone(),
                    });
                    if let Ok(mut guard) = results.lock() {
                        guard[idx] = Some(res);
                    }
                }
            });
        }
    });

    let items: Vec<BatchItemResult> = results
        .into_inner()
        .unwrap_or_else(|e| e.into_inner())
        .into_iter()
        .flatten()
        .collect();
    let summary = build_summary(recipe, items, token.is_cancelled(), started_at);
    on_event(BatchEvent::Completed {
        summary: summary.clone(),
    });
    Ok(summary)
}

fn run_dry_preview<F>(
    discovered: &[DiscoveredInput],
    planned: &[PlannedOutputs],
    recipe: &BatchRecipe,
    on_event: &F,
    started_at: Instant,
) -> Result<BatchSummaryReport, BatchError>
where
    F: Fn(BatchEvent),
{
    let step_summary = recipe
        .steps
        .iter()
        .map(BatchStep::display_name)
        .collect::<Vec<_>>()
        .join(" -> ");
    let mut items = Vec::with_capacity(discovered.len());
    for (idx, (item, plan)) in discovered.iter().zip(planned).enumerate() {
        let res = BatchItemResult {
            index: idx,
            input_path: item.path.clone(),
            output_paths: plan.preview_paths.clone(),
            status: BatchItemStatus::Succeeded,
            steps_completed: recipe.steps.len(),
            elapsed_ms: 0,
            detail: format!("[Dry-Run] {step_summary}"),
        };
        on_event(BatchEvent::ItemFinished {
            result: res.clone(),
        });
        items.push(res);
    }
    let summary = build_summary(recipe, items, false, started_at);
    on_event(BatchEvent::Completed {
        summary: summary.clone(),
    });
    Ok(summary)
}

#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
fn run_merge_all_batch<F>(
    discovered: &[DiscoveredInput],
    out_dir: &Path,
    output_name: &str,
    recipe: &BatchRecipe,
    on_event: &F,
    token: &JobToken,
    started_at: Instant,
) -> Result<BatchSummaryReport, BatchError>
where
    F: Fn(BatchEvent),
{
    let target = safe_child_path(out_dir, output_name)?;
    for d in discovered {
        if paths_refer_to_same_file(&d.path, &target) {
            return Err(BatchError::UnsafePath(format!(
                "merge output {} would overwrite input file",
                target.display()
            )));
        }
    }

    if recipe.dry_run {
        let item = BatchItemResult {
            index: 0,
            input_path: discovered[0].path.clone(),
            output_paths: vec![target],
            status: BatchItemStatus::Succeeded,
            steps_completed: recipe.steps.len(),
            elapsed_ms: 0,
            detail: format!("[Dry-Run] Merge {} PDFs", discovered.len()),
        };
        on_event(BatchEvent::ItemFinished {
            result: item.clone(),
        });
        let summary = build_summary(recipe, vec![item], false, started_at);
        on_event(BatchEvent::Completed {
            summary: summary.clone(),
        });
        return Ok(summary);
    }

    std::fs::create_dir_all(out_dir)?;
    let paths: Vec<PathBuf> = discovered.iter().map(|d| d.path.clone()).collect();
    let path_refs: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
    let tail_steps = &recipe.steps[1..];
    let item = if tail_steps.is_empty() {
        let _stamp = merge_pdfs(&path_refs, &target)?;
        BatchItemResult {
            index: 0,
            input_path: paths[0].clone(),
            output_paths: vec![target],
            status: BatchItemStatus::Succeeded,
            steps_completed: 1,
            elapsed_ms: started_at.elapsed().as_millis() as u64,
            detail: format!("Merged {} PDF files", paths.len()),
        }
    } else {
        let tmp = tempfile::tempdir()?;
        let merged_tmp = tmp.path().join(output_name);
        let _stamp = merge_pdfs(&path_refs, &merged_tmp)?;
        let mut follow_recipe = recipe.clone();
        follow_recipe.steps = tail_steps.to_vec();
        follow_recipe.naming_template = "{stem}.{ext}".to_owned();
        follow_recipe.mirror_subdirs = false;
        let shared = SharedResources::load_for_recipe(&follow_recipe)?;
        let merged_input = DiscoveredInput {
            path: merged_tmp.clone(),
            rel_subdir: PathBuf::new(),
        };
        let follow_plans =
            plan_all_outputs(std::slice::from_ref(&merged_input), out_dir, &follow_recipe)?;
        let on_step = |si: usize, name: &str| {
            on_event(BatchEvent::ItemStepProgress {
                index: 0,
                step_index: si + 1,
                step_name: name.to_owned(),
            });
        };
        let exec_ctx = StepExecCtx {
            input: &merged_input,
            out_dir,
            planned: &follow_plans[0],
            recipe: &follow_recipe,
            shared: &shared,
            on_step: &on_step,
            token,
        };
        let mut res = execute_item_pipeline(&exec_ctx, 0);
        // If tail steps were read-only (e.g. AuditPdfA), persist the merged PDF itself to `target`.
        if matches!(res.status, BatchItemStatus::Succeeded) && res.output_paths.is_empty() {
            let mut src = File::open(&merged_tmp)?;
            atomic_write(&target, None, |w| {
                std::io::copy(&mut src, w)?;
                Ok(())
            })?;
            res.output_paths.push(target);
        }
        res.steps_completed += 1;
        res.detail = format!("Merged {} files · {}", paths.len(), res.detail);
        res
    };

    on_event(BatchEvent::ItemFinished {
        result: item.clone(),
    });
    let summary = build_summary(recipe, vec![item], token.is_cancelled(), started_at);
    on_event(BatchEvent::Completed {
        summary: summary.clone(),
    });
    Ok(summary)
}

fn build_summary(
    recipe: &BatchRecipe,
    items: Vec<BatchItemResult>,
    cancelled: bool,
    started_at: Instant,
) -> BatchSummaryReport {
    let mut succeeded = 0usize;
    let mut skipped = 0usize;
    let mut failed = 0usize;
    for it in &items {
        match it.status {
            BatchItemStatus::Succeeded => succeeded += 1,
            BatchItemStatus::Skipped => skipped += 1,
            BatchItemStatus::Failed(_) => failed += 1,
            BatchItemStatus::Pending | BatchItemStatus::Running => {}
        }
    }
    BatchSummaryReport {
        recipe_name: recipe.name.clone(),
        total_items: items.len(),
        succeeded,
        skipped,
        failed,
        cancelled,
        dry_run: recipe.dry_run,
        elapsed_ms: started_at.elapsed().as_millis() as u64,
        items,
    }
}

/// Write a structured JSON batch execution report atomically to `output`.
pub fn write_batch_report_json(
    report: &BatchSummaryReport,
    output: &Path,
) -> Result<(), BatchError> {
    let bytes = serde_json::to_vec_pretty(report)
        .map_err(|e| BatchError::Report(format!("JSON report error: {e}")))?;
    atomic_write(output, None, |w| {
        w.write_all(&bytes)?;
        Ok(())
    })?;
    Ok(())
}

/// Write an RFC 4180 CSV batch execution report with hardened spreadsheet formula-injection neutralization.
pub fn write_batch_report_csv(
    report: &BatchSummaryReport,
    output: &Path,
) -> Result<(), BatchError> {
    let mut wtr = csv::Writer::from_writer(Vec::new());
    wtr.write_record([
        "index",
        "input_path",
        "status",
        "steps_completed",
        "elapsed_ms",
        "outputs",
        "detail",
    ])
    .map_err(|e| BatchError::Report(format!("CSV header error: {e}")))?;

    for item in &report.items {
        let status_str = match &item.status {
            BatchItemStatus::Pending => "pending",
            BatchItemStatus::Running => "running",
            BatchItemStatus::Succeeded => "succeeded",
            BatchItemStatus::Skipped => "skipped",
            BatchItemStatus::Failed(_) => "failed",
        };
        let outs = item
            .output_paths
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join("; ");
        wtr.write_record([
            item.index.to_string(),
            neutralize_csv_cell(&item.input_path.display().to_string()),
            status_str.to_owned(),
            item.steps_completed.to_string(),
            item.elapsed_ms.to_string(),
            neutralize_csv_cell(&outs),
            neutralize_csv_cell(&item.detail),
        ])
        .map_err(|e| BatchError::Report(format!("CSV row error: {e}")))?;
    }

    let bytes = wtr
        .into_inner()
        .map_err(|e| BatchError::Report(format!("CSV flush error: {e}")))?;
    atomic_write(output, None, |w| {
        w.write_all(&bytes)?;
        Ok(())
    })?;
    Ok(())
}

fn neutralize_csv_cell(s: &str) -> String {
    let trimmed = s.trim_start();
    if s.starts_with(['=', '+', '-', '@', '\t', '\r', '\n'])
        || trimmed.starts_with(['=', '+', '-', '@'])
    {
        format!("'{s}")
    } else {
        s.to_owned()
    }
}
