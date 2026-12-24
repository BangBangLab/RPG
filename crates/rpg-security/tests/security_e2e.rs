//! End-to-end Milestone 4 security & digital signature tests with 3-engine cross-verification:
//! 1. RPG 100% pure-Rust verifier (`rpg-security`)
//! 2. Host OpenSSL (`openssl cms -verify`, test-only external Oracle)
//! 3. Host Poppler `pdfsig` (test-only external Oracle)
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![allow(clippy::too_many_lines)]
use krilla::Document as KrillaDoc;
use krilla::geom::Point as KPoint;
use krilla::text::Font as KFont;
use rpg_io::{FontRole, OpenPolicy, shared_font_ref};
use rpg_model::{
    AnnotColor, AnnotId, Annotation, AnnotationKind, DocMdpPermission, EncryptPolicy,
    EncryptionAlgorithm, IntegrityStatus, PageIndex, PageRect, PdfPermissions, ResourceLimits,
    RevisionCoverage, SignatureAppearance, SignatureSubFilter, TrustStatus,
};
use rpg_pdf::{IncrementalBundle, PdfDocument, PdfError, extract_raw_signatures};
use rpg_render::{RenderTheme, rasterize_page};
use rpg_security::{
    KeyAlgorithm, SelfSignedCertParams, SignOptions, SigningIdentity, TrustStore, decrypt_pdf,
    encrypt_pdf, generate_root_ca_identity, generate_self_signed_pkcs12,
    generate_self_signed_pkcs12_with_validity, issue_signed_pkcs12, sign_pdf, verify_signatures,
};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tempfile::tempdir;

fn make_sample_pdf(path: &Path, title: &str, body: &str) {
    let font_bytes = shared_font_ref(FontRole::LatinRegular)
        .or_else(|| shared_font_ref(FontRole::CjkRegular))
        .expect("system TrueType font required for synthetic PDF generation");
    let font = KFont::new(Arc::clone(font_bytes).into(), 0).unwrap();
    let mut doc = KrillaDoc::new();
    let mut page = doc.start_page();
    let mut surface = page.surface();
    surface.draw_text(
        KPoint::from_xy(60.0, 90.0),
        font.clone(),
        18.0,
        title,
        false,
        krilla::text::TextDirection::Auto,
    );
    surface.draw_text(
        KPoint::from_xy(60.0, 130.0),
        font,
        12.0,
        body,
        false,
        krilla::text::TextDirection::Auto,
    );
    surface.finish();
    page.finish();
    let bytes = doc.finish().unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn find_openssl() -> Option<PathBuf> {
    for p in ["/usr/bin/openssl", "openssl"] {
        if Command::new(p)
            .arg("version")
            .output()
            .is_ok_and(|o| o.status.success())
        {
            return Some(PathBuf::from(p));
        }
    }
    None
}

fn find_pdfsig() -> Option<PathBuf> {
    for p in ["/usr/bin/pdfsig", "pdfsig"] {
        if Command::new(p)
            .arg("-v")
            .output()
            .is_ok_and(|o| o.status.success())
        {
            return Some(PathBuf::from(p));
        }
    }
    None
}

/// Cross-verify a signed PDF's first signature using host `openssl cms -verify`.
fn assert_openssl_verifies_pdf_sig(pdf_path: &Path, ca_pem: Option<&Path>) {
    let Some(openssl) = find_openssl() else {
        return;
    };
    let doc =
        PdfDocument::open(pdf_path, "", OpenPolicy::Auto, &ResourceLimits::default()).unwrap();
    let raw_sigs = extract_raw_signatures(&doc).unwrap();
    assert!(!raw_sigs.is_empty(), "expected at least one signature");
    let raw = &raw_sigs[0];
    let [b0, b1, b2, b3] = raw.byte_range.expect("ByteRange missing");

    let all = std::fs::read(pdf_path).unwrap();
    let mut signed_content = Vec::with_capacity((b1 + b3) as usize);
    signed_content.extend_from_slice(&all[b0 as usize..(b0 + b1) as usize]);
    signed_content.extend_from_slice(&all[b2 as usize..(b2 + b3) as usize]);

    // Trim trailing zero padding from DER ContentInfo using outer SEQUENCE length.
    let der_raw = &raw.contents_raw;
    let der_len = der_outer_len(der_raw);
    let tmp = tempdir().unwrap();
    let content_path = tmp.path().join("signed_bytes.bin");
    let cms_path = tmp.path().join("sig.der");
    std::fs::write(&content_path, &signed_content).unwrap();
    std::fs::write(&cms_path, &der_raw[..der_len]).unwrap();

    let verified_out = tmp.path().join("verified_out.bin");
    let mut cmd = Command::new(&openssl);
    cmd.args(["cms", "-verify", "-binary", "-inform", "DER", "-in"])
        .arg(&cms_path)
        .arg("-content")
        .arg(&content_path)
        .arg("-out")
        .arg(&verified_out);
    if let Some(ca) = ca_pem {
        cmd.arg("-CAfile").arg(ca).arg("-purpose").arg("any");
    } else {
        cmd.arg("-noverify");
    }
    let out = cmd.output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "OpenSSL cms -verify failed for {}: {stderr}",
        pdf_path.display()
    );
}

fn assert_pdfsig_validates(pdf_path: &Path, expected_valid_count: usize) {
    let Some(pdfsig) = find_pdfsig() else {
        return;
    };
    let out = Command::new(&pdfsig)
        .args(["-nocert"])
        .arg(pdf_path)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let valid_hits = stdout.matches("Signature is Valid.").count();
    assert!(
        valid_hits >= expected_valid_count,
        "pdfsig expected >= {expected_valid_count} valid signatures, got {valid_hits}\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
}

fn der_outer_len(raw: &[u8]) -> usize {
    assert_eq!(raw[0], 0x30);
    if raw[1] < 0x80 {
        2 + usize::from(raw[1])
    } else {
        let n = usize::from(raw[1] & 0x7F);
        let mut len = 0usize;
        for &b in &raw[2..2 + n] {
            len = (len << 8) | usize::from(b);
        }
        2 + n + len
    }
}

#[test]
fn aes256_and_aes128_encrypt_permissions_encrypted_incremental_and_decrypt_roundtrip() {
    let dir = tempdir().unwrap();
    let base_pdf = dir.path().join("base.pdf");
    make_sample_pdf(
        &base_pdf,
        "RPG Milestone 4 Encryption Test",
        "Confidential AES-256 and AES-128 roundtrip document.",
    );

    let limits = ResourceLimits::default();
    let doc = PdfDocument::open(&base_pdf, "", OpenPolicy::Auto, &limits).unwrap();
    assert!(!doc.is_encrypted());
    assert!(!doc.security_info().encrypted);

    for (algo, tag) in [
        (EncryptionAlgorithm::Aes256, "aes256"),
        (EncryptionAlgorithm::Aes128, "aes128"),
    ] {
        let enc_pdf = dir.path().join(format!("protected_{tag}.pdf"));
        let policy = EncryptPolicy {
            user_password: "user-pass-123".to_owned(),
            owner_password: "owner-master-999".to_owned(),
            algorithm: algo,
            permissions: PdfPermissions {
                print_low: true,
                print_high: false,
                modify_contents: false,
                copy_extract: false,
                annotate_forms: true,
                fill_forms: true,
                accessibility: true,
                assemble: false,
            },
            encrypt_metadata: true,
        };
        encrypt_pdf(&doc, &policy, None, &enc_pdf, None).unwrap();

        // 1. Wrong password must fail cleanly.
        let wrong = PdfDocument::open(&enc_pdf, "wrong-pw", OpenPolicy::Auto, &limits);
        assert!(
            matches!(wrong, Err(PdfError::PasswordRequired)),
            "{tag}: expected PasswordRequired for wrong password"
        );

        // 2. User password opens with exact restricted permissions.
        let user_doc = PdfDocument::open(&enc_pdf, "user-pass-123", OpenPolicy::Auto, &limits)
            .expect("open with user pw");
        let user_sec = user_doc.security_info();
        assert!(user_sec.encrypted);
        assert_eq!(user_sec.algorithm, Some(algo));
        assert!(!user_sec.unlocked_as_owner);
        assert!(user_sec.has_user_password);
        assert!(!user_sec.can_copy());
        assert!(user_sec.can_annotate());
        assert!(user_sec.can_fill_forms());
        assert!(!user_sec.can_modify());
        assert!(!user_sec.can_assemble());
        assert!(user_sec.can_print());
        assert!(!user_sec.permissions.print_high);

        // 3. Owner password grants unrestricted access (tests Alg 7 owner recovery on AES-128 too!).
        let owner_doc = PdfDocument::open(&enc_pdf, "owner-master-999", OpenPolicy::Auto, &limits)
            .expect("open with owner pw");
        let owner_sec = owner_doc.security_info();
        assert!(owner_sec.encrypted);
        assert!(owner_sec.unlocked_as_owner);
        assert!(owner_sec.can_copy());
        assert!(owner_sec.can_modify());

        // 4. O(1) encrypted incremental update (annotation added to encrypted PDF opened by Owner!).
        let inc_pdf = dir.path().join(format!("inc_{tag}.pdf"));
        let note = Annotation {
            id: AnnotId(1),
            pdf_obj_num: None,
            page: PageIndex(0),
            rect: PageRect::new(72.0, 200.0, 96.0, 224.0),
            kind: AnnotationKind::StickyNote,
            color: AnnotColor::HIGHLIGHT_YELLOW,
            author: "Auditor".to_owned(),
            contents: format!("Encrypted incremental note ({tag})"),
            modified: String::new(),
        };
        let notes = [note];
        let bundle = IncrementalBundle {
            annotations: &notes,
            ..IncrementalBundle::default()
        };
        bundle.save_to(&owner_doc, &inc_pdf, None).unwrap();

        // Reload encrypted incremental PDF with User PW and verify annotation persisted & decrypts!
        let reloaded = PdfDocument::open(&inc_pdf, "user-pass-123", OpenPolicy::Auto, &limits)
            .expect("reopen encrypted incremental PDF");
        assert!(reloaded.is_encrypted());
        let annots = reloaded.page_annotations(PageIndex(0)).unwrap();
        assert!(
            annots.iter().any(|a| a
                .contents
                .contains(&format!("Encrypted incremental note ({tag})"))),
            "{tag}: encrypted incremental annotation missing after reload"
        );

        // 5. Decrypt rejects User password, succeeds with Owner password (critical Alg 7 test on AES-128!).
        let dec_pdf = dir.path().join(format!("unlocked_{tag}.pdf"));
        assert!(decrypt_pdf(&reloaded, "user-pass-123", &dec_pdf, None).is_err());
        decrypt_pdf(&reloaded, "owner-master-999", &dec_pdf, None).unwrap();

        let plain_doc = PdfDocument::open(&dec_pdf, "", OpenPolicy::Auto, &limits)
            .expect("reopen decrypted PDF without password");
        assert!(!plain_doc.is_encrypted());
        assert!(!plain_doc.security_info().encrypted);
        assert_eq!(plain_doc.page_count(), 1);
    }
}

#[test]
fn sign_rsa2048_p256_p384_pkcs7_and_pades_cross_verified_with_openssl_and_pdfsig() {
    let dir = tempdir().unwrap();
    let base_pdf = dir.path().join("contract.pdf");
    make_sample_pdf(
        &base_pdf,
        "Master Services Agreement",
        "Digitally signed using pure-Rust PKCS#7 and PAdES-B-B.",
    );
    let limits = ResourceLimits::default();
    let base_doc = PdfDocument::open(&base_pdf, "", OpenPolicy::Auto, &limits).unwrap();
    let base_bmp = rasterize_page(
        &base_doc,
        PageIndex(0),
        1.0,
        RenderTheme::Normal,
        true,
        &limits,
    )
    .unwrap();

    let cases = [
        (
            "rsa2048_pkcs7",
            KeyAlgorithm::Rsa2048,
            SignatureSubFilter::AdbePkcs7Detached,
            false,
            "RSA-2048",
            "SHA-256",
        ),
        (
            "p256_pades_visible",
            KeyAlgorithm::P256,
            SignatureSubFilter::EtsiCadesDetached,
            true,
            "ECDSA P-256",
            "SHA-256",
        ),
        (
            "p384_pades",
            KeyAlgorithm::P384,
            SignatureSubFilter::EtsiCadesDetached,
            false,
            "ECDSA P-384",
            "SHA-384",
        ),
    ];

    for (tag, algo, sub_filter, visible, exp_key, exp_digest) in cases {
        let params = SelfSignedCertParams {
            common_name: format!("Alice {tag}"),
            organization: Some("RPG Crypto Lab".to_owned()),
            country: Some("US".to_owned()),
            validity_days: 365,
            algorithm: algo,
        };
        let (p12_bytes, _id) = generate_self_signed_pkcs12(&params, "secret-p12").unwrap();
        let loaded = SigningIdentity::from_pkcs12_bytes(&p12_bytes, "secret-p12").unwrap();

        let signed_pdf = dir.path().join(format!("signed_{tag}.pdf"));
        let opts = SignOptions {
            sub_filter: sub_filter.clone(),
            appearance: SignatureAppearance {
                visible,
                page: PageIndex(0),
                rect: PageRect::new(320.0, 680.0, 550.0, 750.0),
                reason: Some("Contract Execution".to_owned()),
                location: Some("Shanghai".to_owned()),
                contact_info: Some("alice@example.com".to_owned()),
            },
            ..SignOptions::default()
        };
        sign_pdf(&base_doc, &loaded, &opts, &signed_pdf, None).unwrap();

        // Engine 1: RPG pure-Rust verifier
        let sdoc = PdfDocument::open(&signed_pdf, "", OpenPolicy::Auto, &limits).unwrap();
        assert!(sdoc.has_signatures());
        let reports = verify_signatures(&sdoc, &TrustStore::empty()).unwrap();
        assert_eq!(reports.len(), 1, "{tag}: expected 1 signature");
        let rep = &reports[0];
        assert_eq!(rep.integrity, IntegrityStatus::Valid, "{tag}: {rep:?}");
        assert_eq!(rep.trust, TrustStatus::SelfSigned, "{tag}: {rep:?}");
        assert_eq!(rep.coverage, RevisionCoverage::WholeFile);
        assert_eq!(rep.signer_name, format!("Alice {tag}"));
        assert_eq!(rep.signature_algorithm, exp_key);
        assert_eq!(rep.digest_algorithm, exp_digest);
        assert_eq!(rep.sub_filter, sub_filter);

        // Visible seal stamp pixel verification
        if visible {
            assert!(rep.widget.is_some());
            let signed_bmp =
                rasterize_page(&sdoc, PageIndex(0), 1.0, RenderTheme::Normal, true, &limits)
                    .unwrap();
            let diff_pixels = base_bmp
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .zip(signed_bmp.rgba.as_chunks::<4>().0.iter())
                .filter(|(a, b)| a != b)
                .count();
            assert!(
                diff_pixels > 500,
                "expected visible signature stamp pixels to change page bitmap, got {diff_pixels}"
            );
        }

        // Engine 2: Host OpenSSL CMS verifier
        assert_openssl_verifies_pdf_sig(&signed_pdf, None);

        // Engine 3: Host Poppler `pdfsig` verifier
        assert_pdfsig_validates(&signed_pdf, 1);
    }
}

#[test]
fn ca_chain_trust_self_signed_expired_and_mismatched_key_rejection() {
    let dir = tempdir().unwrap();
    let base_pdf = dir.path().join("ca_doc.pdf");
    make_sample_pdf(&base_pdf, "CA Trust Chain Test", "Offline Enterprise PKI");
    let limits = ResourceLimits::default();
    let base_doc = PdfDocument::open(&base_pdf, "", OpenPolicy::Auto, &limits).unwrap();

    // 1. Offline Root CA -> Leaf P-256 signing cert
    let root_ca = generate_root_ca_identity(&SelfSignedCertParams {
        common_name: "RPG Enterprise Root CA".to_owned(),
        organization: Some("RPG Trust".to_owned()),
        country: Some("US".to_owned()),
        validity_days: 3650,
        algorithm: KeyAlgorithm::P256,
    })
    .unwrap();
    let (leaf_p12, _leaf) = issue_signed_pkcs12(
        &root_ca,
        &SelfSignedCertParams {
            common_name: "Bob Legal Counsel".to_owned(),
            organization: Some("RPG Trust".to_owned()),
            country: Some("US".to_owned()),
            validity_days: 365,
            algorithm: KeyAlgorithm::P256,
        },
        "leaf-pw",
    )
    .unwrap();
    let leaf_id = SigningIdentity::from_pkcs12_bytes(&leaf_p12, "leaf-pw").unwrap();

    let signed_pdf = dir.path().join("ca_signed.pdf");
    sign_pdf(
        &base_doc,
        &leaf_id,
        &SignOptions::default(),
        &signed_pdf,
        None,
    )
    .unwrap();

    let sdoc = PdfDocument::open(&signed_pdf, "", OpenPolicy::Auto, &limits).unwrap();

    // Empty store => Valid integrity, UntrustedChain
    let r_empty = verify_signatures(&sdoc, &TrustStore::empty()).unwrap();
    assert_eq!(r_empty[0].integrity, IntegrityStatus::Valid);
    assert!(matches!(r_empty[0].trust, TrustStatus::UntrustedChain(_)));

    // Store with Root CA => Valid + TrustedByStore + 2-cert chain
    let root_pem = root_ca.leaf_cert_pem().unwrap();
    let root_pem_path = dir.path().join("root_ca.pem");
    std::fs::write(&root_pem_path, &root_pem).unwrap();

    let mut store = TrustStore::empty();
    store.add_pem_str(&root_pem).unwrap();
    let r_trusted = verify_signatures(&sdoc, &store).unwrap();
    assert_eq!(r_trusted[0].integrity, IntegrityStatus::Valid);
    assert_eq!(r_trusted[0].trust, TrustStatus::TrustedByStore);
    assert_eq!(r_trusted[0].cert_chain.len(), 2);
    assert_eq!(r_trusted[0].signer_name, "Bob Legal Counsel");

    // OpenSSL full X.509 CA-chain verification!
    assert_openssl_verifies_pdf_sig(&signed_pdf, Some(&root_pem_path));

    // 2. Expired certificate detection
    let past_start = SystemTime::now() - Duration::from_secs(7200);
    let past_end = SystemTime::now() - Duration::from_secs(3600);
    let (_exp_p12, exp_id) = generate_self_signed_pkcs12_with_validity(
        &SelfSignedCertParams {
            common_name: "Expired Signer".to_owned(),
            ..SelfSignedCertParams::default()
        },
        past_start,
        past_end,
        "pw",
    )
    .unwrap();
    let exp_pdf = dir.path().join("expired.pdf");
    sign_pdf(&base_doc, &exp_id, &SignOptions::default(), &exp_pdf, None).unwrap();
    let exp_doc = PdfDocument::open(&exp_pdf, "", OpenPolicy::Auto, &limits).unwrap();
    let exp_rep = verify_signatures(&exp_doc, &TrustStore::empty()).unwrap();
    assert_eq!(exp_rep[0].integrity, IntegrityStatus::Valid);
    assert_eq!(exp_rep[0].trust, TrustStatus::Expired);

    // 3. Mismatched PEM certificate + wrong private key must be rejected (P0-6 regression)
    let cert_a_path = dir.path().join("cert_a.pem");
    std::fs::write(&cert_a_path, root_ca.leaf_cert_pem().unwrap()).unwrap();
    let wrong_key_path = dir.path().join("wrong_key.pem");
    let (_, other_id) = generate_self_signed_pkcs12(&SelfSignedCertParams::default(), "x").unwrap();
    // Write a different valid PEM private key via OpenSSL or mismatch with P12 bytes; here verify P12 wrong pw fails too
    let _ = other_id;
    assert!(SigningIdentity::from_pkcs12_bytes(&leaf_p12, "wrong-pw").is_err());
    if let Some(openssl) = find_openssl() {
        let ok = Command::new(openssl)
            .args([
                "ecparam",
                "-name",
                "prime256v1",
                "-genkey",
                "-noout",
                "-out",
            ])
            .arg(&wrong_key_path)
            .status()
            .unwrap()
            .success();
        if ok {
            assert!(
                SigningIdentity::from_pem_files(&cert_a_path, &wrong_key_path, None).is_err(),
                "mismatched cert + private key MUST be rejected"
            );
        }
    }
}

#[test]
fn tamper_byterange_shadow_attack_trailing_garbage_and_docmdp_p1_enforcement() {
    let dir = tempdir().unwrap();
    let base_pdf = dir.path().join("audit.pdf");
    make_sample_pdf(&base_pdf, "Tamper & Shadow Attack Test", "Payload XYZ");
    let limits = ResourceLimits::default();
    let base_doc = PdfDocument::open(&base_pdf, "", OpenPolicy::Auto, &limits).unwrap();
    let (_p12, signer) =
        generate_self_signed_pkcs12(&SelfSignedCertParams::default(), "pw").unwrap();

    let certified_pdf = dir.path().join("certified_p1.pdf");
    let opts = SignOptions {
        doc_mdp: Some(DocMdpPermission::NoChangesAllowed),
        ..SignOptions::default()
    };
    sign_pdf(&base_doc, &signer, &opts, &certified_pdf, None).unwrap();

    // 1. DocMDP `/P 1` blocks countersigning via `sign_pdf`.
    let cert_doc = PdfDocument::open(&certified_pdf, "", OpenPolicy::Auto, &limits).unwrap();
    let blocked_out = dir.path().join("blocked.pdf");
    assert!(
        matches!(
            sign_pdf(
                &cert_doc,
                &signer,
                &SignOptions::default(),
                &blocked_out,
                None
            ),
            Err(rpg_security::SecurityError::DocMdpLocked(_))
        ),
        "expected DocMdpLocked error when signing a /P 1 certified document"
    );

    // 2. Appending an incremental update after `/P 1` triggers `doc_mdp_violated = true`.
    let post_mod_pdf = dir.path().join("post_mod.pdf");
    let mod_notes = [Annotation {
        id: AnnotId(1),
        pdf_obj_num: None,
        page: PageIndex(0),
        rect: PageRect::new(50.0, 50.0, 80.0, 80.0),
        kind: AnnotationKind::StickyNote,
        color: AnnotColor::RED,
        author: "Mallory".to_owned(),
        contents: "Unauthorized edit".to_owned(),
        modified: String::new(),
    }];
    let bundle = IncrementalBundle {
        annotations: &mod_notes,
        ..IncrementalBundle::default()
    };
    bundle.save_to(&cert_doc, &post_mod_pdf, None).unwrap();
    let mod_doc = PdfDocument::open(&post_mod_pdf, "", OpenPolicy::Auto, &limits).unwrap();
    let mod_rep = verify_signatures(&mod_doc, &TrustStore::empty()).unwrap();
    assert_eq!(mod_rep[0].integrity, IntegrityStatus::Valid);
    assert_eq!(
        mod_rep[0].coverage,
        RevisionCoverage::IncrementalUpdatesAfterSignature {
            doc_mdp_violated: true
        }
    );

    // 3. 1-byte tamper in signed PDF body => Tampered.
    let mut tampered = std::fs::read(&certified_pdf).unwrap();
    tampered[20] ^= 0x01;
    let tampered_pdf = dir.path().join("tampered.pdf");
    std::fs::write(&tampered_pdf, &tampered).unwrap();
    let t_doc = PdfDocument::open(&tampered_pdf, "", OpenPolicy::Auto, &limits).unwrap();
    let t_rep = verify_signatures(&t_doc, &TrustStore::empty()).unwrap();
    assert!(matches!(t_rep[0].integrity, IntegrityStatus::Tampered(_)));

    // 4. DER trailing-garbage smuggling (non-zero byte inside `/Contents` zero padding) => Tampered.
    let raw_sigs = extract_raw_signatures(&cert_doc).unwrap();
    let [_, _b1, b2, _] = raw_sigs[0].byte_range.unwrap();
    let mut garbage = std::fs::read(&certified_pdf).unwrap();
    // Overwrite two hex digits just before `>` (inside the unsigned `/Contents` zero-padding!)
    let pad_pos = (b2 as usize) - 4;
    garbage[pad_pos] = b'A';
    garbage[pad_pos + 1] = b'A';
    let garbage_pdf = dir.path().join("der_garbage.pdf");
    std::fs::write(&garbage_pdf, &garbage).unwrap();
    let g_doc = PdfDocument::open(&garbage_pdf, "", OpenPolicy::Auto, &limits).unwrap();
    let g_rep = verify_signatures(&g_doc, &TrustStore::empty()).unwrap();
    assert!(
        matches!(g_rep[0].integrity, IntegrityStatus::Tampered(_)),
        "expected Tampered on non-zero DER trailing bytes, got {:?}",
        g_rep[0].integrity
    );

    // 5. ByteRange gap shadow attack (valid PDF key/value smuggled after `>` inside unsigned gap) => Tampered.
    let mut shadow = std::fs::read(&certified_pdf).unwrap();
    let inject_start = (b2 as usize) - 10;
    shadow[inject_start..b2 as usize].copy_from_slice(b"> /Evil 1 ");
    let shadow_pdf = dir.path().join("shadow_gap.pdf");
    std::fs::write(&shadow_pdf, &shadow).unwrap();
    let sh_doc = PdfDocument::open(&shadow_pdf, "", OpenPolicy::Auto, &limits).unwrap();
    let sh_rep = verify_signatures(&sh_doc, &TrustStore::empty()).unwrap();
    assert_eq!(sh_rep.len(), 1);
    assert!(
        matches!(sh_rep[0].integrity, IntegrityStatus::Tampered(_)),
        "expected Tampered on ByteRange gap syntax smuggling, got {:?}",
        sh_rep[0].integrity
    );
}

#[test]
fn countersigning_two_signers_and_signing_aes256_encrypted_pdf() {
    let dir = tempdir().unwrap();
    let base_pdf = dir.path().join("multi.pdf");
    make_sample_pdf(
        &base_pdf,
        "Multi-Signer Agreement",
        "Countersign + Encrypted Sign",
    );
    let limits = ResourceLimits::default();
    let base_doc = PdfDocument::open(&base_pdf, "", OpenPolicy::Auto, &limits).unwrap();

    // 1. Two-signer workflow (Signer A P-256 DocMDP /P 2 -> Signer B RSA-2048 Approval)
    let (_, signer_a) = generate_self_signed_pkcs12(
        &SelfSignedCertParams {
            common_name: "Signer Alpha".to_owned(),
            algorithm: KeyAlgorithm::P256,
            ..SelfSignedCertParams::default()
        },
        "a",
    )
    .unwrap();
    let (_, signer_b) = generate_self_signed_pkcs12(
        &SelfSignedCertParams {
            common_name: "Signer Beta".to_owned(),
            algorithm: KeyAlgorithm::Rsa2048,
            ..SelfSignedCertParams::default()
        },
        "b",
    )
    .unwrap();

    let rev1 = dir.path().join("signed_rev1.pdf");
    sign_pdf(
        &base_doc,
        &signer_a,
        &SignOptions {
            doc_mdp: Some(DocMdpPermission::FormFillAndSign),
            field_name: "SigAlpha".to_owned(),
            ..SignOptions::default()
        },
        &rev1,
        None,
    )
    .unwrap();

    let doc1 = PdfDocument::open(&rev1, "", OpenPolicy::Auto, &limits).unwrap();
    let rev2 = dir.path().join("signed_rev2.pdf");
    sign_pdf(
        &doc1,
        &signer_b,
        &SignOptions {
            sub_filter: SignatureSubFilter::AdbePkcs7Detached,
            field_name: "SigBeta".to_owned(),
            ..SignOptions::default()
        },
        &rev2,
        None,
    )
    .unwrap();

    let doc2 = PdfDocument::open(&rev2, "", OpenPolicy::Auto, &limits).unwrap();
    let reps = verify_signatures(&doc2, &TrustStore::empty()).unwrap();
    assert_eq!(
        reps.len(),
        2,
        "expected both signatures in countersigned PDF"
    );
    assert_eq!(reps[0].integrity, IntegrityStatus::Valid);
    assert_eq!(
        reps[0].coverage,
        RevisionCoverage::IncrementalUpdatesAfterSignature {
            doc_mdp_violated: false
        }
    );
    assert_eq!(reps[1].integrity, IntegrityStatus::Valid);
    assert_eq!(reps[1].coverage, RevisionCoverage::WholeFile);

    // Verify Poppler `pdfsig` validates BOTH signatures!
    assert_pdfsig_validates(&rev2, 2);

    // 2. Signing an AES-256 encrypted PDF (ISO 32000-1 §7.6.1 exempts `/Type /Sig` `/Contents`)
    let enc_pdf = dir.path().join("enc_for_sign.pdf");
    let policy = EncryptPolicy {
        user_password: "open-user".to_owned(),
        owner_password: "master-owner".to_owned(),
        algorithm: EncryptionAlgorithm::Aes256,
        permissions: PdfPermissions {
            fill_forms: true,
            copy_extract: false,
            ..PdfPermissions::read_only()
        },
        encrypt_metadata: true,
    };
    encrypt_pdf(&base_doc, &policy, None, &enc_pdf, None).unwrap();

    let enc_doc = PdfDocument::open(&enc_pdf, "open-user", OpenPolicy::Auto, &limits).unwrap();
    let enc_signed = dir.path().join("enc_signed.pdf");
    sign_pdf(
        &enc_doc,
        &signer_a,
        &SignOptions::default(),
        &enc_signed,
        None,
    )
    .unwrap();

    let es_doc = PdfDocument::open(&enc_signed, "open-user", OpenPolicy::Auto, &limits).unwrap();
    assert!(es_doc.is_encrypted());
    let es_reps = verify_signatures(&es_doc, &TrustStore::empty()).unwrap();
    assert_eq!(es_reps.len(), 1);
    assert_eq!(
        es_reps[0].integrity,
        IntegrityStatus::Valid,
        "signed AES-256 PDF signature failed verification: {:?}",
        es_reps[0]
    );
    assert_eq!(es_reps[0].coverage, RevisionCoverage::WholeFile);

    // Decrypting an encrypted+signed PDF must succeed without crashing on unencrypted `/Contents` (P1-5)
    let dec_after_sign = dir.path().join("dec_after_sign.pdf");
    decrypt_pdf(&es_doc, "master-owner", &dec_after_sign, None).unwrap();
    let dec_doc = PdfDocument::open(&dec_after_sign, "", OpenPolicy::Auto, &limits).unwrap();
    assert!(!dec_doc.is_encrypted());
}

#[test]
fn empty_user_password_permissions_owner_verification_and_incremental_save() {
    let dir = tempdir().unwrap();
    let base_pdf = dir.path().join("base.pdf");
    make_sample_pdf(
        &base_pdf,
        "Permission-Only Encrypted PDF",
        "Opens without a user password while enforcing /P permissions and owner password checks.",
    );
    let limits = ResourceLimits::default();
    let base_doc = PdfDocument::open(&base_pdf, "", OpenPolicy::Auto, &limits).unwrap();

    for (algo, tag) in [
        (EncryptionAlgorithm::Aes256, "aes256"),
        (EncryptionAlgorithm::Aes128, "aes128"),
    ] {
        let enc_pdf = dir.path().join(format!("perm_only_{tag}.pdf"));
        let policy = EncryptPolicy {
            user_password: String::new(),
            owner_password: "owner-only-secret".to_owned(),
            algorithm: algo,
            permissions: PdfPermissions {
                print_low: true,
                annotate_forms: true,
                ..PdfPermissions::read_only()
            },
            encrypt_metadata: true,
        };
        encrypt_pdf(&base_doc, &policy, None, &enc_pdf, None).unwrap();

        // Opening with empty user password must still report encrypted + enforce /P permissions.
        let user_doc = PdfDocument::open(&enc_pdf, "", OpenPolicy::Auto, &limits).unwrap();
        let sec = user_doc.security_info();
        assert!(sec.encrypted, "{tag}: must be reported as encrypted");
        assert!(!sec.has_user_password, "{tag}: user password is empty");
        assert!(
            !sec.unlocked_as_owner,
            "{tag}: empty password must NOT unlock owner rights"
        );
        assert_eq!(sec.algorithm, Some(algo));
        assert!(sec.can_print());
        assert!(sec.can_annotate());
        assert!(!sec.can_modify());
        assert!(!sec.can_copy());

        // Wrong owner password must be rejected by decrypt_pdf even when user_password == "".
        let bad_dec = dir.path().join(format!("bad_dec_{tag}.pdf"));
        let err = decrypt_pdf(&user_doc, "wrong-owner-pw", &bad_dec, None).unwrap_err();
        assert!(
            matches!(err, PdfError::PasswordRequired),
            "{tag}: wrong owner password must return PasswordRequired, got {err:?}"
        );
        assert!(!bad_dec.exists());

        // Incremental save on an empty-user-password PDF must succeed and preserve encryption.
        let inc_pdf = dir.path().join(format!("inc_{tag}.pdf"));
        let note = Annotation {
            id: AnnotId(901),
            pdf_obj_num: None,
            page: PageIndex(0),
            kind: AnnotationKind::StickyNote,
            rect: PageRect::new(72.0, 200.0, 96.0, 224.0),
            color: AnnotColor::HIGHLIGHT_YELLOW,
            author: "Tester".into(),
            contents: format!("Note on {tag}"),
            modified: String::new(),
        };
        let notes = [note];
        let bundle = IncrementalBundle {
            annotations: &notes,
            ..IncrementalBundle::default()
        };
        bundle.save_to(&user_doc, &inc_pdf, None).unwrap();
        let inc_doc = PdfDocument::open(&inc_pdf, "", OpenPolicy::Auto, &limits).unwrap();
        assert!(inc_doc.security_info().encrypted);
        assert!(!inc_doc.security_info().unlocked_as_owner);
        assert!(!inc_doc.page_annotations(PageIndex(0)).unwrap().is_empty());

        // Opening with the real owner password unlocks full permissions and allows decryption.
        let owner_doc =
            PdfDocument::open(&enc_pdf, "owner-only-secret", OpenPolicy::Auto, &limits).unwrap();
        assert!(owner_doc.security_info().unlocked_as_owner);
        assert!(owner_doc.security_info().can_modify());

        let dec_pdf = dir.path().join(format!("dec_{tag}.pdf"));
        decrypt_pdf(&user_doc, "owner-only-secret", &dec_pdf, None).unwrap();
        let plain_doc = PdfDocument::open(&dec_pdf, "", OpenPolicy::Auto, &limits).unwrap();
        assert!(!plain_doc.is_encrypted());
    }
}

#[test]
fn sign_existing_unsigned_signature_placeholder_updates_in_place_without_duplicate_t() {
    use rpg_model::{FormFieldId, FormFieldKind, FormWidget};

    let dir = tempdir().unwrap();
    let base_pdf = dir.path().join("base.pdf");
    make_sample_pdf(
        &base_pdf,
        "Approval Form",
        "Contains one unsigned signature placeholder.",
    );
    let limits = ResourceLimits::default();
    let base_doc = PdfDocument::open(&base_pdf, "", OpenPolicy::Auto, &limits).unwrap();

    // 1. Add an unsigned SignaturePlaceholder via Form Designer incremental save.
    let with_slot_pdf = dir.path().join("with_slot.pdf");
    let placeholder = FormWidget {
        field_id: FormFieldId("ApproverSig".to_owned()),
        label: "Approver Signature".to_owned(),
        page: PageIndex(0),
        rect: PageRect::new(320.0, 660.0, 540.0, 720.0),
        kind: FormFieldKind::SignaturePlaceholder { signed: false },
        read_only: false,
        required: true,
        widget_obj_num: 0,
        parent_obj_num: None,
        draft_id: Some(1),
    };
    let new_widgets = [placeholder];
    let bundle = IncrementalBundle {
        new_form_widgets: &new_widgets,
        ..IncrementalBundle::default()
    };
    bundle.save_to(&base_doc, &with_slot_pdf, None).unwrap();

    let slot_doc = PdfDocument::open(&with_slot_pdf, "", OpenPolicy::Auto, &limits).unwrap();
    let widgets = slot_doc.form_widgets();
    let slot_widget = widgets
        .iter()
        .find(|w| w.field_id.0 == "ApproverSig")
        .expect("unsigned placeholder must round-trip");
    assert!(matches!(
        slot_widget.kind,
        FormFieldKind::SignaturePlaceholder { signed: false }
    ));
    let orig_obj = slot_widget.widget_obj_num;
    assert_ne!(orig_obj, 0);

    // 2. Sign targeting the existing unsigned widget in-place.
    let (p12, _id) = generate_self_signed_pkcs12(
        &SelfSignedCertParams {
            common_name: "InPlace Signer".to_owned(),
            organization: Some("RPG".to_owned()),
            country: Some("US".to_owned()),
            validity_days: 365,
            algorithm: KeyAlgorithm::P256,
        },
        "pw123",
    )
    .unwrap();
    let id = SigningIdentity::from_pkcs12_bytes(&p12, "pw123").unwrap();
    let signed_pdf = dir.path().join("signed_in_place.pdf");
    let opts = SignOptions {
        sub_filter: SignatureSubFilter::EtsiCadesDetached,
        appearance: SignatureAppearance {
            visible: true,
            page: slot_widget.page,
            rect: slot_widget.rect,
            reason: Some("Final approval".to_owned()),
            location: Some("HQ".to_owned()),
            contact_info: None,
        },
        field_name: "ApproverSig".to_owned(),
        existing_widget_obj: Some(orig_obj),
        ..SignOptions::default()
    };
    sign_pdf(&slot_doc, &id, &opts, &signed_pdf, None).unwrap();

    // 3. Assert ZERO duplicate /T in /AcroForm /Fields, original widget carries /V and /F 132,
    //    and cryptographic verification succeeds!
    let ldoc = lopdf::Document::load(&signed_pdf).unwrap();
    let cat_ref = ldoc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    let cat = ldoc.get_object(cat_ref).unwrap().as_dict().unwrap();
    let af = match cat.get(b"AcroForm").unwrap() {
        lopdf::Object::Reference(r) => ldoc.get_object(*r).unwrap().as_dict().unwrap(),
        lopdf::Object::Dictionary(d) => d,
        other => panic!("unexpected AcroForm: {other:?}"),
    };
    let fields = af.get(b"Fields").unwrap().as_array().unwrap();
    let mut approver_objs = Vec::new();
    for item in fields {
        if let Ok(r) = item.as_reference()
            && let Ok(d) = ldoc.get_object(r).and_then(lopdf::Object::as_dict)
            && let Ok(raw) = d.get(b"T").and_then(lopdf::Object::as_str)
        {
            let name = if raw.starts_with(&[0xFE, 0xFF]) {
                let u16s: Vec<u16> = raw[2..]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .copied()
                    .map(u16::from_be_bytes)
                    .collect();
                String::from_utf16_lossy(&u16s)
            } else {
                String::from_utf8_lossy(raw).into_owned()
            };
            if name == "ApproverSig" {
                approver_objs.push(r.0);
            }
        }
    }
    assert_eq!(
        fields.len(),
        1,
        "must not append a duplicate AcroForm field"
    );
    assert_eq!(
        approver_objs,
        vec![orig_obj],
        "must update existing unsigned widget in-place with zero duplicate /T entries"
    );
    let updated_dict = ldoc.get_object((orig_obj, 0)).unwrap().as_dict().unwrap();
    assert!(
        updated_dict.get(b"V").is_ok(),
        "original widget must now reference signature value /V"
    );
    assert_eq!(
        updated_dict.get(b"F").unwrap().as_i64().unwrap(),
        132,
        "signed widget must set Print|Locked (/F 132)"
    );

    let signed_doc = PdfDocument::open(&signed_pdf, "", OpenPolicy::Auto, &limits).unwrap();
    let verified = verify_signatures(&signed_doc, &TrustStore::empty()).unwrap();
    assert_eq!(verified.len(), 1);
    assert_eq!(verified[0].field_name, "ApproverSig");
    assert_eq!(verified[0].integrity, IntegrityStatus::Valid);
}
