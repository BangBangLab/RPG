//! Offline OCR configuration and per-page result contracts.

use crate::page::PageIndex;
use crate::text::PageTextLayer;
use serde::{Deserialize, Serialize};

/// PP-OCRv6 model size tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum OcrTier {
    /// Lightweight fastest model (`models/tiny`).
    Tiny,
    /// Balanced accuracy/speed model (`models/small`, default).
    #[default]
    Small,
}

/// Speed vs accuracy decoding preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum OcrPreset {
    /// Fastest recognition pass.
    Speed,
    /// Balanced speed and accuracy (default).
    #[default]
    Balanced,
    /// Higher resolution canvas and low-confidence retry.
    Accuracy,
}

/// Target compute device for OCR inference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum OcrDeviceKind {
    /// Host CPU with SIMD kernels (default, always available).
    #[default]
    Cpu,
    /// Automatic GPU backend (requires `gpu` feature on `rpg-ocr`).
    GpuAuto,
}

/// User-facing OCR configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OcrConfig {
    /// Model tier (`small` or `tiny`).
    pub tier: OcrTier,
    /// Decoding preset (`speed`, `balanced`, `accuracy`).
    pub preset: OcrPreset,
    /// Target compute device.
    pub device: OcrDeviceKind,
    /// Enable 0°/180° orientation detection when `cls.onnx` is present.
    pub detect_orientation: bool,
    /// Target DPI when rasterizing non-simple scanned pages (clamped to 150..=360).
    pub render_dpi: u16,
    /// Number of CPU worker threads per OCR engine (`0` = auto).
    pub threads: usize,
    /// Minimum per-line confidence `[0, 100]` percent to keep in output.
    pub min_confidence_pct: u8,
}

impl Default for OcrConfig {
    fn default() -> Self {
        Self {
            tier: OcrTier::Small,
            preset: OcrPreset::Balanced,
            device: OcrDeviceKind::Cpu,
            detect_orientation: false,
            render_dpi: 220,
            threads: 0,
            min_confidence_pct: 45,
        }
    }
}

/// Completed OCR output for a single page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrPageResult {
    /// Zero-based page index.
    pub page: PageIndex,
    /// Unified text layer with per-character bounding boxes in display page space.
    pub layer: PageTextLayer,
    /// End-to-end recognition latency in milliseconds.
    pub elapsed_ms: u32,
    /// Mean confidence across kept lines in `[0.0, 1.0]`.
    pub mean_confidence: f32,
}
