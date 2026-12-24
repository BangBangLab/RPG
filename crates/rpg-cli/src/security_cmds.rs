//! CLI subcommands for PDF encryption, permissions, X.509 generation, signing, and verification.

use crate::args::{next_arg, open_pdf, parse_rect};
use anyhow::{Context, Result, bail};
use rpg_model::{
    DocMdpPermission, EncryptPolicy, EncryptionAlgorithm, IntegrityStatus, PageIndex, PageRect,
    ResourceLimits, RevisionCoverage, SignatureSubFilter, TrustStatus,
};
use rpg_security::{
    KeyAlgorithm, SelfSignedCertParams, SignOptions, SigningIdentity, TrustStore, decrypt_pdf,
    encrypt_pdf, generate_self_signed_pkcs12, sign_pdf, verify_signatures,
};
use std::path::PathBuf;
use zeroize::Zeroizing;

/// `rpg-cli permissions <pdf> [--password PW] [--json] [--safe-io]`
pub(crate) fn cmd_permissions(args: &[String]) -> Result<()> {
    let mut input: Option<PathBuf> = None;
    let mut password = Zeroizing::new(String::new());
    let mut as_json = false;
    let mut safe_io = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--password" => password = Zeroizing::new(next_arg(args, &mut i, "--password")?),
            "--json" => as_json = true,
            "--safe-io" => safe_io = true,
            s if !s.starts_with('-') && input.is_none() => input = Some(PathBuf::from(s)),
            other => bail!("unexpected permissions argument `{other}`"),
        }
        i += 1;
    }

    let input = input.context("usage: rpg-cli permissions <pdf> [--password PW] [--json]")?;
    let doc = open_pdf(&input, &password, safe_io, &ResourceLimits::default())?;
    let info = doc.security_info();

    if as_json {
        println!("{}", serde_json::to_string_pretty(&info)?);
        return Ok(());
    }

    println!("File: {}", input.display());
    println!("Encrypted: {}", if info.encrypted { "yes" } else { "no" });
    println!(
        "Algorithm: {} (R={})",
        info.algorithm.map_or("None", |a| a.label()),
        info.revision
    );
    if info.encrypted {
        println!(
            "Session: {}",
            if info.unlocked_as_owner {
                "Owner (unrestricted)"
            } else {
                "User (restricted)"
            }
        );
    }
    let p = info.permissions;
    println!("Permissions:");
    println!(
        "  Print: {} (high-res: {})",
        yes_no(p.print_low),
        yes_no(p.print_high)
    );
    println!("  Copy / Extract Text: {}", yes_no(p.copy_extract));
    println!("  Modify Contents: {}", yes_no(p.modify_contents));
    println!("  Annotate & Comment: {}", yes_no(p.annotate_forms));
    println!("  Fill Forms & Sign: {}", yes_no(p.fill_forms));
    println!("  Assemble Pages: {}", yes_no(p.assemble));
    println!("  Accessibility Extract: {}", yes_no(p.accessibility));
    Ok(())
}

/// `rpg-cli protect <in.pdf> --out <out.pdf> [--user-password PW] [--owner-password PW] ...`
pub(crate) fn cmd_protect(args: &[String]) -> Result<()> {
    let mut input: Option<PathBuf> = None;
    let mut out: Option<PathBuf> = None;
    let mut current_pw = Zeroizing::new(String::new());
    let mut safe_io = false;
    let mut policy = EncryptPolicy::default();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" | "-o" => out = Some(PathBuf::from(next_arg(args, &mut i, "--out")?)),
            "--user-password" => policy.user_password = next_arg(args, &mut i, "--user-password")?,
            "--owner-password" => {
                policy.owner_password = next_arg(args, &mut i, "--owner-password")?;
            }
            "--password" => current_pw = Zeroizing::new(next_arg(args, &mut i, "--password")?),
            "--algo" => {
                policy.algorithm = match next_arg(args, &mut i, "--algo")?
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "aes256" | "aes-256" => EncryptionAlgorithm::Aes256,
                    "aes128" | "aes-128" => EncryptionAlgorithm::Aes128,
                    other => bail!("unsupported --algo `{other}` (use aes256 or aes128)"),
                };
            }
            "--allow-print" => match next_arg(args, &mut i, "--allow-print")?
                .to_ascii_lowercase()
                .as_str()
            {
                "high" | "all" => {
                    policy.permissions.print_low = true;
                    policy.permissions.print_high = true;
                }
                "low" => {
                    policy.permissions.print_low = true;
                    policy.permissions.print_high = false;
                }
                "none" | "no" => {
                    policy.permissions.print_low = false;
                    policy.permissions.print_high = false;
                }
                other => bail!("invalid --allow-print `{other}` (use high|low|none)"),
            },
            "--no-copy" => policy.permissions.copy_extract = false,
            "--no-modify" => policy.permissions.modify_contents = false,
            "--no-annotate" => policy.permissions.annotate_forms = false,
            "--no-forms" => policy.permissions.fill_forms = false,
            "--no-assemble" => policy.permissions.assemble = false,
            "--no-accessibility" => policy.permissions.accessibility = false,
            "--no-encrypt-metadata" => policy.encrypt_metadata = false,
            "--safe-io" => safe_io = true,
            s if !s.starts_with('-') && input.is_none() => input = Some(PathBuf::from(s)),
            other => bail!("unexpected protect argument `{other}`"),
        }
        i += 1;
    }

    let input = input.context("usage: rpg-cli protect <in.pdf> --out <out.pdf> ...")?;
    let out = out.context("missing --out <out.pdf>")?;
    if policy.user_password.is_empty() && policy.owner_password.is_empty() {
        bail!("at least one of --user-password or --owner-password must be provided");
    }

    let doc = open_pdf(&input, &current_pw, safe_io, &ResourceLimits::default())?;
    let owner_opt = (!current_pw.is_empty()).then_some(current_pw.as_str());
    encrypt_pdf(&doc, &policy, owner_opt, &out, None)?;
    println!(
        "Protected {} -> {} ({})",
        input.display(),
        out.display(),
        policy.algorithm.label()
    );
    Ok(())
}

/// `rpg-cli unlock <in.pdf> --out <out.pdf> --owner-password PW [--safe-io]`
pub(crate) fn cmd_unlock(args: &[String]) -> Result<()> {
    let mut input: Option<PathBuf> = None;
    let mut out: Option<PathBuf> = None;
    let mut owner_pw = Zeroizing::new(String::new());
    let mut safe_io = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" | "-o" => out = Some(PathBuf::from(next_arg(args, &mut i, "--out")?)),
            "--owner-password" | "--password" => {
                owner_pw = Zeroizing::new(next_arg(args, &mut i, "--owner-password")?);
            }
            "--safe-io" => safe_io = true,
            s if !s.starts_with('-') && input.is_none() => input = Some(PathBuf::from(s)),
            other => bail!("unexpected unlock argument `{other}`"),
        }
        i += 1;
    }

    let input =
        input.context("usage: rpg-cli unlock <in.pdf> --out <out.pdf> --owner-password PW")?;
    let out = out.context("missing --out <out.pdf>")?;
    if owner_pw.is_empty() {
        bail!("--owner-password is required to remove PDF encryption");
    }

    let doc = open_pdf(&input, &owner_pw, safe_io, &ResourceLimits::default())?;
    decrypt_pdf(&doc, &owner_pw, &out, None)?;
    println!("Unlocked {} -> {}", input.display(), out.display());
    Ok(())
}

/// `rpg-cli gen-cert --out <cert.p12> --cn <name> --password <pw> [--org ORG] [--country US] [--days 365] [--algo p256|p384|rsa2048] [--cert-pem-out cert.pem]`
pub(crate) fn cmd_gen_cert(args: &[String]) -> Result<()> {
    let mut out: Option<PathBuf> = None;
    let mut pem_out: Option<PathBuf> = None;
    let mut password = Zeroizing::new(String::new());
    let mut params = SelfSignedCertParams::default();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" | "-o" => out = Some(PathBuf::from(next_arg(args, &mut i, "--out")?)),
            "--cert-pem-out" => {
                pem_out = Some(PathBuf::from(next_arg(args, &mut i, "--cert-pem-out")?));
            }
            "--cn" => params.common_name = next_arg(args, &mut i, "--cn")?,
            "--org" => params.organization = Some(next_arg(args, &mut i, "--org")?),
            "--country" => params.country = Some(next_arg(args, &mut i, "--country")?),
            "--days" => {
                params.validity_days = next_arg(args, &mut i, "--days")?
                    .parse()
                    .context("invalid --days integer")?;
            }
            "--algo" => {
                params.algorithm = match next_arg(args, &mut i, "--algo")?
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "p256" | "ecdsa-p256" | "ecdsa" => KeyAlgorithm::P256,
                    "p384" | "ecdsa-p384" => KeyAlgorithm::P384,
                    "rsa" | "rsa2048" | "rsa-2048" => KeyAlgorithm::Rsa2048,
                    other => bail!("unsupported --algo `{other}` (use p256, p384, or rsa2048)"),
                };
            }
            "--password" => password = Zeroizing::new(next_arg(args, &mut i, "--password")?),
            other => bail!("unexpected gen-cert argument `{other}`"),
        }
        i += 1;
    }

    let out =
        out.context("usage: rpg-cli gen-cert --out <cert.p12> --cn <name> --password <pw>")?;
    let (p12_bytes, identity) = generate_self_signed_pkcs12(&params, &password)?;
    if let Some(parent) = out.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    write_private_key_file(&out, &p12_bytes)?;
    if let Some(pem_path) = pem_out {
        std::fs::write(&pem_path, identity.leaf_cert_pem()?)?;
    }
    let summary = identity.cert_summary();
    println!(
        "Generated {} PKCS#12 keystore -> {} (CN={}, SHA-256={})",
        params.algorithm.label(),
        out.display(),
        summary.subject,
        summary.sha256_fingerprint
    );
    Ok(())
}

/// `rpg-cli sign <in.pdf> --out <out.pdf> (--p12 cert.p12 --p12-password pw | --cert c.pem --key k.pem) ...`
#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
pub(crate) fn cmd_sign(args: &[String]) -> Result<()> {
    let mut input: Option<PathBuf> = None;
    let mut out: Option<PathBuf> = None;
    let mut p12_path: Option<PathBuf> = None;
    let mut p12_pw = Zeroizing::new(String::new());
    let mut cert_pem: Option<PathBuf> = None;
    let mut key_pem: Option<PathBuf> = None;
    let mut key_pw: Option<Zeroizing<String>> = None;
    let mut pdf_pw = Zeroizing::new(String::new());
    let mut safe_io = false;
    let mut opts = SignOptions::default();
    let mut custom_rect: Option<PageRect> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" | "-o" => out = Some(PathBuf::from(next_arg(args, &mut i, "--out")?)),
            "--p12" | "--pfx" => p12_path = Some(PathBuf::from(next_arg(args, &mut i, "--p12")?)),
            "--p12-password" => p12_pw = Zeroizing::new(next_arg(args, &mut i, "--p12-password")?),
            "--cert" => cert_pem = Some(PathBuf::from(next_arg(args, &mut i, "--cert")?)),
            "--key" => key_pem = Some(PathBuf::from(next_arg(args, &mut i, "--key")?)),
            "--key-password" => {
                key_pw = Some(Zeroizing::new(next_arg(args, &mut i, "--key-password")?));
            }
            "--password" => pdf_pw = Zeroizing::new(next_arg(args, &mut i, "--password")?),
            "--profile" => {
                opts.sub_filter = match next_arg(args, &mut i, "--profile")?
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "pades" | "cades" | "etsi" => SignatureSubFilter::EtsiCadesDetached,
                    "pkcs7" | "adbe" => SignatureSubFilter::AdbePkcs7Detached,
                    other => bail!("unsupported --profile `{other}` (use pades or pkcs7)"),
                };
            }
            "--visible" => opts.appearance.visible = true,
            "--page" => {
                let p: u32 = next_arg(args, &mut i, "--page")?
                    .parse()
                    .context("invalid --page number")?;
                if p == 0 {
                    bail!("--page must be >= 1 (1-based page number)");
                }
                opts.appearance.page = PageIndex(p - 1);
            }
            "--rect" => custom_rect = Some(parse_rect(&next_arg(args, &mut i, "--rect")?)?),
            "--reason" => opts.appearance.reason = Some(next_arg(args, &mut i, "--reason")?),
            "--location" => opts.appearance.location = Some(next_arg(args, &mut i, "--location")?),
            "--contact" => {
                opts.appearance.contact_info = Some(next_arg(args, &mut i, "--contact")?);
            }
            "--field-name" => opts.field_name = next_arg(args, &mut i, "--field-name")?,
            "--doc-mdp" => {
                let v: u8 = next_arg(args, &mut i, "--doc-mdp")?
                    .parse()
                    .context("invalid --doc-mdp (expected 1, 2, or 3)")?;
                opts.doc_mdp = Some(DocMdpPermission::from_u8(v).context(
                    "--doc-mdp must be 1 (no changes), 2 (forms/sign), or 3 (annotate)",
                )?);
            }
            "--safe-io" => safe_io = true,
            s if !s.starts_with('-') && input.is_none() => input = Some(PathBuf::from(s)),
            other => bail!("unexpected sign argument `{other}`"),
        }
        i += 1;
    }

    let input =
        input.context("usage: rpg-cli sign <in.pdf> --out <out.pdf> --p12 <cert.p12> ...")?;
    let out = out.context("missing --out <out.pdf>")?;

    let identity = if let Some(p12) = p12_path {
        SigningIdentity::from_pkcs12_file(&p12, &p12_pw)?
    } else if let (Some(c), Some(k)) = (cert_pem, key_pem) {
        SigningIdentity::from_pem_files(&c, &k, key_pw.as_deref().map(String::as_str))?
    } else {
        bail!("provide either `--p12 <cert.p12>` or `--cert <cert.pem> --key <key.pem>`");
    };

    let doc = open_pdf(&input, &pdf_pw, safe_io, &ResourceLimits::default())?;
    if let Some(rect) = custom_rect {
        opts.appearance.rect = rect;
    } else if opts.appearance.visible
        && let Ok(metrics) = doc.page_metrics(opts.appearance.page)
    {
        let w = 220.0f32.min((metrics.width_pt - 36.0).max(120.0));
        let h = 62.0f32;
        let x0 = (metrics.width_pt - w - 24.0).max(18.0);
        let y0 = (metrics.height_pt - h - 24.0).max(18.0);
        opts.appearance.rect = PageRect::new(x0, y0, x0 + w, y0 + h);
    }

    sign_pdf(&doc, &identity, &opts, &out, None)?;
    println!(
        "Signed {} -> {} (signer={}, profile={})",
        input.display(),
        out.display(),
        identity.signer_display_name(),
        opts.sub_filter.as_pdf_name()
    );
    Ok(())
}

/// `rpg-cli verify <pdf> [--trust-ca <ca.pem>]... [--import-ca <ca.pem>] [--strict-trust] [--password PW] [--json] [--safe-io]`
#[allow(clippy::too_many_lines)] // Legacy >90 lines; split when refactored
pub(crate) fn cmd_verify(args: &[String]) -> Result<()> {
    let mut input: Option<PathBuf> = None;
    let mut trust_cas: Vec<PathBuf> = Vec::new();
    let mut import_ca: Option<PathBuf> = None;
    let mut password = String::new();
    let mut as_json = false;
    let mut strict_trust = false;
    let mut safe_io = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--trust-ca" => trust_cas.push(PathBuf::from(next_arg(args, &mut i, "--trust-ca")?)),
            "--import-ca" => {
                import_ca = Some(PathBuf::from(next_arg(args, &mut i, "--import-ca")?))
            }
            "--password" => password = next_arg(args, &mut i, "--password")?,
            "--json" => as_json = true,
            "--strict-trust" => strict_trust = true,
            "--safe-io" => safe_io = true,
            s if !s.starts_with('-') && input.is_none() => input = Some(PathBuf::from(s)),
            other => bail!("unexpected verify argument `{other}`"),
        }
        i += 1;
    }

    if let Some(ca_path) = import_ca {
        let dest = TrustStore::import_file_to_default_dir(&ca_path)?;
        println!("Imported trusted CA -> {}", dest.display());
        if input.is_none() {
            return Ok(());
        }
    }

    let input = input.context("usage: rpg-cli verify <pdf> [--trust-ca <ca.pem>] [--json]")?;
    let mut store = TrustStore::load_default();
    for ca in &trust_cas {
        store.add_file(ca)?;
    }

    let doc = open_pdf(&input, &password, safe_io, &ResourceLimits::default())?;
    let reports = verify_signatures(&doc, &store)?;

    if as_json {
        println!("{}", serde_json::to_string_pretty(&reports)?);
    } else if reports.is_empty() {
        println!("No digital signatures found in {}.", input.display());
    } else {
        println!("Signatures in {} ({}):", input.display(), reports.len());
        for (idx, r) in reports.iter().enumerate() {
            let integrity_str = match &r.integrity {
                IntegrityStatus::Valid => "VALID".to_owned(),
                IntegrityStatus::Tampered(m) => format!("TAMPERED ({m})"),
                IntegrityStatus::UnsupportedAlgorithm(m) => format!("UNSUPPORTED ({m})"),
                IntegrityStatus::Malformed(m) => format!("MALFORMED ({m})"),
            };
            let trust_str = match &r.trust {
                TrustStatus::TrustedByStore => "Trusted (Offline CA Store)".to_owned(),
                TrustStatus::SelfSigned => "Self-Signed (Not in Trust Store)".to_owned(),
                TrustStatus::UntrustedChain(m) => format!("Untrusted ({m})"),
                TrustStatus::Expired => "Expired Certificate".to_owned(),
                TrustStatus::NotYetValid => "Certificate Not Yet Valid".to_owned(),
            };
            let cov_str = match r.coverage {
                RevisionCoverage::WholeFile => "Whole file",
                RevisionCoverage::IncrementalUpdatesAfterSignature {
                    doc_mdp_violated: true,
                } => "Modified after signature (DocMDP /P 1 VIOLATED)",
                RevisionCoverage::IncrementalUpdatesAfterSignature {
                    doc_mdp_violated: false,
                } => "Incremental updates appended after signature",
            };
            println!(
                "  [{}] {} | Signer: {} | Integrity: {} | Trust: {}",
                idx + 1,
                r.field_name,
                r.signer_name,
                integrity_str,
                trust_str
            );
            println!(
                "      Profile: {} | Digest: {} | Key: {} | Coverage: {}",
                r.sub_filter.as_pdf_name(),
                r.digest_algorithm,
                r.signature_algorithm,
                cov_str
            );
            for w in &r.warnings {
                println!("      Warning: {w}");
            }
        }
    }

    let any_invalid = reports.iter().any(|r| {
        !r.is_cryptographically_valid()
            || matches!(
                r.coverage,
                RevisionCoverage::IncrementalUpdatesAfterSignature {
                    doc_mdp_violated: true
                }
            )
    });
    let any_untrusted = strict_trust
        && (reports.is_empty()
            || reports
                .iter()
                .any(|r| !matches!(r.trust, TrustStatus::TrustedByStore)));
    if any_invalid {
        bail!("one or more PDF digital signatures failed verification or violated DocMDP /P 1");
    }
    if any_untrusted {
        bail!(
            "document has no trusted signatures anchored in the offline TrustStore (--strict-trust)"
        );
    }
    Ok(())
}

fn write_private_key_file(path: &std::path::Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write as _;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    file.write_all(bytes)?;
    Ok(())
}

fn yes_no(v: bool) -> &'static str {
    if v { "allowed" } else { "restricted" }
}
