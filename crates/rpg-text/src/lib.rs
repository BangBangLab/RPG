//! Zero-full-load per-page text extraction (`hayro-interpret::Device`),
//! reading-order layout, spatial selection, and progressive background search.
#![forbid(unsafe_code)]

pub mod device;
pub mod editable;
pub mod error;
pub mod index;
pub mod layout;
pub mod search;
pub mod selection;
pub mod structured;

pub use device::extract_page_text;
pub use editable::{EditableImagePreview, EditablePageSnapshot, extract_editable_page};
pub use error::TextError;
pub use index::{IndexProgress, SearchResults, TextIndex};
pub use search::search_page;
pub use selection::{
    SelectionResult, TextAnchor, hit_test, select_line_at, select_range, select_word_at,
};
pub use structured::{
    ExtractedImage, PageRule, SpanStyle, StructuredPage, StyledLine, StyledSpan,
    extract_page_structured,
};
