//! Safe input discovery (symlink-cycle & escape guarded) and collision-free output path synthesis.

use crate::error::BatchError;
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

/// Maximum files accepted in a single batch discovery walk.
const MAX_DISCOVERED_FILES: usize = 10_000;

/// One discovered input file paired with its relative subdirectory (for `--mirror-subdirs`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredInput {
    /// Source file path on disk.
    pub path: PathBuf,
    /// Relative directory under its root input folder (empty for directly passed files).
    pub rel_subdir: PathBuf,
}

/// Discover input files from a mix of files and folders, applying an optional glob pattern.
///
/// Enforces symlink-cycle detection and blocks symlinks escaping outside their input directory root.
pub fn discover_inputs(
    raw_inputs: &[PathBuf],
    glob_pattern: Option<&str>,
) -> Result<Vec<DiscoveredInput>, BatchError> {
    let mut results = Vec::new();
    let mut seen_files: HashSet<PathBuf> = HashSet::new();
    let mut visited_dirs: HashSet<PathBuf> = HashSet::new();

    for entry in raw_inputs {
        if !entry.exists() {
            return Err(BatchError::InvalidRecipe(format!(
                "input path does not exist: {}",
                entry.display()
            )));
        }
        if entry.is_file() {
            let canon = std::fs::canonicalize(entry).unwrap_or_else(|_| entry.clone());
            if matches_glob_opt(entry, glob_pattern) && seen_files.insert(canon) {
                results.push(DiscoveredInput {
                    path: entry.clone(),
                    rel_subdir: PathBuf::new(),
                });
            }
        } else if entry.is_dir() {
            let canon_root = std::fs::canonicalize(entry).unwrap_or_else(|_| entry.clone());
            walk_dir_safe(
                entry,
                &canon_root,
                entry,
                glob_pattern,
                &mut visited_dirs,
                &mut seen_files,
                &mut results,
            )?;
        }
    }

    results.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(results)
}

fn walk_dir_safe(
    root: &Path,
    canon_root: &Path,
    dir: &Path,
    glob_pattern: Option<&str>,
    visited_dirs: &mut HashSet<PathBuf>,
    seen_files: &mut HashSet<PathBuf>,
    out: &mut Vec<DiscoveredInput>,
) -> Result<(), BatchError> {
    let canon_dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    if !canon_dir.starts_with(canon_root) || !visited_dirs.insert(canon_dir) {
        return Ok(()); // Block symlink escapes outside root and symlink cycles.
    }

    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok().map(|de| de.path()))
        .collect();
    entries.sort();

    for path in entries {
        if out.len() >= MAX_DISCOVERED_FILES {
            return Err(BatchError::InvalidRecipe(format!(
                "discovered input count exceeds limit ({MAX_DISCOVERED_FILES})"
            )));
        }
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            // Only follow symlinks whose canonical target remains strictly inside `canon_root`.
            let Ok(canon_target) = std::fs::canonicalize(&path) else {
                continue;
            };
            if !canon_target.starts_with(canon_root) {
                continue;
            }
            if canon_target.is_dir() {
                walk_dir_safe(
                    root,
                    canon_root,
                    &path,
                    glob_pattern,
                    visited_dirs,
                    seen_files,
                    out,
                )?;
            } else if canon_target.is_file() && matches_glob_opt(&path, glob_pattern) {
                push_discovered(root, &path, seen_files, out);
            }
            continue;
        }
        if meta.is_dir() {
            walk_dir_safe(
                root,
                canon_root,
                &path,
                glob_pattern,
                visited_dirs,
                seen_files,
                out,
            )?;
        } else if meta.is_file() && matches_glob_opt(&path, glob_pattern) {
            push_discovered(root, &path, seen_files, out);
        }
    }
    Ok(())
}

fn push_discovered(
    root: &Path,
    path: &Path,
    seen_files: &mut HashSet<PathBuf>,
    out: &mut Vec<DiscoveredInput>,
) {
    let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if !seen_files.insert(canon) {
        return;
    }
    let rel_subdir = path
        .parent()
        .and_then(|p| p.strip_prefix(root).ok())
        .map(sanitize_rel_subdir)
        .unwrap_or_default();
    out.push(DiscoveredInput {
        path: path.to_path_buf(),
        rel_subdir,
    });
}

/// Validate a filename template and synthesize a safe output path inside `out_dir`.
pub fn compute_output_path(
    out_dir: &Path,
    input: &DiscoveredInput,
    index: usize,
    template: &str,
    ext: &str,
    mirror_subdirs: bool,
) -> Result<PathBuf, BatchError> {
    validate_filename_template(template)?;
    let raw_stem = input
        .path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("document");
    let stem = sanitize_filename_component(raw_stem);
    let clean_ext = sanitize_filename_component(ext.trim_start_matches('.'));
    let idx_str = format!("{:04}", index + 1);

    let rendered = template
        .replace("{stem}", &stem)
        .replace("{index}", &idx_str)
        .replace("{ext}", &clean_ext);
    validate_single_filename(&rendered)?;

    let mut target_dir = out_dir.to_path_buf();
    if mirror_subdirs && !input.rel_subdir.as_os_str().is_empty() {
        target_dir.push(sanitize_rel_subdir(&input.rel_subdir));
    }
    let candidate = target_dir.join(&rendered);
    verify_not_escaping_out_dir(out_dir, &candidate)?;

    if paths_refer_to_same_file(&input.path, &candidate) {
        return Err(BatchError::UnsafePath(format!(
            "output path {} would overwrite input file in place",
            candidate.display()
        )));
    }
    Ok(candidate)
}

/// Validate a single output filename (such as `MergeAll::output_name`) inside `out_dir`.
pub fn safe_child_path(out_dir: &Path, filename: &str) -> Result<PathBuf, BatchError> {
    validate_single_filename(filename)?;
    let candidate = out_dir.join(filename);
    verify_not_escaping_out_dir(out_dir, &candidate)?;
    Ok(candidate)
}

/// Sanitize a single filename stem safely (used by `Split` and template substitution).
pub(crate) fn sanitize_filename_component(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '\0' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        "document".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Check if two paths refer to the exact same filesystem entry (preventing self-overwrite).
pub(crate) fn paths_refer_to_same_file(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    if let (Ok(ca), Ok(cb)) = (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        return ca == cb;
    }
    false
}

/// Verify that existing ancestors/targets of `candidate` stay strictly inside `out_dir` (no symlink escape).
fn verify_not_escaping_out_dir(out_dir: &Path, candidate: &Path) -> Result<(), BatchError> {
    let Ok(canon_out) = std::fs::canonicalize(out_dir) else {
        return Ok(()); // `out_dir` does not exist yet (e.g. dry-run).
    };
    let mut cur = candidate;
    while !cur.exists() {
        match cur.parent() {
            Some(p) if !p.as_os_str().is_empty() => cur = p,
            _ => return Ok(()),
        }
    }
    let canon_existing = std::fs::canonicalize(cur)?;
    if !canon_existing.starts_with(&canon_out) {
        return Err(BatchError::UnsafePath(format!(
            "output path {} resolves outside output directory {}",
            candidate.display(),
            out_dir.display()
        )));
    }
    Ok(())
}

fn validate_filename_template(template: &str) -> Result<(), BatchError> {
    let trimmed = template.trim();
    if trimmed.is_empty() {
        return Err(BatchError::UnsafePath(
            "naming template must not be empty".into(),
        ));
    }
    if trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.contains('\0')
    {
        return Err(BatchError::UnsafePath(format!(
            "naming template `{template}` must be a plain filename without path separators or `..`"
        )));
    }
    Ok(())
}

fn validate_single_filename(name: &str) -> Result<(), BatchError> {
    if name.contains('/') || name.contains('\\') || name.contains('\0') || name.contains(':') {
        return Err(BatchError::UnsafePath(format!(
            "output filename `{name}` contains forbidden path characters"
        )));
    }
    let p = Path::new(name);
    let mut comps = p.components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(seg)), None) => {
            let s = seg.to_string_lossy();
            if s.is_empty() || s == "." || s == ".." {
                return Err(BatchError::UnsafePath(format!(
                    "invalid output filename `{name}`"
                )));
            }
            Ok(())
        }
        _ => Err(BatchError::UnsafePath(format!(
            "output filename `{name}` escapes output directory"
        ))),
    }
}

fn sanitize_rel_subdir(rel: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in rel.components() {
        if let Component::Normal(seg) = comp {
            out.push(seg);
        }
    }
    out
}

fn matches_glob_opt(path: &Path, pattern: Option<&str>) -> bool {
    let Some(pat) = pattern.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    let pat_lower = pat.to_ascii_lowercase();
    let fname = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let full = path.to_string_lossy().to_ascii_lowercase();
    if pat_lower.contains('/') || pat_lower.contains('\\') {
        let norm_pat = pat_lower.replace('\\', "/");
        let norm_full = full.replace('\\', "/");
        glob_match(&norm_pat, &norm_full)
    } else {
        glob_match(&pat_lower, &fname)
    }
}

/// Pure-Rust iterative wildcard glob matcher (`*` matches 0+ chars, `?` matches 1 char).
pub(crate) fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}
