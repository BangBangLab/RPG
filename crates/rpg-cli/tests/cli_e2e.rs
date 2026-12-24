//! End-to-end subprocess tests invoking the compiled `rpg-cli` binary across
//! M1 & M2 commands (`info`, `text`, `search`, `render`, `merge`, `split`,
//! `organize`, `annotate`, `redact`, `forms`, `fill-form`).
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![allow(clippy::too_many_lines)]
use lopdf::{Document as LopdfDoc, Object, Stream, StringFormat, dictionary};
use std::process::Command;
use tempfile::tempdir;

fn cli() -> Command {
    Command::new(env!("CARGO_BIN_EXE_rpg-cli"))
}

fn write_sample_pdf(path: &std::path::Path, lines: &[(&str, &str)], with_form: bool) {
    let mut doc = LopdfDoc::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });

    let mut kids = Vec::new();
    let mut fields = Vec::new();
    for (idx, (l1, l2)) in lines.iter().enumerate() {
        let page_id = doc.new_object_id();
        let content = format!("BT /F1 16 Tf 72 740 Td ({l1}) Tj 0 -44 Td ({l2}) Tj ET");
        let cid = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
        let mut page_dict = dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
            "Contents" => cid,
        };
        if with_form && idx == 0 {
            let name_w = doc.add_object(dictionary! {
                "Type" => "Annot",
                "Subtype" => "Widget",
                "FT" => "Tx",
                "T" => Object::String(b"FullName".to_vec(), StringFormat::Literal),
                "V" => Object::String(b"Guest".to_vec(), StringFormat::Literal),
                "Rect" => vec![150.into(), 600.into(), 380.into(), 626.into()],
                "P" => page_id,
            });
            let agree_w = doc.add_object(dictionary! {
                "Type" => "Annot",
                "Subtype" => "Widget",
                "FT" => "Btn",
                "T" => Object::String(b"Agree".to_vec(), StringFormat::Literal),
                "V" => "Off",
                "AS" => "Off",
                "Rect" => vec![150.into(), 560.into(), 170.into(), 580.into()],
                "P" => page_id,
            });
            page_dict.set("Annots", vec![name_w.into(), agree_w.into()]);
            fields.push(name_w.into());
            fields.push(agree_w.into());
        }
        doc.objects.insert(page_id, Object::Dictionary(page_dict));
        kids.push(page_id.into());
    }

    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => lines.len() as i64,
        }),
    );
    let mut catalog = dictionary! { "Type" => "Catalog", "Pages" => pages_id };
    if with_form {
        catalog.set("AcroForm", dictionary! { "Fields" => fields });
    }
    let cat_id = doc.add_object(catalog);
    doc.trailer.set("Root", cat_id);
    doc.save(path).unwrap();
}

#[test]
fn cli_end_to_end_pipeline_info_merge_split_organize_annotate_redact_and_forms() {
    let dir = tempdir().unwrap();
    let pdf1 = dir.path().join("one.pdf");
    let pdf2 = dir.path().join("two.pdf");
    write_sample_pdf(
        &pdf1,
        &[
            ("VISIBLE-HEADER-ONE", "SECRET-TOKEN-42"),
            ("SECOND-PAGE-ALPHA", "KEEP-ME"),
        ],
        true,
    );
    write_sample_pdf(&pdf2, &[("THIRD-PAGE-BETA", "EXTRA-LINE")], false);

    // 1. info & search
    let out = cli()
        .args(["info", pdf1.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "info failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Pages") && stdout.contains('2'));

    let out = cli()
        .args(["search", pdf1.to_str().unwrap(), "SECRET-TOKEN-42"])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("SECRET-TOKEN-42"));

    // 2. render
    let render_dir = dir.path().join("rendered");
    let out = cli()
        .args([
            "render",
            pdf1.to_str().unwrap(),
            "--out",
            render_dir.to_str().unwrap(),
            "--pages",
            "1",
            "--dpi",
            "72",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "render failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(render_dir.join("page-0001.png").is_file());

    // 3. merge
    let merged = dir.path().join("merged.pdf");
    let out = cli()
        .args([
            "merge",
            pdf1.to_str().unwrap(),
            pdf2.to_str().unwrap(),
            "--out",
            merged.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "merge failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let info_m = cli()
        .args(["info", merged.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&info_m.stdout).contains('3'));

    // 4. split
    let split_dir = dir.path().join("split_out");
    let out = cli()
        .args([
            "split",
            merged.to_str().unwrap(),
            "--ranges",
            "1-2;3",
            "--out-dir",
            split_dir.to_str().unwrap(),
            "--prefix",
            "part",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "split failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(split_dir.join("part-001.pdf").is_file());
    assert!(split_dir.join("part-002.pdf").is_file());

    // 5. organize (reverse order + rotate page 1 + insert blank after 1)
    let organized = dir.path().join("organized.pdf");
    let out = cli()
        .args([
            "organize",
            merged.to_str().unwrap(),
            "--out",
            organized.to_str().unwrap(),
            "--pages",
            "3,1",
            "--rotate",
            "1:90",
            "--insert-blank-after",
            "1",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "organize failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text_org = cli()
        .args(["text", organized.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&text_org.stdout).contains("THIRD-PAGE-BETA"));

    // 6. annotate
    let annotated = dir.path().join("annotated.pdf");
    let out = cli()
        .args([
            "annotate",
            pdf1.to_str().unwrap(),
            "--out",
            annotated.to_str().unwrap(),
            "--page",
            "1",
            "--kind",
            "stamp",
            "--rect",
            "300,100,480,145",
            "--text",
            "APPROVED",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "annotate failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // 7. redact --match (must permanently scrub SECRET-TOKEN-42!)
    let redacted = dir.path().join("redacted.pdf");
    let out = cli()
        .args([
            "redact",
            pdf1.to_str().unwrap(),
            "--out",
            redacted.to_str().unwrap(),
            "--match",
            "SECRET-TOKEN-42",
            "--text",
            "REDACTED",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "redact failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text_red = cli()
        .args(["text", redacted.to_str().unwrap()])
        .output()
        .unwrap();
    let txt = String::from_utf8_lossy(&text_red.stdout);
    assert!(
        txt.contains("VISIBLE-HEADER-ONE"),
        "public text missing: {txt}"
    );
    assert!(
        !txt.contains("SECRET-TOKEN-42"),
        "secret text survived CLI redaction: {txt}"
    );

    // 8. forms + fill-form round-trip
    let forms_before = cli()
        .args(["forms", pdf1.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert!(forms_before.status.success());
    assert!(String::from_utf8_lossy(&forms_before.stdout).contains("FullName"));

    let filled = dir.path().join("filled.pdf");
    let out = cli()
        .args([
            "fill-form",
            pdf1.to_str().unwrap(),
            "--out",
            filled.to_str().unwrap(),
            "--set",
            "FullName=Grace Hopper",
            "--set",
            "Agree=true",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "fill-form failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let forms_after = cli()
        .args(["forms", filled.to_str().unwrap()])
        .output()
        .unwrap();
    let after_str = String::from_utf8_lossy(&forms_after.stdout);
    assert!(
        after_str.contains("Grace Hopper"),
        "expected filled name in: {after_str}"
    );
    assert!(
        after_str.contains("true"),
        "expected checked box in: {after_str}"
    );
}

#[test]
fn cli_end_to_end_export_and_create_conversions() {
    let dir = tempdir().unwrap();

    // 1. Create PDF from Markdown via `rpg-cli create`
    let md_path = dir.path().join("brief.md");
    std::fs::write(
        &md_path,
        "# CLI Conversion Test\n\n\
         | Metric | Value |\n\
         | --- | ---: |\n\
         | Throughput | 240.5 |\n\
         | Errors | 0 |\n",
    )
    .unwrap();
    let created_pdf = dir.path().join("brief.pdf");
    let out = cli()
        .args([
            "create",
            md_path.to_str().unwrap(),
            "--out",
            created_pdf.to_str().unwrap(),
            "--page-size",
            "a4",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "cli create md failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(created_pdf.is_file());

    // 2. Export PDF -> md, html, docx, txt, csv, xlsx, tiff via `rpg-cli export`
    for (ext, flag) in [
        ("md", "md"),
        ("html", "html"),
        ("docx", "docx"),
        ("txt", "txt"),
        ("csv", "csv"),
        ("xlsx", "xlsx"),
        ("tif", "tiff"),
    ] {
        let dest = dir.path().join(format!("exported.{ext}"));
        let out = cli()
            .args([
                "export",
                created_pdf.to_str().unwrap(),
                "--to",
                flag,
                "--no-ocr",
                "--out",
                dest.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "cli export --to {flag} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            std::fs::metadata(&dest).unwrap().len() > 24,
            "exported.{ext} unexpectedly empty"
        );
    }
    let exported_txt = std::fs::read_to_string(dir.path().join("exported.txt")).unwrap();
    assert!(
        exported_txt.contains("CLI Conversion Test") && exported_txt.contains("240.5"),
        "unexpected exported.txt content: {exported_txt}"
    );

    // 3. Round-trip: exported .xlsx and .tif back to PDF via `rpg-cli create`
    let from_xlsx = dir.path().join("from_xlsx.pdf");
    let out = cli()
        .args([
            "create",
            dir.path().join("exported.xlsx").to_str().unwrap(),
            "--out",
            from_xlsx.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "cli create xlsx failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let txt_out = cli()
        .args(["text", from_xlsx.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&txt_out.stdout).contains("240.5"));

    let from_tif = dir.path().join("from_tif.pdf");
    let out = cli()
        .args([
            "create",
            dir.path().join("exported.tif").to_str().unwrap(),
            "--out",
            from_tif.to_str().unwrap(),
            "--page-size",
            "fit",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "cli create tif failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(from_tif.is_file());
}

#[test]
fn cli_end_to_end_protect_unlock_gen_cert_sign_and_verify() {
    let dir = tempdir().unwrap();
    let base_pdf = dir.path().join("agreement.pdf");
    write_sample_pdf(
        &base_pdf,
        &[("CLI-SECURITY-HEADER", "CLI-SECURITY-BODY-1")],
        false,
    );

    // 1. protect (AES-256 + --no-copy + distinct user & owner passwords)
    let protected = dir.path().join("protected.pdf");
    let out = cli()
        .args([
            "protect",
            base_pdf.to_str().unwrap(),
            "--out",
            protected.to_str().unwrap(),
            "--user-password",
            "open123",
            "--owner-password",
            "master999",
            "--algo",
            "aes256",
            "--no-copy",
            "--no-modify",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "cli protect failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // 2. permissions --json with User password
    let out = cli()
        .args([
            "permissions",
            protected.to_str().unwrap(),
            "--password",
            "open123",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    let perm_json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(perm_json["encrypted"], true);
    assert_eq!(perm_json["unlocked_as_owner"], false);
    assert_eq!(perm_json["permissions"]["copy_extract"], false);

    // 3. unlock fails with user password, succeeds with owner password
    let unlocked = dir.path().join("unlocked.pdf");
    let bad_unlock = cli()
        .args([
            "unlock",
            protected.to_str().unwrap(),
            "--out",
            unlocked.to_str().unwrap(),
            "--owner-password",
            "open123",
        ])
        .output()
        .unwrap();
    assert!(
        !bad_unlock.status.success(),
        "unlock must reject user password"
    );

    let ok_unlock = cli()
        .args([
            "unlock",
            protected.to_str().unwrap(),
            "--out",
            unlocked.to_str().unwrap(),
            "--owner-password",
            "master999",
        ])
        .output()
        .unwrap();
    assert!(
        ok_unlock.status.success(),
        "cli unlock failed: {}",
        String::from_utf8_lossy(&ok_unlock.stderr)
    );
    let perm_plain = cli()
        .args(["permissions", unlocked.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    let plain_json: serde_json::Value = serde_json::from_slice(&perm_plain.stdout).unwrap();
    assert_eq!(plain_json["encrypted"], false);

    // 4. gen-cert (pure-Rust P-256 .p12 + .pem export)
    let p12 = dir.path().join("signer.p12");
    let cert_pem = dir.path().join("signer.pem");
    let out = cli()
        .args([
            "gen-cert",
            "--out",
            p12.to_str().unwrap(),
            "--cert-pem-out",
            cert_pem.to_str().unwrap(),
            "--cn",
            "CLI Test Signer",
            "--org",
            "RPG QA",
            "--algo",
            "p256",
            "--password",
            "p12pass",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "cli gen-cert failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(p12.is_file() && cert_pem.is_file());

    // 5. sign (PAdES + visible seal + DocMDP /P 1)
    let signed = dir.path().join("signed.pdf");
    let out = cli()
        .args([
            "sign",
            unlocked.to_str().unwrap(),
            "--out",
            signed.to_str().unwrap(),
            "--p12",
            p12.to_str().unwrap(),
            "--p12-password",
            "p12pass",
            "--profile",
            "pades",
            "--visible",
            "--page",
            "1",
            "--reason",
            "QA Approval",
            "--location",
            "Offline Lab",
            "--doc-mdp",
            "1",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "cli sign failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // 6. verify --trust-ca <signer.pem> --strict-trust --json => exits 0 & TrustedByStore
    let out = cli()
        .args([
            "verify",
            signed.to_str().unwrap(),
            "--trust-ca",
            cert_pem.to_str().unwrap(),
            "--strict-trust",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "cli verify failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let ver_json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let arr = ver_json.as_array().unwrap();
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["integrity"], "Valid");
    assert_eq!(arr[0]["trust"], "TrustedByStore");
    assert_eq!(arr[0]["signer_name"], "CLI Test Signer");

    // 7. Tampered PDF MUST cause `rpg-cli verify` to exit non-zero!
    let mut bytes = std::fs::read(&signed).unwrap();
    bytes[16] ^= 0xFF;
    let tampered = dir.path().join("tampered.pdf");
    std::fs::write(&tampered, &bytes).unwrap();
    let bad_ver = cli()
        .args(["verify", tampered.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        !bad_ver.status.success(),
        "cli verify MUST exit non-zero on tampered PDF"
    );
}

#[test]
fn cli_end_to_end_pdfa_diff_and_batch_workflows() {
    let dir = tempdir().unwrap();

    // 1. Create PDF/A-3u with embedded source Markdown via `rpg-cli create --pdfa 3u --embed-source`
    let md_a = dir.path().join("spec_v1.md");
    std::fs::write(
        &md_a,
        "# Enterprise Archival Policy v1\n\n\
         Payment term is **30 days** net. All invoices are archived offline.\n",
    )
    .unwrap();
    let md_b = dir.path().join("spec_v2.md");
    std::fs::write(
        &md_b,
        "# Enterprise Archival Policy v2\n\n\
         Payment term is **45 days** net. All invoices are archived offline with digital seals.\n",
    )
    .unwrap();

    let pdfa_v1 = dir.path().join("spec_v1_a3u.pdf");
    let pdfa_v2 = dir.path().join("spec_v2_a2u.pdf");
    let out = cli()
        .args([
            "create",
            md_a.to_str().unwrap(),
            "--out",
            pdfa_v1.to_str().unwrap(),
            "--pdfa",
            "3u",
            "--embed-source",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "cli create --pdfa 3u failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let out = cli()
        .args([
            "create",
            md_b.to_str().unwrap(),
            "--out",
            pdfa_v2.to_str().unwrap(),
            "--pdfa",
            "2u",
        ])
        .output()
        .unwrap();
    assert!(out.status.success());

    // 2. `rpg-cli pdfa-audit` passes on PDF/A-3u and fails on non-PDF/A PDF!
    let audit_ok = cli()
        .args([
            "pdfa-audit",
            pdfa_v1.to_str().unwrap(),
            "--target",
            "3u",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        audit_ok.status.success(),
        "pdfa-audit failed: {}",
        String::from_utf8_lossy(&audit_ok.stderr)
    );
    let audit_json: serde_json::Value = serde_json::from_slice(&audit_ok.stdout).unwrap();
    assert_eq!(audit_json["compliant"], true);

    let plain_pdf = dir.path().join("plain.pdf");
    write_sample_pdf(
        &plain_pdf,
        &[
            ("Legacy Plain PDF Page 1", "Unembedded Helvetica"),
            ("Page 2 Body", "Contract Annex"),
        ],
        false,
    );
    let audit_fail = cli()
        .args(["pdfa-audit", plain_pdf.to_str().unwrap(), "--target", "2u"])
        .output()
        .unwrap();
    assert!(
        !audit_fail.status.success(),
        "plain PDF must fail pdfa-audit"
    );

    // 3. `rpg-cli pdfa-export` upgrades plain PDF -> compliant PDF/A-2u!
    let upgraded = dir.path().join("upgraded_2u.pdf");
    let exp = cli()
        .args([
            "pdfa-export",
            plain_pdf.to_str().unwrap(),
            "--out",
            upgraded.to_str().unwrap(),
            "--level",
            "2u",
            "--dpi",
            "140",
            "--no-ocr",
        ])
        .output()
        .unwrap();
    assert!(
        exp.status.success(),
        "pdfa-export failed: {}",
        String::from_utf8_lossy(&exp.stderr)
    );
    let audit_up = cli()
        .args(["pdfa-audit", upgraded.to_str().unwrap(), "--target", "2u"])
        .output()
        .unwrap();
    assert!(audit_up.status.success());

    // 4. `rpg-cli diff`: identical exits 0 with `--fail-on-diff`, changed exits non-zero & writes HTML/JSON/MD/PDF!
    let diff_same = cli()
        .args([
            "diff",
            pdfa_v1.to_str().unwrap(),
            pdfa_v1.to_str().unwrap(),
            "--fail-on-diff",
        ])
        .output()
        .unwrap();
    assert!(diff_same.status.success(), "identical PDFs should exit 0");

    let html_rep = dir.path().join("diff.html");
    let json_rep = dir.path().join("diff.json");
    let md_rep = dir.path().join("diff.md");
    let pdf_rep = dir.path().join("diff.pdf");
    let diff_chg = cli()
        .args([
            "diff",
            pdfa_v1.to_str().unwrap(),
            pdfa_v2.to_str().unwrap(),
            "--html",
            html_rep.to_str().unwrap(),
            "--json",
            json_rep.to_str().unwrap(),
            "--md",
            md_rep.to_str().unwrap(),
            "--pdf",
            pdf_rep.to_str().unwrap(),
            "--fail-on-diff",
        ])
        .output()
        .unwrap();
    assert!(
        !diff_chg.status.success(),
        "--fail-on-diff must exit non-zero when PDFs differ"
    );
    assert!(html_rep.is_file() && json_rep.is_file() && md_rep.is_file() && pdf_rep.is_file());

    // 5. `rpg-cli batch`: --dump-recipe, --dry-run, and real multi-file batch with CSV/JSON reports!
    let sample_recipe = dir.path().join("sample_recipe.json");
    let dump = cli()
        .args(["batch", "--dump-recipe", sample_recipe.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(dump.status.success());
    assert!(sample_recipe.is_file());

    let batch_in = dir.path().join("batch_in");
    std::fs::create_dir_all(&batch_in).unwrap();
    std::fs::copy(&plain_pdf, batch_in.join("doc1.pdf")).unwrap();
    std::fs::copy(&plain_pdf, batch_in.join("doc2.pdf")).unwrap();
    let batch_out = dir.path().join("batch_out");
    let csv_out = dir.path().join("batch.csv");
    let json_out = dir.path().join("batch.json");

    let dry = cli()
        .args([
            "batch",
            "--in",
            batch_in.to_str().unwrap(),
            "--out-dir",
            batch_out.to_str().unwrap(),
            "--op",
            "watermark",
            "--dry-run",
        ])
        .output()
        .unwrap();
    assert!(dry.status.success());
    assert!(!batch_out.exists(), "dry-run must not write outputs");

    let run = cli()
        .args([
            "batch",
            "--in",
            batch_in.to_str().unwrap(),
            "--out-dir",
            batch_out.to_str().unwrap(),
            "--op",
            "watermark",
            "--watermark-text",
            "APPROVED",
            "--jobs",
            "2",
            "--report-csv",
            csv_out.to_str().unwrap(),
            "--report-json",
            json_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "cli batch failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(batch_out.join("doc1.pdf").is_file() && batch_out.join("doc2.pdf").is_file());
    assert!(csv_out.is_file() && json_out.is_file());
}
