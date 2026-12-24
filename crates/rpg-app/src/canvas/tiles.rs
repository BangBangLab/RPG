//! Bounded GPU texture cache mapping `rpg_render::TileKey` bitmaps to `egui::TextureHandle`.

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use rpg_model::{DocRevision, PageIndex};
use rpg_render::{RenderTheme, TileBitmap, TileKey};
use std::collections::HashMap;

/// Hard GPU texture budget (~96 MiB uncompressed RGBA) preventing VRAM growth on huge PDFs.
const MAX_GPU_TEXTURE_BYTES: usize = 96 * 1024 * 1024;

type PageSlotKey = (u64, DocRevision, PageIndex, RenderTheme, bool);

struct Entry {
    handle: TextureHandle,
    bytes: usize,
    last_frame: u64,
}

/// LRU-evicted GPU texture pool fed by `RenderScheduler` responses.
#[derive(Default)]
pub(crate) struct TexturePool {
    entries: HashMap<TileKey, Entry>,
    page_fallbacks: HashMap<PageSlotKey, Vec<TileKey>>,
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
            "rpg-t-{}-{}-{}-{}x{}-{}",
            key.doc_id,
            key.page.0,
            key.scale_milli,
            key.tile_x,
            key.tile_y,
            u8::from(key.include_annotations)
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
        if key.tile_size == 0 {
            let slot = (
                key.doc_id,
                key.revision,
                key.page,
                key.theme,
                key.include_annotations,
            );
            let list = self.page_fallbacks.entry(slot).or_default();
            if !list.contains(&key) {
                list.push(key);
            }
        }
        self.evict_if_needed();
    }

    /// Fetch a texture handle if already uploaded, touching its recency timestamp.
    pub fn get(&mut self, key: &TileKey) -> Option<&TextureHandle> {
        let entry = self.entries.get_mut(key)?;
        entry.last_frame = self.frame;
        Some(&entry.handle)
    }

    /// Peek the closest already-uploaded whole-page texture (`tile_size == 0`) at another
    /// zoom level as a zero-flash fallback without touching LRU recency (avoids pinning stale zoom tiles).
    #[must_use]
    pub fn best_page_fallback(
        &self,
        doc_id: u64,
        revision: DocRevision,
        page: PageIndex,
        theme: RenderTheme,
        include_annotations: bool,
        target_scale_milli: u32,
    ) -> Option<&TextureHandle> {
        let slot = (doc_id, revision, page, theme, include_annotations);
        let best_key = self.page_fallbacks.get(&slot).and_then(|keys| {
            keys.iter()
                .filter(|k| self.entries.contains_key(k))
                .min_by_key(|k| k.scale_milli.abs_diff(target_scale_milli))
                .copied()
        })?;
        self.entries.get(&best_key).map(|e| &e.handle)
    }

    /// Evict all GPU textures and fallback index entries belonging to a closed document.
    pub fn evict_doc(&mut self, doc_id: u64) {
        let keys: Vec<TileKey> = self
            .entries
            .keys()
            .filter(|k| k.doc_id == doc_id)
            .copied()
            .collect();
        for key in keys {
            if let Some(removed) = self.entries.remove(&key) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.bytes);
            }
        }
        self.page_fallbacks.retain(|slot, _| slot.0 != doc_id);
    }

    /// Current approximate GPU texture bytes resident.
    #[cfg(test)]
    #[must_use]
    pub const fn bytes_used(&self) -> usize {
        self.total_bytes
    }

    #[cfg(test)]
    pub(crate) fn fallback_slot_count(&self) -> usize {
        self.page_fallbacks.len()
    }

    #[cfg(test)]
    pub(crate) fn last_frame_of(&self, key: &TileKey) -> Option<u64> {
        self.entries.get(key).map(|e| e.last_frame)
    }

    fn evict_if_needed(&mut self) {
        while self.total_bytes > MAX_GPU_TEXTURE_BYTES && self.entries.len() > 8 {
            let Some(k) = self
                .entries
                .iter()
                .min_by_key(|(_, e)| e.last_frame)
                .map(|(&k, _)| k)
            else {
                break;
            };
            let Some(removed) = self.entries.remove(&k) else {
                continue;
            };
            self.total_bytes = self.total_bytes.saturating_sub(removed.bytes);
            if k.tile_size == 0 {
                self.remove_page_fallback(k);
            }
        }
    }

    fn remove_page_fallback(&mut self, key: TileKey) {
        let slot = (
            key.doc_id,
            key.revision,
            key.page,
            key.theme,
            key.include_annotations,
        );
        let Some(list) = self.page_fallbacks.get_mut(&slot) else {
            return;
        };
        list.retain(|existing| *existing != key);
        if list.is_empty() {
            self.page_fallbacks.remove(&slot);
        }
    }
}
