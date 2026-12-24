//! Synthetic styled PDF fixtures for offscreen UI harness and visual-review tests.

use lopdf::{Document as LopdfDoc, Object, Stream, StringFormat, dictionary};

pub(super) fn build_styled_multipage_pdf(pages: usize) -> Vec<u8> {
    let mut doc = LopdfDoc::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font_regular = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let font_bold = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica-Bold",
    });

    let palette = [
        (0.14, 0.36, 0.72),
        (0.12, 0.52, 0.42),
        (0.56, 0.24, 0.52),
        (0.76, 0.38, 0.12),
        (0.20, 0.32, 0.48),
        (0.58, 0.16, 0.22),
    ];

    let mut kids = Vec::with_capacity(pages);
    let mut page_ids = Vec::with_capacity(pages);
    for i in 0..pages {
        let (r, g, b) = palette[i % palette.len()];
        let marker = if i == pages - 1 {
            "FINAL-NEEDLE-TOKEN"
        } else {
            "Performance & Security Specification"
        };
        let content = format!(
            "q {r:.2} {g:.2} {b:.2} rg 0 772 595 70 re f Q \
             BT /F2 20 Tf 1 1 1 rg 48 798 Td (RPG Milestone 2 Technical Brief - Section {}) Tj ET \
             BT /F2 15 Tf 0.12 0.14 0.18 rg 48 726 Td (1. Architecture Overview - {marker}) Tj ET \
             BT /F1 12 Tf 0.18 0.20 0.24 rg 48 696 Td (RPG opens multi-hundred-megabyte PDFs in under 10 ms via hybrid mmap I/O.) Tj \
             0 -22 Td (Annotations carry ISO 32000 appearance streams and commit via O(1) incremental append.) Tj \
             0 -22 Td (True redaction strips underlying text operators and scrubs embedded image pixels.) Tj \
             0 -34 Td (Confidential Identifier: SSN-492-88-1024   Budget Code: PROJ-ORION-99) Tj \
             0 -26 Td (Review Status: Pending Final Sign-off by Core Engineering Lead.) Tj ET \
             q 0.85 0.88 0.92 RG 1 w 48 530 499 1 re S Q \
             BT /F2 13 Tf 0.16 0.24 0.38 rg 48 498 Td (2. Benchmark Summary & Offline Streaming OCR) Tj ET \
             BT /F1 11 Tf 0.22 0.24 0.28 rg 48 472 Td (2,000-page 256 MiB PDF: Open 5.2 ms | Random Jump p95 0.96 ms | Tile p95 0.98 ms) Tj \
             0 -20 Td (Offline PP-OCRv6 latency: 358 ms/page with invisible 3 Tr searchable layer.) Tj ET",
            i + 1
        );
        let content_id = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => dictionary! {
                "Font" => dictionary! { "F1" => font_regular, "F2" => font_bold }
            },
            "Contents" => content_id,
        });
        page_ids.push(page_id);
        kids.push(page_id.into());
    }

    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => pages as i64,
        }),
    );

    let outlines_id = doc.new_object_id();
    let mut item_ids = Vec::new();
    for (i, &pid) in page_ids.iter().take(4).enumerate() {
        let title = format!("Section {} - Technical Overview", i + 1);
        let id = doc.add_object(dictionary! {
            "Title" => Object::String(title.into_bytes(), StringFormat::Literal),
            "Parent" => outlines_id,
            "Dest" => vec![pid.into(), Object::Name(b"Fit".to_vec())],
        });
        item_ids.push(id);
    }
    for i in 0..item_ids.len() {
        if let Ok(Object::Dictionary(d)) = doc.get_object_mut(item_ids[i]) {
            if i > 0 {
                d.set("Prev", item_ids[i - 1]);
            }
            if i + 1 < item_ids.len() {
                d.set("Next", item_ids[i + 1]);
            }
        }
    }
    if let (Some(&first), Some(&last)) = (item_ids.first(), item_ids.last()) {
        doc.objects.insert(
            outlines_id,
            Object::Dictionary(dictionary! {
                "Type" => "Outlines",
                "First" => first,
                "Last" => last,
                "Count" => item_ids.len() as i64,
            }),
        );
    }

    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
        "Outlines" => outlines_id,
    });
    doc.trailer.set("Root", catalog_id);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    bytes
}

pub(super) fn build_styled_acroform_pdf() -> Vec<u8> {
    let mut doc = LopdfDoc::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font_regular = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let font_bold = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica-Bold",
    });
    let page_id = doc.new_object_id();

    let name_w = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "FT" => "Tx",
        "T" => Object::String(b"FullName".to_vec(), StringFormat::Literal),
        "TU" => Object::String(b"Applicant Full Name".to_vec(), StringFormat::Literal),
        "V" => Object::String(b"Ada Lovelace".to_vec(), StringFormat::Literal),
        "Rect" => vec![200.into(), 656.into(), 480.into(), 684.into()],
        "P" => page_id,
    });
    let email_w = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "FT" => "Tx",
        "T" => Object::String(b"WorkEmail".to_vec(), StringFormat::Literal),
        "TU" => Object::String(b"Contact Email".to_vec(), StringFormat::Literal),
        "V" => Object::String(b"ada@analytical-engine.org".to_vec(), StringFormat::Literal),
        "Rect" => vec![200.into(), 604.into(), 480.into(), 632.into()],
        "P" => page_id,
    });
    let agree_w = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "FT" => "Btn",
        "T" => Object::String(b"AgreeTerms".to_vec(), StringFormat::Literal),
        "V" => "Yes",
        "AS" => "Yes",
        "Rect" => vec![200.into(), 552.into(), 222.into(), 574.into()],
        "P" => page_id,
    });

    let radio_parent = doc.new_object_id();
    let radio_std = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "Parent" => radio_parent,
        "AS" => "Off",
        "AP" => dictionary! { "N" => dictionary! { "Standard" => Object::Null, "Off" => Object::Null } },
        "Rect" => vec![200.into(), 496.into(), 220.into(), 516.into()],
        "P" => page_id,
    });
    let radio_pro = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "Parent" => radio_parent,
        "AS" => "Enterprise",
        "AP" => dictionary! { "N" => dictionary! { "Enterprise" => Object::Null, "Off" => Object::Null } },
        "Rect" => vec![330.into(), 496.into(), 350.into(), 516.into()],
        "P" => page_id,
    });
    doc.objects.insert(
        radio_parent,
        Object::Dictionary(dictionary! {
            "FT" => "Btn",
            "Ff" => (1i64 << 15),
            "T" => Object::String(b"LicenseTier".to_vec(), StringFormat::Literal),
            "V" => "Enterprise",
            "Kids" => vec![radio_std.into(), radio_pro.into()],
        }),
    );

    let region_w = doc.add_object(dictionary! {
        "Type" => "Annot",
        "Subtype" => "Widget",
        "FT" => "Ch",
        "Ff" => (1i64 << 17),
        "T" => Object::String(b"DeploymentRegion".to_vec(), StringFormat::Literal),
        "Opt" => vec![
            Object::String(b"APAC (Shanghai)".to_vec(), StringFormat::Literal),
            Object::String(b"EMEA (Frankfurt)".to_vec(), StringFormat::Literal),
            Object::String(b"AMER (Oregon)".to_vec(), StringFormat::Literal),
        ],
        "V" => Object::String(b"APAC (Shanghai)".to_vec(), StringFormat::Literal),
        "Rect" => vec![200.into(), 436.into(), 410.into(), 466.into()],
        "P" => page_id,
    });

    let stream_src = "\
        q 0.11 0.34 0.68 rg 0 760 595 82 re f Q \
        BT /F2 20 Tf 1 1 1 rg 48 792 Td (RPG Enterprise Deployment Application Form) Tj ET \
        BT /F1 11 Tf 0.85 0.90 0.98 rg 48 772 Td (Interactive ISO 32000 AcroForm - Fill directly and save with O(1) incremental update) Tj ET \
        q 0.95 0.96 0.98 rg 40 390 515 330 re f 0.80 0.84 0.90 RG 1 w 40 390 515 330 re S Q \
        BT /F2 12 Tf 0.14 0.18 0.24 rg \
          64 666 Td (Applicant Full Name:) Tj \
          0 -52 Td (Work Email Address:) Tj \
          0 -52 Td (Compliance Policy:) Tj \
          0 -56 Td (License Tier:) Tj \
          0 -58 Td (Primary Region:) Tj \
        ET \
        BT /F1 11 Tf 0.22 0.26 0.32 rg \
          1 0 0 1 232 558 Tm (I confirm offline-first security & data handling requirements) Tj \
          1 0 0 1 228 502 Tm (Standard) Tj \
          1 0 0 1 358 502 Tm (Enterprise) Tj \
        ET";
    let content_id = doc.add_object(Stream::new(dictionary! {}, stream_src.as_bytes().to_vec()));

    doc.objects.insert(
        page_id,
        Object::Dictionary(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => dictionary! {
                "Font" => dictionary! { "F1" => font_regular, "F2" => font_bold }
            },
            "Contents" => content_id,
            "Annots" => vec![
                name_w.into(),
                email_w.into(),
                agree_w.into(),
                radio_std.into(),
                radio_pro.into(),
                region_w.into(),
            ],
        }),
    );
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![page_id.into()],
            "Count" => 1,
        }),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
        "AcroForm" => dictionary! {
            "Fields" => vec![
                name_w.into(),
                email_w.into(),
                agree_w.into(),
                radio_parent.into(),
                region_w.into(),
            ],
            "DR" => dictionary! { "Font" => dictionary! { "Helv" => font_regular } },
        },
    });
    doc.trailer.set("Root", catalog_id);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    bytes
}
