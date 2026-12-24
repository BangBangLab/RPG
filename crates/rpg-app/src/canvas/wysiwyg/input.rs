//! Keyboard, pointer, grapheme navigation, clipboard, inline style shortcuts,
//! context menu trigger, and native OS IME (`Preedit` / `Commit` / `DeleteSurrounding` /
//! `IMEOutput`) controller for the canvas WYSIWYG rich-text editor.

use super::WysiwygSession;
use super::mapped::MappedBlock;
use super::text_nav::{
    next_grapheme, next_word_boundary, paragraph_range, prev_grapheme, prev_word_boundary,
    step_chars_left, step_chars_right, word_range,
};
use crate::app::is_ime_busy;
use crate::commands::{Cmd, ContextMenuTarget, MenuKind, OpenMenu};
use crate::tab::SelectedEditObject;
use eframe::egui::{
    self, CursorIcon, Event, EventFilter, IMEPurpose, ImeEvent, Key, Modifiers, Rect, Sense,
};
use rpg_edit::EditOpKind;
use rpg_model::EditableTextBlock;

/// Outcome emitted by one frame of [`handle_wysiwyg_input`].
pub(crate) struct InputOutcome {
    pub updated_block: Option<(EditableTextBlock, EditOpKind)>,
    pub command: Option<Cmd>,
    pub exit_inline: bool,
    pub seal_coalescing: bool,
    pub has_focus: bool,
}

struct EditCtx<'a> {
    ctx: &'a egui::Context,
    widget_id: egui::Id,
    orig: &'a EditableTextBlock,
    working: Option<EditableTextBlock>,
    dirty_kind: Option<EditOpKind>,
    mapped: &'a MappedBlock,
    ime_busy: bool,
    now: f64,
    out: InputOutcome,
}

impl EditCtx<'_> {
    fn cur(&self) -> &EditableTextBlock {
        self.working.as_ref().unwrap_or(self.orig)
    }

    fn cur_mut(&mut self) -> &mut EditableTextBlock {
        self.working.get_or_insert_with(|| self.orig.clone())
    }
}

/// Process pointer selection, keyboard editing, shortcuts, context menu, and OS IME events.
pub(crate) fn handle_wysiwyg_input(
    ui: &mut egui::Ui,
    session: &mut WysiwygSession,
    block: &EditableTextBlock,
    mapped: &MappedBlock,
    editor_rect: Rect,
    now: f64,
) -> InputOutcome {
    let widget_id = ui.make_persistent_id(("rpg_wysiwyg_editor", block.id.0));
    let resp = ui
        .interact(editor_rect.expand(2.0), widget_id, Sense::click_and_drag())
        .on_hover_cursor(CursorIcon::Text);

    if session.focus_pending {
        ui.memory_mut(|m| m.request_focus(widget_id));
        session.focus_pending = false;
    }

    let mut ec = EditCtx {
        ctx: ui.ctx(),
        widget_id,
        orig: block,
        working: None,
        dirty_kind: None,
        mapped,
        ime_busy: is_ime_busy(ui.ctx()),
        now,
        out: InputOutcome {
            updated_block: None,
            command: None,
            exit_inline: false,
            seal_coalescing: false,
            has_focus: false,
        },
    };

    handle_pointer_events(ui, &resp, session, &mut ec);

    let has_focus = ui.memory(|m| m.has_focus(widget_id));
    ec.out.has_focus = has_focus;
    if has_focus {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                widget_id,
                EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            );
        });
        let events = ui.input(|i| i.events.clone());
        for ev in &events {
            process_event(ev, session, &mut ec);
        }
        if ec.out.exit_inline {
            ui.memory_mut(|m| m.surrender_focus(widget_id));
            ec.out.has_focus = false;
        } else {
            let caret = mapped.caret_rect(session.head, session.prefer_next_row);
            ui.ctx().output_mut(|o| {
                o.ime = Some(egui::output::IMEOutput {
                    purpose: IMEPurpose::Normal,
                    rect: editor_rect,
                    cursor_rect: caret,
                    should_interrupt_composition: false,
                });
            });
        }
    } else if !session.ime_preedit.is_empty() {
        session.ime_preedit.clear();
        ui.ctx().output_mut(|o| {
            o.ime = Some(egui::output::IMEOutput {
                purpose: IMEPurpose::Normal,
                rect: editor_rect,
                cursor_rect: mapped.caret_rect(session.head, session.prefer_next_row),
                should_interrupt_composition: true,
            });
        });
    }

    if let (Some(updated), Some(kind)) = (ec.working, ec.dirty_kind) {
        ec.out.updated_block = Some((updated, kind));
    }
    ec.out
}

fn handle_pointer_events(
    ui: &egui::Ui,
    resp: &egui::Response,
    session: &mut WysiwygSession,
    ec: &mut EditCtx<'_>,
) {
    let shift = ui.input(|i| i.modifiers.shift);
    let Some(pos) = resp.interact_pointer_pos() else {
        return;
    };
    let blk = ec.cur();
    if resp.secondary_clicked() {
        ec.out.command = Some(Cmd::OpenMenu(OpenMenu {
            kind: MenuKind::Context(ContextMenuTarget::EditObject(SelectedEditObject::Text(
                blk.id,
            ))),
            anchor: pos,
            align_right: false,
        }));
        return;
    }
    if resp.triple_clicked() {
        ui.memory_mut(|m| m.request_focus(resp.id));
        let byte = ec.mapped.hit_test(pos);
        let range = paragraph_range(&blk.text, byte);
        session.anchor = range.start;
        session.head = range.end;
        session.sync_style_from_block(blk, ec.now);
        ec.out.seal_coalescing = true;
    } else if resp.double_clicked() {
        ui.memory_mut(|m| m.request_focus(resp.id));
        let byte = ec.mapped.hit_test(pos);
        let range = word_range(&blk.text, byte);
        session.anchor = range.start;
        session.head = range.end;
        session.sync_style_from_block(blk, ec.now);
        ec.out.seal_coalescing = true;
    } else if resp.drag_started() || resp.clicked() {
        ui.memory_mut(|m| m.request_focus(resp.id));
        let byte = ec.mapped.hit_test(pos);
        if !shift {
            session.anchor = byte;
        }
        session.head = byte;
        session.sync_style_from_block(blk, ec.now);
        ec.out.seal_coalescing = true;
    } else if resp.dragged() {
        session.head = ec.mapped.hit_test(pos);
        session.preferred_x = None;
        session.blink_start = ec.now;
    }
}

fn process_event(ev: &Event, session: &mut WysiwygSession, ec: &mut EditCtx<'_>) {
    match ev {
        Event::Ime(ime) => handle_ime_event(ime, session, ec),
        Event::Text(text) if !text.is_empty() && session.ime_preedit.is_empty() => {
            let clean = text.replace('\r', "");
            if !clean.is_empty() {
                insert_text_at_selection(session, ec, &clean);
            }
        }
        Event::Paste(text) if !text.is_empty() => {
            let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
            insert_text_at_selection(session, ec, &normalized);
            ec.out.seal_coalescing = true;
        }
        Event::Copy => {
            let blk = ec.cur();
            let range = session.selection_range(blk.text.len());
            if !range.is_empty() {
                ec.ctx.copy_text(blk.text[range].to_owned());
            }
        }
        Event::Cut => {
            let len = ec.cur().text.len();
            let range = session.selection_range(len);
            if !range.is_empty() {
                let cut_text = ec.cur().text[range.clone()].to_owned();
                ec.ctx.copy_text(cut_text);
                let style = session.active_style.clone();
                let now = ec.now;
                let blk = ec.cur_mut();
                blk.replace_range(range.clone(), "", style);
                session.collapse_to(range.start, blk, now);
                ec.dirty_kind = Some(EditOpKind::Typing);
                ec.out.seal_coalescing = true;
            }
        }
        Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } if !ec.ime_busy && session.ime_preedit.is_empty() => {
            handle_key_press(*key, *modifiers, session, ec);
        }
        _ => {}
    }
}

fn handle_ime_event(ime: &ImeEvent, session: &mut WysiwygSession, ec: &mut EditCtx<'_>) {
    #[allow(deprecated)]
    match ime {
        ImeEvent::Preedit { text, .. } => {
            session.ime_preedit = text.clone();
            session.blink_start = ec.now;
        }
        ImeEvent::Commit(text) => {
            session.ime_preedit.clear();
            if !text.is_empty() && text != "\n" && text != "\r" {
                insert_text_at_selection(session, ec, text);
            }
        }
        ImeEvent::DeleteSurrounding {
            before_chars,
            after_chars,
        } => {
            let (start, end) = {
                let txt = &ec.cur().text;
                (
                    step_chars_left(txt, session.head, *before_chars),
                    step_chars_right(txt, session.head, *after_chars),
                )
            };
            if end > start {
                let style = session.active_style.clone();
                let now = ec.now;
                let blk = ec.cur_mut();
                blk.replace_range(start..end, "", style);
                session.collapse_to(start, blk, now);
                ec.dirty_kind = Some(EditOpKind::Typing);
            }
        }
        ImeEvent::Disabled => session.ime_preedit.clear(),
        ImeEvent::Enabled => {}
    }
}

fn handle_key_press(key: Key, m: Modifiers, session: &mut WysiwygSession, ec: &mut EditCtx<'_>) {
    let cmd = m.command || m.ctrl;
    let shift = m.shift;
    match key {
        Key::Escape => {
            // Consume Escape so the outer frame handler does NOT also pop Focus Mode (F8)!
            ec.ctx
                .input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
            ec.out.exit_inline = true;
            ec.out.seal_coalescing = true;
        }
        Key::Z if cmd && !shift => ec.out.command = Some(Cmd::Undo),
        Key::Y if cmd => ec.out.command = Some(Cmd::Redo),
        Key::Z if cmd && shift => ec.out.command = Some(Cmd::Redo),
        Key::A if cmd => {
            session.anchor = 0;
            session.head = ec.cur().text.len();
            session.blink_start = ec.now;
            ec.out.seal_coalescing = true;
        }
        Key::B if cmd => toggle_inline_style(session, ec, |s| {
            let next = !s.is_bold();
            s.set_bold(next);
        }),
        Key::I if cmd => toggle_inline_style(session, ec, |s| {
            let next = !s.italic;
            s.set_italic(next);
        }),
        Key::U if cmd => toggle_inline_style(session, ec, |s| {
            s.underline = !s.underline;
        }),
        Key::Enter => {
            insert_text_at_selection(session, ec, "\n");
            ec.out.seal_coalescing = true;
        }
        Key::Backspace | Key::Delete => delete_at_caret(key == Key::Delete, cmd, session, ec),
        Key::ArrowLeft | Key::ArrowRight => {
            let right = key == Key::ArrowRight;
            let blk = ec.cur();
            let next = if !shift && !session.is_collapsed() {
                let r = session.selection_range(blk.text.len());
                if right { r.end } else { r.start }
            } else if cmd {
                if right {
                    next_word_boundary(&blk.text, session.head)
                } else {
                    prev_word_boundary(&blk.text, session.head)
                }
            } else if right {
                next_grapheme(&blk.text, session.head)
            } else {
                prev_grapheme(&blk.text, session.head)
            };
            session.prefer_next_row = true;
            session.move_to(next, shift, blk, ec.now);
            ec.out.seal_coalescing = true;
        }
        Key::ArrowUp | Key::ArrowDown => {
            let (next, px) =
                ec.mapped
                    .move_vertical(session.head, key == Key::ArrowDown, session.preferred_x);
            session.prefer_next_row = true;
            session.move_to(next, shift, ec.cur(), ec.now);
            session.preferred_x = Some(px);
            ec.out.seal_coalescing = true;
        }
        Key::Home | Key::End => {
            let to_end = key == Key::End;
            let blk = ec.cur();
            let next = if cmd {
                if to_end { blk.text.len() } else { 0 }
            } else {
                ec.mapped
                    .line_home_end(session.head, to_end, session.prefer_next_row)
            };
            session.prefer_next_row = !to_end;
            session.move_to(next, shift, blk, ec.now);
            ec.out.seal_coalescing = true;
        }
        _ => {}
    }
    let _ = ec.widget_id;
}

fn delete_at_caret(forward: bool, word: bool, session: &mut WysiwygSession, ec: &mut EditCtx<'_>) {
    let del = {
        let txt = &ec.cur().text;
        let range = session.selection_range(txt.len());
        if !range.is_empty() {
            range
        } else if forward {
            let end = if word {
                next_word_boundary(txt, session.head)
            } else {
                next_grapheme(txt, session.head)
            };
            session.head..end
        } else {
            let start = if word {
                prev_word_boundary(txt, session.head)
            } else {
                prev_grapheme(txt, session.head)
            };
            start..session.head
        }
    };
    if !del.is_empty() {
        let style = session.active_style.clone();
        let now = ec.now;
        let blk = ec.cur_mut();
        blk.replace_range(del.clone(), "", style);
        session.collapse_to(del.start, blk, now);
        ec.dirty_kind = Some(EditOpKind::Typing);
    }
}

fn insert_text_at_selection(session: &mut WysiwygSession, ec: &mut EditCtx<'_>, text: &str) {
    let range = session.selection_range(ec.cur().text.len());
    let style = session.active_style.clone();
    let now = ec.now;
    let blk = ec.cur_mut();
    blk.replace_range(range.clone(), text, style);
    let next_pos = (range.start + text.len()).min(blk.text.len());
    session.anchor = next_pos;
    session.head = next_pos;
    session.prefer_next_row = true;
    session.preferred_x = None;
    session.blink_start = now;
    ec.dirty_kind = Some(EditOpKind::Typing);
}

fn toggle_inline_style<F>(session: &mut WysiwygSession, ec: &mut EditCtx<'_>, mut f: F)
where
    F: FnMut(&mut rpg_model::RunStyle),
{
    let range = session.selection_range(ec.cur().text.len());
    if range.is_empty() {
        f(&mut session.active_style);
        session.blink_start = ec.now;
    } else {
        ec.cur_mut().apply_style_range(range, &mut f);
        f(&mut session.active_style);
        ec.dirty_kind = Some(EditOpKind::Formatting);
    }
}
