//! The program `fid-verify` (spec node `TRUST.VERIFY.CLI`); all of it is in [`fid_verify::cli`].

use fid_pkg::reader::FileOpener;
use fid_verify::cli::{self, Output};
use fid_verify::report::EXIT_INTERNAL;
use std::io::Write;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Result<Vec<String>, _> = std::env::args_os().skip(1).map(std::ffi::OsString::into_string).collect();
    let Output { mut code, stdout, mut stderr } = match &args {
        Ok(args) => cli::run(&FileOpener, cli::PROGRAM, &args.iter().map(String::as_str).collect::<Vec<_>>()),
        Err(_) => cli::usage_error(cli::PROGRAM, "an argument is not Unicode text", false),
    };
    let mut out = std::io::stdout().lock();
    if let Err(e) = out.write_all(&stdout).and_then(|()| out.flush()) {
        // Nobody saw the whole report, so do not exit as if somebody had.
        code = EXIT_INTERNAL;
        stderr.extend_from_slice(format!("error: cannot write the report: {e}\n").as_bytes());
    }
    // Nothing is left to tell if this fails; the exit code says it.
    let _ = std::io::stderr().write_all(&stderr);
    ExitCode::from(code)
}
