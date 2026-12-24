//! Acrobat-grade WYSIWYG inline rich-text canvas editor built on the
//! Rabbit-Markdown `Mapped` galley architecture, native OS IME, off-thread
//! local PDF background sampling, and anti-occlusion floating formatting toolbar.

pub(crate) mod backdrop;
pub(crate) mod floating_bar;
pub(crate) mod input;
pub(crate) mod mapped;
pub(crate) mod props_popover;
mod text_nav;

use crate::app::is_overlay_active;
use crate::canvas::box_handles::paint_dashed_rect;
use crate::commands::Cmd;
use crate::i18n::Locale;
use crate::theme::{CanvasPalette, Palette, annot_for_render_theme};
use eframe::egui::{self, Rect, Stroke};
use rpg_edit::EditOpKind;
use rpg_model::{ContentEditId, DocRevision, EditableTextBlock, PageRect, Rotation, RunStyle};
use rpg_render::RenderTheme;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::time::Duration;

pub(crate) use backdrop::{resolve_block_mask_color, sample_page_block_backdrops};
pub(crate) use floating_bar::show_floating_format_bar;
pub(crate) use mapped::{MappedBlock, paint_rich_block_preview};
pub(crate) use props_popover::show_floating_image_bar;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LayoutCacheKey {
    overlay_rev: DocRevision,
    zoom_bits: u32,
    sr_bits: [u32; 4],
    rotation: Rotation,
    render_theme: RenderTheme,
    preedit_hash: u64,
}

/// Active inline rich-text editing session inside one [`EditableTextBlock`].
#[derive(Clone)]
pub(crate) struct WysiwygSession {
    pub block_id: ContentEditId,
    pub anchor: usize,
    pub head: usize,
    pub prefer_next_row: bool,
    pub preferred_x: Option<f32>,
    pub ime_preedit: String,
    pub blink_start: f64,
    pub active_style: RunStyle,
    pub focus_pending: bool,
    cached_layout: Option<(LayoutCacheKey, MappedBlock)>,
}

impl std::fmt::Debug for WysiwygSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WysiwygSession")
            .field("block_id", &self.block_id)
            .field("anchor", &self.anchor)
            .field("head", &self.head)
            .field("ime_preedit", &self.ime_preedit)
            .finish()
    }
}

impl WysiwygSession {
    /// Start an inline editing session on `block` placing the caret at `caret_byte`.
    #[must_use]
    pub(crate) fn enter(block: &EditableTextBlock, caret_byte: usize, now: f64) -> Self {
        let clamped = block
            .text
            .floor_char_boundary(caret_byte.min(block.text.len()));
        Self {
            block_id: block.id,
            anchor: clamped,
            head: clamped,
            prefer_next_row: true,
            preferred_x: None,
            ime_preedit: String::new(),
            blink_start: now,
            active_style: block.style_at_byte(clamped),
            focus_pending: true,
            cached_layout: None,
        }
    }

    /// Returns `true` when selection is a collapsed caret.
    #[must_use]
    pub(crate) const fn is_collapsed(&self) -> bool {
        self.anchor == self.head
    }

    /// Ordered UTF-8 selection byte range clamped to `text_len`.
    #[must_use]
    pub(crate) fn selection_range(&self, text_len: usize) -> Range<usize> {
        let a = self.anchor.min(text_len);
        let b = self.head.min(text_len);
        a.min(b)..a.max(b)
    }

    /// Per-frame offset clamping that PRESERVES user collapsed-caret style toggles
    /// (`Ctrl+B`/`I`/`U` or Floating Bar clicks) unless offsets actually went out of bounds.
    pub(crate) fn clamp_offsets_only(&mut self, block: &EditableTextBlock) {
        let next_a = block
            .text
            .floor_char_boundary(self.anchor.min(block.text.len()));
        let next_h = block
            .text
            .floor_char_boundary(self.head.min(block.text.len()));
        let shifted = next_a != self.anchor || next_h != self.head;
        self.anchor = next_a;
        self.head = next_h;
        if shifted && self.is_collapsed() {
            self.active_style = block.style_at_byte(self.head);
        }
    }

    /// Re-sync caret & `active_style` after external mutations (Undo/Redo).
    pub(crate) fn sync_after_external_mutation(&mut self, block: &EditableTextBlock) {
        self.anchor = block
            .text
            .floor_char_boundary(self.anchor.min(block.text.len()));
        self.head = block
            .text
            .floor_char_boundary(self.head.min(block.text.len()));
        self.cached_layout = None;
        if self.is_collapsed() {
            self.active_style = block.style_at_byte(self.head);
        }
    }

    pub(crate) fn sync_style_from_block(&mut self, block: &EditableTextBlock, now: f64) {
        self.preferred_x = None;
        self.blink_start = now;
        self.active_style = block.style_at_byte(self.head);
    }

    pub(crate) fn collapse_to(&mut self, byte: usize, block: &EditableTextBlock, now: f64) {
        let clamped = block.text.floor_char_boundary(byte.min(block.text.len()));
        self.anchor = clamped;
        self.head = clamped;
        self.prefer_next_row = true;
        self.sync_style_from_block(block, now);
    }

    pub(crate) fn move_to(
        &mut self,
        byte: usize,
        extend_selection: bool,
        block: &EditableTextBlock,
        now: f64,
    ) {
        let clamped = block.text.floor_char_boundary(byte.min(block.text.len()));
        self.head = clamped;
        if !extend_selection {
            self.anchor = clamped;
        }
        self.preferred_x = None;
        self.blink_start = now;
        self.active_style = block.style_at_byte(clamped);
    }

    fn resolve_mapped(
        &mut self,
        ui: &egui::Ui,
        block: &EditableTextBlock,
        args: &WysiwygEditorArgs,
    ) -> MappedBlock {
        let mut h = DefaultHasher::new();
        self.ime_preedit.hash(&mut h);
        if !self.ime_preedit.is_empty() {
            self.head.hash(&mut h);
        }
        let key = LayoutCacheKey {
            overlay_rev: args.overlay_rev,
            zoom_bits: args.zoom.to_bits(),
            sr_bits: [
                args.sr.min.x.to_bits(),
                args.sr.min.y.to_bits(),
                args.sr.max.x.to_bits(),
                args.sr.max.y.to_bits(),
            ],
            rotation: args.view_rotation,
            render_theme: args.render_theme,
            preedit_hash: h.finish(),
        };
        if let Some((cached_key, cached)) = &self.cached_layout
            && *cached_key == key
        {
            return cached.clone();
        }
        let preedit_splice = (!self.ime_preedit.is_empty()).then_some(mapped::ImePreeditSplice {
            at_byte: self.head,
            text: &self.ime_preedit,
            style: &self.active_style,
        });
        let laid = MappedBlock::layout(
            ui,
            block,
            args.sr,
            args.zoom,
            args.view_rotation,
            args.render_theme,
            preedit_splice,
        );
        self.cached_layout = Some((key, laid.clone()));
        laid
    }
}

/// Visual & input rendering environment for [`show_wysiwyg_inline_editor`].
pub(crate) struct WysiwygEditorArgs {
    pub sr: Rect,
    pub canvas_clip: Rect,
    pub page_bounds: PageRect,
    pub zoom: f32,
    pub view_rotation: Rotation,
    pub overlay_rev: DocRevision,
    pub render_theme: RenderTheme,
    pub locale: Locale,
    pub palette: Palette,
}

/// Result returned by [`show_wysiwyg_inline_editor`].
pub(crate) struct WysiwygFrameResult {
    /// Updated text block + undo category to execute on `tab.history`.
    pub updated_block: Option<(EditableTextBlock, EditOpKind)>,
    /// High-level command (Undo/Redo/Delete/ContextMenu).
    pub command: Option<Cmd>,
    /// Whether the user pressed Escape to leave inline editing.
    pub exit_inline: bool,
    /// Whether undo coalescing should be sealed after this frame.
    pub seal_coalescing: bool,
    /// Interactive rects (editor, floating toolbar, optional properties popover).
    pub interactive_rects: Vec<Rect>,
}

/// Render and drive the live canvas WYSIWYG rich-text editor + floating format bar.
pub(crate) fn show_wysiwyg_inline_editor(
    ui: &mut egui::Ui,
    session: &mut WysiwygSession,
    block: &EditableTextBlock,
    props_open: &mut bool,
    args: WysiwygEditorArgs,
) -> WysiwygFrameResult {
    session.clamp_offsets_only(block);
    let now = ui.input(|i| i.time);
    let mapped = session.resolve_mapped(ui, block, &args);
    let editor_rect = mapped.expanded_screen_rect();

    // 1. Paint active outline, selection highlight, and rich galley.
    let painter = ui.painter().with_clip_rect(args.canvas_clip);
    let cp = CanvasPalette::for_render_theme(args.render_theme);
    paint_dashed_rect(
        &painter,
        editor_rect.expand(1.5),
        Stroke::new(1.5, cp.canvas_accent),
        false,
    );
    let sel_range = session.selection_range(block.text.len());
    for sel_r in mapped.selection_rects(sel_range) {
        painter.rect_filled(sel_r, 2u8, cp.selection);
    }
    mapped.paint(
        &painter,
        annot_for_render_theme(block.style.color, args.render_theme),
    );

    // 2. Render anti-occlusion floating formatting toolbar BEFORE processing editor clicks.
    let bar_res = show_floating_format_bar(
        ui,
        block,
        Some(session),
        props_open,
        editor_rect,
        args.canvas_clip,
        args.locale,
        args.palette,
    );
    if bar_res.keep_editor_focus {
        session.focus_pending = true;
        session.blink_start = now;
    }

    // 3. Drive keyboard, pointer, clipboard, context menu, and OS IME input.
    let block_for_input = bar_res.updated_block.as_ref().map_or(block, |(b, _)| b);
    let inp = input::handle_wysiwyg_input(ui, session, block_for_input, &mapped, editor_rect, now);

    // 4. Paint caret ONLY when focused (or acquiring focus) & no modal/menu overlays the editor;
    //    schedule repaint strictly on the next blink transition when OS window is focused.
    let editor_focused = (inp.has_focus || session.focus_pending) && !is_overlay_active(ui.ctx());
    if session.is_collapsed() && editor_focused && !inp.exit_inline {
        let elapsed = (now - session.blink_start).max(0.0);
        let phase = elapsed % 1.06;
        if phase < 0.62 || !session.ime_preedit.is_empty() {
            let caret = mapped.caret_rect(session.head, session.prefer_next_row);
            if args.view_rotation == Rotation::Deg0 || args.view_rotation == Rotation::Deg180 {
                painter.vline(
                    caret.left(),
                    (caret.top() + 1.0)..=(caret.bottom() - 1.0),
                    Stroke::new(1.75, cp.canvas_accent),
                );
            } else {
                painter.hline(
                    (caret.left() + 1.0)..=(caret.right() - 1.0),
                    caret.top(),
                    Stroke::new(1.75, cp.canvas_accent),
                );
            }
        }
        if ui.input(|i| i.focused) && session.ime_preedit.is_empty() {
            let wait = if phase < 0.62 {
                0.62 - phase
            } else {
                1.06 - phase
            };
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f64(wait.max(0.016)));
        }
    }

    // 5. Auto-expand `block.rect.y1` on ANY content or formatting update (typing OR floating bar).
    let mut updated_block = inp.updated_block.or(bar_res.updated_block);
    if let Some((ref mut blk, _)) = updated_block {
        expand_block_height_if_needed(
            ui,
            blk,
            args.sr,
            args.zoom,
            args.view_rotation,
            args.page_bounds,
        );
    }

    let mut interactive_rects = vec![editor_rect, bar_res.bar_rect];
    if let Some(pop_r) = bar_res.popover_rect {
        interactive_rects.push(pop_r);
    }

    WysiwygFrameResult {
        updated_block,
        command: bar_res.command.or(inp.command),
        exit_inline: inp.exit_inline,
        seal_coalescing: inp.seal_coalescing,
        interactive_rects,
    }
}

/// Expand `block.rect.y1` smoothly downward (clamped to `page_bounds.y1`) whenever laid-out
/// rich text outgrows its current height (e.g. typing, increasing font size, or increasing leading).
pub(crate) fn expand_block_height_if_needed(
    ui: &egui::Ui,
    block: &mut EditableTextBlock,
    sr: Rect,
    zoom: f32,
    rotation: Rotation,
    page_bounds: PageRect,
) {
    let probe = MappedBlock::layout(ui, block, sr, zoom, rotation, RenderTheme::Normal, None);
    let needed_h = probe.required_height_pt() + 6.0;
    if needed_h > block.rect.height() {
        block.rect.y1 = (block.rect.y0 + needed_h).min(page_bounds.y1);
    }
}
