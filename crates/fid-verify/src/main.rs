//! The program `fid-verify` (spec node `TRUST.VERIFY.CLI`); all of it is in [`fid_verify::cli`] and, after the word
//! `mcp`, in [`fid_verify::mcp`] and, after `replay`, in
//! [`fid_verify::replay`].

use fid_pkg::reader::FileOpener;
use fid_verify::{cli, mcp, replay};
use std::ffi::OsString;
use std::io::Write;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if let Some((_, rest)) = args.split_first().filter(|(first, _)| *first == mcp::SUBCOMMAND) {
        return ExitCode::from(mcp::run(rest, std::io::stdin().lock(), std::io::stdout().lock(), std::io::stderr()));
    }
    let json = args.iter().any(|a| a == "--json");
    let mut out = match args.iter().map(|a| a.to_str()).collect::<Option<Vec<&str>>>() {
        Some(args) if args.first() == Some(&replay::SUBCOMMAND) => replay::run(&FileOpener, &args[1..]),
        Some(args) => cli::run(&FileOpener, cli::PROGRAM, &args),
        None => cli::usage_error(cli::PROGRAM, "an argument is not Unicode text", json),
    };
    let mut stdout = std::io::stdout().lock();
    if let Err(e) = stdout.write_all(&out.stdout).and_then(|()| stdout.flush()) {
        // Nobody saw the whole report, so do not exit as if somebody had.
        out = cli::write_error(&e, json);
    }
    // Nothing is left to tell if this fails; the exit code says it.
    let _ = std::io::stderr().write_all(&out.stderr);
    ExitCode::from(out.code)
}
