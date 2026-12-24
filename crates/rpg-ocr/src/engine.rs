//! Thread-safe, lazily initialized `qppocr` PP-OCRv6 engine wrapper.

use crate::error::OcrError;
use crate::geometry::ocr_result_to_layer_xy;
use qppocr::{DeviceChoice, Engine, OcrResult, Preset, Tier};
use rpg_io::ResourceLocator;
use rpg_model::{OcrConfig, OcrDeviceKind, OcrPageResult, OcrPreset, OcrTier, PageIndex};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::time::Instant;

/// Shareable, concurrency-safe (`&self`) PP-OCRv6 inference engine.
pub struct OcrEngine {
    inner: Arc<Engine>,
    config: OcrConfig,
}

impl OcrEngine {
    /// Load PP-OCRv6 weights from `locator` according to `config`.
    pub fn load(config: OcrConfig, locator: &ResourceLocator) -> Result<Self, OcrError> {
        let paths = locator.locate_ocr_models(config.tier)?;
        let tier = match config.tier {
            OcrTier::Tiny => Tier::Tiny,
            OcrTier::Small => Tier::Small,
        };
        let preset = match config.preset {
            OcrPreset::Speed => Preset::Speed,
            OcrPreset::Balanced => Preset::Balanced,
            OcrPreset::Accuracy => Preset::Accuracy,
        };
        let threads = if config.threads == 0 {
            std::thread::available_parallelism().map_or(4, |n| n.get().clamp(2, 8))
        } else {
            config.threads.clamp(1, 32)
        };

        let mut builder = Engine::builder()
            .tier(tier)
            .preset(preset)
            .threads(threads)
            .detect_orientation(config.detect_orientation)
            .advanced(|opts| {
                opts.det_max_side = 1536;
                opts.max_side_len = 2800;
                opts.max_candidates = 1024;
            });

        if config.device == OcrDeviceKind::GpuAuto {
            builder = builder.device(DeviceChoice::gpu());
        }

        let engine = builder
            .build(&paths.root_dir)
            .map_err(|e| OcrError::EngineInit(e.to_string()))?;

        Ok(Self {
            inner: Arc::new(engine),
            config,
        })
    }

    /// Active OCR configuration.
    #[must_use]
    pub const fn config(&self) -> &OcrConfig {
        &self.config
    }

    /// Human-readable active compute device summary (e.g., `Cpu` or `Gpu`).
    #[must_use]
    pub fn device_summary(&self) -> String {
        format!("{:?}", self.inner.device())
    }

    /// Enumerate compute devices available to `qppocr` on this machine.
    #[must_use]
    pub fn available_devices() -> Vec<String> {
        qppocr::list_devices()
            .into_iter()
            .map(|d| format!("{} ({})", d.name, d.api))
            .collect()
    }

    /// Run PP-OCRv6 detection + recognition on a packed RGB8 image, isolated in a panic guard.
    pub fn recognize_rgb(
        &self,
        page: PageIndex,
        width: u32,
        height: u32,
        rgb: Vec<u8>,
    ) -> Result<OcrResult, OcrError> {
        if width < 12 || height < 12 {
            return Err(OcrError::Inference {
                page,
                reason: format!("image too small for OCR ({width}x{height})"),
            });
        }
        let image =
            qppocr::rgb_from_bytes(width, height, rgb).map_err(|e| OcrError::Inference {
                page,
                reason: e.to_string(),
            })?;
        let engine = Arc::clone(&self.inner);
        let outcome = catch_unwind(AssertUnwindSafe(move || engine.run(&image))).map_err(|_| {
            OcrError::Inference {
                page,
                reason: "OCR backend panicked during inference".into(),
            }
        })?;
        outcome.map_err(|e| OcrError::Inference {
            page,
            reason: e.to_string(),
        })
    }

    /// Run PP-OCRv6 on a standalone RGB8 raster image and map coordinates into PDF points.
    ///
    /// Keeps `qppocr` types strictly encapsulated inside `rpg-ocr` so downstream crates
    /// (such as `rpg-convert`) can build searchable image-to-PDF layers using `rpg-model` types.
    pub fn recognize_image_rgb(
        &self,
        page: PageIndex,
        width: u32,
        height: u32,
        rgb: Vec<u8>,
        page_width_pt: f32,
        page_height_pt: f32,
    ) -> Result<OcrPageResult, OcrError> {
        let t0 = Instant::now();
        let raw = self.recognize_rgb(page, width, height, rgb)?;
        let scale_x = (width as f32 / page_width_pt.max(1.0)).max(0.01);
        let scale_y = (height as f32 / page_height_pt.max(1.0)).max(0.01);
        let min_conf = f32::from(self.config.min_confidence_pct) / 100.0;
        let (layer, mean_confidence) =
            ocr_result_to_layer_xy(page, &raw, scale_x, scale_y, min_conf);
        Ok(OcrPageResult {
            page,
            layer,
            mean_confidence,
            elapsed_ms: t0.elapsed().as_millis().min(u128::from(u32::MAX)) as u32,
        })
    }
}
