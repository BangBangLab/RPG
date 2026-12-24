//! Reproducible synthetic huge-PDF & offline OCR benchmark runner (`rpg-cli bench`).

use anyhow::{Result, bail};
use rpg_io::{OpenPolicy, ResourceLocator};
use rpg_model::{
    DocRevision, JobToken, OcrConfig, PageIndex, PixelRect, ResourceLimits, SearchOptions,
};
use rpg_ocr::{OcrEngine, recognize_pages_pipelined};
use rpg_pdf::{PdfDocument, bake_ocr_layers};
use rpg_render::{
    DEFAULT_TILE_SIZE, RenderTheme, TileGrid, TileKey, rasterize_page, rasterize_tile,
};
use rpg_text::{TextIndex, extract_page_text};
use std::fmt::Write as _;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

struct BenchOpts {
    pages: usize,
    target_mib: usize,
    ocr_pages: usize,
    policy: OpenPolicy,
}

fn parse_bench_opts(args: &[String]) -> Result<BenchOpts> {
    let mut opts = BenchOpts {
        pages: 2000,
        target_mib: 128,
        ocr_pages: 2,
        policy: OpenPolicy::Auto,
    };
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--pages" => {
                i += 1;
                opts.pages = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(2000);
            }
            "--target-mib" => {
                i += 1;
                opts.target_mib = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(128);
            }
            "--ocr-pages" => {
                i += 1;
                opts.ocr_pages = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(2);
            }
            "--safe-io" => opts.policy = OpenPolicy::SafePaged,
            other => bail!("unknown bench option `{other}`"),
        }
        i += 1;
    }
    Ok(opts)
}

pub(crate) fn cmd_bench(args: &[String]) -> Result<()> {
    let opts = parse_bench_opts(args)?;
    let tmp = tempfile::tempdir()?;
    let pdf_path = tmp.path().join("synthetic-huge.pdf");
    let t_gen = Instant::now();
    generate_synthetic_pdf(&pdf_path, opts.pages.max(10), opts.target_mib)?;
    let actual_size = std::fs::metadata(&pdf_path)?.len();
    println!(
        "Generated synthetic PDF: {} pages, {:.2} MiB in {:.2} ms",
        opts.pages,
        actual_size as f64 / (1024.0 * 1024.0),
        t_gen.elapsed().as_secs_f64() * 1000.0
    );

    let limits = ResourceLimits::default();
    let t_open = Instant::now();
    let doc = Arc::new(PdfDocument::open(&pdf_path, "", opts.policy, &limits)?);
    let open_ms = t_open.elapsed().as_secs_f64() * 1000.0;

    let t_first = Instant::now();
    let _first = rasterize_page(&doc, PageIndex(0), 1.5, RenderTheme::Normal, true, &limits)?;
    let first_ms = t_first.elapsed().as_secs_f64() * 1000.0;

    let jump_samples = bench_random_jumps(&doc, &limits)?;
    let tile_samples = bench_zoomed_tiles(&doc, &limits)?;

    let t_txt = Instant::now();
    let last_idx = PageIndex((doc.page_count() - 1) as u32);
    let last_layer = extract_page_text(&doc, last_idx)?;
    let text_page_ms = t_txt.elapsed().as_secs_f64() * 1000.0;

    let index = TextIndex::new(&doc, &limits);
    let t_search = Instant::now();
    let search_res = index.search_document(
        "RPG-BENCH-SENTINEL",
        SearchOptions::default(),
        &JobToken::new(),
    )?;
    let search_ms = t_search.elapsed().as_secs_f64() * 1000.0;

    println!("\n--- RPG Huge-PDF Benchmark Report ---");
    println!("IO Backing Mode:         {:?}", doc.backing_mode());
    println!("Open Latency:            {open_ms:.2} ms");
    println!("First Page Render (1.5x):{first_ms:.2} ms");
    println!(
        "Random Jump Render (50): p50={:.2} ms, p95={:.2} ms",
        percentile(&jump_samples, 0.50),
        percentile(&jump_samples, 0.95)
    );
    println!(
        "400% Zoom 512px Tile:    p50={:.2} ms, p95={:.2} ms ({} tiles)",
        percentile(&tile_samples, 0.50),
        percentile(&tile_samples, 0.95),
        tile_samples.len()
    );
    println!(
        "Single-Page Text Extract:{text_page_ms:.2} ms ({} chars on last page)",
        last_layer.non_whitespace_chars()
    );
    println!(
        "Full-Doc Search ({}p):  {search_ms:.2} ms ({} hit(s))",
        doc.page_count(),
        search_res.hits.len()
    );

    if opts.ocr_pages > 0 {
        bench_ocr(&doc, opts.ocr_pages, actual_size, tmp.path(), limits)?;
    }

    if let Some((rss_mib, hwm_mib)) = read_linux_rss_mib() {
        println!("Process Memory (Linux):  VmRSS={rss_mib:.1} MiB, Peak VmHWM={hwm_mib:.1} MiB");
    }

    Ok(())
}

fn bench_random_jumps(doc: &PdfDocument, limits: &ResourceLimits) -> Result<Vec<f64>> {
    let mut jump_samples = Vec::with_capacity(50);
    let mut seed: u64 = 0x5EED_CAFE_1234_5678;
    for _ in 0..50 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let p = ((seed >> 33) as usize) % doc.page_count();
        let t = Instant::now();
        let _ = rasterize_page(
            doc,
            PageIndex(p as u32),
            1.25,
            RenderTheme::Normal,
            true,
            limits,
        )?;
        jump_samples.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    Ok(jump_samples)
}

fn bench_zoomed_tiles(doc: &PdfDocument, limits: &ResourceLimits) -> Result<Vec<f64>> {
    let metrics0 = doc.page_metrics(PageIndex(0))?;
    let zoom_scale = 4.0f32;
    let grid = TileGrid::for_page(
        metrics0.width_pt,
        metrics0.height_pt,
        zoom_scale,
        DEFAULT_TILE_SIZE,
    );
    let vis = grid.visible_tiles(PixelRect {
        x: 200,
        y: 200,
        width: 1024,
        height: 768,
    });
    let mut tile_samples = Vec::with_capacity(vis.len());
    for (tx, ty, rect) in vis {
        let key = TileKey {
            doc_id: doc.doc_id(),
            revision: DocRevision(0),
            page: PageIndex(0),
            scale_milli: TileKey::quantize_scale(zoom_scale),
            tile_x: tx,
            tile_y: ty,
            tile_size: grid.tile_size,
            theme: RenderTheme::Normal,
            include_annotations: true,
        };
        let t = Instant::now();
        let _ = rasterize_tile(doc, key, rect, limits)?;
        tile_samples.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    Ok(tile_samples)
}

fn bench_ocr(
    doc: &Arc<PdfDocument>,
    ocr_pages: usize,
    actual_size: u64,
    tmp_dir: &Path,
    limits: ResourceLimits,
) -> Result<()> {
    let locator = ResourceLocator::new();
    match OcrEngine::load(OcrConfig::default(), &locator) {
        Ok(engine) => {
            let engine = Arc::new(engine);
            let targets: Vec<PageIndex> = (0..ocr_pages.min(doc.page_count()))
                .map(|i| PageIndex(i as u32))
                .collect();
            let t_ocr = Instant::now();
            let results = recognize_pages_pipelined(
                engine,
                Arc::clone(doc),
                &targets,
                limits,
                &JobToken::new(),
                |_| {},
            )?;
            let ocr_ms = t_ocr.elapsed().as_secs_f64() * 1000.0;
            let out_pdf = tmp_dir.join("searchable-out.pdf");
            let t_inc = Instant::now();
            bake_ocr_layers(doc, &results, &out_pdf, None)?;
            let inc_ms = t_inc.elapsed().as_secs_f64() * 1000.0;
            let delta_bytes = std::fs::metadata(&out_pdf)?
                .len()
                .saturating_sub(actual_size);
            println!(
                "Offline OCR ({}p):       {ocr_ms:.2} ms ({:.2} ms/page)",
                results.len(),
                ocr_ms / results.len().max(1) as f64
            );
            println!(
                "O(1) Incremental Save:   {inc_ms:.2} ms (+{delta_bytes} bytes delta over {:.1} MiB base)",
                actual_size as f64 / (1024.0 * 1024.0)
            );
        }
        Err(err) => {
            println!("Offline OCR Benchmark:   skipped ({err})");
        }
    }
    Ok(())
}

/// Fast pure-Rust valid PDF 1.4 generator with `pages` pages and optional valid padding streams
/// so we can benchmark real multi-hundred-MiB / multi-thousand-page PDFs reproducibly.
fn generate_synthetic_pdf(path: &Path, pages: usize, target_mib: usize) -> Result<()> {
    let mut w = BufWriter::with_capacity(1024 * 1024, File::create(path)?);
    let mut offsets: Vec<u64> = Vec::new();
    let mut pos: u64 = 0;

    let write_bytes = |w: &mut BufWriter<File>, pos: &mut u64, bytes: &[u8]| -> Result<()> {
        w.write_all(bytes)?;
        *pos += bytes.len() as u64;
        Ok(())
    };

    write_bytes(&mut w, &mut pos, b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n")?;

    // Object numbering:
    // 1 = Catalog, 2 = Pages root, 3 = Standard Helvetica Font
    // For each page i in 0..pages:
    //   page_obj    = 4 + 2*i
    //   content_obj = 5 + 2*i
    // Optional padding stream objects follow after 4 + 2*pages.
    let base_objects = 3 + 2 * pages;
    let target_bytes = (target_mib as u64) * 1024 * 1024;
    let pad_chunk: usize = 4 * 1024 * 1024; // 4 MiB valid unreferenced stream object per chunk
    let est_base = (pages as u64) * 320;
    let pad_chunks = target_bytes
        .saturating_sub(est_base)
        .div_ceil(pad_chunk as u64) as usize;
    offsets.resize(base_objects + pad_chunks + 1, 0);

    // 1: Catalog
    offsets[1] = pos;
    write_bytes(
        &mut w,
        &mut pos,
        b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n",
    )?;

    // 2: Pages
    offsets[2] = pos;
    let mut kids = String::with_capacity(pages * 10);
    for i in 0..pages {
        let page_id = 4 + 2 * i;
        let _ = write!(kids, "{page_id} 0 R ");
    }
    let pages_obj = format!("2 0 obj\n<< /Type /Pages /Count {pages} /Kids [{kids}] >>\nendobj\n");
    write_bytes(&mut w, &mut pos, pages_obj.as_bytes())?;

    // 3: Standard Type1 Font (Helvetica)
    offsets[3] = pos;
    write_bytes(
        &mut w,
        &mut pos,
        b"3 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n",
    )?;

    for i in 0..pages {
        let page_id = 4 + 2 * i;
        let content_id = 5 + 2 * i;
        offsets[page_id] = pos;
        let page_dict = format!(
            "{page_id} 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 3 0 R >> >> /Contents {content_id} 0 R >>\nendobj\n"
        );
        write_bytes(&mut w, &mut pos, page_dict.as_bytes())?;

        let sentinel = if i + 1 == pages {
            " RPG-BENCH-SENTINEL"
        } else {
            ""
        };
        let stream_body = format!(
            "BT /F1 18 Tf 72 760 Td (RPG Rust PDF Glyph - Page {}{sentinel}) Tj 0 -28 Td /F1 12 Tf (Synthetic benchmark document validating sub-20ms mmap open and tiled render.) Tj ET",
            i + 1
        );
        offsets[content_id] = pos;
        let stream_obj = format!(
            "{content_id} 0 obj\n<< /Length {} >>\nstream\n{stream_body}\nendstream\nendobj\n",
            stream_body.len()
        );
        write_bytes(&mut w, &mut pos, stream_obj.as_bytes())?;
    }

    if pad_chunks > 0 {
        let payload = vec![b'A'; pad_chunk];
        for c in 0..pad_chunks {
            let id = base_objects + 1 + c;
            offsets[id] = pos;
            let header = format!("{id} 0 obj\n<< /Length {pad_chunk} >>\nstream\n");
            write_bytes(&mut w, &mut pos, header.as_bytes())?;
            write_bytes(&mut w, &mut pos, &payload)?;
            write_bytes(&mut w, &mut pos, b"\nendstream\nendobj\n")?;
        }
    }

    let xref_pos = pos;
    let total_objs = offsets.len();
    let xref_head = format!("xref\n0 {total_objs}\n0000000000 65535 f \n");
    write_bytes(&mut w, &mut pos, xref_head.as_bytes())?;
    for &off in &offsets[1..] {
        let line = format!("{off:010} 00000 n \n");
        write_bytes(&mut w, &mut pos, line.as_bytes())?;
    }
    let trailer =
        format!("trailer\n<< /Size {total_objs} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n");
    write_bytes(&mut w, &mut pos, trailer.as_bytes())?;
    w.flush()?;
    Ok(())
}

fn percentile(samples: &[f64], p: f64) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let idx = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn read_linux_rss_mib() -> Option<(f64, f64)> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let parse_kb = |key: &str| -> Option<f64> {
        status.lines().find_map(|line| {
            let rest = line.strip_prefix(key)?;
            let kb: f64 = rest.split_whitespace().next()?.parse().ok()?;
            Some(kb / 1024.0)
        })
    };
    Some((parse_kb("VmRSS:")?, parse_kb("VmHWM:")?))
}
