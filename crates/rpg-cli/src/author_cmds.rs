//! Authoring CLI subcommands: `annotate`, `redact`, `forms`, and `fill-form`.

use crate::args::{next_arg, open_pdf, parse_rect};
use anyhow::{Context, Result, bail};
use rpg_model::{
    AnnotColor, AnnotId, Annotation, AnnotationKind, JobToken, PageIndex, PagePoint,
    ResourceLimits, SearchOptions, StampKind,
};
use rpg_pdf::{IncrementalBundle, RedactionSpec, apply_redactions};
use rpg_text::TextIndex;
use std::path::PathBuf;
use std::sync::Arc;

#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
pub(crate) fn cmd_annotate(args: &[String]) -> Result<()> {
    let mut input: Option<PathBuf> = None;
    let mut out: Option<PathBuf> = None;
    let mut page_num: u32 = 1;
    let mut kind_str = "highlight".to_owned();
    let mut rect_str = "72,100,320,124".to_owned();
    let mut text = String::new();
    let mut color_hex = String::new();
    let mut author = "RPG".to_owned();
    let mut password = String::new();
    let mut safe_io = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" | "-o" => out = Some(PathBuf::from(next_arg(args, &mut i, "--out")?)),
            "--page" => page_num = next_arg(args, &mut i, "--page")?.parse()?,
            "--kind" => kind_str = next_arg(args, &mut i, "--kind")?,
            "--rect" => rect_str = next_arg(args, &mut i, "--rect")?,
            "--text" => text = next_arg(args, &mut i, "--text")?,
            "--color" => color_hex = next_arg(args, &mut i, "--color")?,
            "--author" => author = next_arg(args, &mut i, "--author")?,
            "--password" => password = next_arg(args, &mut i, "--password")?,
            "--safe-io" => safe_io = true,
            s if s.starts_with('-') => bail!("unknown flag `{s}`"),
            s => input = Some(PathBuf::from(s)),
        }
        i += 1;
    }

    let input = input.context(
        "usage: rpg-cli annotate <in.pdf> --out <out.pdf> --page 1 --kind highlight --rect x0,y0,x1,y1",
    )?;
    let out = out.context("missing required --out <out.pdf>")?;
    let rect = parse_rect(&rect_str)?;
    let page = PageIndex(page_num.saturating_sub(1));

    let default_color = match kind_str.as_str() {
        "highlight" => AnnotColor::HIGHLIGHT_YELLOW,
        "note" => AnnotColor::NOTE_AMBER,
        "stamp" | "redact" => AnnotColor::RED,
        _ => AnnotColor::BLUE,
    };
    let color = if color_hex.is_empty() {
        default_color
    } else {
        AnnotColor::from_hex(&color_hex).context("invalid --color hex (use #RRGGBB)")?
    };

    let kind = match kind_str.as_str() {
        "highlight" => AnnotationKind::Highlight { quads: vec![rect] },
        "underline" => AnnotationKind::Underline { quads: vec![rect] },
        "strikeout" => AnnotationKind::StrikeOut { quads: vec![rect] },
        "note" => AnnotationKind::StickyNote,
        "freetext" => AnnotationKind::FreeText {
            text: if text.is_empty() {
                "Note".into()
            } else {
                text.clone()
            },
            font_size_pt: 12.0,
        },
        "rect" => AnnotationKind::Rectangle {
            stroke_width: 1.5,
            fill: None,
        },
        "ellipse" => AnnotationKind::Ellipse {
            stroke_width: 1.5,
            fill: None,
        },
        "arrow" => AnnotationKind::Arrow {
            start: PagePoint::new(rect.x0, rect.y1),
            end: PagePoint::new(rect.x1, rect.y0),
            stroke_width: 2.0,
        },
        "stamp" => AnnotationKind::Stamp {
            kind: match text.to_ascii_uppercase().as_str() {
                "APPROVED" | "" => StampKind::Approved,
                "DRAFT" => StampKind::Draft,
                "CONFIDENTIAL" => StampKind::Confidential,
                "REVIEWED" => StampKind::Reviewed,
                _ => StampKind::Custom(text.clone()),
            },
        },
        other => bail!("unsupported annotation kind `{other}`"),
    };

    let annot = Annotation {
        id: AnnotId(1),
        page,
        rect,
        color,
        contents: text,
        author,
        modified: String::new(),
        kind,
        pdf_obj_num: None,
    };

    let limits = ResourceLimits::default();
    let doc = open_pdf(&input, &password, safe_io, &limits)?;
    IncrementalBundle {
        annotations: &[annot],
        ..Default::default()
    }
    .save_to(&doc, &out, None)?;
    println!(
        "Added `{kind_str}` annotation on page {page_num} -> {}",
        out.display()
    );
    Ok(())
}

pub(crate) fn cmd_redact(args: &[String]) -> Result<()> {
    let mut input: Option<PathBuf> = None;
    let mut out: Option<PathBuf> = None;
    let mut page_num: Option<u32> = None;
    let mut rect_str: Option<String> = None;
    let mut pattern: Option<String> = None;
    let mut regex = false;
    let mut overlay_text: Option<String> = None;
    let mut password = String::new();
    let mut safe_io = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" | "-o" => out = Some(PathBuf::from(next_arg(args, &mut i, "--out")?)),
            "--page" => page_num = Some(next_arg(args, &mut i, "--page")?.parse()?),
            "--rect" => rect_str = Some(next_arg(args, &mut i, "--rect")?),
            "--match" => pattern = Some(next_arg(args, &mut i, "--match")?),
            "--regex" => regex = true,
            "--text" => overlay_text = Some(next_arg(args, &mut i, "--text")?),
            "--password" => password = next_arg(args, &mut i, "--password")?,
            "--safe-io" => safe_io = true,
            s if s.starts_with('-') => bail!("unknown flag `{s}`"),
            s => input = Some(PathBuf::from(s)),
        }
        i += 1;
    }

    let input = input.context(
        "usage: rpg-cli redact <in.pdf> --out <out.pdf> (--match QUERY [--regex] | --page N --rect x0,y0,x1,y1)",
    )?;
    let out = out.context("missing required --out <out.pdf>")?;
    let limits = ResourceLimits::default();
    let doc = Arc::new(open_pdf(&input, &password, safe_io, &limits)?);

    let mut specs = Vec::new();
    if let (Some(p), Some(r_str)) = (page_num, rect_str) {
        specs.push(RedactionSpec {
            page: PageIndex(p.saturating_sub(1)),
            rect: parse_rect(&r_str)?,
            overlay_text: overlay_text.clone(),
            fill_color: AnnotColor::BLACK,
        });
    }
    if let Some(q) = pattern {
        let index = TextIndex::new(&doc, &limits);
        let opts = SearchOptions {
            case_sensitive: false,
            regex,
            whole_word: false,
        };
        let found = index.search_document(&q, opts, &JobToken::new())?;
        for hit in found.hits {
            for r in hit.rects {
                specs.push(RedactionSpec {
                    page: hit.page,
                    rect: r,
                    overlay_text: overlay_text.clone(),
                    fill_color: AnnotColor::BLACK,
                });
            }
        }
    }
    if specs.is_empty() {
        bail!("no redaction targets matched");
    }

    let (report, _) = apply_redactions(&doc, &specs, &out, None)?;
    println!(
        "Redacted {} region(s) across {} page(s) (text ops scrubbed: {}, images scrubbed: {}, annots removed: {}) -> {}",
        specs.len(),
        report.pages_touched,
        report.text_ops_redacted,
        report.images_scrubbed,
        report.annots_removed,
        out.display()
    );
    Ok(())
}

pub(crate) fn cmd_forms(args: &[String]) -> Result<()> {
    let mut input: Option<PathBuf> = None;
    let mut as_json = false;
    let mut password = String::new();
    let mut safe_io = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => as_json = true,
            "--password" => password = next_arg(args, &mut i, "--password")?,
            "--safe-io" => safe_io = true,
            s if s.starts_with('-') => bail!("unknown flag `{s}`"),
            s => input = Some(PathBuf::from(s)),
        }
        i += 1;
    }
    let input = input.context("usage: rpg-cli forms <in.pdf> [--json]")?;
    let limits = ResourceLimits::default();
    let doc = open_pdf(&input, &password, safe_io, &limits)?;
    let widgets = doc.form_widgets();
    if as_json {
        println!("{}", serde_json::to_string_pretty(&widgets)?);
    } else if widgets.is_empty() {
        println!("No interactive AcroForm fields found.");
    } else {
        for w in &widgets {
            println!(
                "P.{:<4} {:<24} = {:?}  ({})",
                w.page.to_number(),
                w.field_id.0,
                w.display_value(),
                w.label
            );
        }
    }
    Ok(())
}

pub(crate) fn cmd_fill_form(args: &[String]) -> Result<()> {
    let mut input: Option<PathBuf> = None;
    let mut out: Option<PathBuf> = None;
    let mut assignments: Vec<(String, String)> = Vec::new();
    let mut password = String::new();
    let mut safe_io = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" | "-o" => out = Some(PathBuf::from(next_arg(args, &mut i, "--out")?)),
            "--set" => {
                let raw = next_arg(args, &mut i, "--set")?;
                let (k, v) = raw
                    .split_once('=')
                    .with_context(|| format!("expected FIELD=VALUE, got `{raw}`"))?;
                assignments.push((k.trim().to_owned(), v.to_owned()));
            }
            "--password" => password = next_arg(args, &mut i, "--password")?,
            "--safe-io" => safe_io = true,
            s if s.starts_with('-') => bail!("unknown flag `{s}`"),
            s => input = Some(PathBuf::from(s)),
        }
        i += 1;
    }
    let input =
        input.context("usage: rpg-cli fill-form <in.pdf> --out <out.pdf> --set Field=Value")?;
    let out = out.context("missing required --out <out.pdf>")?;
    let limits = ResourceLimits::default();
    let doc = open_pdf(&input, &password, safe_io, &limits)?;
    let mut widgets = doc.form_widgets();
    let mut updated = Vec::new();

    for w in &mut widgets {
        let mut changed = false;
        for (field, val) in &assignments {
            if &w.field_id.0 == field && w.set_from_str(val) {
                changed = true;
            }
        }
        if changed {
            updated.push(w.clone());
        }
    }
    if updated.is_empty() {
        bail!("no matching writable AcroForm fields updated");
    }

    IncrementalBundle {
        form_updates: &updated,
        ..Default::default()
    }
    .save_to(&doc, &out, None)?;
    println!(
        "Updated {} AcroForm widget(s) -> {}",
        updated.len(),
        out.display()
    );
    Ok(())
}
