//! Pure-Rust offline PP-OCRv6 inference (`qppocr`), pipelined multi-page OCR,
//! viewport-first desktop scheduler, and per-character display-space geometry.
#![forbid(unsafe_code)]

pub mod engine;
pub mod error;
pub mod geometry;
pub mod pipeline;
pub mod preprocess;

pub use engine::OcrEngine;
pub use error::OcrError;
pub use pipeline::{OcrEvent, StreamingOcrScheduler, recognize_page, recognize_pages_pipelined};
