//! Headless CLI subcommands for direct PDF content editing & visual AcroForm design:
//! `inspect-blocks`, `edit-content`, and `design-form`.

use crate::args::{next_arg, open_pdf, parse_rect};
use anyhow::{Context, Result, bail};
use rpg_model::{
    AnnotColor, ContentEditId, EditableImage, EditableTextBlock, FormFieldId, FormFieldKind,
    FormWidget, PageContentEdits, PageIndex, PageRect, ResourceLimits, TextAlign, TextBlockStyle,
    TextFontFamily,
};
use rpg_pdf::{IncrementalBundle, apply_content_edits};
use rpg_text::extract_editable_page;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

const MAX_CLI_IMAGE_BYTES: u64 = 64 * 1024 * 1024;

pub(crate) fn cmd_inspect_blocks(args: &[String]) -> Result<()> {
    let mut input: Option<PathBuf> = None;
    let mut page_num: u32 = 1;
    let mut as_json = false;
    let mut password = String::new();
    let mut safe_io = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--page" => page_num = next_arg(args, &mut i, "--page")?.parse()?,
            "--json" => as_json = true,
            "--password" => password = next_arg(args, &mut i, "--password")?,
            "--safe-io" => safe_io = true,
            s if s.starts_with('-') => bail!("unknown flag `{s}`"),
            s => {
                if input.is_some() {
                    bail!("unexpected extra positional argument `{s}`");
                }
                input = Some(PathBuf::from(s));
            }
        }
        i += 1;
    }
    let input = input.context("usage: rpg-cli inspect-blocks <in.pdf> [--page 1] [--json]")?;
    if page_num == 0 {
        bail!("--page is 1-based");
    }
    let limits = ResourceLimits::default();
    let doc = open_pdf(&input, &password, safe_io, &limits)?;
    let page = PageIndex(page_num - 1);
    let snap = extract_editable_page(&doc, page, &limits)?;

    if as_json {
        let blocks: Vec<_> = snap
            .text_blocks
            .iter()
            .map(|b| {
                serde_json::json!({
                    "id": b.id.0,
                    "rect": [b.rect.x0, b.rect.y0, b.rect.x1, b.rect.y1],
                    "family": b.style.family.label(),
                    "font_size_pt": b.style.font_size_pt,
                    "bold": b.style.bold,
                    "italic": b.style.italic,
                    "run_count": b.runs.len(),
                    "text": b.text,
                })
            })
            .collect();
        let images: Vec<_> = snap
            .images
            .iter()
            .map(|im| {
                serde_json::json!({
                    "id": im.image.id.0,
                    "rect": [im.image.rect.x0, im.image.rect.y0, im.image.rect.x1, im.image.rect.y1],
                    "width_px": im.width_px,
                    "height_px": im.height_px,
                    "xobj": im.image.orig_xobj_name.as_deref().map(|b| String::from_utf8_lossy(b).into_owned()),
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "page": page_num,
                "text_blocks": blocks,
                "images": images,
            }))?
        );
    } else {
        println!(
            "Page {page_num}: {} text block(s), {} image(s)",
            snap.text_blocks.len(),
            snap.images.len()
        );
        for b in &snap.text_blocks {
            println!(
                "  [Text #{}] ({:.1},{:.1},{:.1},{:.1}) {:.1}pt: {:?}",
                b.id.0, b.rect.x0, b.rect.y0, b.rect.x1, b.rect.y1, b.style.font_size_pt, b.text
            );
        }
        for im in &snap.images {
            let r = im.image.rect;
            println!(
                "  [Image #{}] ({:.1},{:.1},{:.1},{:.1}) {}x{}px",
                im.image.id.0, r.x0, r.y0, r.x1, r.y1, im.width_px, im.height_px
            );
        }
    }
    Ok(())
}

struct EditContentOpts {
    input: PathBuf,
    out: PathBuf,
    replace_specs: Vec<String>,
    add_text_specs: Vec<String>,
    add_img_specs: Vec<String>,
    del_img_specs: Vec<String>,
    style: TextBlockStyle,
    password: String,
    safe_io: bool,
}

fn parse_edit_content_opts(args: &[String]) -> Result<EditContentOpts> {
    let mut input: Option<PathBuf> = None;
    let mut out: Option<PathBuf> = None;
    let mut replace_specs = Vec::new();
    let mut add_text_specs = Vec::new();
    let mut add_img_specs = Vec::new();
    let mut del_img_specs = Vec::new();
    let mut style = TextBlockStyle::default();
    let mut password = String::new();
    let mut safe_io = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" | "-o" => out = Some(PathBuf::from(next_arg(args, &mut i, "--out")?)),
            "--replace-text" => replace_specs.push(next_arg(args, &mut i, "--replace-text")?),
            "--add-text" => add_text_specs.push(next_arg(args, &mut i, "--add-text")?),
            "--add-image" => add_img_specs.push(next_arg(args, &mut i, "--add-image")?),
            "--delete-image" => del_img_specs.push(next_arg(args, &mut i, "--delete-image")?),
            "--font" => {
                let raw = next_arg(args, &mut i, "--font")?;
                style.family = TextFontFamily::parse_label(&raw)
                    .with_context(|| format!("unknown --font `{raw}` (use sans|serif|mono)"))?;
            }
            "--size" => {
                let raw = next_arg(args, &mut i, "--size")?;
                let sz: f32 = raw
                    .parse()
                    .with_context(|| format!("invalid --size `{raw}`"))?;
                if !sz.is_finite() || !(1.0..=1000.0).contains(&sz) {
                    bail!("--size must be a finite number between 1.0 and 1000.0, got `{raw}`");
                }
                style.font_size_pt = sz;
            }
            "--bold" => style.bold = true,
            "--italic" => style.italic = true,
            "--color" => {
                let raw = next_arg(args, &mut i, "--color")?;
                style.color = AnnotColor::from_hex(&raw)
                    .with_context(|| format!("invalid --color `{raw}`"))?;
            }
            "--align" => {
                let raw = next_arg(args, &mut i, "--align")?;
                style.align = TextAlign::parse_label(&raw).with_context(|| {
                    format!("unknown --align `{raw}` (use left|center|right|justify)")
                })?;
            }
            "--password" => password = next_arg(args, &mut i, "--password")?,
            "--safe-io" => safe_io = true,
            s if s.starts_with('-') => bail!("unknown flag `{s}`"),
            s => {
                if input.is_some() {
                    bail!("unexpected extra positional argument `{s}`");
                }
                input = Some(PathBuf::from(s));
            }
        }
        i += 1;
    }

    Ok(EditContentOpts {
        input: input.context(
            "usage: rpg-cli edit-content <in.pdf> --out <out.pdf> [--replace-text P:x0,y0,x1,y1=TEXT] [--add-text ...] [--add-image P:img.png@x0,y0,x1,y1]",
        )?,
        out: out.context("missing required --out <out.pdf>")?,
        replace_specs,
        add_text_specs,
        add_img_specs,
        del_img_specs,
        style,
        password,
        safe_io,
    })
}

fn build_content_edits(opts: &EditContentOpts) -> Result<PageContentEdits> {
    let mut edits = PageContentEdits::default();
    let mut next_id = 1u64;

    for raw in &opts.replace_specs {
        let (page, rect, text) = parse_page_rect_text(raw)?;
        edits.text_blocks.push(EditableTextBlock::new_plain(
            ContentEditId(next_id),
            page,
            rect,
            Some(rect),
            text,
            opts.style,
        ));
        next_id += 1;
    }
    for raw in &opts.add_text_specs {
        let (page, rect, text) = parse_page_rect_text(raw)?;
        edits.text_blocks.push(EditableTextBlock::new_plain(
            ContentEditId(next_id),
            page,
            rect,
            None,
            text,
            opts.style,
        ));
        next_id += 1;
    }
    for raw in &opts.add_img_specs {
        let (page_str, rest) = raw
            .split_once(':')
            .with_context(|| format!("expected PAGE:IMG_PATH@x0,y0,x1,y1, got `{raw}`"))?;
        let (img_path, rect_str) = rest
            .rsplit_once('@')
            .with_context(|| format!("expected PAGE:IMG_PATH@x0,y0,x1,y1, got `{raw}`"))?;
        let page = parse_1based_page(page_str)?;
        let rect = parse_rect(rect_str)?;
        let meta = std::fs::metadata(img_path)
            .with_context(|| format!("failed to stat image `{img_path}`"))?;
        if meta.len() > MAX_CLI_IMAGE_BYTES {
            bail!(
                "image `{img_path}` ({} bytes) exceeds {MAX_CLI_IMAGE_BYTES}-byte limit",
                meta.len()
            );
        }
        let bytes = std::fs::read(img_path)
            .with_context(|| format!("failed to read image `{img_path}`"))?;
        edits.images.push(EditableImage {
            id: ContentEditId(next_id),
            page,
            rect,
            orig_rect: None,
            orig_xobj_name: None,
            replacement_bytes: Some(Arc::from(bytes)),
            rotation_deg: 0,
            opacity: 1.0,
            deleted: false,
        });
        next_id += 1;
    }
    for raw in &opts.del_img_specs {
        let (page_str, rect_str) = raw
            .split_once(':')
            .with_context(|| format!("expected PAGE:x0,y0,x1,y1, got `{raw}`"))?;
        edits.images.push(EditableImage {
            id: ContentEditId(next_id),
            page: parse_1based_page(page_str)?,
            rect: parse_rect(rect_str)?,
            orig_rect: Some(parse_rect(rect_str)?),
            orig_xobj_name: None,
            replacement_bytes: None,
            rotation_deg: 0,
            opacity: 1.0,
            deleted: true,
        });
        next_id += 1;
    }
    Ok(edits)
}

pub(crate) fn cmd_edit_content(args: &[String]) -> Result<()> {
    let opts = parse_edit_content_opts(args)?;
    let limits = ResourceLimits::default();
    let doc = open_pdf(&opts.input, &opts.password, opts.safe_io, &limits)?;
    let edits = build_content_edits(&opts)?;
    let (report, _) = apply_content_edits(&doc, &edits, &opts.out, None)?;
    println!(
        "Edited {} page(s) (stripped {} text ops / {} images, wrote {} text blocks / {} images) -> {}",
        report.pages_touched,
        report.text_ops_stripped,
        report.image_ops_stripped,
        report.text_blocks_written,
        report.images_written,
        opts.out.display()
    );
    Ok(())
}

#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
pub(crate) fn cmd_design_form(args: &[String]) -> Result<()> {
    let mut input: Option<PathBuf> = None;
    let mut out: Option<PathBuf> = None;
    let mut add_specs: Vec<String> = Vec::new();
    let mut delete_names: Vec<String> = Vec::new();
    let mut options_raw = String::from("Option 1,Option 2,Option 3");
    let mut required = false;
    let mut multiline = false;
    let mut password = String::new();
    let mut safe_io = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" | "-o" => out = Some(PathBuf::from(next_arg(args, &mut i, "--out")?)),
            "--add" => add_specs.push(next_arg(args, &mut i, "--add")?),
            "--delete" => delete_names.push(next_arg(args, &mut i, "--delete")?),
            "--options" => options_raw = next_arg(args, &mut i, "--options")?,
            "--required" => required = true,
            "--multiline" => multiline = true,
            "--password" => password = next_arg(args, &mut i, "--password")?,
            "--safe-io" => safe_io = true,
            s if s.starts_with('-') => bail!("unknown flag `{s}`"),
            s => {
                if input.is_some() {
                    bail!("unexpected extra positional argument `{s}`");
                }
                input = Some(PathBuf::from(s));
            }
        }
        i += 1;
    }

    let input = input.context(
        "usage: rpg-cli design-form <in.pdf> --out <out.pdf> --add <text|checkbox|radio|choice|signature>:<name>@<page>:<x0>,<y0>,<x1>,<y1>",
    )?;
    let out = out.context("missing required --out <out.pdf>")?;
    let limits = ResourceLimits::default();
    let doc = open_pdf(&input, &password, safe_io, &limits)?;

    let options: Vec<String> = options_raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();

    let mut new_widgets = Vec::new();
    for (idx, raw) in add_specs.iter().enumerate() {
        let (kind_and_name, loc) = raw
            .rsplit_once('@')
            .with_context(|| format!("expected TYPE:NAME@PAGE:x0,y0,x1,y1, got `{raw}`"))?;
        let (kind_str, name) = kind_and_name
            .split_once(':')
            .with_context(|| format!("expected TYPE:NAME@..., got `{raw}`"))?;
        let (page_str, rect_str) = loc
            .split_once(':')
            .with_context(|| format!("expected ...@PAGE:x0,y0,x1,y1, got `{raw}`"))?;
        let page = parse_1based_page(page_str)?;
        let rect = parse_rect(rect_str)?;
        let (field_name, kind) = match kind_str.trim().to_ascii_lowercase().as_str() {
            "text" | "tx" => (
                name.trim(),
                FormFieldKind::Text {
                    value: String::new(),
                    multiline,
                    max_len: None,
                },
            ),
            "checkbox" | "check" => (
                name.trim(),
                FormFieldKind::Checkbox {
                    checked: false,
                    on_state: "Yes".to_owned(),
                },
            ),
            "radio" => {
                let (grp, opt) = name.split_once('#').unwrap_or((name, "Option1"));
                let opt = opt.trim();
                if opt.is_empty() || opt.eq_ignore_ascii_case("off") {
                    bail!("radio option value cannot be empty or `Off` in `{raw}`");
                }
                (
                    grp.trim(),
                    FormFieldKind::Radio {
                        option_value: opt.to_owned(),
                        selected: None,
                        options: vec![opt.to_owned()],
                    },
                )
            }
            "choice" | "dropdown" => (
                name.trim(),
                FormFieldKind::Choice {
                    selected: options.first().cloned(),
                    options: options.clone(),
                    editable: false,
                },
            ),
            "signature" | "sig" => (
                name.trim(),
                FormFieldKind::SignaturePlaceholder { signed: false },
            ),
            other => bail!("unsupported form field type `{other}`"),
        };
        if field_name.is_empty() {
            bail!("form field name cannot be empty in `{raw}`");
        }
        new_widgets.push(FormWidget {
            field_id: FormFieldId(field_name.to_owned()),
            label: field_name.to_owned(),
            page,
            rect,
            kind,
            read_only: false,
            required,
            widget_obj_num: 0,
            parent_obj_num: None,
            draft_id: Some(idx as u64 + 1),
        });
    }

    // Synchronize sibling radio `options` lists for each shared radio group name.
    let mut radio_groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for w in &new_widgets {
        if let FormFieldKind::Radio { option_value, .. } = &w.kind {
            let entry = radio_groups.entry(w.field_id.0.clone()).or_default();
            if !entry.contains(option_value) {
                entry.push(option_value.clone());
            }
        }
    }
    for w in &mut new_widgets {
        if let FormFieldKind::Radio { options: opts, .. } = &mut w.kind
            && let Some(all_opts) = radio_groups.get(&w.field_id.0)
        {
            *opts = all_opts.clone();
        }
    }

    let mut deleted: BTreeSet<(PageIndex, u32)> = BTreeSet::new();
    for del_name in &delete_names {
        let mut matched = false;
        for w in doc.form_widgets() {
            if &w.field_id.0 == del_name {
                deleted.insert((w.page, w.widget_obj_num));
                matched = true;
            }
        }
        if !matched {
            bail!("--delete target `{del_name}` did not match any form field in document");
        }
    }

    let bundle = IncrementalBundle {
        new_form_widgets: &new_widgets,
        deleted_form_widgets: Some(&deleted),
        ..Default::default()
    };
    bundle.save_to(&doc, &out, None)?;
    println!(
        "Designed form (+{} field(s), -{} deleted) -> {}",
        new_widgets.len(),
        deleted.len(),
        out.display()
    );
    Ok(())
}

fn parse_1based_page(s: &str) -> Result<PageIndex> {
    let p: u32 = s
        .trim()
        .parse()
        .with_context(|| format!("invalid page number `{s}`"))?;
    if p == 0 {
        bail!("page numbers are 1-based");
    }
    Ok(PageIndex(p - 1))
}

fn parse_page_rect_text(raw: &str) -> Result<(PageIndex, PageRect, String)> {
    let (head, text) = raw
        .split_once('=')
        .with_context(|| format!("expected PAGE:x0,y0,x1,y1=TEXT, got `{raw}`"))?;
    let (page_str, rect_str) = head
        .split_once(':')
        .with_context(|| format!("expected PAGE:x0,y0,x1,y1=TEXT, got `{raw}`"))?;
    Ok((
        parse_1based_page(page_str)?,
        parse_rect(rect_str)?,
        text.to_owned(),
    ))
}
