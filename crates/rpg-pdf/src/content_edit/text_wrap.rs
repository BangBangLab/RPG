//! Multi-run rich paragraph word-wrapping and font-slot assignment helper for [`super::text_layout`].

use super::font_embed::{FontRegistry, FontSlot};
use super::orig_font::OriginalFontPool;
use rpg_model::{RichTextRun, RunStyle, TextAlign};

#[derive(Clone)]
pub(super) enum ResolvedFont {
    Original {
        escaped_key: String,
        is_italic: bool,
    },
    Embedded(FontSlot),
}

pub(super) struct LaidRun {
    pub font: ResolvedFont,
    pub text: String,
    pub style: RunStyle,
    pub width_pt: f32,
    pub x_offset_pt: f32,
}

pub(super) struct WrappedLine {
    pub runs: Vec<LaidRun>,
    pub width_pt: f32,
    pub max_fs: f32,
    pub indent_pt: f32,
    pub soft_wrapped: bool,
}

struct StyledToken {
    text: String,
    style: RunStyle,
    width_pt: f32,
    is_space: bool,
    original_key: Option<String>,
}

pub(super) struct WrapCfg {
    pub max_w: f32,
    pub dom_fs: f32,
    pub first_indent: f32,
    pub align: TextAlign,
}

pub(super) fn sanitize_fs(fs: f32) -> f32 {
    if fs.is_finite() {
        fs.clamp(6.0, 144.0)
    } else {
        12.0
    }
}

pub(super) fn split_runs_by_newline(runs: &[RichTextRun]) -> Vec<Vec<RichTextRun>> {
    let mut paragraphs: Vec<Vec<RichTextRun>> = vec![Vec::new()];
    for run in runs {
        let mut parts = run.text.split('\n');
        if let Some(first) = parts.next() {
            let clean = first.trim_end_matches('\r');
            if !clean.is_empty()
                && let Some(cur) = paragraphs.last_mut()
            {
                cur.push(RichTextRun::new(clean, run.style.clone()));
            }
        }
        for next_part in parts {
            let clean = next_part.trim_end_matches('\r');
            let mut next_para = Vec::new();
            if !clean.is_empty() {
                next_para.push(RichTextRun::new(clean, run.style.clone()));
            }
            paragraphs.push(next_para);
        }
    }
    paragraphs
}

pub(super) fn wrap_rich_paragraph(
    para_runs: &[RichTextRun],
    cfg: &WrapCfg,
    registry: &mut FontRegistry,
    orig_fonts: &OriginalFontPool,
    out_lines: &mut Vec<WrappedLine>,
) {
    if para_runs.is_empty() {
        out_lines.push(WrappedLine {
            runs: Vec::new(),
            width_pt: 0.0,
            max_fs: cfg.dom_fs,
            indent_pt: 0.0,
            soft_wrapped: false,
        });
        return;
    }
    let tokens = tokenize_rich_runs(para_runs, registry, orig_fonts);
    let mut cur_toks: Vec<StyledToken> = Vec::new();
    let mut cur_w = 0.0f32;
    let mut is_first_line = true;

    for tok in tokens {
        let line_indent = if is_first_line { cfg.first_indent } else { 0.0 };
        let line_max_w = (cfg.max_w - line_indent).max(cfg.dom_fs * 2.0);
        if cur_toks.is_empty() && !is_first_line && tok.is_space {
            continue;
        }
        if !cur_toks.is_empty() && cur_w + tok.width_pt > line_max_w + 1.0 {
            out_lines.push(finalize_wrapped_line(
                std::mem::take(&mut cur_toks),
                cfg.dom_fs,
                line_indent,
                true,
                cfg.align,
                registry,
                orig_fonts,
            ));
            cur_w = 0.0;
            is_first_line = false;
            if tok.is_space {
                continue;
            }
        }
        let active_limit = if is_first_line {
            (cfg.max_w - cfg.first_indent).max(cfg.dom_fs * 2.0)
        } else {
            cfg.max_w
        };
        if cur_toks.is_empty() && tok.width_pt > active_limit + 1.0 && tok.text.chars().count() > 1
        {
            split_oversized_token(
                tok,
                active_limit,
                cfg,
                &mut is_first_line,
                registry,
                orig_fonts,
                &mut cur_toks,
                &mut cur_w,
                out_lines,
            );
        } else {
            cur_w += tok.width_pt;
            cur_toks.push(tok);
        }
    }
    if !cur_toks.is_empty() {
        let line_indent = if is_first_line { cfg.first_indent } else { 0.0 };
        out_lines.push(finalize_wrapped_line(
            cur_toks,
            cfg.dom_fs,
            line_indent,
            false,
            cfg.align,
            registry,
            orig_fonts,
        ));
    }
}

#[allow(clippy::too_many_arguments)]
fn split_oversized_token(
    tok: StyledToken,
    limit: f32,
    cfg: &WrapCfg,
    is_first_line: &mut bool,
    registry: &mut FontRegistry,
    orig_fonts: &OriginalFontPool,
    cur_toks: &mut Vec<StyledToken>,
    cur_w: &mut f32,
    out_lines: &mut Vec<WrappedLine>,
) {
    let fs = sanitize_fs(tok.style.font_size_pt);
    for ch in tok.text.chars() {
        let s = ch.to_string();
        let cw = measure_styled_str(
            &s,
            &tok.style,
            tok.original_key.as_deref(),
            registry,
            orig_fonts,
        );
        if !cur_toks.is_empty() && *cur_w + cw > limit + 1.0 {
            let ind = if *is_first_line {
                cfg.first_indent
            } else {
                0.0
            };
            out_lines.push(finalize_wrapped_line(
                std::mem::take(cur_toks),
                cfg.dom_fs,
                ind,
                true,
                cfg.align,
                registry,
                orig_fonts,
            ));
            *cur_w = 0.0;
            *is_first_line = false;
        }
        cur_toks.push(StyledToken {
            text: s,
            style: tok.style.clone(),
            width_pt: cw.max(fs * 0.1),
            is_space: ch.is_whitespace(),
            original_key: tok.original_key.clone(),
        });
        *cur_w += cw;
    }
}

fn tokenize_rich_runs(
    para_runs: &[RichTextRun],
    registry: &mut FontRegistry,
    orig_fonts: &OriginalFontPool,
) -> Vec<StyledToken> {
    let mut out = Vec::new();
    for run in para_runs {
        let orig_key = orig_fonts
            .match_run(&run.style, &run.text)
            .map(|e| e.resource_key_escaped.clone());
        let mut word = String::new();
        for ch in run.text.chars() {
            if ch.is_whitespace() || is_cjk_breakable(ch) {
                if !word.is_empty() {
                    let text = std::mem::take(&mut word);
                    let w = measure_styled_str(
                        &text,
                        &run.style,
                        orig_key.as_deref(),
                        registry,
                        orig_fonts,
                    );
                    out.push(StyledToken {
                        text,
                        style: run.style.clone(),
                        width_pt: w,
                        is_space: false,
                        original_key: orig_key.clone(),
                    });
                }
                let s = ch.to_string();
                let w =
                    measure_styled_str(&s, &run.style, orig_key.as_deref(), registry, orig_fonts);
                out.push(StyledToken {
                    text: s,
                    style: run.style.clone(),
                    width_pt: w,
                    is_space: ch.is_whitespace(),
                    original_key: orig_key.clone(),
                });
            } else {
                word.push(ch);
            }
        }
        if !word.is_empty() {
            let w =
                measure_styled_str(&word, &run.style, orig_key.as_deref(), registry, orig_fonts);
            out.push(StyledToken {
                text: word,
                style: run.style.clone(),
                width_pt: w,
                is_space: false,
                original_key: orig_key,
            });
        }
    }
    out
}

fn finalize_wrapped_line(
    mut toks: Vec<StyledToken>,
    dom_fs: f32,
    indent_pt: f32,
    soft_wrapped: bool,
    align: TextAlign,
    registry: &mut FontRegistry,
    orig_fonts: &OriginalFontPool,
) -> WrappedLine {
    while toks.last().is_some_and(|t| t.is_space) {
        toks.pop();
    }
    let mut runs: Vec<LaidRun> = Vec::new();
    let mut x = 0.0f32;
    let mut max_fs = dom_fs;

    for tok in toks {
        let fs = sanitize_fs(tok.style.font_size_pt);
        max_fs = max_fs.max(fs);
        if align == TextAlign::Justify && soft_wrapped && tok.is_space {
            let font = if let Some(ref escaped_key) = tok.original_key
                && let Some(enc) = orig_fonts.match_run(&tok.style, " ")
            {
                ResolvedFont::Original {
                    escaped_key: escaped_key.clone(),
                    is_italic: enc.is_italic,
                }
            } else {
                ResolvedFont::Embedded(registry.choose_slot(
                    tok.style.family,
                    tok.style.is_bold(),
                    tok.style.italic,
                    ' ',
                ))
            };
            runs.push(LaidRun {
                font,
                text: " ".to_owned(),
                style: tok.style,
                width_pt: tok.width_pt,
                x_offset_pt: x,
            });
            x += tok.width_pt;
            continue;
        }
        if let Some(ref escaped_key) = tok.original_key
            && let Some(enc) = orig_fonts.match_run(&tok.style, &tok.text)
        {
            append_laid_run(
                &mut runs,
                ResolvedFont::Original {
                    escaped_key: escaped_key.clone(),
                    is_italic: enc.is_italic,
                },
                tok.text,
                tok.style,
                tok.width_pt,
                x,
            );
            x += tok.width_pt;
            continue;
        }
        let tc = if tok.style.char_spacing_pt.is_finite() {
            tok.style.char_spacing_pt.clamp(-2.0, 20.0)
        } else {
            0.0
        };
        for ch in tok.text.chars() {
            let slot =
                registry.choose_slot(tok.style.family, tok.style.is_bold(), tok.style.italic, ch);
            let cw = registry.slot_char_advance_pt(slot, ch, fs) + tc;
            append_laid_run_char(
                &mut runs,
                ResolvedFont::Embedded(slot),
                ch,
                &tok.style,
                cw,
                x,
            );
            x += cw;
        }
    }
    WrappedLine {
        runs,
        width_pt: x,
        max_fs,
        indent_pt,
        soft_wrapped,
    }
}

fn same_resolved_font(a: &ResolvedFont, b: &ResolvedFont) -> bool {
    match (a, b) {
        (
            ResolvedFont::Original { escaped_key: a, .. },
            ResolvedFont::Original { escaped_key: b, .. },
        ) => a == b,
        (ResolvedFont::Embedded(a), ResolvedFont::Embedded(b)) => a == b,
        _ => false,
    }
}

fn append_laid_run_char(
    runs: &mut Vec<LaidRun>,
    font: ResolvedFont,
    ch: char,
    style: &RunStyle,
    width_pt: f32,
    x_offset_pt: f32,
) {
    if let Some(last) = runs.last_mut()
        && same_resolved_font(&last.font, &font)
        && last.style.same_visual_style(style)
    {
        last.text.push(ch);
        last.width_pt += width_pt;
    } else {
        runs.push(LaidRun {
            font,
            text: ch.to_string(),
            style: style.clone(),
            width_pt,
            x_offset_pt,
        });
    }
}

fn append_laid_run(
    runs: &mut Vec<LaidRun>,
    font: ResolvedFont,
    text: String,
    style: RunStyle,
    width_pt: f32,
    x_offset_pt: f32,
) {
    if let Some(last) = runs.last_mut()
        && same_resolved_font(&last.font, &font)
        && last.style.same_visual_style(&style)
    {
        last.text.push_str(&text);
        last.width_pt += width_pt;
    } else {
        runs.push(LaidRun {
            font,
            text,
            style,
            width_pt,
            x_offset_pt,
        });
    }
}

fn measure_styled_str(
    s: &str,
    style: &RunStyle,
    orig_key: Option<&str>,
    registry: &mut FontRegistry,
    orig_fonts: &OriginalFontPool,
) -> f32 {
    let fs = sanitize_fs(style.font_size_pt);
    let tc = if style.char_spacing_pt.is_finite() {
        style.char_spacing_pt.clamp(-2.0, 20.0)
    } else {
        0.0
    };
    if orig_key.is_some()
        && let Some(enc) = orig_fonts.match_run(style, s)
    {
        return s.chars().map(|c| enc.char_advance_pt(c, fs) + tc).sum();
    }
    s.chars()
        .map(|c| registry.char_advance_pt(style.family, style.is_bold(), style.italic, c, fs) + tc)
        .sum()
}

fn is_cjk_breakable(ch: char) -> bool {
    let u = ch as u32;
    matches!(
        u,
        0x2E80..=0x9FFF | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFFEF | 0x20000..=0x2FA1F
    )
}
