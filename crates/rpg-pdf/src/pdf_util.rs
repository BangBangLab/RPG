//! Shared internal PDF string, dictionary, rectangle, and vector-operator helpers
//! used across `rpg-pdf` submodules without sideways module coupling.

use crate::error::PdfError;
use crate::incremental::{
    IncrementalWriter, PdfObj, clone_hayro_dict_entries, hayro_object_to_pdf_obj,
};
use hayro_syntax::object::{Array, Dict, MaybeRef, Rect as HayroRect};
use lopdf::{Document as LopdfDoc, Object, ObjectId};
use rpg_model::{PageIndex, PdfRect, Rotation};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io::Cursor;
use std::panic::{AssertUnwindSafe, catch_unwind};

/// Decode a PDF text string (UTF-16BE with BOM, UTF-8 with BOM, or PDFDocEncoding/Latin-1).
pub(crate) fn decode_pdf_text_string(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[hi, lo]| u16::from_be_bytes([hi, lo]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    if let Ok(utf8) = std::str::from_utf8(bytes) {
        return utf8.to_owned();
    }
    bytes.iter().map(|&b| char::from(b)).collect()
}

/// Encode a UTF-8 Rust string as PDF UTF-16BE with BOM (`FE FF ...`).
pub(crate) fn encode_utf16be(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(2 + text.len() * 2);
    bytes.extend_from_slice(&[0xFE, 0xFF]);
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_be_bytes());
    }
    bytes
}

/// Escape ASCII text for a PDF literal string `(...)` used with Standard-14 Type1 fonts.
pub(crate) fn pdf_ascii_literal(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '(' => out.push_str("\\("),
            ')' => out.push_str("\\)"),
            '\\' => out.push_str("\\\\"),
            c if c.is_ascii_graphic() || c == ' ' => out.push(c),
            _ => out.push(' '),
        }
    }
    out
}

/// Escape raw bytes as a valid ISO 32000-1 §7.3.5 PDF name (without leading `/`).
pub(crate) fn pdf_name_escaped(raw: &[u8]) -> String {
    let mut out = String::with_capacity(raw.len());
    for &b in raw {
        let regular = (0x21..=0x7E).contains(&b)
            && !matches!(
                b,
                b'#' | b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
            );
        if regular {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "#{b:02X}");
        }
    }
    out
}

/// Decode an image from bytes while enforcing strict dimension & pixel caps BEFORE allocation.
pub fn decode_image_bounded(
    bytes: &[u8],
    max_pixels: u64,
) -> Result<image::DynamicImage, PdfError> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| PdfError::Invalid(format!("failed to detect image format: {e}")))?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(max_pixels.saturating_mul(8).max(64 * 1024 * 1024));
    reader.limits(limits.clone());

    let (w, h) = reader
        .into_dimensions()
        .map_err(|e| PdfError::Invalid(format!("failed to read image dimensions: {e}")))?;
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > max_pixels {
        return Err(PdfError::Invalid(format!(
            "image dimensions {w}x{h} exceed pixel safety limit ({max_pixels} px)"
        )));
    }

    let mut dec = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| PdfError::Invalid(format!("failed to detect image format: {e}")))?;
    dec.limits(limits);
    dec.decode()
        .map_err(|e| PdfError::Invalid(format!("failed to decode image: {e}")))
}

/// Convert a `hayro_syntax` rectangle into a normalized [`PdfRect`].
pub(crate) fn hayro_rect_to_pdf(r: HayroRect) -> PdfRect {
    PdfRect::new(r.x0 as f32, r.y0 as f32, r.x1 as f32, r.y1 as f32)
}

/// Serialize a [`PdfRect`] into a 4-element PDF `/Rect` or `/CropBox` array.
pub(crate) fn pdf_rect_obj(r: PdfRect) -> PdfObj {
    PdfObj::Array(vec![
        PdfObj::Real(f64::from(r.x0)),
        PdfObj::Real(f64::from(r.y0)),
        PdfObj::Real(f64::from(r.x1)),
        PdfObj::Real(f64::from(r.y1)),
    ])
}

/// Insert or replace `key` inside a mutable PDF dictionary entry vector.
pub(crate) fn set_dict_key(entries: &mut Vec<(Vec<u8>, PdfObj)>, key: &[u8], val: PdfObj) {
    entries.retain(|(k, _)| k.as_slice() != key);
    entries.push((key.to_vec(), val));
}

/// Composable `/Annots` array patcher for `page_patches`.
///
/// Reads already-patched `/Annots` from `page_patches[page]` if another pass
/// (e.g. annotations before form widgets) already modified this page, otherwise
/// seeds from `raw_page`, removes any references whose object numbers are in
/// `remove_obj_nums`, appends `add_refs`, and writes the merged array back.
pub(crate) fn patch_page_annots(
    raw_page: &Dict<'_>,
    page: PageIndex,
    page_patches: &mut BTreeMap<PageIndex, Vec<(Vec<u8>, PdfObj)>>,
    remove_obj_nums: &BTreeSet<u32>,
    add_refs: &[PdfObj],
) {
    let entries = page_patches
        .entry(page)
        .or_insert_with(|| clone_hayro_dict_entries(raw_page));

    let mut refs: Vec<PdfObj> = if let Some((_, PdfObj::Array(existing))) =
        entries.iter().find(|(k, _)| k.as_slice() == b"Annots")
    {
        existing.clone()
    } else {
        let mut seeded = Vec::new();
        if let Some(arr) = raw_page.get::<Array<'_>>(b"Annots") {
            for item in arr.raw_iter() {
                match item {
                    MaybeRef::Ref(r) => seeded.push(PdfObj::Ref(r.obj_number, r.gen_number as u16)),
                    MaybeRef::NotRef(obj) => seeded.push(hayro_object_to_pdf_obj(obj, 0)),
                }
            }
        }
        seeded
    };

    refs.retain(|obj| !matches!(obj, PdfObj::Ref(n, _) if remove_obj_nums.contains(n)));
    refs.extend(add_refs.iter().cloned());
    set_dict_key(entries, b"Annots", PdfObj::Array(refs));
}

/// Allocate a shared Standard-14 Helvetica Type1 font object with WinAnsiEncoding in `writer`.
pub(crate) fn add_helvetica_font(writer: &mut IncrementalWriter) -> u32 {
    writer.add_object(PdfObj::dict(vec![
        ("Type", PdfObj::name("Font")),
        ("Subtype", PdfObj::name("Type1")),
        ("BaseFont", PdfObj::name("Helvetica")),
        ("Encoding", PdfObj::name("WinAnsiEncoding")),
    ]))
}

/// Append a 4-segment cubic Bezier ellipse path centered at `(cx, cy)` with radii `(rx, ry)`
/// followed by paint operator `paint_op` (`"S"`, `"B"`, or `"f"`).
pub(crate) fn append_ellipse_ops(
    ops: &mut String,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    paint_op: &str,
) {
    const K: f32 = 0.552_284_8;
    let _ = writeln!(
        ops,
        "{:.2} {:.2} m {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c \
         {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c \
         {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c \
         {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c {paint_op}",
        cx + rx,
        cy,
        cx + rx,
        cy + ry * K,
        cx + rx * K,
        cy + ry,
        cx,
        cy + ry,
        cx - rx * K,
        cy + ry,
        cx - rx,
        cy + ry * K,
        cx - rx,
        cy,
        cx - rx,
        cy - ry * K,
        cx - rx * K,
        cy - ry,
        cx,
        cy - ry,
        cx + rx * K,
        cy - ry,
        cx + rx,
        cy - ry * K,
        cx + rx,
        cy
    );
}

/// Emit a standard `/Type /XObject /Subtype /Form` appearance stream object.
pub(crate) fn emit_form_xobject(
    writer: &mut IncrementalWriter,
    w: f32,
    h: f32,
    resources: PdfObj,
    data: Vec<u8>,
    compress: bool,
) -> u32 {
    emit_oriented_ap(writer, w, h, Rotation::Deg0, resources, data, compress)
}

/// Emit a Form XObject whose internal drawing space `(disp_w, disp_h)` is upright
/// in display orientation and rotated cleanly via `/Matrix` when the page has `/Rotate`.
pub(crate) fn emit_oriented_ap(
    writer: &mut IncrementalWriter,
    disp_w: f32,
    disp_h: f32,
    rotation: Rotation,
    resources: PdfObj,
    data: Vec<u8>,
    compress: bool,
) -> u32 {
    let matrix = match rotation {
        Rotation::Deg0 => None,
        Rotation::Deg90 => Some([0.0_f64, 1.0, -1.0, 0.0, f64::from(disp_h), 0.0]),
        Rotation::Deg180 => Some([-1.0, 0.0, 0.0, -1.0, f64::from(disp_w), f64::from(disp_h)]),
        Rotation::Deg270 => Some([0.0, -1.0, 1.0, 0.0, 0.0, f64::from(disp_w)]),
    };
    let mut dict = vec![
        (b"Type".to_vec(), PdfObj::name("XObject")),
        (b"Subtype".to_vec(), PdfObj::name("Form")),
        (
            b"BBox".to_vec(),
            PdfObj::Array(vec![
                PdfObj::Int(0),
                PdfObj::Int(0),
                PdfObj::Real(f64::from(disp_w)),
                PdfObj::Real(f64::from(disp_h)),
            ]),
        ),
        (b"Resources".to_vec(), resources),
    ];
    if let Some(m) = matrix {
        dict.push((
            b"Matrix".to_vec(),
            PdfObj::Array(m.into_iter().map(PdfObj::Real).collect()),
        ));
    }
    writer.add_object(PdfObj::Stream {
        dict,
        data,
        compress,
    })
}

/// Walk up `/Parent` chain in `lopdf::Document` to resolve an inherited page attribute.
pub(crate) fn find_inherited_lopdf(
    doc: &LopdfDoc,
    page_id: ObjectId,
    key: &[u8],
) -> Option<Object> {
    let mut cur = Some(page_id);
    for _ in 0..32 {
        let id = cur?;
        let dict = doc.get_dictionary(id).ok()?;
        if let Ok(val) = dict.get(key) {
            return Some(val.clone());
        }
        cur = dict.get(b"Parent").and_then(Object::as_reference).ok();
    }
    None
}

/// Parse a PDF into `lopdf::Document` behind a `catch_unwind` panic firewall.
pub(crate) fn load_lopdf_guarded(bytes: &[u8], context: &str) -> Result<LopdfDoc, PdfError> {
    let parsed = catch_unwind(AssertUnwindSafe(|| LopdfDoc::load_mem(bytes))).map_err(|_| {
        PdfError::Invalid(format!("PDF structural parser panicked during {context}"))
    })?;
    parsed.map_err(|e| PdfError::Invalid(format!("failed to load PDF for {context}: {e}")))
}
