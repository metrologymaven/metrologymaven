//! CLI binary for `fid-shell-ci` (`VIZ.SHELL.THEME.CHECK`).
//!
//! Usage:
//!   `fid-shell-ci theme-check [--package <dir> | --bundled] [--density comfortable|compact] [--json]`
//!
//! Exit codes:
//!   - `0`: all checks passed (`0` findings)
//!   - `1`: one or more contrast, focus-visible, or target-size findings detected
//!   - `2`: invalid arguments, I/O error, or corrupt/missing token package

#![forbid(unsafe_code)]

use fid_shell::DensityMode;
use fid_shell_ci::theme_check::{run_theme_check_bundled, run_theme_check_on_dir, ThemeCheckConfig, ThemeCheckError};
use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str =
    "Usage: fid-shell-ci theme-check [--package <dir> | --bundled] [--density comfortable|compact] [--json]";

enum SourceMode {
    Bundled,
    Package(PathBuf),
}

struct CliArgs {
    source: SourceMode,
    density: DensityMode,
    json: bool,
}

fn main() -> ExitCode {
    let raw: Vec<String> = env::args().skip(1).collect();
    if raw.is_empty() || matches!(raw.first().map(String::as_str), Some("-h" | "--help")) {
        if raw.is_empty() {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }

    match parse_args(&raw) {
        Ok(Some(args)) => run_cli(args),
        Ok(None) => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Err(msg) => {
            eprintln!("error: {msg}\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn parse_args(args: &[String]) -> Result<Option<CliArgs>, String> {
    let Some(sub) = args.first().map(String::as_str) else {
        return Err("missing subcommand".to_string());
    };
    if sub != "theme-check" {
        return Err(format!("unknown subcommand {sub:?}; expected \"theme-check\""));
    }

    let mut package_dir: Option<PathBuf> = None;
    let mut bundled = false;
    let mut density = DensityMode::Comfortable;
    let mut json = false;

    let mut idx = 1usize;
    while idx < args.len() {
        match args[idx].as_str() {
            "-h" | "--help" => return Ok(None),
            "--bundled" => {
                bundled = true;
                idx += 1;
            }
            "--json" => {
                json = true;
                idx += 1;
            }
            "--package" => {
                let Some(val) = args.get(idx + 1) else {
                    return Err("--package requires a directory path".to_string());
                };
                if package_dir.is_some() {
                    return Err("--package specified more than once".to_string());
                }
                package_dir = Some(PathBuf::from(val));
                idx += 2;
            }
            "--density" => {
                let Some(val) = args.get(idx + 1) else {
                    return Err("--density requires \"comfortable\" or \"compact\"".to_string());
                };
                density = DensityMode::parse(val)
                    .ok_or_else(|| format!("invalid --density {val:?}; expected comfortable|compact"))?;
                idx += 2;
            }
            other => {
                return Err(format!("unrecognized argument {other:?}"));
            }
        }
    }

    if bundled && package_dir.is_some() {
        return Err("--package and --bundled are mutually exclusive".to_string());
    }

    let source = match package_dir {
        Some(dir) => SourceMode::Package(dir),
        None => SourceMode::Bundled,
    };

    Ok(Some(CliArgs { source, density, json }))
}

fn run_cli(args: CliArgs) -> ExitCode {
    let config = ThemeCheckConfig { density: args.density, ..ThemeCheckConfig::default() };
    let res = match &args.source {
        SourceMode::Bundled => run_theme_check_bundled(&config),
        SourceMode::Package(dir) => run_theme_check_on_dir(dir, &config),
    };

    match res {
        Ok(report) => {
            if args.json {
                match report.to_canonical_json() {
                    Ok(text) => println!("{text}"),
                    Err(e) => {
                        eprintln!("error: {e}");
                        return ExitCode::from(2);
                    }
                }
            } else {
                print!("{}", report.format_human());
            }
            if report.passed {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
        Err(e) => {
            print_error(&e);
            ExitCode::from(2)
        }
    }
}

fn print_error(err: &ThemeCheckError) {
    eprintln!("error: {err}");
}
