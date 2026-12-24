//! Hybrid PDF storage backing, crash-safe atomic writes, and read-only
//! resource discovery for RPG.
//!
//! This crate is the **only** crate in the workspace that touches `unsafe`
//! (confined strictly to [`mmap::MappedFile::open`]). Every other crate
//! enforces `#![forbid(unsafe_code)]`.
#![deny(unsafe_code)]

pub mod atomic;
pub mod backing;
pub mod error;
mod font_paths;
pub mod fonts;
pub mod mmap;
pub mod paged;
pub mod resources;

pub use atomic::{FileStamp, atomic_append_copy, atomic_write};
pub use backing::{BackingMode, OpenPolicy, PdfBacking, SharedBytes};
pub use error::IoError;
pub use fonts::{
    FontRole, fallback_font_face, font_role_is_italic, resolve_ttc_face_index, shared_font_bytes,
    shared_font_face, shared_font_ref,
};
pub use paged::PagedFile;
pub use resources::{OcrModelPaths, ResourceLocator};
