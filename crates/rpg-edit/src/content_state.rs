//! Direct PDF content editing state methods on [`DocumentOverlay`].
//!
//! Separated from `overlay.rs` so each module stays concise and focused (< 500 lines).

use crate::overlay::DocumentOverlay;
use rpg_model::{ContentEditId, EditableImage, EditableTextBlock, PageContentEdits, PageIndex};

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
            self.text_blocks.entry(b.id).or_insert(b);
        }
        for img in images {
            self.editable_images.entry(img.id).or_insert(img);
        }
    }

    /// Active (non-deleted) text blocks on `page`.
    pub fn page_text_blocks(&self, page: PageIndex) -> Vec<&EditableTextBlock> {
        self.text_blocks
            .values()
            .filter(|b| b.page == page && !b.deleted)
            .collect()
    }

    /// All text blocks on `page`, including deleted native blocks (used for canvas masking).
    pub fn page_all_text_blocks(&self, page: PageIndex) -> Vec<&EditableTextBlock> {
        self.text_blocks
            .values()
            .filter(|b| b.page == page)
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
        let prev = self.text_blocks.insert(id, block);
        self.dirty_text_blocks.insert(id);
        self.bump_dirty();
        prev
    }

    /// Restore a text block during undo, preserving its original dirty status.
    pub fn restore_text_block(&mut self, block: EditableTextBlock, was_dirty: bool) {
        let id = block.id;
        self.text_blocks.insert(id, block);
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
        self.dirty_text_blocks.remove(&id);
        self.recompute_dirty();
        prev
    }

    /// Active (non-deleted) editable images on `page`.
    pub fn page_editable_images(&self, page: PageIndex) -> Vec<&EditableImage> {
        self.editable_images
            .values()
            .filter(|im| im.page == page && !im.deleted)
            .collect()
    }

    /// All editable images on `page`, including deleted native images (used for canvas masking).
    pub fn page_all_editable_images(&self, page: PageIndex) -> Vec<&EditableImage> {
        self.editable_images
            .values()
            .filter(|im| im.page == page)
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
        let prev = self.editable_images.insert(id, img);
        self.dirty_editable_images.insert(id);
        self.bump_dirty();
        prev
    }

    /// Restore an editable image during undo.
    pub fn restore_editable_image(&mut self, img: EditableImage, was_dirty: bool) {
        let id = img.id;
        self.editable_images.insert(id, img);
        if was_dirty {
            self.dirty_editable_images.insert(id);
        } else {
            self.dirty_editable_images.remove(&id);
        }
        self.recompute_dirty();
    }

    /// Remove a newly added editable image from the overlay.
    pub fn remove_editable_image(&mut self, id: ContentEditId) -> Option<EditableImage> {
        let prev = self.editable_images.remove(&id);
        self.dirty_editable_images.remove(&id);
        self.recompute_dirty();
        prev
    }

    /// Snapshot pending dirty direct content edits ready for `rpg-pdf::content_edit`.
    #[must_use]
    pub fn pending_content_edits(&self) -> PageContentEdits {
        PageContentEdits {
            text_blocks: self
                .dirty_text_blocks
                .iter()
                .filter_map(|id| self.text_blocks.get(id).cloned())
                .collect(),
            images: self
                .dirty_editable_images
                .iter()
                .filter_map(|id| self.editable_images.get(id).cloned())
                .collect(),
        }
    }
}
