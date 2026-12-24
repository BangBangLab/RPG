//! Automated architecture guardrails enforcing `docs/CODE_HEALTH.md` and `docs/ARCHITECTURE.md`:
//! 1. Every workspace crate except `rpg-io` starts with `#![forbid(unsafe_code)]`.
//! 2. Within `rpg-io`, `unsafe` appears ONLY in `src/mmap.rs` (with `// SAFETY:`).
//! 3. All headless workspace crates (discovered dynamically from `cargo metadata`) have zero GUI deps.
//! 4. Zero unauthorized network crates (`reqwest`, `ureq`, `hyper`, `surf`, `curl`) anywhere.
//! 5. Strict acyclic Layer 0 -> 1 -> 2 -> 3 -> 4 dependency direction across all workspace crates.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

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
        if name == "rpg-io" {
            assert!(
                src.contains("#![deny(unsafe_code)]"),
                "rpg-io must declare #![deny(unsafe_code)]"
            );
            for rs in collect_rs(&dir.join("src")) {
                let body = fs::read_to_string(&rs).unwrap();
                let is_mmap = rs.file_name().is_some_and(|n| n == "mmap.rs");
                if !is_mmap {
                    assert!(
                        !body.contains("allow(unsafe_code)")
                            && !body.contains("expect(unsafe_code)"),
                        "unexpected unsafe_code exemption in {}",
                        rs.display()
                    );
                } else {
                    assert!(
                        body.contains("// SAFETY:"),
                        "mmap.rs must document SAFETY invariants"
                    );
                }
            }
        } else {
            assert!(
                src.contains("#![forbid(unsafe_code)]"),
                "crate `{name}` must declare #![forbid(unsafe_code)] in {}",
                entry_file.display()
            );
        }
    }
}

#[test]
fn headless_crates_layering_and_offline_dependency_boundaries() {
    let root = workspace_root();
    let output = Command::new("cargo")
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(output.status.success(), "cargo metadata failed");
    let meta: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let packages = meta["packages"].as_array().unwrap();

    let forbidden_gui = ["eframe", "egui", "egui-phosphor", "rfd", "arboard"];
    let forbidden_net = ["reqwest", "ureq", "hyper", "surf", "curl"];

    for pkg in packages {
        let name = pkg["name"].as_str().unwrap_or("");
        let my_layer = crate_layer(name).unwrap_or_else(|| {
            panic!("unknown workspace crate `{name}`; register its layer in arch_guard.rs")
        });
        let deps = pkg["dependencies"].as_array().unwrap();
        for dep in deps {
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
                assert!(
                    dep_layer <= my_layer,
                    "layer violation: `{name}` (L{my_layer}) depends on `{dep_name}` (L{dep_layer})"
                );
                assert!(
                    !(name == "rpg-model" && dep_name != "rpg-model"),
                    "rpg-model must have zero internal workspace dependencies (found `{dep_name}`)"
                );
                assert!(
                    !(my_layer == 2 && dep_layer == 2),
                    "Layer 2 sibling coupling forbidden: `{name}` must not depend on `{dep_name}`"
                );
                assert!(
                    !(my_layer == 3 && dep_layer == 3),
                    "Layer 3 sibling coupling forbidden: `{name}` must not depend on `{dep_name}`"
                );
                assert!(
                    !(my_layer == 4 && dep_layer == 4),
                    "Layer 4 sibling coupling forbidden: `{name}` must not depend on `{dep_name}`"
                );
            }
        }
    }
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
