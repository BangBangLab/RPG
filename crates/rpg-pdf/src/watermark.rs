//! Pure-Rust O(1) incremental vector watermark overlay writer.
//!
//! Appends a crisp rotated text watermark via an isolated `q ... Q` content stream
//! and `ExtGState` transparency dictionary without rewriting the base PDF.

use crate::document::PdfDocument;
use crate::error::PdfError;
use crate::incremental::{IncrementalWriter, PdfObj, clone_hayro_dict_entries};
use crate::pdf_util::{add_helvetica_font, pdf_ascii_literal, set_dict_key};
use hayro_syntax::object::{Array, Dict, MaybeRef};
use rpg_io::{FileStamp, atomic_append_copy};
use rpg_model::{PageIndex, PageRangeSpec, WatermarkSpec};
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::Path;

const WM_FONT_KEY: &str = "RpgWmF0";
const WM_GS_KEY: &str = "RpgWmGs0";

/// Build the incremental PDF tail adding a vector text watermark to selected pages.
#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
pub fn build_watermark_incremental_tail(
    doc: &PdfDocument,
    spec: &WatermarkSpec,
) -> Result<Vec<u8>, PdfError> {
    let text = spec.text.trim();
    if text.is_empty() {
        return Err(PdfError::Invalid("watermark text must not be empty".into()));
    }
    if !text.is_ascii() {
        return Err(PdfError::Invalid(
            "watermark text currently requires ASCII characters for Standard-14 vector overlay"
                .into(),
        ));
    }
    if !spec.font_size_pt.is_finite() || spec.font_size_pt <= 0.0 {
        return Err(PdfError::Invalid(
            "watermark font_size_pt must be a finite positive number".into(),
        ));
    }
    if !spec.angle_deg.is_finite() {
        return Err(PdfError::Invalid(
            "watermark angle_deg must be a finite number".into(),
        ));
    }

    let selected_pages: BTreeSet<PageIndex> = match spec.pages.as_deref() {
        Some(expr) if !expr.trim().is_empty() => PageRangeSpec::parse(expr, doc.page_count())
            .map_err(|e| PdfError::Invalid(e.to_string()))?
            .pages()
            .iter()
            .copied()
            .collect(),
        _ => (0..doc.page_count()).map(|i| PageIndex(i as u32)).collect(),
    };
    if selected_pages.is_empty() {
        return Ok(Vec::new());
    }

    let mut writer = IncrementalWriter::for_document(doc)?;
    let font_id = add_helvetica_font(&mut writer);
    let alpha = (f64::from(spec.opacity_percent.clamp(5, 100)) / 100.0).clamp(0.05, 1.0);
    let gs_id = writer.add_object(PdfObj::dict(vec![
        ("Type", PdfObj::name("ExtGState")),
        ("ca", PdfObj::Real(alpha)),
        ("CA", PdfObj::Real(alpha)),
    ]));
    let q_stream_id = writer.add_object(PdfObj::Stream {
        dict: Vec::new(),
        data: b"q\n".to_vec(),
        compress: false,
    });

    let (r, g, b) = parse_hex_rgb(&spec.color_hex);
    let font_size = spec.font_size_pt.clamp(8.0, 144.0);
    let base_angle = spec.angle_deg.clamp(-180.0, 180.0);
    let escaped = pdf_ascii_literal(text);
    // Approximate Helvetica string width (~0.56 em per unescaped character) to center cleanly.
    let est_width = (text.chars().count() as f32) * font_size * 0.56;

    for page in selected_pages {
        let metrics = doc.page_metrics(page)?;
        let Some(raw_page) = doc.syntax().pages().get(page.as_usize()) else {
            continue;
        };
        let Some(page_obj_id) = raw_page.raw().obj_id() else {
            return Err(PdfError::Invalid(format!(
                "page {} dictionary is not an indirect object",
                page.to_number()
            )));
        };

        // Compensate for clockwise page /Rotate so watermark always appears upright to the viewer.
        let eff_angle = base_angle - f32::from(metrics.rotation.degrees());
        let rad = eff_angle.to_radians();
        let cos_a = rad.cos();
        let sin_a = rad.sin();

        let box_rect = metrics.crop_box;
        let cx = (box_rect.x0 + box_rect.x1) * 0.5;
        let cy = (box_rect.y0 + box_rect.y1) * 0.5;
        let dx = -est_width * 0.5;
        let dy = -font_size * 0.35;
        let tx = cx + dx * cos_a - dy * sin_a;
        let ty = cy + dx * sin_a + dy * cos_a;

        let mut ops = String::with_capacity(256);
        let _ = writeln!(ops, "Q\nq");
        let _ = writeln!(ops, "/{WM_GS_KEY} gs");
        let _ = writeln!(ops, "{r:.3} {g:.3} {b:.3} rg");
        let _ = writeln!(ops, "BT");
        let _ = writeln!(ops, "/{WM_FONT_KEY} {font_size:.2} Tf");
        let _ = writeln!(
            ops,
            "{cos_a:.4} {sin_a:.4} {:.4} {cos_a:.4} {tx:.2} {ty:.2} Tm",
            -sin_a
        );
        let _ = writeln!(ops, "({escaped}) Tj");
        let _ = writeln!(ops, "ET\nQ");

        let wm_stream_id = writer.add_object(PdfObj::Stream {
            dict: Vec::new(),
            data: ops.into_bytes(),
            compress: true,
        });

        let mut page_entries = clone_hayro_dict_entries(raw_page.raw());
        patch_contents(&mut page_entries, raw_page.raw(), q_stream_id, wm_stream_id);
        patch_resources(
            &mut page_entries,
            raw_page.raw(),
            raw_page.resources(),
            font_id,
            gs_id,
            &mut writer,
        );
        writer.update_object(
            page_obj_id.obj_number,
            page_obj_id.gen_number as u16,
            PdfObj::Dict(page_entries),
        );
    }

    writer.finish_tail()
}

/// Atomically save a watermarked copy of `doc` via O(1) incremental update.
pub fn apply_watermark_incremental(
    doc: &PdfDocument,
    spec: &WatermarkSpec,
    destination: &Path,
    expected_stamp: Option<FileStamp>,
) -> Result<FileStamp, PdfError> {
    let tail = build_watermark_incremental_tail(doc, spec)?;
    let stamp = atomic_append_copy(doc.backing(), destination, expected_stamp, &tail)?;
    Ok(stamp)
}

fn parse_hex_rgb(hex: &str) -> (f32, f32, f32) {
    let trimmed = hex.trim().trim_start_matches('#');
    if trimmed.len() == 6
        && let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&trimmed[0..2], 16),
            u8::from_str_radix(&trimmed[2..4], 16),
            u8::from_str_radix(&trimmed[4..6], 16),
        )
    {
        return (
            f32::from(r) / 255.0,
            f32::from(g) / 255.0,
            f32::from(b) / 255.0,
        );
    }
    (0.28, 0.33, 0.41)
}

fn patch_contents(
    page_entries: &mut Vec<(Vec<u8>, PdfObj)>,
    raw_page: &Dict<'_>,
    q_stream_id: u32,
    wm_stream_id: u32,
) {
    let mut refs = vec![PdfObj::Ref(q_stream_id, 0)];
    if let Some(orig) = raw_page.get_raw::<hayro_syntax::object::Object<'_>>(b"Contents") {
        match orig {
            MaybeRef::Ref(r) => {
                if let Some(arr) = raw_page.get::<Array<'_>>(b"Contents") {
                    for item in arr.raw_iter() {
                        if let MaybeRef::Ref(item_ref) = item {
                            refs.push(PdfObj::Ref(item_ref.obj_number, item_ref.gen_number as u16));
                        }
                    }
                } else {
                    refs.push(PdfObj::Ref(r.obj_number, r.gen_number as u16));
                }
            }
            MaybeRef::NotRef(hayro_syntax::object::Object::Array(arr)) => {
                for item in arr.raw_iter() {
                    if let MaybeRef::Ref(item_ref) = item {
                        refs.push(PdfObj::Ref(item_ref.obj_number, item_ref.gen_number as u16));
                    }
                }
            }
            MaybeRef::NotRef(_) => {}
        }
    }
    refs.push(PdfObj::Ref(wm_stream_id, 0));
    set_dict_key(page_entries, b"Contents", PdfObj::Array(refs));
}

fn patch_resources(
    page_entries: &mut Vec<(Vec<u8>, PdfObj)>,
    raw_page: &Dict<'_>,
    effective: &hayro_syntax::page::Resources<'_>,
    font_id: u32,
    gs_id: u32,
    writer: &mut IncrementalWriter,
) {
    let mut res_entries = raw_page
        .get::<Dict<'_>>(b"Resources")
        .map(|d| clone_hayro_dict_entries(&d))
        .unwrap_or_default();

    let mut font_entries = clone_hayro_dict_entries(&effective.fonts);
    set_dict_key(
        &mut font_entries,
        WM_FONT_KEY.as_bytes(),
        PdfObj::Ref(font_id, 0),
    );
    let font_dict_id = writer.add_object(PdfObj::Dict(font_entries));
    set_dict_key(&mut res_entries, b"Font", PdfObj::Ref(font_dict_id, 0));

    let mut gs_entries = clone_hayro_dict_entries(&effective.ext_g_states);
    set_dict_key(&mut gs_entries, WM_GS_KEY.as_bytes(), PdfObj::Ref(gs_id, 0));
    let gs_dict_id = writer.add_object(PdfObj::Dict(gs_entries));
    set_dict_key(&mut res_entries, b"ExtGState", PdfObj::Ref(gs_dict_id, 0));

    let copy_if_missing = |res: &mut Vec<(Vec<u8>, PdfObj)>, key: &[u8], dict: &Dict<'_>| {
        if !dict.is_empty() && !res.iter().any(|(k, _)| k.as_slice() == key) {
            res.push((key.to_vec(), PdfObj::Dict(clone_hayro_dict_entries(dict))));
        }
    };
    copy_if_missing(&mut res_entries, b"XObject", &effective.x_objects);
    copy_if_missing(&mut res_entries, b"ColorSpace", &effective.color_spaces);
    copy_if_missing(&mut res_entries, b"Pattern", &effective.patterns);
    copy_if_missing(&mut res_entries, b"Shading", &effective.shadings);
    copy_if_missing(&mut res_entries, b"Properties", &effective.properties);

    let res_obj_id = writer.add_object(PdfObj::Dict(res_entries));
    set_dict_key(page_entries, b"Resources", PdfObj::Ref(res_obj_id, 0));
}
