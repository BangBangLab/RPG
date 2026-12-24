//! Incremental PDF Type0 (`Identity-H` + `/ToUnicode`) subset font emission
//! for [`crate::ap_font`].

use crate::ap_font::EmbeddedApFont;
use crate::content_edit::font_subset::{PreparedFontSubset, SubsetBuildSpec, build_font_subset};
use crate::incremental::{IncrementalWriter, PdfObj};
use rpg_io::{FontRole, shared_font_face};
use rpg_model::TextFontFamily;
use std::collections::BTreeSet;

pub(crate) fn try_embed_role(
    writer: &mut IncrementalWriter,
    role: FontRole,
    res_name: &'static str,
    cjk: bool,
    chars: &BTreeSet<char>,
) -> Option<EmbeddedApFont> {
    let (bytes, face_index) = shared_font_face(role)?;
    let prep = build_font_subset(&SubsetBuildSpec {
        raw_font: bytes.as_slice(),
        face_index,
        res_name,
        family: TextFontFamily::Sans,
        bold: false,
        italic: false,
        cjk,
        chars,
    })?;
    if prep.char_to_gid.is_empty() {
        return None;
    }
    let char_to_gid = prep.char_to_gid.clone();
    let gid_widths = prep.gid_widths.clone();
    let font_obj_id = emit_prepared_subset_incremental(writer, prep);
    Some(EmbeddedApFont {
        font_obj_id,
        res_name,
        char_to_gid,
        gid_widths,
    })
}

fn emit_prepared_subset_incremental(
    writer: &mut IncrementalWriter,
    prep: PreparedFontSubset,
) -> u32 {
    let width_runs = prep.contiguous_width_runs();
    let font_file_id = writer.add_object(PdfObj::Stream {
        dict: if prep.is_truetype {
            vec![(
                b"Length1".to_vec(),
                PdfObj::Int(prep.font_stream_bytes.len() as i64),
            )]
        } else {
            vec![(b"Subtype".to_vec(), PdfObj::name("CIDFontType0C"))]
        },
        data: prep.font_stream_bytes,
        compress: true,
    });
    let file_key = if prep.is_truetype {
        "FontFile2"
    } else {
        "FontFile3"
    };
    let desc_id = writer.add_object(PdfObj::dict(vec![
        ("Type", PdfObj::name("FontDescriptor")),
        ("FontName", PdfObj::name(&prep.ps_name)),
        ("Flags", PdfObj::Int(prep.flags)),
        (
            "FontBBox",
            PdfObj::Array(prep.bbox.into_iter().map(PdfObj::Int).collect()),
        ),
        ("ItalicAngle", PdfObj::Int(prep.italic_angle)),
        ("Ascent", PdfObj::Int(prep.ascent)),
        ("Descent", PdfObj::Int(prep.descent)),
        ("CapHeight", PdfObj::Int(prep.cap_height)),
        ("StemV", PdfObj::Int(prep.stem_v)),
        ("FontWeight", PdfObj::Int(prep.font_weight)),
        (file_key, PdfObj::Ref(font_file_id, 0)),
    ]));

    let mut w_arr = Vec::new();
    for (start_gid, widths) in width_runs {
        w_arr.push(PdfObj::Int(i64::from(start_gid)));
        w_arr.push(PdfObj::Array(widths.into_iter().map(PdfObj::Int).collect()));
    }

    let mut cid_entries = vec![
        (b"Type".to_vec(), PdfObj::name("Font")),
        (
            b"Subtype".to_vec(),
            PdfObj::name(if prep.is_truetype {
                "CIDFontType2"
            } else {
                "CIDFontType0"
            }),
        ),
        (b"BaseFont".to_vec(), PdfObj::name(&prep.ps_name)),
        (
            b"CIDSystemInfo".to_vec(),
            PdfObj::dict(vec![
                ("Registry", PdfObj::String(b"Adobe".to_vec())),
                ("Ordering", PdfObj::String(b"Identity".to_vec())),
                ("Supplement", PdfObj::Int(0)),
            ]),
        ),
        (b"FontDescriptor".to_vec(), PdfObj::Ref(desc_id, 0)),
        (b"DW".to_vec(), PdfObj::Int(1000)),
        (b"W".to_vec(), PdfObj::Array(w_arr)),
    ];
    if prep.is_truetype {
        cid_entries.push((b"CIDToGIDMap".to_vec(), PdfObj::name("Identity")));
    }
    let cid_id = writer.add_object(PdfObj::Dict(cid_entries));

    let cmap_id = writer.add_object(PdfObj::Stream {
        dict: Vec::new(),
        data: prep.tounicode_cmap,
        compress: true,
    });

    writer.add_object(PdfObj::dict(vec![
        ("Type", PdfObj::name("Font")),
        ("Subtype", PdfObj::name("Type0")),
        ("BaseFont", PdfObj::name(&prep.ps_name)),
        ("Encoding", PdfObj::name("Identity-H")),
        (
            "DescendantFonts",
            PdfObj::Array(vec![PdfObj::Ref(cid_id, 0)]),
        ),
        ("ToUnicode", PdfObj::Ref(cmap_id, 0)),
    ]))
}
