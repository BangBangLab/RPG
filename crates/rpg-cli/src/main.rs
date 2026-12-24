//! Headless CLI entrypoint for RPG (Rust PDF Glyph).
//!
//! Shares core library crates with the desktop GUI while maintaining zero GUI dependencies.
#![forbid(unsafe_code)]

mod args;
mod author_cmds;
mod batch_cmds;
mod bench;
mod commands;
mod convert_cmds;
mod diff_cmds;
mod edit_cmds;
mod page_cmds;
mod pdfa_cmds;
mod security_cmds;

use anyhow::{Result, bail};
use std::process::ExitCode;

fn main() -> ExitCode {
    let outcome = std::thread::Builder::new()
        .name("rpg-cli".into())
        .stack_size(24 * 1024 * 1024)
        .spawn(run)
        .map_err(anyhow::Error::from)
        .and_then(|handle| {
            handle
                .join()
                .map_err(|_| anyhow::anyhow!("RPG CLI worker terminated unexpectedly"))?
        });

    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("rpg-cli: {err:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        print_help();
        return Ok(());
    }
    if matches!(args[0].as_str(), "-V" | "--version") {
        println!("RPG (Rust PDF Glyph) {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    match args[0].as_str() {
        "info" => commands::cmd_info(&args[1..]),
        "render" => commands::cmd_render(&args[1..]),
        "text" => commands::cmd_text(&args[1..]),
        "search" => commands::cmd_search(&args[1..]),
        "ocr" => commands::cmd_ocr(&args[1..]),
        "merge" => page_cmds::cmd_merge(&args[1..]),
        "split" => page_cmds::cmd_split(&args[1..]),
        "organize" => page_cmds::cmd_organize(&args[1..]),
        "annotate" => author_cmds::cmd_annotate(&args[1..]),
        "redact" => author_cmds::cmd_redact(&args[1..]),
        "forms" => author_cmds::cmd_forms(&args[1..]),
        "fill-form" => author_cmds::cmd_fill_form(&args[1..]),
        "inspect-blocks" => edit_cmds::cmd_inspect_blocks(&args[1..]),
        "edit-content" => edit_cmds::cmd_edit_content(&args[1..]),
        "design-form" => edit_cmds::cmd_design_form(&args[1..]),
        "export" => convert_cmds::cmd_export(&args[1..]),
        "create" => convert_cmds::cmd_create(&args[1..]),
        "permissions" => security_cmds::cmd_permissions(&args[1..]),
        "protect" => security_cmds::cmd_protect(&args[1..]),
        "unlock" => security_cmds::cmd_unlock(&args[1..]),
        "gen-cert" => security_cmds::cmd_gen_cert(&args[1..]),
        "sign" => security_cmds::cmd_sign(&args[1..]),
        "verify" => security_cmds::cmd_verify(&args[1..]),
        "pdfa-audit" => pdfa_cmds::cmd_pdfa_audit(&args[1..]),
        "pdfa-export" => pdfa_cmds::cmd_pdfa_export(&args[1..]),
        "diff" => diff_cmds::cmd_diff(&args[1..]),
        "batch" => batch_cmds::cmd_batch(&args[1..]),
        "devices" => commands::cmd_devices(),
        "bench" => bench::cmd_bench(&args[1..]),
        other => bail!("unknown command `{other}` (run `rpg-cli --help` for usage)"),
    }
}

fn print_help() {
    println!(
        "RPG (Rust PDF Glyph) {} — Pure-Rust PDF Toolkit\n\n\
         USAGE:\n\
         \trpg-cli <COMMAND> [OPTIONS]\n\n\
         COMMANDS:\n\
         \tinfo     <pdf> [--password PW] [--safe-io]\n\
         \trender   <pdf> --out <dir> [--pages RANGE] [--dpi 150] [--theme normal|sepia|dark]\n\
         \ttext     <pdf> [--pages RANGE] [--json]\n\
         \tsearch   <pdf> <query> [--case-sensitive] [--regex] [--whole-word]\n\
         \tocr       <pdf> [--out searchable.pdf] [--text-out out.txt] [--pages RANGE]\n\
         \tmerge     <in1.pdf> <in2.pdf> ... --out <merged.pdf>\n\
         \tsplit     <pdf> --ranges \"1-2;3-4\" --out-dir <dir> [--prefix part]\n\
         \torganize  <pdf> --out <out.pdf> [--pages ...] [--rotate 1:90] [--delete 2] [--insert-pdf other.pdf:1-2@2] [--replace-pdf other.pdf:1@2] [--insert-image img.png@1]\n\
         \tannotate  <pdf> --out <out.pdf> --page 1 --kind highlight|note|stamp ... --rect ...\n\
         \tredact    <pdf> --out <out.pdf> (--match QUERY [--regex] | --page N --rect ...)\n\
         \tforms     <pdf> [--json]\n\
         \tfill-form <pdf> --out <out.pdf> --set Field=Value ...\n\
         \tinspect-blocks <pdf> [--page 1] [--json]\n\
         \tedit-content <pdf> --out <out.pdf> [--replace-text ...] [--add-text ...] [--add-image ...]\n\
         \tdesign-form <pdf> --out <out.pdf> --add <text|checkbox|radio|choice|signature>:<name>@<page>:<x0>,<y0>,<x1>,<y1> [--delete <name>]\n\
         \texport      <pdf> --out <out|dir> [--to md|html|docx|txt|csv|xlsx|png|jpg|webp|tiff]\n\
         \tcreate      <in1> [in2...] --out <out.pdf> [--page-size a4|letter|fit] [--ocr] [--pdfa 1b|2b|2u|3b|3u|4] [--embed-source]\n\
         \tpdfa-audit  <pdf> [--target 1b|2b|2u|3b|3u|4] [--json]\n\
         \tpdfa-export <in.pdf> --out <out.pdf> [--level 2u] [--mode raster-text|vector] [--dpi 200]\n\
         \tdiff        <base.pdf> <target1.pdf> [target2...] [--align smart|positional] [--html out.html] [--json out.json] [--md out.md] [--pdf out.pdf] [--fail-on-diff]\n\
         \tbatch       --in <dir|file>... --out-dir <dir> (--recipe <pipeline.json> | --op ocr|pdfa|audit-pdfa|export|create|encrypt|unlock|sign|verify|redact|merge|watermark)\n\
         \tpermissions <pdf> [--password PW] [--json]\n\
         \tprotect     <in.pdf> --out <out.pdf> [--user-password PW] [--owner-password PW] [--algo aes256|aes128] [--no-copy ...]\n\
         \tunlock      <in.pdf> --out <out.pdf> --owner-password PW\n\
         \tgen-cert    --out <cert.p12> --cn <name> --password <pw> [--algo p256|p384|rsa2048]\n\
         \tsign        <in.pdf> --out <out.pdf> --p12 <cert.p12> --p12-password <pw> [--profile pades|pkcs7] [--visible] [--doc-mdp 1|2|3]\n\
         \tverify      <pdf> [--trust-ca <ca.pem>] [--strict-trust] [--json]\n\
         \tdevices     List available OCR compute devices\n\
         \tbench     [--pages 2000] [--target-mib 128] [--ocr-pages 2] [--safe-io]",
        env!("CARGO_PKG_VERSION")
    );
}
