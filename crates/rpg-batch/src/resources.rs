//! Shared pre-loaded batch resources (`Arc`), recipe validation, and collision-free output planning.

use crate::discover::{
    DiscoveredInput, compute_output_path, paths_refer_to_same_file, sanitize_filename_component,
};
use crate::error::BatchError;
use rpg_io::ResourceLocator;
use rpg_model::{BatchRecipe, BatchStep, OcrConfig, ResourceLimits};
use rpg_ocr::OcrEngine;
use rpg_security::{SigningIdentity, TrustStore};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Expensive read-only resources loaded once per batch run and shared across worker threads.
pub(crate) struct SharedResources {
    pub ocr: Option<Arc<OcrEngine>>,
    pub sign_identities: HashMap<PathBuf, Arc<SigningIdentity>>,
    pub trust_stores: HashMap<Option<PathBuf>, Arc<TrustStore>>,
    pub limits: ResourceLimits,
}

impl SharedResources {
    /// Pre-load any OCR engine, PKCS#12 signing identities, and X.509 trust stores referenced by `recipe`.
    pub(crate) fn load_for_recipe(recipe: &BatchRecipe) -> Result<Self, BatchError> {
        let mut ocr = None;
        let mut sign_identities = HashMap::new();
        let mut trust_stores = HashMap::new();
        let locator = ResourceLocator::new();

        for step in &recipe.steps {
            match step {
                BatchStep::Ocr { preset, .. } => {
                    if ocr.is_none() {
                        let cfg = OcrConfig {
                            preset: *preset,
                            ..OcrConfig::default()
                        };
                        ocr = Some(Arc::new(OcrEngine::load(cfg, &locator)?));
                    }
                }
                BatchStep::ConvertToPdfA { auto_ocr: true, .. } => {
                    if ocr.is_none()
                        && let Ok(engine) = OcrEngine::load(OcrConfig::default(), &locator)
                    {
                        ocr = Some(Arc::new(engine));
                    }
                }
                BatchStep::Sign {
                    p12_path,
                    p12_password,
                    ..
                } => {
                    if !sign_identities.contains_key(p12_path) {
                        let id = SigningIdentity::from_pkcs12_file(p12_path, p12_password)?;
                        sign_identities.insert(p12_path.clone(), Arc::new(id));
                    }
                }
                BatchStep::VerifySignatures { trust_dir, .. }
                    if !trust_stores.contains_key(trust_dir) =>
                {
                    let store = match trust_dir {
                        Some(dir) => TrustStore::load_from_dir(dir)?,
                        None => TrustStore::load_default(),
                    };
                    trust_stores.insert(trust_dir.clone(), Arc::new(store));
                }
                _ => {}
            }
        }

        Ok(Self {
            ocr,
            sign_identities,
            trust_stores,
            limits: ResourceLimits::default(),
        })
    }
}

/// Validate structural step ordering constraints (e.g. `MergeAll` must be first, `Split` must be last).
pub(crate) fn validate_recipe_steps(recipe: &BatchRecipe) -> Result<(), BatchError> {
    if recipe.steps.is_empty() {
        return Err(BatchError::InvalidRecipe(
            "batch recipe must contain at least one step".into(),
        ));
    }
    let last = recipe.steps.len() - 1;
    for (idx, step) in recipe.steps.iter().enumerate() {
        if matches!(step, BatchStep::MergeAll { .. }) && idx > 0 {
            return Err(BatchError::InvalidRecipe(
                "MergeAll must be the first step in a batch pipeline".into(),
            ));
        }
        if matches!(step, BatchStep::Split { .. }) && idx < last {
            return Err(BatchError::InvalidRecipe(
                "Split produces multiple files and must be the final step in a batch pipeline"
                    .into(),
            ));
        }
        if matches!(step, BatchStep::Export { .. }) && idx < last {
            return Err(BatchError::InvalidRecipe(
                "Export emits a non-PDF format and must be the final step in a batch pipeline"
                    .into(),
            ));
        }
    }
    Ok(())
}

/// Pre-planned collision-free output path(s) for one queued batch item.
#[derive(Debug, Clone)]
pub(crate) struct PlannedOutputs {
    /// Final single output file path (when pipeline emits a PDF or Export file).
    pub primary: Option<PathBuf>,
    /// Sanitized stem used by `Split` (disambiguated when two inputs share a stem).
    pub split_stem: String,
    /// Predicted output paths for dry-run display.
    pub preview_paths: Vec<PathBuf>,
}

/// Pre-compute collision-free output destinations for every discovered input before spawning workers.
pub(crate) fn plan_all_outputs(
    discovered: &[DiscoveredInput],
    out_dir: &Path,
    recipe: &BatchRecipe,
) -> Result<Vec<PlannedOutputs>, BatchError> {
    let (produces_file, final_ext, split_count) = infer_recipe_output_kind(recipe);
    let mut claimed: HashSet<PathBuf> = HashSet::new();
    let mut claimed_stems: HashSet<(PathBuf, String)> = HashSet::new();
    let mut planned = Vec::with_capacity(discovered.len());

    for (idx, input) in discovered.iter().enumerate() {
        let raw_stem = input
            .path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("document");
        let base_stem = sanitize_filename_component(raw_stem);
        let target_sub = if recipe.mirror_subdirs && !input.rel_subdir.as_os_str().is_empty() {
            out_dir.join(&input.rel_subdir)
        } else {
            out_dir.to_path_buf()
        };

        if let Some(n_parts) = split_count {
            planned.push(plan_split_output(
                input,
                idx,
                &base_stem,
                &target_sub,
                n_parts,
                &mut claimed_stems,
            )?);
            continue;
        }
        if !produces_file {
            planned.push(PlannedOutputs {
                primary: None,
                split_stem: base_stem,
                preview_paths: Vec::new(),
            });
            continue;
        }

        let mut dst = compute_output_path(
            out_dir,
            input,
            idx,
            &recipe.naming_template,
            final_ext,
            recipe.mirror_subdirs,
        )?;
        if !claimed.insert(dst.clone()) {
            dst = compute_output_path(
                out_dir,
                input,
                idx,
                "{stem}_{index}.{ext}",
                final_ext,
                recipe.mirror_subdirs,
            )?;
            claimed.insert(dst.clone());
        }
        planned.push(PlannedOutputs {
            primary: Some(dst.clone()),
            split_stem: base_stem,
            preview_paths: vec![dst],
        });
    }

    Ok(planned)
}

fn infer_recipe_output_kind(recipe: &BatchRecipe) -> (bool, &'static str, Option<usize>) {
    let mut produces_file = false;
    let mut final_ext = "pdf";
    let mut split_count: Option<usize> = None;
    for step in &recipe.steps {
        match step {
            BatchStep::AuditPdfA { .. } | BatchStep::VerifySignatures { .. } => {}
            BatchStep::Export { format, .. } => {
                produces_file = true;
                final_ext = format.extension();
            }
            BatchStep::Split { ranges } => {
                produces_file = true;
                split_count = Some(ranges.len().max(1));
            }
            _ => {
                produces_file = true;
                final_ext = "pdf";
            }
        }
    }
    (produces_file, final_ext, split_count)
}

fn plan_split_output(
    input: &DiscoveredInput,
    idx: usize,
    base_stem: &str,
    target_sub: &Path,
    n_parts: usize,
    claimed_stems: &mut HashSet<(PathBuf, String)>,
) -> Result<PlannedOutputs, BatchError> {
    let mut split_stem = base_stem.to_owned();
    if !claimed_stems.insert((target_sub.to_path_buf(), split_stem.clone())) {
        split_stem = format!("{base_stem}_{:04}", idx + 1);
        claimed_stems.insert((target_sub.to_path_buf(), split_stem.clone()));
    }
    let mut preview = Vec::with_capacity(n_parts);
    for part_idx in 0..n_parts {
        let cand = target_sub.join(format!("{split_stem}-{:03}.pdf", part_idx + 1));
        if paths_refer_to_same_file(&input.path, &cand) {
            return Err(BatchError::UnsafePath(format!(
                "split output {} would overwrite input file",
                cand.display()
            )));
        }
        preview.push(cand);
    }
    Ok(PlannedOutputs {
        primary: None,
        split_stem,
        preview_paths: preview,
    })
}
