//! Direct PDF content editing state methods on [`DocumentOverlay`].
//!
//! Maintains per-page secondary indexes (`O(page_blocks)` frame queries) and
//! bounded clean-page LRU eviction (`MAX_CLEAN_INSPECTED_PAGES`) so browsing
//! large documents in Edit mode never accumulates unbounded memory.

use crate::overlay::DocumentOverlay;
use rpg_model::{ContentEditId, EditableImage, EditableTextBlock, PageContentEdits, PageIndex};

const MAX_CLEAN_INSPECTED_PAGES: usize = 32;

impl DocumentOverlay {
    /// Whether `page` has already been inspected into editable blocks/images.
    #[must_use]
    pub fn is_edit_page_inspected(&self, page: PageIndex) -> bool {
        self.inspected_edit_pages.contains(&page)
    }

    /// Seed lazily inspected native text blocks and images for `page` without marking dirty.
    pub fn seed_inspected_page(
        &mut self,
        page: PageIndex,
        blocks: Vec<EditableTextBlock>,
        images: Vec<EditableImage>,
    ) {
        if !self.inspected_edit_pages.insert(page) {
            return;
        }
        for b in blocks {
            let id = b.id;
            self.text_blocks.entry(id).or_insert(b);
            self.page_text_index.entry(page).or_default().insert(id);
        }
        for img in images {
            let id = img.id;
            self.editable_images.entry(id).or_insert(img);
            self.page_image_index.entry(page).or_default().insert(id);
        }
        self.touch_inspected_page(page);
        self.evict_stale_clean_inspected_pages(page);
    }

    fn touch_inspected_page(&mut self, page: PageIndex) {
        self.clean_inspected_order.retain(|&p| p != page);
        self.clean_inspected_order.push_back(page);
    }

    fn page_has_dirty_content(&self, page: PageIndex) -> bool {
        let text_dirty = self
            .page_text_index
            .get(&page)
            .is_some_and(|ids| ids.iter().any(|id| self.dirty_text_blocks.contains(id)));
        if text_dirty {
            return true;
        }
        self.page_image_index
            .get(&page)
            .is_some_and(|ids| ids.iter().any(|id| self.dirty_editable_images.contains(id)))
    }

    fn evict_stale_clean_inspected_pages(&mut self, keep_page: PageIndex) {
        let mut attempts = self.clean_inspected_order.len();
        while self.clean_inspected_order.len() > MAX_CLEAN_INSPECTED_PAGES && attempts > 0 {
            attempts -= 1;
            let Some(cand) = self.clean_inspected_order.pop_front() else {
                break;
            };
            if cand == keep_page || self.page_has_dirty_content(cand) {
                self.clean_inspected_order.push_back(cand);
                continue;
            }
            self.inspected_edit_pages.remove(&cand);
            if let Some(ids) = self.page_text_index.remove(&cand) {
                for id in ids {
                    if !self.dirty_text_blocks.contains(&id) {
                        self.text_blocks.remove(&id);
                    }
                }
            }
            if let Some(ids) = self.page_image_index.remove(&cand) {
                for id in ids {
                    if !self.dirty_editable_images.contains(&id) {
                        self.editable_images.remove(&id);
                    }
                }
            }
        }
    }

    /// Active (non-deleted) text blocks on `page` (`O(page_blocks)`).
    pub fn page_text_blocks(&self, page: PageIndex) -> Vec<&EditableTextBlock> {
        let Some(ids) = self.page_text_index.get(&page) else {
            return Vec::new();
        };
        ids.iter()
            .filter_map(|id| self.text_blocks.get(id).filter(|b| !b.deleted))
            .collect()
    }

    /// All text blocks on `page`, including deleted native blocks (`O(page_blocks)`).
    pub fn page_all_text_blocks(&self, page: PageIndex) -> Vec<&EditableTextBlock> {
        let Some(ids) = self.page_text_index.get(&page) else {
            return Vec::new();
        };
        ids.iter()
            .filter_map(|id| self.text_blocks.get(id))
            .collect()
    }

    /// Retrieve one text block by ID.
    #[must_use]
    pub fn text_block(&self, id: ContentEditId) -> Option<&EditableTextBlock> {
        self.text_blocks.get(&id)
    }

    /// Whether `id` has uncommitted direct content edits.
    #[must_use]
    pub fn is_text_block_dirty(&self, id: ContentEditId) -> bool {
        self.dirty_text_blocks.contains(&id)
    }

    /// Insert or update an editable text block and mark it dirty.
    pub fn upsert_text_block(&mut self, block: EditableTextBlock) -> Option<EditableTextBlock> {
        let id = block.id;
        let page = block.page;
        let prev = self.text_blocks.insert(id, block);
        if let Some(ref old) = prev
            && old.page != page
            && let Some(set) = self.page_text_index.get_mut(&old.page)
        {
            set.remove(&id);
        }
        self.page_text_index.entry(page).or_default().insert(id);
        self.dirty_text_blocks.insert(id);
        self.bump_dirty();
        prev
    }

    /// Restore a text block during undo, preserving its original dirty status.
    pub fn restore_text_block(&mut self, block: EditableTextBlock, was_dirty: bool) {
        let id = block.id;
        let page = block.page;
        if let Some(old) = self.text_blocks.insert(id, block)
            && old.page != page
            && let Some(set) = self.page_text_index.get_mut(&old.page)
        {
            set.remove(&id);
        }
        self.page_text_index.entry(page).or_default().insert(id);
        if was_dirty {
            self.dirty_text_blocks.insert(id);
        } else {
            self.dirty_text_blocks.remove(&id);
        }
        self.recompute_dirty();
    }

    /// Remove a newly added text block from the overlay (used by undo).
    pub fn remove_text_block(&mut self, id: ContentEditId) -> Option<EditableTextBlock> {
        let prev = self.text_blocks.remove(&id);
        if let Some(ref b) = prev
            && let Some(set) = self.page_text_index.get_mut(&b.page)
        {
            set.remove(&id);
        }
        self.dirty_text_blocks.remove(&id);
        self.recompute_dirty();
        prev
    }

    /// Active (non-deleted) editable images on `page` (`O(page_images)`).
    pub fn page_editable_images(&self, page: PageIndex) -> Vec<&EditableImage> {
        let Some(ids) = self.page_image_index.get(&page) else {
            return Vec::new();
        };
        ids.iter()
            .filter_map(|id| self.editable_images.get(id).filter(|im| !im.deleted))
            .collect()
    }

    /// All editable images on `page`, including deleted native images (`O(page_images)`).
    pub fn page_all_editable_images(&self, page: PageIndex) -> Vec<&EditableImage> {
        let Some(ids) = self.page_image_index.get(&page) else {
            return Vec::new();
        };
        ids.iter()
            .filter_map(|id| self.editable_images.get(id))
            .collect()
    }

    /// Retrieve one editable image by ID.
    #[must_use]
    pub fn editable_image(&self, id: ContentEditId) -> Option<&EditableImage> {
        self.editable_images.get(&id)
    }

    /// Whether editable image `id` has uncommitted edits.
    #[must_use]
    pub fn is_editable_image_dirty(&self, id: ContentEditId) -> bool {
        self.dirty_editable_images.contains(&id)
    }

    /// Insert or update an editable image and mark it dirty.
    pub fn upsert_editable_image(&mut self, img: EditableImage) -> Option<EditableImage> {
        let id = img.id;
        let page = img.page;
        let prev = self.editable_images.insert(id, img);
        if let Some(ref old) = prev
            && old.page != page
            && let Some(set) = self.page_image_index.get_mut(&old.page)
        {
            set.remove(&id);
        }
        self.page_image_index.entry(page).or_default().insert(id);
        self.dirty_editable_images.insert(id);
        self.bump_dirty();
        prev
    }

    /// Restore an editable image during undo, preserving its original dirty status.
    pub fn restore_editable_image(&mut self, img: EditableImage, was_dirty: bool) {
        let id = img.id;
        let page = img.page;
        if let Some(old) = self.editable_images.insert(id, img)
            && old.page != page
            && let Some(set) = self.page_image_index.get_mut(&old.page)
        {
            set.remove(&id);
        }
        self.page_image_index.entry(page).or_default().insert(id);
        if was_dirty {
            self.dirty_editable_images.insert(id);
        } else {
            self.dirty_editable_images.remove(&id);
        }
        self.recompute_dirty();
    }

    /// Remove a newly inserted image from the overlay (used by undo).
    pub fn remove_editable_image(&mut self, id: ContentEditId) -> Option<EditableImage> {
        let prev = self.editable_images.remove(&id);
        if let Some(ref im) = prev
            && let Some(set) = self.page_image_index.get_mut(&im.page)
        {
            set.remove(&id);
        }
        self.dirty_editable_images.remove(&id);
        self.recompute_dirty();
        prev
    }

    /// Collect all dirty direct content edits ready to hand to `rpg_pdf::apply_content_edits`.
    #[must_use]
    pub fn pending_content_edits(&self) -> PageContentEdits {
        let text_blocks = self
            .dirty_text_blocks
            .iter()
            .filter_map(|id| self.text_blocks.get(id).cloned())
            .collect();
        let images = self
            .dirty_editable_images
            .iter()
            .filter_map(|id| self.editable_images.get(id).cloned())
            .collect();
        PageContentEdits {
            text_blocks,
            images,
        }
    }
}
