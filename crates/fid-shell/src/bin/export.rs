//! `fid-shell-export` CLI: exports canonical `panels.json` or the 4×4 `audit-ui` artifact matrix
//! for out-of-process `fid-northstar audit-ui --require-matrix --json`.

#![forbid(unsafe_code)]

use fid_shell::{export_audit_matrix, DockHost, ShellError};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "\
usage:
  fid-shell-export panels <out-file>
  fid-shell-export audit-ui <out-dir> [--repo-root <dir>]";

fn default_repo_root() -> Result<PathBuf, ShellError> {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or_else(|| ShellError::Io("unable to resolve workspace root".into()))
}

fn run(args: &[String]) -> Result<(), ShellError> {
    match args.first().map(String::as_str) {
        Some("panels") => {
            let Some(out_file) = args.get(1) else {
                return Err(ShellError::Data(USAGE.to_string()));
            };
            if args.len() != 2 {
                return Err(ShellError::Data(USAGE.to_string()));
            }
            let mut host = DockHost::new(1);
            host.register_demo_panels()?;
            let bytes = host.export_panels_json()?;
            let dest = Path::new(out_file);
            if let Some(parent) = dest.parent() {
                if !parent.as_os_str().is_empty() {
                    fs::create_dir_all(parent)?;
                }
            }
            fs::write(dest, &bytes)?;
            println!("exported panels.json ({} bytes) to {}", bytes.len(), dest.display());
            Ok(())
        }
        Some("audit-ui") => {
            let Some(out_dir) = args.get(1) else {
                return Err(ShellError::Data(USAGE.to_string()));
            };
            let repo_root = match (args.get(2).map(String::as_str), args.get(3)) {
                (None, None) => default_repo_root()?,
                (Some("--repo-root"), Some(dir)) if args.len() == 4 => PathBuf::from(dir),
                _ => return Err(ShellError::Data(USAGE.to_string())),
            };
            let summary = export_audit_matrix(&repo_root, Path::new(out_dir))?;
            println!(
                "exported {} frames ({} status pairs, manifest={}) to {}",
                summary.frames_exported, summary.status_pairs_exported, summary.manifest_digest, out_dir
            );
            Ok(())
        }
        _ => Err(ShellError::Data(USAGE.to_string())),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("fid-shell-export: {err}");
            ExitCode::FAILURE
        }
    }
}
