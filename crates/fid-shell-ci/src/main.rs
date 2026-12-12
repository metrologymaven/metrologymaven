//! CLI binary for `fid-shell-ci` (`VIZ.SHELL.THEME.CHECK`, `VIZ.SHELL.PALETTE.FORMS`, `VIZ.SHELL.PALETTE.KEYMAP`).
//!
//! Usage:
//!   `fid-shell-ci theme-check [--package <dir> | --bundled] [--density comfortable|compact] [--json]`
//!   `fid-shell-ci forms-check --manifest <path> [--catalogue <path>] [--json]`
//!   `fid-shell-ci keymap-check --manifest <path> [--src-root <dir>] [--scope-namespaces <csv>] [--json]`
//!
//! Exit codes:
//!   - `0`: all checks passed (`0` findings)
//!   - `1`: one or more check findings detected (contrast/focus/target-size, unsupported schema constructs, unreachable action, conflict/reserved key, or hand-authored menu)
//!   - `2`: invalid arguments, I/O error, symlink refused, or corrupt/missing token package or manifest

#![forbid(unsafe_code)]

use fid_shell::DensityMode;
use fid_shell_ci::forms_check::run_forms_check_on_file;
use fid_shell_ci::keymap_check::run_keymap_check_on_file;
use fid_shell_ci::theme_check::{run_theme_check_bundled, run_theme_check_on_dir, ThemeCheckConfig, ThemeCheckError};
use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "Usage:\n  \
    fid-shell-ci theme-check [--package <dir> | --bundled] [--density comfortable|compact] [--json]\n  \
    fid-shell-ci forms-check --manifest <path> [--catalogue <path>] [--json]\n  \
    fid-shell-ci keymap-check --manifest <path> [--src-root <dir>] [--scope-namespaces <csv>] [--json]";

enum SourceMode {
    Bundled,
    Package(PathBuf),
}

enum Subcommand {
    Theme { source: SourceMode, density: DensityMode, json: bool },
    Forms { manifest: PathBuf, catalogue: Option<PathBuf>, json: bool },
    Keymap { manifest: PathBuf, src_root: Option<PathBuf>, scope_namespaces: Option<Vec<String>>, json: bool },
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
        Ok(Some(cmd)) => run_cli(cmd),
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

fn parse_args(args: &[String]) -> Result<Option<Subcommand>, String> {
    let Some(sub) = args.first().map(String::as_str) else {
        return Err("missing subcommand".to_string());
    };
    match sub {
        "theme-check" => parse_theme_check(&args[1..]),
        "forms-check" => parse_forms_check(&args[1..]),
        "keymap-check" => parse_keymap_check(&args[1..]),
        other => {
            Err(format!("unknown subcommand {other:?}; expected \"theme-check\", \"forms-check\", or \"keymap-check\""))
        }
    }
}

fn parse_theme_check(args: &[String]) -> Result<Option<Subcommand>, String> {
    let mut package_dir: Option<PathBuf> = None;
    let mut bundled = false;
    let mut density = DensityMode::Comfortable;
    let mut json = false;

    let mut idx = 0usize;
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

    Ok(Some(Subcommand::Theme { source, density, json }))
}

fn parse_forms_check(args: &[String]) -> Result<Option<Subcommand>, String> {
    let mut manifest: Option<PathBuf> = None;
    let mut catalogue: Option<PathBuf> = None;
    let mut json = false;

    let mut idx = 0usize;
    while idx < args.len() {
        match args[idx].as_str() {
            "-h" | "--help" => return Ok(None),
            "--json" => {
                json = true;
                idx += 1;
            }
            "--manifest" => {
                let Some(val) = args.get(idx + 1) else {
                    return Err("--manifest requires a file path".to_string());
                };
                if manifest.is_some() {
                    return Err("--manifest specified more than once".to_string());
                }
                manifest = Some(PathBuf::from(val));
                idx += 2;
            }
            "--catalogue" => {
                let Some(val) = args.get(idx + 1) else {
                    return Err("--catalogue requires a file path".to_string());
                };
                if catalogue.is_some() {
                    return Err("--catalogue specified more than once".to_string());
                }
                catalogue = Some(PathBuf::from(val));
                idx += 2;
            }
            other => {
                return Err(format!("unrecognized argument {other:?}"));
            }
        }
    }

    let Some(manifest_path) = manifest else {
        return Err("--manifest <path> is required for forms-check".to_string());
    };

    Ok(Some(Subcommand::Forms { manifest: manifest_path, catalogue, json }))
}

fn parse_keymap_check(args: &[String]) -> Result<Option<Subcommand>, String> {
    let mut manifest: Option<PathBuf> = None;
    let mut src_root: Option<PathBuf> = None;
    let mut scope_namespaces: Option<Vec<String>> = None;
    let mut json = false;

    let mut idx = 0usize;
    while idx < args.len() {
        match args[idx].as_str() {
            "-h" | "--help" => return Ok(None),
            "--json" => {
                json = true;
                idx += 1;
            }
            "--manifest" => {
                let Some(val) = args.get(idx + 1) else {
                    return Err("--manifest requires a file path".to_string());
                };
                if manifest.is_some() {
                    return Err("--manifest specified more than once".to_string());
                }
                manifest = Some(PathBuf::from(val));
                idx += 2;
            }
            "--src-root" => {
                let Some(val) = args.get(idx + 1) else {
                    return Err("--src-root requires a directory path".to_string());
                };
                if src_root.is_some() {
                    return Err("--src-root specified more than once".to_string());
                }
                src_root = Some(PathBuf::from(val));
                idx += 2;
            }
            "--scope-namespaces" => {
                let Some(val) = args.get(idx + 1) else {
                    return Err("--scope-namespaces requires a comma-separated namespace list".to_string());
                };
                if scope_namespaces.is_some() {
                    return Err("--scope-namespaces specified more than once".to_string());
                }
                let parsed: Vec<String> =
                    val.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect();
                if parsed.is_empty() {
                    return Err("--scope-namespaces must not be empty".to_string());
                }
                scope_namespaces = Some(parsed);
                idx += 2;
            }
            other => {
                return Err(format!("unrecognized argument {other:?}"));
            }
        }
    }

    let Some(manifest_path) = manifest else {
        return Err("--manifest <path> is required for keymap-check".to_string());
    };

    Ok(Some(Subcommand::Keymap { manifest: manifest_path, src_root, scope_namespaces, json }))
}

fn run_cli(cmd: Subcommand) -> ExitCode {
    match cmd {
        Subcommand::Theme { source, density, json } => {
            let config = ThemeCheckConfig { density, ..ThemeCheckConfig::default() };
            let res = match &source {
                SourceMode::Bundled => run_theme_check_bundled(&config),
                SourceMode::Package(dir) => run_theme_check_on_dir(dir, &config),
            };
            match res {
                Ok(report) => {
                    if json {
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
                    print_theme_error(&e);
                    ExitCode::from(2)
                }
            }
        }
        Subcommand::Forms { manifest, catalogue, json } => {
            match run_forms_check_on_file(&manifest, catalogue.as_deref()) {
                Ok(audit) => {
                    if json {
                        match audit.to_canonical_json() {
                            Ok(text) => println!("{text}"),
                            Err(e) => {
                                eprintln!("error: {e}");
                                return ExitCode::from(2);
                            }
                        }
                    } else {
                        print!("{}", audit.format_human());
                    }
                    if audit.passed {
                        ExitCode::SUCCESS
                    } else {
                        ExitCode::from(1)
                    }
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::from(2)
                }
            }
        }
        Subcommand::Keymap { manifest, src_root, scope_namespaces, json } => {
            match run_keymap_check_on_file(&manifest, src_root.as_deref(), scope_namespaces.as_deref(), None) {
                Ok(audit) => {
                    if json {
                        match audit.to_canonical_json() {
                            Ok(text) => println!("{text}"),
                            Err(e) => {
                                eprintln!("error: {e}");
                                return ExitCode::from(2);
                            }
                        }
                    } else {
                        print!("{}", audit.format_human());
                    }
                    if audit.passed {
                        ExitCode::SUCCESS
                    } else {
                        ExitCode::from(1)
                    }
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::from(2)
                }
            }
        }
    }
}

fn print_theme_error(err: &ThemeCheckError) {
    eprintln!("error: {err}");
}
