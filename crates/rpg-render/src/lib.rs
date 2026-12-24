//! Multi-LOD tiled PDF rasterization, byte-budget tile caching, font fallback,
//! and prioritized asynchronous scheduling built on `hayro`.
#![forbid(unsafe_code)]

pub mod cache;
pub mod error;
pub mod fonts;
pub mod raster;
pub mod scheduler;
pub mod tile;

pub use cache::{ByteBudgetCache, CacheStats};
pub use error::RenderError;
pub use fonts::interpreter_settings;
pub use raster::{rasterize_page, rasterize_tile};
pub use scheduler::{RenderPriority, RenderRequest, RenderResponse, RenderScheduler};
pub use tile::{DEFAULT_TILE_SIZE, RenderTheme, TileBitmap, TileGrid, TileKey};
