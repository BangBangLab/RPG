//! Page-level CLI subcommands: `merge`, `split`, and `organize`.

use crate::args::{next_arg, open_pdf};
use anyhow::{Context, Result, bail};
use rpg_model::{PageIndex, PagePlan, PagePlanEntry, PageRangeSpec, ResourceLimits, Rotation};
use rpg_pdf::{apply_page_plan_rewrite, decode_image_bounded, merge_pdfs, split_pdf};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(crate) fn cmd_merge(args: &[String]) -> Result<()> {
    let mut inputs: Vec<PathBuf> = Vec::new();
    let mut out: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" | "-o" => out = Some(PathBuf::from(next_arg(args, &mut i, "--out")?)),
            s if s.starts_with('-') => bail!("unknown flag `{s}`"),
            s => inputs.push(PathBuf::from(s)),
        }
        i += 1;
    }
    if inputs.len() < 2 {
        bail!("usage: rpg-cli merge <in1.pdf> <in2.pdf> [...] --out <merged.pdf>");
    }
    let out = out.context("missing required --out <merged.pdf>")?;
    let refs: Vec<&Path> = inputs.iter().map(PathBuf::as_path).collect();
    merge_pdfs(&refs, &out)?;
    println!("Merged {} files -> {}", inputs.len(), out.display());
    Ok(())
}

pub(crate) fn cmd_split(args: &[String]) -> Result<()> {
    let mut input: Option<PathBuf> = None;
    let mut out_dir: Option<PathBuf> = None;
    let mut ranges_raw = String::new();
    let mut prefix = "part".to_owned();
    let mut password = String::new();
    let mut safe_io = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out-dir" | "-o" => {
                out_dir = Some(PathBuf::from(next_arg(args, &mut i, "--out-dir")?))
            }
            "--ranges" => ranges_raw = next_arg(args, &mut i, "--ranges")?,
            "--prefix" => prefix = next_arg(args, &mut i, "--prefix")?,
            "--password" => password = next_arg(args, &mut i, "--password")?,
            "--safe-io" => safe_io = true,
            s if s.starts_with('-') => bail!("unknown flag `{s}`"),
            s => input = Some(PathBuf::from(s)),
        }
        i += 1;
    }
    let input =
        input.context("usage: rpg-cli split <in.pdf> --ranges \"1-2;3-4\" --out-dir <dir>")?;
    let out_dir = out_dir.context("missing required --out-dir <dir>")?;
    let limits = ResourceLimits::default();
    let doc = open_pdf(&input, &password, safe_io, &limits)?;
    let total = doc.page_count();

    let specs: Vec<PageRangeSpec> = if ranges_raw.trim().is_empty() {
        (1..=total)
            .map(|p| PageRangeSpec::parse(&p.to_string(), total))
            .collect::<std::result::Result<_, _>>()?
    } else {
        ranges_raw
            .split(';')
            .filter(|s| !s.trim().is_empty())
            .map(|part| PageRangeSpec::parse(part, total))
            .collect::<std::result::Result<_, _>>()?
    };

    let files = split_pdf(&doc, &specs, &out_dir, &prefix)?;
    for f in &files {
        println!("Wrote {}", f.display());
    }
    Ok(())
}

#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
pub(crate) fn cmd_organize(args: &[String]) -> Result<()> {
    let mut input: Option<PathBuf> = None;
    let mut out: Option<PathBuf> = None;
    let mut order_raw: Option<String> = None;
    let mut rotate_raw: Vec<String> = Vec::new();
    let mut delete_raw: Option<String> = None;
    let mut insert_blank_after: Vec<usize> = Vec::new();
    let mut insert_pdf_specs: Vec<String> = Vec::new();
    let mut replace_pdf_specs: Vec<String> = Vec::new();
    let mut insert_image_specs: Vec<String> = Vec::new();
    let mut password = String::new();
    let mut safe_io = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" | "-o" => out = Some(PathBuf::from(next_arg(args, &mut i, "--out")?)),
            "--pages" => order_raw = Some(next_arg(args, &mut i, "--pages")?),
            "--rotate" => rotate_raw.push(next_arg(args, &mut i, "--rotate")?),
            "--delete" => delete_raw = Some(next_arg(args, &mut i, "--delete")?),
            "--insert-blank-after" => {
                insert_blank_after.push(next_arg(args, &mut i, "--insert-blank-after")?.parse()?);
            }
            "--insert-pdf" => insert_pdf_specs.push(next_arg(args, &mut i, "--insert-pdf")?),
            "--replace-pdf" => replace_pdf_specs.push(next_arg(args, &mut i, "--replace-pdf")?),
            "--insert-image" => insert_image_specs.push(next_arg(args, &mut i, "--insert-image")?),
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
        "usage: rpg-cli organize <in.pdf> --out <out.pdf> [--pages ...] [--rotate 1:90]",
    )?;
    let out = out.context("missing required --out <out.pdf>")?;
    let limits = ResourceLimits::default();
    let doc = open_pdf(&input, &password, safe_io, &limits)?;
    let total = doc.page_count();

    let mut plan = if let Some(expr) = order_raw {
        let mut custom = PagePlan::identity(0);
        for tok in expr.split([',', ' ']).filter(|s| !s.is_empty()) {
            let p1: usize = tok
                .parse()
                .with_context(|| format!("invalid page `{tok}`"))?;
            if p1 == 0 || p1 > total {
                bail!("page {p1} out of range 1..={total}");
            }
            custom.entries_mut().push(PagePlanEntry::Source {
                source_page: PageIndex((p1 - 1) as u32),
                extra_rotation: Rotation::Deg0,
                crop_override: None,
            });
        }
        custom
    } else {
        PagePlan::identity(total)
    };

    if let Some(del_expr) = delete_raw {
        let del = PageRangeSpec::parse(&del_expr, total)?;
        let del_set: BTreeSet<PageIndex> = del.pages().iter().copied().collect();
        plan.entries_mut().retain(|e| {
            !matches!(e, PagePlanEntry::Source { source_page, .. } if del_set.contains(source_page))
        });
    }

    for spec in rotate_raw {
        for pair in spec.split(',').filter(|s| !s.trim().is_empty()) {
            let (p_str, deg_str) = pair
                .split_once(':')
                .with_context(|| format!("expected PAGE:DEG, got `{pair}`"))?;
            let p1: usize = p_str.trim().parse()?;
            let deg: i32 = deg_str.trim().parse()?;
            if deg % 90 != 0 {
                bail!("rotation angle must be a multiple of 90 degrees, got `{deg}`");
            }
            if p1 == 0 || p1 > plan.len() {
                bail!("rotation page {p1} out of range 1..={}", plan.len());
            }
            plan.rotate_at(p1 - 1, deg);
        }
    }

    for after in insert_blank_after {
        plan.insert_blank(after.min(plan.len()), 595.28, 841.89);
    }

    for spec in insert_pdf_specs {
        let (path, range_opt, pos_str) = parse_external_pdf_spec(&spec)?;
        let ext_entries = build_external_entries(&path, range_opt.as_deref(), safe_io, &limits)?;
        let pos = parse_insert_pos(&pos_str, plan.len())?;
        plan.insert_external_pages(pos, ext_entries);
    }

    for spec in replace_pdf_specs {
        let (path, range_opt, target_str) = parse_external_pdf_spec(&spec)?;
        let ext_entries = build_external_entries(&path, range_opt.as_deref(), safe_io, &limits)?;
        let target_range = PageRangeSpec::parse(&target_str, plan.len())?;
        let indices: Vec<usize> = target_range.pages().iter().map(|p| p.as_usize()).collect();
        if !plan.replace_pages(&indices, ext_entries) {
            bail!("failed to replace target pages `{target_str}`");
        }
    }

    for spec in insert_image_specs {
        let (img_str, pos_str) = spec
            .rsplit_once('@')
            .with_context(|| format!("expected IMG_PATH@POS, got `{spec}`"))?;
        let meta = std::fs::metadata(img_str)
            .with_context(|| format!("failed to stat image `{img_str}`"))?;
        if meta.len() > 64 * 1024 * 1024 {
            bail!("image `{img_str}` exceeds 64 MiB safety limit");
        }
        let raw =
            std::fs::read(img_str).with_context(|| format!("failed to read image `{img_str}`"))?;
        let img = decode_image_bounded(&raw, 36_000_000)
            .with_context(|| format!("failed to decode image `{img_str}`"))?;
        let w_pt = (img.width() as f32 * 0.75).clamp(72.0, 1200.0);
        let h_pt = (img.height() as f32 * 0.75).clamp(72.0, 1600.0);
        let pos = parse_insert_pos(pos_str, plan.len())?;
        plan.insert_image(pos, w_pt, h_pt, Arc::from(raw));
    }

    apply_page_plan_rewrite(&doc, &plan, &out, None)?;
    println!("Organized {} page(s) -> {}", plan.len(), out.display());
    Ok(())
}

fn parse_external_pdf_spec(spec: &str) -> Result<(PathBuf, Option<String>, String)> {
    let (src_part, target_part) = spec
        .rsplit_once('@')
        .with_context(|| format!("expected OTHER.pdf[:RANGE]@POS, got `{spec}`"))?;
    if !Path::new(src_part).is_file()
        && let Some((path_part, range_part)) = src_part.rsplit_once(':')
        && !path_part.is_empty()
        && Path::new(path_part).is_file()
        && !range_part.trim().is_empty()
        && range_part
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '-' | ',' | ' '))
    {
        return Ok((
            PathBuf::from(path_part),
            Some(range_part.to_owned()),
            target_part.to_owned(),
        ));
    }
    Ok((PathBuf::from(src_part), None, target_part.to_owned()))
}

fn build_external_entries(
    path: &Path,
    range_opt: Option<&str>,
    safe_io: bool,
    limits: &ResourceLimits,
) -> Result<Vec<PagePlanEntry>> {
    let ext_doc = open_pdf(path, "", safe_io, limits)?;
    let ext_total = ext_doc.page_count();
    let pages: Vec<PageIndex> = if let Some(expr) = range_opt {
        PageRangeSpec::parse(expr, ext_total)?.pages().to_vec()
    } else {
        (0..ext_total).map(|i| PageIndex(i as u32)).collect()
    };
    Ok(pages
        .into_iter()
        .map(|p| {
            let (w, h) = ext_doc
                .page_metrics(p)
                .map_or((595.28, 841.89), |m| (m.width_pt, m.height_pt));
            PagePlanEntry::ExternalPdfPage {
                source_path: path.to_path_buf(),
                source_page: p,
                width_pt: w,
                height_pt: h,
                extra_rotation: Rotation::Deg0,
                crop_override: None,
            }
        })
        .collect())
}

fn parse_insert_pos(raw: &str, plan_len: usize) -> Result<usize> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("end") {
        return Ok(plan_len);
    }
    if trimmed.eq_ignore_ascii_case("start") {
        return Ok(0);
    }
    let pos1: usize = trimmed.parse().with_context(|| {
        format!(
            "invalid insert position `{raw}` (use 1..={}, `start`, or `end`)",
            plan_len + 1
        )
    })?;
    if pos1 == 0 || pos1 > plan_len + 1 {
        bail!("insert position {pos1} out of range 1..={}", plan_len + 1);
    }
    Ok(pos1 - 1)
}
