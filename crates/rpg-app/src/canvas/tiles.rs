//! Bounded GPU texture cache mapping `rpg_render::TileKey` bitmaps to `egui::TextureHandle`.

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use rpg_render::{TileBitmap, TileKey};
use std::collections::HashMap;

/// Hard GPU texture budget (~96 MiB uncompressed RGBA) preventing VRAM growth on huge PDFs.
const MAX_GPU_TEXTURE_BYTES: usize = 96 * 1024 * 1024;

struct Entry {
    handle: TextureHandle,
    bytes: usize,
    last_frame: u64,
}

/// LRU-evicted GPU texture pool fed by `RenderScheduler` responses.
#[derive(Default)]
pub(crate) struct TexturePool {
    entries: HashMap<TileKey, Entry>,
    total_bytes: usize,
    frame: u64,
}

impl TexturePool {
    /// Advance frame counter for accurate LRU eviction.
    pub fn begin_frame(&mut self) {
        self.frame = self.frame.saturating_add(1);
    }

    /// Upload a rendered [`TileBitmap`] into GPU memory (zero alpha premultiplication cost).
    pub fn upload(&mut self, ctx: &egui::Context, bmp: &TileBitmap) {
        let key = bmp.key;
        if let Some(existing) = self.entries.get_mut(&key) {
            existing.last_frame = self.frame;
            return;
        }
        let img = ColorImage::from_rgba_premultiplied(
            [bmp.width as usize, bmp.height as usize],
            &bmp.rgba,
        );
        let name = format!(
            "rpg-t-{}-{}-{}-{}x{}",
            key.doc_id, key.page.0, key.scale_milli, key.tile_x, key.tile_y
        );
        let handle = ctx.load_texture(name, img, TextureOptions::LINEAR);
        let bytes = bmp.byte_len();
        self.total_bytes = self.total_bytes.saturating_add(bytes);
        self.entries.insert(
            key,
            Entry {
                handle,
                bytes,
                last_frame: self.frame,
            },
        );
        self.evict_if_needed();
    }

    /// Fetch a texture handle if already uploaded, touching its recency timestamp.
    pub fn get(&mut self, key: &TileKey) -> Option<&TextureHandle> {
        let entry = self.entries.get_mut(key)?;
        entry.last_frame = self.frame;
        Some(&entry.handle)
    }

    /// Current approximate GPU texture bytes resident.
    #[must_use]
    pub const fn bytes_used(&self) -> usize {
        self.total_bytes
    }

    fn evict_if_needed(&mut self) {
        while self.total_bytes > MAX_GPU_TEXTURE_BYTES && self.entries.len() > 8 {
            let oldest = self
                .entries
                .iter()
                .min_by_key(|(_, e)| e.last_frame)
                .map(|(&k, _)| k);
            let Some(k) = oldest else {
                break;
            };
            if let Some(removed) = self.entries.remove(&k) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.bytes);
            }
        }
    }
}
