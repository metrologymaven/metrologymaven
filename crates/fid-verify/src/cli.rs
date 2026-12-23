//! The command line of `fid-verify <package>`, which is also the one of `fid verify package`
//! (spec node `TRUST.VERIFY.CLI`).
//!
//! The report goes to standard output. If there is none, standard output stays empty and the
//! error goes to standard error.

use crate::command::{verify_package, VerifyError, VerifyParams};
use crate::report::{EXIT_PASS, REPORT_VERSION, TOOL_NAME, TOOL_VERSION};
use fid_canon::{to_canonical_bytes, CValue};
use fid_pkg::reader::PackageOpener;
use fid_pkg::FORMAT_VERSION;

use std::collections::BTreeMap;

/// Name of the program.
pub const PROGRAM: &str = TOOL_NAME;
/// The same command line in the main program.
pub const FID_PROGRAM: &str = "fid verify package";

const HELP: &str = "\
Checks a Result Package: files, signatures, journal chain and result links. Works offline.

  --trust-root <file>  the keys you trust; without it no signature is trusted
  --revoked <file>     keys that were revoked
  --keys <file>        keys you know but do not trust, to tell their signatures from unknown ones
  --as-of <time>       report keys whose validity ended before this time (like 2026-03-01T00:00:00Z)
  --replay             also compute the results again, see `fid-verify replay --help`
  --fail-fast          skip the sections after the first one that fails
  --json               print the whole report as JSON, or the error
  --version            alone or with --json: the versions of program, report and package format
  --help               alone: print this text
  mcp                  as the first word: serve the checks to an AI client, see `fid-verify mcp --help`;
                       a package of that name is checked as ./mcp
  replay               as the first word: only compute the results again, see `fid-verify replay --help`
  --                   what follows is the package, even if it begins with a hyphen; scripts
                       that do not choose the file name themselves need this

Exit code: 0 passed (or help or version printed); otherwise the sum of 1 signatures, 2 chain or links, 4 other results on
replay, 8 replay not possible. 64 damaged or malformed file, 65 wrong arguments or a file that
cannot be opened, 70 other error.
";

/// What to print, and the exit code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub code: u8,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

fn usage_line(program: &str) -> String {
    format!(
        "usage: {program} <package> [--trust-root <file>] [--revoked <file>] [--keys <file>] [--as-of <time>] [--replay] [--fail-fast] [--json]\n"
    )
}

pub(crate) fn failure(e: &VerifyError, json: bool) -> Output {
    let stderr = if json {
        let mut b = e.to_canonical_bytes();
        b.push(b'\n');
        b
    } else {
        format!("error: {}\n", e.message()).into_bytes()
    };
    Output { code: e.exit_code(), stdout: Vec::new(), stderr }
}

/// For a report that could not be written.
pub fn write_error(e: &std::io::Error, json: bool) -> Output {
    failure(&VerifyError::Write(e.to_string()), json)
}

/// Wrong arguments.
pub fn usage_error(program: &str, message: &str, json: bool) -> Output {
    let mut out = failure(&VerifyError::Params(message.to_string()), json);
    if !json {
        out.stderr.extend_from_slice(usage_line(program).as_bytes());
    }
    out
}

fn version(json: bool) -> Vec<u8> {
    let (tool, report, format) = (TOOL_VERSION, REPORT_VERSION, FORMAT_VERSION);
    if !json {
        return format!("{TOOL_NAME} {tool}, report {report}, package format {format}\n").into_bytes();
    }
    let text = |s: &str| CValue::Str(s.to_string());
    let mut b = to_canonical_bytes(&CValue::Obj(BTreeMap::from([
        ("name".to_string(), text(TOOL_NAME)),
        ("version".to_string(), text(tool)),
        ("report_version".to_string(), text(report)),
        ("package_format_versions".to_string(), CValue::Arr(vec![text(&format.to_string())])),
    ])))
    .unwrap_or_default();
    b.push(b'\n');
    b
}

/// Runs the program `program` with `args`, the words after its name.
pub fn run(opener: &dyn PackageOpener, program: &str, args: &[&str]) -> Output {
    // Known before the other arguments are read, so that each error has the right form.
    let options = args.split(|a| *a == "--").next().unwrap_or_default();
    let json = options.contains(&"--json");
    let wrong = |message: &str| usage_error(program, message, json);
    let shown = |stdout: Vec<u8>| Output { code: EXIT_PASS, stdout, stderr: Vec::new() };
    // Exit code 0 without a check, so only for whoever asks for nothing else.
    if options.iter().any(|a| matches!(*a, "--help" | "-h")) {
        return match args.len() {
            1 => shown(format!("{}\n{HELP}", usage_line(program)).into_bytes()),
            _ => wrong("--help goes alone"),
        };
    }
    if options.contains(&"--version") {
        return match args.len() {
            1 => shown(version(false)),
            2 if json => shown(version(true)),
            _ => wrong("--version goes with --json only"),
        };
    }

    let mut p = VerifyParams::default();
    let mut package: Option<&str> = None;
    let (mut seen_json, mut only_names) = (false, false);
    let mut it = args.iter().copied();
    while let Some(a) = it.next() {
        let flag = match a {
            _ if only_names || !a.starts_with('-') => {
                if package.replace(a).is_some() {
                    return wrong("more than one package");
                }
                continue;
            }
            "--" => {
                only_names = true;
                continue;
            }
            "--json" => std::mem::replace(&mut seen_json, true),
            "--replay" => p.replay.replace(true).is_some(),
            "--fail-fast" => p.fail_fast.replace(true).is_some(),
            "--trust-root" | "--revoked" | "--keys" | "--as-of" => {
                let slot = match a {
                    "--trust-root" => &mut p.trust_root,
                    "--revoked" => &mut p.revoked,
                    "--keys" => &mut p.keys,
                    _ => &mut p.as_of,
                };
                match it.next() {
                    Some(v) if !v.starts_with('-') => slot.replace(v.to_string()).is_some(),
                    _ => return wrong(&format!("{a} needs a value")),
                }
            }
            _ => return wrong(&format!("unknown option {a}")),
        };
        if flag {
            return wrong(&format!("{a} is there twice"));
        }
    }
    let Some(package) = package else { return wrong("no package given") };
    p.package = package.to_string();

    let report = match verify_package(opener, p) {
        Ok(r) => r,
        Err(e) => return failure(&e, json),
    };
    let stdout = if json {
        match report.to_canonical_bytes() {
            Ok(mut b) => {
                b.push(b'\n');
                b
            }
            Err(e) => return failure(&VerifyError::Write(e.to_string()), json),
        }
    } else {
        report.summary().into_bytes()
    };
    Output { code: report.exit_code, stdout, stderr: Vec::new() }
}
