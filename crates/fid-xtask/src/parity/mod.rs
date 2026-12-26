//! Feature coverage from registry and acceptance-test evidence (ECO.PARITY).
mod drift;
mod generate;
mod io;
mod model;
mod status;
mod trace;

use io::{publish, read};
use model::{cell, digest, number, obj, percent, text, valid_revision, Seed, Trace};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

// A byte limit alone allows millions of tiny JSON objects. This also leaves
// room for a generated trace (15 elements per seed, plus its references).
fn parse(bytes: &[u8]) -> Result<fid_canon::CValue, fid_canon::CanonError> {
    fid_canon::parse_with_budget(bytes, fid_canon::MAX_INPUT_BYTES, fid_canon::MAX_DEPTH, 2_000_000)
}

pub(super) const USAGE: &str = "usage: cargo xtask parity trace --tree <root> --manifest <json> --tests <json> [--revision <id>] [--json] [--out <dir>]
       cargo xtask parity gen --trace <json> --out <dir> [--release <tag>]
       cargo xtask parity status --trace <json> --apps-status <json> --scope-map <toml> --out <dir> [--strict] [--release <tag>]
       cargo xtask parity drift --report <dir> --inputs <dir>";

pub(super) fn run(args: &[String]) -> ExitCode {
    match execute(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

fn execute(args: &[String]) -> Result<(), String> {
    let mut args = args.iter().map(String::as_str);
    let command = args.next().ok_or(USAGE)?;
    let (required, optional, flags, input_code, io_code) = match command {
        "trace" => ("--tree --manifest --tests", "--out --revision", "--json", "TRACE-INPUT", "TRACE-IO"),
        "gen" => ("--trace --out", "--release", "", "PARITY-TRACE", "PARITY-IO"),
        "status" => ("--trace --apps-status --scope-map --out", "--release", "--strict", "STATUS-INPUT", "STATUS-IO"),
        "drift" => ("--report --inputs", "", "", "DRIFT-INPUT", "DRIFT-IO"),
        _ => return Err(USAGE.into()),
    };
    let usage = || format!("{input_code} {USAGE}");
    let mut opts = BTreeMap::new();
    while let Some(key) = args.next() {
        let value = if flags.split_whitespace().any(|k| k == key) {
            ""
        } else if required.split_whitespace().chain(optional.split_whitespace()).any(|k| k == key) {
            args.next().filter(|s| !s.is_empty() && !s.starts_with("--")).ok_or_else(usage)?
        } else {
            return Err(usage());
        };
        if opts.insert(key, value).is_some() {
            return Err(usage());
        }
    }
    let path = |key: &str| opts.get(key).map(Path::new).ok_or_else(usage);
    let input = |key: &str| read(path(key)?).map_err(|e| format!("{input_code} {key}: {e}"));
    let output_error = |e| format!("{io_code} {e}");
    if command == "drift" {
        return drift::check(path("--report")?, path("--inputs")?);
    }
    if command == "trace" {
        let trace = trace::build(
            path("--tree")?,
            &input("--manifest")?,
            &input("--tests")?,
            opts.get("--revision").copied(),
            trace::Budget::default(),
        )?;
        let bytes = trace.bytes(fid_canon::MAX_INPUT_BYTES).map_err(|e| format!("TRACE-INPUT {e}"))?;
        if let Some(dir) = opts.get("--out") {
            publish(Path::new(dir), &[("trace.json", &bytes)]).map_err(output_error)?;
        }
        if opts.contains_key("--json") || !opts.contains_key("--out") {
            std::io::stdout().lock().write_all(&bytes).map_err(|e| format!("TRACE-IO {e}"))?;
        }
        return Ok(());
    }

    let mut out = PathBuf::from(path("--out")?);
    if let Some(tag) = opts.get("--release") {
        if !valid_revision(tag) || tag.ends_with('.') {
            return Err(format!("{io_code} invalid release tag"));
        }
        out.push(tag);
    }
    let trace = input("--trace")?;
    let release = opts.get("--release").copied();
    let result = if command == "status" {
        generate::reports(&trace, Some((&input("--apps-status")?, &input("--scope-map")?)), release)
    } else {
        generate::reports(&trace, None, release)
    }
    .map_err(|e| format!("{input_code} {e}"))?;
    let (json, md) = if command == "gen" { ("parity.json", "parity.md") } else { ("status.json", "status.md") };
    publish(&out, &[(json, &result.json), (md, &result.md)]).map_err(output_error)?;
    if opts.contains_key("--strict") && result.findings {
        return Err("STATUS-FINDINGS see status.md".into());
    }
    Ok(())
}
