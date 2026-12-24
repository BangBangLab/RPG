//! Automated architecture guardrails enforcing `docs/CODE_HEALTH.md` and `docs/ARCHITECTURE.md`:
//! 1. Every workspace crate except `rpg-io` starts with `#![forbid(unsafe_code)]` (comment-stripped).
//! 2. Within `rpg-io`, `unsafe` appears ONLY in `src/mmap.rs` (with `// SAFETY:`), rejecting any
//!    comment-stripped `unsafe_code` override, `allow(warnings)`, or `unsafe` keyword elsewhere.
//! 3. All 12 headless workspace crates have zero direct OR transitive GUI deps (`cargo metadata --offline`).
//! 4. All 13 workspace crates have zero direct OR transitive forbidden network deps.
//! 5. Strict acyclic Layer 0 -> 1 -> 2 -> 3 -> 4 dependency direction across all workspace crates.
//! 6. Member manifests centralize ALL dependency versions (including `[dependencies.<crate>]` sub-tables)
//!    in root `[workspace.dependencies]` and inherit `[lints] workspace = true`.
//! 7. Production `src/` files obey the 500-line hard ceiling (800-line absolute cap + legacy ratchet),
//!    and test files obey the 1000-line hard ceiling.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Hard line ceiling for all new or modified production `src/` files (`docs/CODE_HEALTH.md` §4).
const PROD_SRC_HARD_CAP: usize = 500;

/// Absolute repository-wide line ceiling for any production `src/` file.
const PROD_SRC_ABS_CAP: usize = 800;

/// Hard line ceiling for test files (`docs/CODE_HEALTH.md` §4).
const TEST_FILE_HARD_CAP: usize = 1000;

/// Frozen non-growing ratchet for grandfathered legacy production files currently 501..=620 lines.
/// When any of these files is refactored below 500 lines, remove its entry from this table.
const LEGACY_PROD_OVER_500: &[(&str, usize)] = &[
    ("crates/rpg-security/src/cert_util.rs", 620),
    ("crates/rpg-security/src/cms_verify.rs", 609),
    ("crates/rpg-pdf/src/incremental.rs", 594),
    ("crates/rpg-convert/src/writers/docx.rs", 530),
    ("crates/rpg-convert/src/pdf_in/tables.rs", 514),
];

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn crate_layer(name: &str) -> Option<u8> {
    match name {
        "rpg-model" | "rpg-io" => Some(0),
        "rpg-pdf" | "rpg-render" | "rpg-text" | "rpg-ocr" => Some(1),
        "rpg-edit" | "rpg-convert" | "rpg-security" | "rpg-diff" => Some(2),
        "rpg-batch" => Some(3),
        "rpg-cli" | "rpg-app" => Some(4),
        _ => None,
    }
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// If `bytes[i..]` starts a Rust raw string (`r"..."`, `r#"..."#`, `br#"..."#`, `cr#"..."#`)
/// preceded by a non-identifier byte, returns `(opening_quote_end_idx, hash_count)`.
fn try_raw_string_start(bytes: &[u8], i: usize) -> Option<(usize, usize)> {
    let prev_ok = i == 0 || !is_ident_byte(bytes[i - 1]);
    if !prev_ok {
        return None;
    }
    let after_prefix = if bytes[i] == b'r' {
        i + 1
    } else if i + 1 < bytes.len() && matches!(bytes[i], b'b' | b'c') && bytes[i + 1] == b'r' {
        i + 2
    } else {
        return None;
    };
    let mut j = after_prefix;
    while j < bytes.len() && bytes[j] == b'#' {
        j += 1;
    }
    if j < bytes.len() && bytes[j] == b'"' {
        Some((j + 1, j - after_prefix))
    } else {
        None
    }
}

fn consume_raw_string(
    bytes: &[u8],
    start: usize,
    hashes: usize,
    strip_strings: bool,
    out: &mut Vec<u8>,
) -> usize {
    let mut i = start;
    while i < bytes.len() {
        if bytes[i] == b'"'
            && i + hashes < bytes.len()
            && (0..hashes).all(|k| bytes[i + 1 + k] == b'#')
        {
            if !strip_strings {
                out.extend_from_slice(&bytes[i..=i + hashes]);
            }
            return i + 1 + hashes;
        }
        if !strip_strings {
            out.push(bytes[i]);
        } else if bytes[i] == b'\n' {
            out.push(b'\n');
        }
        i += 1;
    }
    i
}

fn consume_quoted_string(
    bytes: &[u8],
    start: usize,
    strip_strings: bool,
    out: &mut Vec<u8>,
) -> usize {
    let mut i = start;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            if !strip_strings {
                out.extend_from_slice(&bytes[i..i + 2]);
            }
            i += 2;
            continue;
        }
        if !strip_strings {
            out.push(bytes[i]);
        } else if bytes[i] == b'\n' {
            out.push(b'\n');
        }
        let done = bytes[i] == b'"';
        i += 1;
        if done {
            return i;
        }
    }
    i
}

fn consume_block_comment(bytes: &[u8], start: usize, out: &mut Vec<u8>) -> usize {
    let mut i = start;
    let mut depth = 1usize;
    while i < bytes.len() && depth > 0 {
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            depth += 1;
            i += 2;
        } else if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'/' {
            depth -= 1;
            i += 2;
            if depth == 0 {
                out.push(b' ');
            }
        } else {
            if bytes[i] == b'\n' {
                out.push(b'\n');
            }
            i += 1;
        }
    }
    i
}

/// Strip `//` line comments and nested `/* ... */` block comments while preserving valid UTF-8.
/// When `strip_strings` is true, also blanks out normal & raw string literals so
/// string literals cannot trigger or spoof Rust token checks (`unsafe`, `Color32::`).
fn strip_rust_comments_impl(src: &str, strip_strings: bool) -> String {
    let bytes = src.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;

    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i = consume_block_comment(bytes, i + 2, &mut out);
            continue;
        }
        if let Some((next_i, hashes)) = try_raw_string_start(bytes, i) {
            if strip_strings {
                out.push(b' ');
            } else {
                out.extend_from_slice(&bytes[i..next_i]);
            }
            i = consume_raw_string(bytes, next_i, hashes, strip_strings, &mut out);
            continue;
        }
        if bytes[i] == b'\'' {
            let char_len = if i + 2 < bytes.len() && bytes[i + 1] != b'\\' && bytes[i + 2] == b'\''
            {
                Some(3)
            } else if i + 3 < bytes.len() && bytes[i + 1] == b'\\' && bytes[i + 3] == b'\'' {
                Some(4)
            } else {
                None
            };
            if let Some(len) = char_len {
                if strip_strings {
                    out.push(b' ');
                } else {
                    out.extend_from_slice(&bytes[i..i + len]);
                }
                i += len;
                continue;
            }
        }
        if bytes[i] == b'"' {
            out.push(if strip_strings { b' ' } else { b'"' });
            i = consume_quoted_string(bytes, i + 1, strip_strings, &mut out);
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).expect("stripped Rust source remains valid UTF-8")
}

fn strip_rust_comments(src: &str) -> String {
    strip_rust_comments_impl(src, true)
}

fn strip_comments_keep_strings(src: &str) -> String {
    strip_rust_comments_impl(src, false)
}

fn contains_ident_token(code: &str, ident: &str) -> bool {
    let bytes = code.as_bytes();
    let needle = ident.as_bytes();
    let mut pos = 0;
    while let Some(rel) = code[pos..].find(ident) {
        let start = pos + rel;
        let end = start + needle.len();
        let before_ok =
            start == 0 || !(bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_');
        let after_ok =
            end == bytes.len() || !(bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_');
        if before_ok && after_ok {
            return true;
        }
        pos = end;
    }
    false
}

#[test]
fn unsafe_code_is_strictly_quarantined_to_rpg_io_mmap() {
    let root = workspace_root();
    let crates_dir = root.join("crates");
    for entry in fs::read_dir(&crates_dir).unwrap() {
        let dir = entry.unwrap().path();
        if !dir.is_dir() {
            continue;
        }
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        let entry_file = if dir.join("src/lib.rs").is_file() {
            dir.join("src/lib.rs")
        } else {
            dir.join("src/main.rs")
        };
        let src = fs::read_to_string(&entry_file).unwrap();
        let code_only = strip_rust_comments(&src);
        let compact_entry: String = code_only
            .chars()
            .filter(|c| !c.is_ascii_whitespace())
            .collect();
        if name == "rpg-io" {
            assert!(
                compact_entry.contains("#![deny(unsafe_code)]"),
                "rpg-io must declare #![deny(unsafe_code)] (non-comment)"
            );
            for rs in collect_rs(&dir.join("src")) {
                let body = fs::read_to_string(&rs).unwrap();
                let is_mmap = rs.file_name().is_some_and(|n| n == "mmap.rs");
                if is_mmap {
                    assert!(
                        body.contains("// SAFETY:"),
                        "mmap.rs must document SAFETY invariants"
                    );
                    continue;
                }
                let stripped = strip_rust_comments(&body);
                let compact: String = stripped
                    .chars()
                    .filter(|c| !c.is_ascii_whitespace())
                    .collect();
                let is_lib = rs.file_name().is_some_and(|n| n == "lib.rs");
                let cleaned = if is_lib {
                    compact.replacen("#![deny(unsafe_code)]", "", 1)
                } else {
                    compact
                };
                assert!(
                    !cleaned.contains("unsafe_code")
                        && !cleaned.contains("allow(warnings)")
                        && !cleaned.contains("expect(warnings)")
                        && !contains_ident_token(&stripped, "unsafe"),
                    "unexpected unsafe keyword or unsafe_code/warnings override in {}",
                    rs.display()
                );
            }
        } else {
            assert!(
                compact_entry.contains("#![forbid(unsafe_code)]"),
                "crate `{name}` must declare #![forbid(unsafe_code)] in {} (non-comment)",
                entry_file.display()
            );
        }
    }
    // Negative self-test: comments must never spoof crate-level forbid.
    let spoofed = "//! #![forbid(unsafe_code)]\nfn main() {}\n";
    let stripped = strip_rust_comments(spoofed);
    assert!(!stripped.contains("forbid(unsafe_code)"));
}

/// Parse `Cargo.lock` directly (100% offline, cross-platform) into a package -> deps graph.
fn parse_cargo_lock_graph(lock_text: &str) -> HashMap<String, Vec<String>> {
    let mut graph: HashMap<String, Vec<String>> = HashMap::new();
    let mut cur_name: Option<String> = None;
    let mut in_deps = false;
    for raw in lock_text.lines() {
        let line = raw.trim();
        if line == "[[package]]" {
            cur_name = None;
            in_deps = false;
            continue;
        }
        if let Some(rest) = line.strip_prefix("name = \"")
            && let Some(name) = rest.strip_suffix('"')
        {
            cur_name = Some(name.to_owned());
            graph.entry(name.to_owned()).or_default();
            continue;
        }
        if line == "dependencies = [" {
            in_deps = true;
            continue;
        }
        if in_deps {
            if line == "]" {
                in_deps = false;
                continue;
            }
            if let Some(pkg) = &cur_name
                && let Some(stripped) = line.strip_prefix('"')
                && let Some(end_q) = stripped.find('"')
            {
                let dep_spec = &stripped[..end_q];
                let dep_name = dep_spec.split_whitespace().next().unwrap_or(dep_spec);
                graph
                    .entry(pkg.clone())
                    .or_default()
                    .push(dep_name.to_owned());
            }
        }
    }
    graph
}

fn assert_layer_dependency(name: &str, my_layer: u8, dep_name: &str, dep_layer: u8) {
    assert!(
        dep_layer <= my_layer,
        "layer violation: `{name}` (L{my_layer}) depends on `{dep_name}` (L{dep_layer})"
    );
    assert!(
        !(name == "rpg-model" && dep_name != "rpg-model"),
        "rpg-model must have zero internal workspace dependencies (found `{dep_name}`)"
    );
    assert!(
        !(name == "rpg-pdf" && dep_layer == 1 && dep_name != "rpg-pdf"),
        "Layer 1 `rpg-pdf` must not depend on sibling `{dep_name}`"
    );
    assert!(
        !(name == "rpg-text" && matches!(dep_name, "rpg-render" | "rpg-ocr")),
        "Layer 1 `rpg-text` must stay decoupled from `{dep_name}`"
    );
    assert!(
        !(name == "rpg-render" && matches!(dep_name, "rpg-text" | "rpg-ocr")),
        "Layer 1 `rpg-render` must stay decoupled from `{dep_name}`"
    );
    assert!(
        !(my_layer >= 2 && my_layer == dep_layer),
        "Layer {my_layer} sibling coupling forbidden: `{name}` must not depend on `{dep_name}`"
    );
}

#[test]
fn headless_crates_layering_and_offline_dependency_boundaries() {
    let root = workspace_root();
    let output = Command::new("cargo")
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(output.status.success(), "cargo metadata --no-deps failed");
    let meta: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let packages = meta["packages"].as_array().unwrap();
    let lock_text = fs::read_to_string(root.join("Cargo.lock")).unwrap();
    let lock_graph = parse_cargo_lock_graph(&lock_text);

    let forbidden_gui = ["eframe", "egui", "egui-phosphor", "rfd", "arboard"];
    let forbidden_net = ["reqwest", "ureq", "hyper", "surf", "curl"];

    for pkg in packages {
        let name = pkg["name"].as_str().unwrap_or("");
        let my_layer = crate_layer(name).unwrap_or_else(|| {
            panic!("unknown workspace crate `{name}`; register its layer in arch_guard.rs")
        });

        // 1. Direct layer & sibling rules
        for dep in pkg["dependencies"].as_array().unwrap() {
            let dep_name = dep["name"].as_str().unwrap_or("");
            let is_normal = dep["kind"].is_null();
            assert!(
                !forbidden_net.contains(&dep_name),
                "crate `{name}` must remain offline-first; forbidden network dep `{dep_name}`"
            );
            if name != "rpg-app" {
                assert!(
                    !forbidden_gui.contains(&dep_name),
                    "headless crate `{name}` must not depend on GUI crate `{dep_name}`"
                );
            }
            if is_normal && let Some(dep_layer) = crate_layer(dep_name) {
                assert_layer_dependency(name, my_layer, dep_name, dep_layer);
            }
        }

        // 2. Transitive closure offline & zero-GUI enforcement via Cargo.lock
        assert!(
            lock_graph.contains_key(name),
            "workspace crate `{name}` missing from Cargo.lock; regenerate Cargo.lock"
        );
        let mut visited: HashSet<&str> = HashSet::new();
        let mut queue: VecDeque<&str> = VecDeque::new();
        if let Some(direct) = lock_graph.get(name) {
            for d in direct {
                if visited.insert(d.as_str()) {
                    queue.push_back(d.as_str());
                }
            }
        }
        while let Some(cur) = queue.pop_front() {
            assert!(
                !forbidden_net.contains(&cur),
                "crate `{name}` must remain offline-first; transitive network dep `{cur}`"
            );
            if name != "rpg-app" {
                assert!(
                    !forbidden_gui.contains(&cur),
                    "headless crate `{name}` must not transitively depend on GUI crate `{cur}`"
                );
            }
            if let Some(nexts) = lock_graph.get(cur) {
                for n in nexts {
                    if visited.insert(n.as_str()) {
                        queue.push_back(n.as_str());
                    }
                }
            }
        }
    }
}

/// Validate a member manifest's `[*.dependencies]` / `[*.dependencies.<crate>]` and `[lints]`.
fn validate_member_manifest(rel_path: &str, crate_name: &str, content: &str) -> Vec<String> {
    let mut violations = Vec::new();
    let mut section = String::new();
    let mut subtable_has_workspace = false;
    let mut in_dep_subtable = false;
    let mut in_multiline_val = false;
    let mut multiline_buf = String::new();
    let mut multiline_start_line = 0usize;
    let mut has_lints_workspace = false;

    let flush_subtable = |sec: &str, has_ws: bool, out: &mut Vec<String>| {
        if !has_ws {
            out.push(format!(
                "{rel_path}: section `[{sec}]` missing `workspace = true`"
            ));
        }
    };

    for (idx, raw_line) in content.lines().enumerate() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if in_multiline_val {
            multiline_buf.push(' ');
            multiline_buf.push_str(line);
            if line.contains('}') {
                in_multiline_val = false;
                let compact: String = multiline_buf
                    .chars()
                    .filter(|c| !c.is_ascii_whitespace())
                    .collect();
                if !compact.contains("workspace=true") {
                    violations.push(format!(
                        "{rel_path}:{multiline_start_line}: multiline dependency must use `workspace = true`"
                    ));
                }
                multiline_buf.clear();
            }
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            if in_dep_subtable {
                flush_subtable(&section, subtable_has_workspace, &mut violations);
            }
            section = line[1..line.len() - 1].trim().to_owned();
            in_dep_subtable = is_dep_subtable_header(&section);
            subtable_has_workspace = false;
            continue;
        }
        let compact: String = line.chars().filter(|c| !c.is_ascii_whitespace()).collect();
        if section == "lints" && compact == "workspace=true" {
            has_lints_workspace = true;
        }
        if is_dep_table_header(&section) {
            let Some((key, val)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let val = val.trim();
            if val.starts_with('{') && !val.contains('}') {
                in_multiline_val = true;
                multiline_start_line = idx + 1;
                multiline_buf = val.to_owned();
                continue;
            }
            let compact_val: String = val.chars().filter(|c| !c.is_ascii_whitespace()).collect();
            let uses_ws = (key.ends_with(".workspace") && compact_val == "true")
                || compact_val.contains("workspace=true");
            if !uses_ws {
                violations.push(format!(
                    "{rel_path}:{}: `{line}` (must inherit from root [workspace.dependencies])",
                    idx + 1
                ));
            }
        } else if in_dep_subtable {
            if compact == "workspace=true" {
                subtable_has_workspace = true;
            } else if compact.starts_with("version=")
                || compact.starts_with("path=")
                || compact.starts_with("git=")
            {
                violations.push(format!(
                    "{rel_path}:{}: `[{section}]` overrides `{line}` instead of root [workspace.dependencies]",
                    idx + 1
                ));
            }
        }
    }
    if in_dep_subtable {
        flush_subtable(&section, subtable_has_workspace, &mut violations);
    }
    if crate_name == "rpg-io" {
        let compact_all: String = content
            .chars()
            .filter(|c| !c.is_ascii_whitespace())
            .collect();
        for required in [
            "too_many_lines=\"warn\"",
            "cognitive_complexity=\"warn\"",
            "unwrap_used=\"deny\"",
            "expect_used=\"deny\"",
        ] {
            if !compact_all.contains(required) {
                violations.push(format!("{rel_path}: rpg-io must mirror `{required}`"));
            }
        }
    } else if !has_lints_workspace {
        violations.push(format!(
            "{rel_path}: member crate `{crate_name}` must declare `[lints] workspace = true`"
        ));
    }
    violations
}

fn is_dep_table_header(sec: &str) -> bool {
    sec == "dependencies"
        || sec == "dev-dependencies"
        || sec == "build-dependencies"
        || sec.ends_with(".dependencies")
        || sec.ends_with(".dev-dependencies")
        || sec.ends_with(".build-dependencies")
}

fn is_dep_subtable_header(sec: &str) -> bool {
    sec.starts_with("dependencies.")
        || sec.starts_with("dev-dependencies.")
        || sec.starts_with("build-dependencies.")
        || sec.contains(".dependencies.")
        || sec.contains(".dev-dependencies.")
        || sec.contains(".build-dependencies.")
}

#[test]
fn member_manifests_centralize_dependency_versions_and_lints_in_workspace() {
    let root = workspace_root();
    let crates_dir = root.join("crates");
    let mut violations = Vec::new();
    for entry in fs::read_dir(&crates_dir).unwrap() {
        let dir = entry.unwrap().path();
        let manifest = dir.join("Cargo.toml");
        if !manifest.is_file() {
            continue;
        }
        let crate_name = dir.file_name().unwrap().to_string_lossy().into_owned();
        let rel = manifest
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let content = fs::read_to_string(&manifest).unwrap();
        violations.extend(validate_member_manifest(&rel, &crate_name, &content));
    }
    assert!(
        violations.is_empty(),
        "non-centralized manifest declarations found:\n{}",
        violations.join("\n")
    );

    let bad_subtable = "[package]\nname = \"x\"\n[lints]\nworkspace = true\n[dependencies.foo]\nversion = \"1.0\"\n";
    assert!(
        !validate_member_manifest("bad/Cargo.toml", "x", bad_subtable).is_empty(),
        "sub-table version override must be rejected"
    );
    let missing_lints = "[package]\nname = \"x\"\n[dependencies]\nanyhow.workspace = true\n";
    assert!(
        !validate_member_manifest("bad/Cargo.toml", "x", missing_lints).is_empty(),
        "missing `[lints] workspace = true` must be rejected"
    );
}

#[test]
fn source_and_test_files_obey_line_ceilings_and_legacy_ratchet() {
    let root = workspace_root();
    let crates_dir = root.join("crates");
    let mut violations = Vec::new();
    for entry in fs::read_dir(&crates_dir).unwrap() {
        let dir = entry.unwrap().path();
        if !dir.is_dir() {
            continue;
        }
        for rs in collect_rs(&dir.join("src")) {
            let rel = rs
                .strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let lines = fs::read_to_string(&rs).unwrap().lines().count();
            if rel.contains("/src/tests/") {
                if lines > TEST_FILE_HARD_CAP {
                    violations.push(format!(
                        "{rel}: {lines} lines exceeds test file hard cap ({TEST_FILE_HARD_CAP})"
                    ));
                }
                continue;
            }
            if lines > PROD_SRC_ABS_CAP {
                violations.push(format!(
                    "{rel}: {lines} lines exceeds absolute cap ({PROD_SRC_ABS_CAP})"
                ));
                continue;
            }
            if let Some(&(_, legacy_max)) = LEGACY_PROD_OVER_500.iter().find(|&&(p, _)| p == rel) {
                if lines > legacy_max {
                    violations.push(format!(
                        "{rel}: {lines} lines grew above grandfathered ratchet ({legacy_max}); split <= {PROD_SRC_HARD_CAP}"
                    ));
                }
            } else if lines > PROD_SRC_HARD_CAP {
                violations.push(format!(
                    "{rel}: {lines} lines exceeds hard production cap ({PROD_SRC_HARD_CAP})"
                ));
            }
        }
        let tests_dir = dir.join("tests");
        if tests_dir.is_dir() {
            for rs in collect_rs(&tests_dir) {
                let rel = rs
                    .strip_prefix(&root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                let lines = fs::read_to_string(&rs).unwrap().lines().count();
                if lines > TEST_FILE_HARD_CAP {
                    violations.push(format!(
                        "{rel}: {lines} lines exceeds test file hard cap ({TEST_FILE_HARD_CAP})"
                    ));
                }
            }
        }
    }
    assert!(
        violations.is_empty(),
        "file line-cap violations:\n{}",
        violations.join("\n")
    );
}

/// All canvas files now strictly use paper-keyed `CanvasPalette` tokens (zero raw `Color32`).
const LEGACY_CANVAS_RAW_COLORS: &[(&str, usize)] = &[];

const BANNED_COLOR_PATTERNS: &[&str] = &[
    "Color32::from_rgb",
    "Color32::from_srgba",
    "Color32::from_gray",
    "Color32::from_white_alpha",
    "Color32::from_black_alpha",
    "Color32::from_hex",
    "Color32::RED",
    "Color32::BLUE",
    "Color32::GREEN",
    "Color32::YELLOW",
    "Color32::BLACK",
    "Color32::GRAY",
    "Color32::LIGHT_GRAY",
    "Color32::DARK_GRAY",
];

const BANNED_UI_JARGON: &[&str] = &[
    "Cache {:.1} MiB",
    "GPU {:.1} MiB",
    "Cache | GPU",
    "MemoryMapped",
    "DocMDP",
    "krilla 0.8.2",
    "Smart LCS",
    "O(1)",
    "(/Outlines)",
    "(/T)",
    "(/TU)",
    "★",
    "✓",
    "✎",
    "✍",
    "▾",
];

fn count_banned_colors(raw: &str) -> usize {
    let stripped = strip_rust_comments(raw);
    let compact: String = stripped
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    BANNED_COLOR_PATTERNS
        .iter()
        .map(|pat| compact.matches(pat).count())
        .sum()
}

fn check_ui_source(rel: &str, raw: &str) -> Vec<String> {
    let mut violations = Vec::new();
    let code_with_strings = strip_comments_keep_strings(raw);
    for jargon in BANNED_UI_JARGON {
        if code_with_strings.contains(jargon) {
            violations.push(format!("{rel}: contains banned UI jargon `{jargon}`"));
        }
    }
    if !rel.starts_with("crates/rpg-app/src/theme/") {
        let count = count_banned_colors(raw);
        let ceiling = LEGACY_CANVAS_RAW_COLORS
            .iter()
            .find_map(|&(p, max)| (p == rel).then_some(max))
            .unwrap_or(0);
        if count > ceiling {
            violations.push(format!(
                "{rel}: hardcoded Color32 count {count} exceeds ceiling {ceiling} outside theme/ (use Palette / CanvasPalette)"
            ));
        }
    }
    violations
}

#[test]
fn ui_chrome_centralizes_colors_and_bans_engine_jargon() {
    // Negative self-tests verifying raw-string safety, whitespace normalization, and jargon bans.
    let raw_unsafe = strip_rust_comments("let _ = r\"C:\\\"; unsafe {}");
    assert!(
        contains_ident_token(&raw_unsafe, "unsafe"),
        "raw string ending with backslash must not blind unsafe guard"
    );
    let raw_comment_spoof =
        strip_rust_comments("let _ = r#\" \" /* \"#; let _ = Color32 :: from_rgb(1, 2, 3);");
    assert!(
        raw_comment_spoof.contains("Color32"),
        "raw string with embedded quote + /* must not swallow following code"
    );
    assert!(
        !check_ui_source(
            "crates/rpg-app/src/chrome/fake.rs",
            "let c = Color32 ::\nfrom_rgb(1,2,3);"
        )
        .is_empty(),
        "whitespace-split Color32::from_rgb must be rejected"
    );
    assert!(
        !check_ui_source("crates/rpg-app/src/chrome/fake.rs", "let s = \"DocMDP\";").is_empty(),
        "banned ASCII UI jargon must be rejected"
    );
    assert!(
        !check_ui_source("crates/rpg-app/src/chrome/fake.rs", "let s = \"PDF/A ★\";").is_empty(),
        "hardcoded multi-byte UTF-8 star must be rejected losslessly"
    );
    assert!(
        check_ui_source(
            "crates/rpg-app/src/chrome/fake.rs",
            "// comment mentioning MemoryMapped DocMDP\nlet ok = \"clean\";"
        )
        .is_empty(),
        "comments must not false-positive jargon guard"
    );

    let root = workspace_root();
    let app_src = root.join("crates/rpg-app/src");
    let mut violations = Vec::new();

    for rs in collect_rs(&app_src) {
        let rel = rs
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if rel.starts_with("crates/rpg-app/src/tests/") {
            continue;
        }
        let raw = fs::read_to_string(&rs).unwrap();
        violations.extend(check_ui_source(&rel, &raw));
    }

    assert!(
        violations.is_empty(),
        "UI design-system violations:\n{}",
        violations.join("\n")
    );
}

fn collect_rs(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(collect_rs(&path));
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
    out
}
