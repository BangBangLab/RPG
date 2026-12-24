//! Shared ISO 32000 `/AP /N` Unicode/CJK font subset emitter and `/Rotate`-aware
//! Form XObject builder for `IncrementalWriter` (reused by `annot_ap` and `form_ap`).

use crate::ap_font_emit::try_embed_role;
use crate::incremental::{IncrementalWriter, PdfObj};
use crate::pdf_util::{add_helvetica_font, pdf_ascii_literal};
use rpg_io::FontRole;
use rpg_model::{Annotation, AnnotationKind, FormFieldKind, FormWidget};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

const CJK_RES_NAME: &str = "FUniC";
const LATIN_RES_NAME: &str = "FUniL";
const MAX_AP_TEXT_CHARS: usize = 8_192;
const MAX_AP_UNIQUE_CHARS: usize = 16_384;
const MAX_WRAP_LINES: usize = 256;
const MAX_SINGLE_LINE_CHARS: usize = 512;

/// Shared subsetted Type0 font resources emitted once per [`crate::IncrementalBundle`].
pub(crate) struct ApFontSet {
    pub helv_font_id: u32,
    cjk_font: Option<EmbeddedApFont>,
    latin_font: Option<EmbeddedApFont>,
}

pub(crate) struct EmbeddedApFont {
    pub font_obj_id: u32,
    pub res_name: &'static str,
    pub char_to_gid: BTreeMap<char, u16>,
    pub gid_widths: BTreeMap<u16, i64>,
}

/// Tracks which font resource keys were referenced inside a single `/AP /N` stream.
#[derive(Default, Clone, Copy)]
pub(crate) struct ApUsedFonts {
    pub helv: bool,
    pub cjk: bool,
    pub latin: bool,
}

impl ApUsedFonts {
    /// Build the `/Font` sub-dictionary entries needed by one appearance stream.
    pub(crate) fn font_dict_entries(self, fonts: &ApFontSet) -> Vec<(Vec<u8>, PdfObj)> {
        let mut entries = Vec::new();
        if self.helv && fonts.helv_font_id != 0 {
            entries.push((b"Helv".to_vec(), PdfObj::Ref(fonts.helv_font_id, 0)));
        }
        if self.cjk
            && let Some(f) = &fonts.cjk_font
        {
            entries.push((
                f.res_name.as_bytes().to_vec(),
                PdfObj::Ref(f.font_obj_id, 0),
            ));
        }
        if self.latin
            && let Some(f) = &fonts.latin_font
        {
            entries.push((
                f.res_name.as_bytes().to_vec(),
                PdfObj::Ref(f.font_obj_id, 0),
            ));
        }
        entries
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FontSlot {
    Helv,
    Cjk,
    Latin,
}

impl ApFontSet {
    /// Scan all appearance texts in an incremental bundle and emit `/Helv` plus at most
    /// two shared Type0 `Identity-H` + `/ToUnicode` subsets when non-ASCII text is present.
    pub(crate) fn build_for_bundle(
        writer: &mut IncrementalWriter,
        annotations: &[Annotation],
        form_updates: &[FormWidget],
        new_form_widgets: &[FormWidget],
        has_deleted_forms: bool,
    ) -> Self {
        let needs_helv = has_deleted_forms
            || !form_updates.is_empty()
            || !new_form_widgets.is_empty()
            || annotations.iter().any(|a| {
                matches!(
                    a.kind,
                    AnnotationKind::FreeText { .. } | AnnotationKind::Stamp { .. }
                )
            });
        if !needs_helv {
            return Self {
                helv_font_id: 0,
                cjk_font: None,
                latin_font: None,
            };
        }
        let helv_font_id = add_helvetica_font(writer);
        let unicode_chars = collect_unicode_ap_chars(annotations, form_updates, new_form_widgets);
        if unicode_chars.is_empty() {
            return Self {
                helv_font_id,
                cjk_font: None,
                latin_font: None,
            };
        }

        let cjk_font = try_embed_role(
            writer,
            FontRole::CjkRegular,
            CJK_RES_NAME,
            true,
            &unicode_chars,
        );
        let uncovered: BTreeSet<char> = unicode_chars
            .iter()
            .copied()
            .filter(|ch| {
                !cjk_font
                    .as_ref()
                    .is_some_and(|f| f.char_to_gid.contains_key(ch))
            })
            .collect();
        let latin_font = if uncovered.is_empty() {
            None
        } else {
            try_embed_role(
                writer,
                FontRole::LatinRegular,
                LATIN_RES_NAME,
                false,
                &uncovered,
            )
        };

        Self {
            helv_font_id,
            cjk_font,
            latin_font,
        }
    }

    /// Approximate advance width of `ch` in PDF points at `fs`.
    pub(crate) fn char_advance_pt(&self, ch: char, fs: f32, ascii_only_line: bool) -> f32 {
        if !ascii_only_line {
            if let Some(f) = &self.cjk_font
                && let Some(&gid) = f.char_to_gid.get(&ch)
                && let Some(&w) = f.gid_widths.get(&gid)
            {
                return (w as f32 / 1000.0) * fs;
            }
            if let Some(f) = &self.latin_font
                && let Some(&gid) = f.char_to_gid.get(&ch)
                && let Some(&w) = f.gid_widths.get(&gid)
            {
                return (w as f32 / 1000.0) * fs;
            }
        }
        if ch.is_ascii() {
            ascii_advance_pt(ch, fs)
        } else {
            fs
        }
    }

    /// Wrap `text` into display lines fitting within `max_w` points (breaking cleanly on
    /// whitespace for Latin runs and character boundaries for CJK/oversized words),
    /// bounded strictly by `max_lines` (`<= 256`) and finite geometry guards.
    pub(crate) fn wrap_text(
        &self,
        text: &str,
        fs: f32,
        max_w: f32,
        max_lines: usize,
    ) -> Vec<String> {
        let safe_fs = if fs.is_finite() && fs > 0.0 { fs } else { 12.0 };
        let safe_w = if max_w.is_finite() && max_w > 0.0 {
            max_w
        } else {
            safe_fs
        };
        let limit = safe_w.max(safe_fs);
        let line_cap = max_lines.clamp(1, MAX_WRAP_LINES);
        let mut out = Vec::new();
        for raw_line in text.split('\n') {
            if out.len() >= line_cap {
                break;
            }
            let line = raw_line.trim_end_matches('\r');
            if line.is_empty() {
                out.push(String::new());
                continue;
            }
            let ascii_only = line.is_ascii();
            let mut cur = String::new();
            let mut cur_w = 0.0f32;
            let mut last_space_byte: Option<usize> = None;
            for ch in line.chars().take(MAX_AP_TEXT_CHARS) {
                let Some(norm) = sanitize_ap_char(ch) else {
                    continue;
                };
                let adv = self.char_advance_pt(norm, safe_fs, ascii_only);
                if !cur.is_empty() && cur_w + adv > limit {
                    if let Some(sp) = last_space_byte.take()
                        && sp > 0
                        && sp < cur.len()
                    {
                        let head = cur[..sp].trim_end().to_owned();
                        let tail = cur[sp..].trim_start().to_owned();
                        out.push(head);
                        if out.len() >= line_cap {
                            cur.clear();
                            break;
                        }
                        cur = tail;
                        cur_w = cur
                            .chars()
                            .map(|c| self.char_advance_pt(c, safe_fs, ascii_only))
                            .sum();
                        if !cur.is_empty() && cur_w + adv > limit {
                            out.push(std::mem::take(&mut cur));
                            if out.len() >= line_cap {
                                break;
                            }
                            cur_w = 0.0;
                            last_space_byte = None;
                        } else {
                            last_space_byte = cur.rfind(' ');
                        }
                    } else {
                        out.push(std::mem::take(&mut cur));
                        if out.len() >= line_cap {
                            break;
                        }
                        cur_w = 0.0;
                        last_space_byte = None;
                    }
                    if norm == ' ' {
                        continue;
                    }
                }
                if norm == ' ' {
                    last_space_byte = Some(cur.len());
                }
                cur.push(norm);
                cur_w += adv;
            }
            if out.len() < line_cap && (!cur.is_empty() || line.trim().is_empty()) {
                out.push(cur);
            }
        }
        out
    }

    /// Emit `Tf` + `Tj` operators for a single line of text at the current text position.
    /// Uses compact `/Helv` for pure printable ASCII and subsetted Type0 hex strings for Unicode.
    pub(crate) fn emit_text_line(
        &self,
        ops: &mut String,
        text: &str,
        fs: f32,
        max_w: Option<f32>,
        used: &mut ApUsedFonts,
    ) {
        let safe_fs = if fs.is_finite() && fs > 0.0 { fs } else { 12.0 };
        let width_budget = max_w
            .filter(|w| w.is_finite() && *w > 0.0)
            .map(|w| w + safe_fs * 2.0);
        let ascii_only = text.is_ascii();
        let mut clean = String::new();
        let mut acc_w = 0.0f32;
        for ch in text.chars().take(MAX_SINGLE_LINE_CHARS) {
            let Some(norm) = sanitize_ap_char(ch) else {
                continue;
            };
            let adv = self.char_advance_pt(norm, safe_fs, ascii_only);
            if let Some(budget) = width_budget
                && !clean.is_empty()
                && acc_w > budget
            {
                break;
            }
            clean.push(norm);
            acc_w += adv;
        }
        if clean.is_empty() {
            return;
        }
        if is_printable_ascii(&clean) {
            used.helv = true;
            let safe = pdf_ascii_literal(&clean);
            let _ = writeln!(ops, "/Helv {safe_fs:.1} Tf ({safe}) Tj");
            return;
        }

        let mut cur_slot: Option<FontSlot> = None;
        let mut run_buf = String::new();
        for ch in clean.chars() {
            let slot = self.choose_slot(ch);
            if cur_slot != Some(slot) {
                if let Some(prev) = cur_slot {
                    self.flush_run(ops, prev, &run_buf, safe_fs, used);
                    run_buf.clear();
                }
                cur_slot = Some(slot);
            }
            run_buf.push(ch);
        }
        if let Some(prev) = cur_slot {
            self.flush_run(ops, prev, &run_buf, safe_fs, used);
        }
    }

    fn choose_slot(&self, ch: char) -> FontSlot {
        if self
            .cjk_font
            .as_ref()
            .is_some_and(|f| f.char_to_gid.contains_key(&ch))
        {
            return FontSlot::Cjk;
        }
        if self
            .latin_font
            .as_ref()
            .is_some_and(|f| f.char_to_gid.contains_key(&ch))
        {
            return FontSlot::Latin;
        }
        FontSlot::Helv
    }

    fn flush_run(
        &self,
        ops: &mut String,
        slot: FontSlot,
        run: &str,
        fs: f32,
        used: &mut ApUsedFonts,
    ) {
        if run.is_empty() {
            return;
        }
        match slot {
            FontSlot::Cjk => {
                if let Some(f) = &self.cjk_font {
                    used.cjk = true;
                    emit_cid_run(ops, f, run, fs);
                    return;
                }
            }
            FontSlot::Latin => {
                if let Some(f) = &self.latin_font {
                    used.latin = true;
                    emit_cid_run(ops, f, run, fs);
                    return;
                }
            }
            FontSlot::Helv => {}
        }
        used.helv = true;
        let safe = pdf_ascii_literal(run);
        let _ = writeln!(ops, "/Helv {fs:.1} Tf ({safe}) Tj");
    }
}

fn ascii_advance_pt(ch: char, fs: f32) -> f32 {
    match ch {
        'i' | 'l' | 'I' | '!' | '.' | ',' | ':' | ';' | '\'' | '|' | ' ' => fs * 0.28,
        'm' | 'w' | 'M' | 'W' => fs * 0.82,
        _ => fs * 0.55,
    }
}

fn sanitize_ap_char(ch: char) -> Option<char> {
    if matches!(ch, '\r' | '\n' | '\t') {
        Some(' ')
    } else if ch.is_control() {
        None
    } else {
        Some(ch)
    }
}

fn emit_cid_run(ops: &mut String, font: &EmbeddedApFont, run: &str, fs: f32) {
    let mut hex = String::with_capacity(run.chars().count() * 4);
    for ch in run.chars() {
        let gid = font.char_to_gid.get(&ch).copied().unwrap_or(0);
        let _ = write!(hex, "{gid:04X}");
    }
    let _ = writeln!(ops, "/{} {fs:.1} Tf <{hex}> Tj", font.res_name);
}

fn is_printable_ascii(s: &str) -> bool {
    s.chars().all(|c| c.is_ascii_graphic() || c == ' ')
}

fn collect_unicode_ap_chars(
    annotations: &[Annotation],
    form_updates: &[FormWidget],
    new_form_widgets: &[FormWidget],
) -> BTreeSet<char> {
    let mut chars = BTreeSet::new();
    let mut push_if_unicode = |text: &str| {
        if chars.len() >= MAX_AP_UNIQUE_CHARS {
            return;
        }
        let sample = text.chars().take(MAX_AP_TEXT_CHARS);
        if sample.clone().any(|c| !c.is_ascii()) {
            for ch in sample {
                if let Some(norm) = sanitize_ap_char(ch) {
                    if chars.len() >= MAX_AP_UNIQUE_CHARS {
                        break;
                    }
                    chars.insert(norm);
                }
            }
        }
    };

    for a in annotations {
        match &a.kind {
            AnnotationKind::FreeText { text, .. } => push_if_unicode(text),
            AnnotationKind::Stamp { kind } => push_if_unicode(kind.label()),
            _ => {}
        }
    }
    for w in form_updates.iter().chain(new_form_widgets.iter()) {
        match &w.kind {
            FormFieldKind::Text { value, .. } => push_if_unicode(value),
            FormFieldKind::Choice {
                selected: Some(val),
                ..
            } => push_if_unicode(val),
            FormFieldKind::SignaturePlaceholder { signed: false } => push_if_unicode(&w.label),
            _ => {}
        }
    }
    chars
}
