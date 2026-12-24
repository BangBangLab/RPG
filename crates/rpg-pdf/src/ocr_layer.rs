//! Bake OCR results into an existing PDF as an ISO 32000 invisible (`3 Tr`)
//! searchable text layer via O(1) incremental update.
//!
//! Original scanned image streams remain bit-for-bit untouched.

use crate::document::PdfDocument;
use crate::error::PdfError;
use crate::incremental::{IncrementalWriter, PdfObj, clone_hayro_dict_entries};
use crate::pdf_util::set_dict_key;
use hayro_syntax::object::{Array, Dict, MaybeRef};
use rpg_model::{OcrPageResult, PageIndex, PagePoint};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

const OCR_FONT_KEY: &str = "RpgOcrF0";

/// Emit invisible `3 Tr` OCR text layers into an existing [`IncrementalWriter`]
/// and `page_patches` map so OCR layers compose cleanly with annotations and rotations.
pub(crate) fn emit_ocr_layers_into(
    doc: &PdfDocument,
    writer: &mut IncrementalWriter,
    pages: &[OcrPageResult],
    page_patches: &mut BTreeMap<PageIndex, Vec<(Vec<u8>, PdfObj)>>,
) -> Result<(), PdfError> {
    if pages.is_empty() {
        return Ok(());
    }

    // Build shared character -> 16-bit CID table across all OCR pages (CID 1..=65534).
    let mut char_to_cid: HashMap<char, u16> = HashMap::new();
    let mut cid_to_char: BTreeMap<u16, char> = BTreeMap::new();
    let mut next_cid: u16 = 1;

    for result in pages {
        for line in &result.layer.lines {
            for cbox in &line.chars {
                if !char_to_cid.contains_key(&cbox.ch) && next_cid < u16::MAX {
                    char_to_cid.insert(cbox.ch, next_cid);
                    cid_to_char.insert(next_cid, cbox.ch);
                    next_cid = next_cid.saturating_add(1);
                }
            }
        }
    }

    if cid_to_char.is_empty() {
        return Ok(());
    }

    let font_obj_id = emit_invisible_type0_font(writer, &cid_to_char);
    let q_stream_id = writer.add_object(PdfObj::Stream {
        dict: Vec::new(),
        data: b"q\n".to_vec(),
        compress: false,
    });

    for result in pages {
        let metrics = doc.page_metrics(result.page)?;
        let Some(raw_page) = doc.syntax().pages().get(result.page.as_usize()) else {
            return Err(PdfError::PageOutOfRange {
                page: result.page,
                total: doc.page_count(),
            });
        };

        let content_bytes = build_page_ocr_stream(result, &metrics, &char_to_cid);
        if content_bytes.is_empty() {
            continue;
        }
        let ocr_stream_id = writer.add_object(PdfObj::Stream {
            dict: Vec::new(),
            data: content_bytes,
            compress: true,
        });

        let page_entries = page_patches
            .entry(result.page)
            .or_insert_with(|| clone_hayro_dict_entries(raw_page.raw()));
        patch_contents_entry(page_entries, raw_page.raw(), q_stream_id, ocr_stream_id);
        patch_resources_entry(
            page_entries,
            raw_page.raw(),
            raw_page.resources(),
            font_obj_id,
            writer,
        );
    }

    Ok(())
}

fn emit_invisible_type0_font(
    writer: &mut IncrementalWriter,
    cid_to_char: &BTreeMap<u16, char>,
) -> u32 {
    let cmap_bytes = build_tounicode_cmap(cid_to_char);
    let tounicode_id = writer.add_object(PdfObj::Stream {
        dict: Vec::new(),
        data: cmap_bytes,
        compress: true,
    });

    let descriptor_id = writer.add_object(PdfObj::dict(vec![
        ("Type", PdfObj::name("FontDescriptor")),
        ("FontName", PdfObj::name("RpgOcrInvisible")),
        ("Flags", PdfObj::Int(32)),
        (
            "FontBBox",
            PdfObj::Array(vec![
                PdfObj::Int(0),
                PdfObj::Int(-200),
                PdfObj::Int(1000),
                PdfObj::Int(1000),
            ]),
        ),
        ("ItalicAngle", PdfObj::Int(0)),
        ("Ascent", PdfObj::Int(880)),
        ("Descent", PdfObj::Int(-120)),
        ("CapHeight", PdfObj::Int(720)),
        ("StemV", PdfObj::Int(80)),
    ]));

    let cid_font_id = writer.add_object(PdfObj::dict(vec![
        ("Type", PdfObj::name("Font")),
        ("Subtype", PdfObj::name("CIDFontType2")),
        ("BaseFont", PdfObj::name("RpgOcrInvisible")),
        (
            "CIDSystemInfo",
            PdfObj::dict(vec![
                ("Registry", PdfObj::String(b"Adobe".to_vec())),
                ("Ordering", PdfObj::String(b"Identity".to_vec())),
                ("Supplement", PdfObj::Int(0)),
            ]),
        ),
        ("FontDescriptor", PdfObj::Ref(descriptor_id, 0)),
        ("DW", PdfObj::Int(1000)),
    ]));

    writer.add_object(PdfObj::dict(vec![
        ("Type", PdfObj::name("Font")),
        ("Subtype", PdfObj::name("Type0")),
        ("BaseFont", PdfObj::name("RpgOcrInvisible")),
        ("Encoding", PdfObj::name("Identity-H")),
        (
            "DescendantFonts",
            PdfObj::Array(vec![PdfObj::Ref(cid_font_id, 0)]),
        ),
        ("ToUnicode", PdfObj::Ref(tounicode_id, 0)),
    ]))
}

fn build_tounicode_cmap(cid_to_char: &BTreeMap<u16, char>) -> Vec<u8> {
    let mut s = String::from(
        "/CIDInit /ProcSet findresource begin\n\
         12 dict begin\n\
         begincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
         /CMapName /RpgOcr-UCS def\n\
         /CMapType 2 def\n\
         1 begincodespacerange\n\
         <0001> <FFFF>\n\
         endcodespacerange\n",
    );

    let pairs: Vec<(u16, char)> = cid_to_char.iter().map(|(&cid, &ch)| (cid, ch)).collect();
    // PDF CMap spec limits each `beginbfchar` block to at most 100 entries.
    for chunk in pairs.chunks(100) {
        let _ = writeln!(s, "{} beginbfchar", chunk.len());
        for &(cid, ch) in chunk {
            let mut utf16 = [0u16; 2];
            let encoded = ch.encode_utf16(&mut utf16);
            let _ = write!(s, "<{cid:04X}> <");
            for &unit in encoded.iter() {
                let _ = write!(s, "{unit:04X}");
            }
            s.push_str(">\n");
        }
        s.push_str("endbfchar\n");
    }

    s.push_str(
        "endcmap\n\
         CMapName currentdict /CMap defineresource pop\n\
         end\n\
         end\n",
    );
    s.into_bytes()
}

fn build_page_ocr_stream(
    result: &OcrPageResult,
    metrics: &rpg_model::PageMetrics,
    char_to_cid: &HashMap<char, u16>,
) -> Vec<u8> {
    let tf = metrics.transform();
    let mut out = String::from("Q\nq\nBT\n3 Tr\n");
    let _ = writeln!(out, "/{OCR_FONT_KEY} 1 Tf");

    let mut emitted_any = false;
    for line in &result.layer.lines {
        for cbox in &line.chars {
            let Some(&cid) = char_to_cid.get(&cbox.ch) else {
                continue;
            };
            let w = cbox.rect.width().max(1.0);
            let h = cbox.rect.height().max(2.0);
            // Position each character's baseline along the bottom edge of its box in display space,
            // then map origin and basis vectors back into unrotated PDF user space.
            let bl = tf.page_to_pdf(PagePoint::new(cbox.rect.x0, cbox.rect.y1));
            let br = tf.page_to_pdf(PagePoint::new(cbox.rect.x1, cbox.rect.y1));
            let tl = tf.page_to_pdf(PagePoint::new(cbox.rect.x0, cbox.rect.y0));

            let ax = br.x - bl.x;
            let ay = br.y - bl.y;
            let cx = tl.x - bl.x;
            let cy = tl.y - bl.y;
            let (a, b, c, d, e, f) = if ax.hypot(ay) < 0.1 || cx.hypot(cy) < 0.1 {
                (w, 0.0, 0.0, h, bl.x, bl.y)
            } else {
                (ax, ay, cx, cy, bl.x, bl.y)
            };
            let _ = writeln!(
                out,
                "{a:.3} {b:.3} {c:.3} {d:.3} {e:.3} {f:.3} Tm <{cid:04X}> Tj"
            );
            emitted_any = true;
        }
    }

    if !emitted_any {
        return Vec::new();
    }
    out.push_str("ET\nQ\n");
    out.into_bytes()
}

fn patch_contents_entry(
    page_entries: &mut Vec<(Vec<u8>, PdfObj)>,
    raw_page: &Dict<'_>,
    q_stream_id: u32,
    ocr_stream_id: u32,
) {
    let mut refs = vec![PdfObj::Ref(q_stream_id, 0)];
    if let Some(orig) = raw_page.get_raw::<hayro_syntax::object::Object<'_>>(b"Contents") {
        match orig {
            MaybeRef::Ref(r) => {
                // Reference may point to a single Stream or an indirect Array of Streams.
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
    refs.push(PdfObj::Ref(ocr_stream_id, 0));

    set_dict_key(page_entries, b"Contents", PdfObj::Array(refs));
}

fn patch_resources_entry(
    page_entries: &mut Vec<(Vec<u8>, PdfObj)>,
    raw_page: &Dict<'_>,
    effective_resources: &hayro_syntax::page::Resources<'_>,
    font_obj_id: u32,
    writer: &mut IncrementalWriter,
) {
    let mut res_entries = raw_page
        .get::<Dict<'_>>(b"Resources")
        .map(|d| clone_hayro_dict_entries(&d))
        .unwrap_or_default();

    let mut font_entries = clone_hayro_dict_entries(&effective_resources.fonts);
    set_dict_key(
        &mut font_entries,
        OCR_FONT_KEY.as_bytes(),
        PdfObj::Ref(font_obj_id, 0),
    );

    let font_dict_id = writer.add_object(PdfObj::Dict(font_entries));
    set_dict_key(&mut res_entries, b"Font", PdfObj::Ref(font_dict_id, 0));

    // Preserve inherited non-Font resource dictionaries when page had no local /Resources.
    let copy_if_missing = |res: &mut Vec<(Vec<u8>, PdfObj)>, key: &[u8], dict: &Dict<'_>| {
        if !dict.is_empty() && !res.iter().any(|(k, _)| k.as_slice() == key) {
            res.push((key.to_vec(), PdfObj::Dict(clone_hayro_dict_entries(dict))));
        }
    };
    copy_if_missing(&mut res_entries, b"XObject", &effective_resources.x_objects);
    copy_if_missing(
        &mut res_entries,
        b"ExtGState",
        &effective_resources.ext_g_states,
    );
    copy_if_missing(
        &mut res_entries,
        b"ColorSpace",
        &effective_resources.color_spaces,
    );
    copy_if_missing(&mut res_entries, b"Pattern", &effective_resources.patterns);
    copy_if_missing(&mut res_entries, b"Shading", &effective_resources.shadings);
    copy_if_missing(
        &mut res_entries,
        b"Properties",
        &effective_resources.properties,
    );

    let res_obj_id = writer.add_object(PdfObj::Dict(res_entries));
    set_dict_key(page_entries, b"Resources", PdfObj::Ref(res_obj_id, 0));
}
