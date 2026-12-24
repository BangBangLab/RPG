//! Read-only discovery of bundled or configured OCR models and fallback fonts.
//!
//! Security invariant: never consult the current working directory or an opened
//! PDF's folder implicitly; only explicit environment variables or paths anchored
//! to the RPG executable / Cargo workspace root are searched.

use crate::error::IoError;
use rpg_model::OcrTier;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Known official SHA-256 digests for PP-OCRv6 `small` ONNX weights (Apache 2.0).
pub const PPOCRV6_SMALL_DET_SHA256: &str =
    "d73e0058b7a8086bbd57f3d10b8bcd4ff95363f67e06e2762b5e814fe9c9410e";
/// Known official SHA-256 digest for PP-OCRv6 `small` recognition model.
pub const PPOCRV6_SMALL_REC_SHA256: &str =
    "5435fd747c9e0efe15a96d0b378d5bd157e9492ed8fd80edf08f30d02fa24634";
/// Known official SHA-256 digest for PP-OCRv6 `small` dictionary.
pub const PPOCRV6_SMALL_DICT_SHA256: &str =
    "b5f2bfe2bdd9448429e3e82b51c789775d9b42f2403d082b00662eb77e401c5d";

/// Resolved directory containing PP-OCRv6 model files for a specific tier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcrModelPaths {
    /// Root `models/` directory passed to `qppocr::Engine::builder().build(...)`.
    pub root_dir: PathBuf,
    /// Tier subdirectory (`small/` or `tiny/`).
    pub tier_dir: PathBuf,
    /// Path to `det.onnx`.
    pub det: PathBuf,
    /// Path to `rec.onnx`.
    pub rec: PathBuf,
    /// Path to `dict.txt`.
    pub dict: PathBuf,
}

/// Locates read-only application assets independently of CWD.
#[derive(Debug, Clone, Default)]
pub struct ResourceLocator {
    override_models: Option<PathBuf>,
    override_fonts: Option<PathBuf>,
}

impl ResourceLocator {
    /// Create a default locator honoring `RPG_MODEL_DIR` / `RPG_FONT_DIR` and executable layout.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Override the model root directory explicitly (e.g., from CLI `--model-dir` or tests).
    #[must_use]
    pub fn with_models_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.override_models = Some(dir.into());
        self
    }

    /// Override the font root directory explicitly.
    #[must_use]
    pub fn with_fonts_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.override_fonts = Some(dir.into());
        self
    }

    /// Locate the root `models` directory if installed or configured.
    #[must_use]
    pub fn models_root(&self) -> Option<PathBuf> {
        if let Some(dir) = &self.override_models
            && dir.is_dir()
        {
            return Some(dir.clone());
        }
        for env_key in ["RPG_MODEL_DIR", "RABBIT_MODEL_DIR"] {
            if let Some(val) = std::env::var_os(env_key).filter(|v| !v.is_empty()) {
                let path = PathBuf::from(val);
                if path.is_dir() {
                    return Some(path);
                }
            }
        }
        std::env::current_exe()
            .ok()
            .and_then(|exe| beside(&exe, "models"))
    }

    /// Locate the root `fonts` directory if installed or configured.
    #[must_use]
    pub fn fonts_root(&self) -> Option<PathBuf> {
        if let Some(dir) = &self.override_fonts
            && dir.is_dir()
        {
            return Some(dir.clone());
        }
        for env_key in ["RPG_FONT_DIR", "RABBIT_FONT_DIR"] {
            if let Some(val) = std::env::var_os(env_key).filter(|v| !v.is_empty()) {
                let path = PathBuf::from(val);
                if path.is_dir() {
                    return Some(path);
                }
            }
        }
        std::env::current_exe()
            .ok()
            .and_then(|exe| beside(&exe, "fonts"))
    }

    /// Resolve and validate model paths for `tier`.
    pub fn locate_ocr_models(&self, tier: OcrTier) -> Result<OcrModelPaths, IoError> {
        let root_dir = self.models_root().ok_or_else(|| {
            IoError::Resource(
                "offline OCR models not found; place `models/small/` beside the executable or set RPG_MODEL_DIR"
                    .to_owned(),
            )
        })?;
        let sub = match tier {
            OcrTier::Small => "small",
            OcrTier::Tiny => "tiny",
        };
        let tier_dir = root_dir.join(sub);
        let det = tier_dir.join("det.onnx");
        let rec = tier_dir.join("rec.onnx");
        let dict = tier_dir.join("dict.txt");
        for required in [&det, &rec, &dict] {
            if !required.is_file() {
                return Err(IoError::Resource(format!(
                    "missing required OCR model file: {}",
                    required.display()
                )));
            }
        }
        Ok(OcrModelPaths {
            root_dir,
            tier_dir,
            det,
            rec,
            dict,
        })
    }

    /// Verify SHA-256 hex digest of a file on disk.
    pub fn verify_sha256(path: &Path, expected_hex: &str) -> Result<(), IoError> {
        let actual = sha256_file_hex(path)?;
        if !actual.eq_ignore_ascii_case(expected_hex) {
            return Err(IoError::Resource(format!(
                "SHA-256 mismatch for {}: expected {expected_hex}, got {actual}",
                path.display()
            )));
        }
        Ok(())
    }
}

/// Compute lowercase hexadecimal SHA-256 digest of a file using streaming IO.
pub fn sha256_file_hex(path: &Path) -> Result<String, IoError> {
    let mut file = File::open(path).map_err(|source| IoError::Fs {
        path: path.to_path_buf(),
        source,
    })?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|source| IoError::Fs {
            path: path.to_path_buf(),
            source,
        })?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    Ok(hex)
}

fn beside(executable: &Path, name: &str) -> Option<PathBuf> {
    let bin = executable.parent()?;
    if bin.ends_with("Contents/MacOS") {
        let bundle = bin.parent()?.join("Resources").join(name);
        if bundle.is_dir() {
            return Some(bundle);
        }
    }
    let portable = bin.join(name);
    if portable.is_dir() {
        return Some(portable);
    }
    for ancestor in bin.ancestors().take(9) {
        if ancestor.file_name().is_some_and(|s| s == "target")
            && let Some(root) = ancestor.parent()
            && root.join("Cargo.toml").is_file()
            && root.join(name).is_dir()
        {
            return Some(root.join(name));
        }
    }
    None
}
