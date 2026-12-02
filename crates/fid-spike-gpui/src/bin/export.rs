//! CLI exporter for `fid-spike-gpui` (`fid-spike-gpui-export <out-dir>`).
//!
//! Exports all 16 `(theme, scale_pct)` RGBA8 frames, per-frame Taffy layout JSONs, verbatim GPUI
//! AccessKit JSONs, Machado CVD status pairs, and canonical `manifest.json` for out-of-process
//! verification via `fid-northstar audit-ui <out-dir> --require-matrix`.

#![forbid(unsafe_code)]

use fid_spike_gpui::export::export_audit_matrix;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn locate_repo_root() -> PathBuf {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest_dir.parent().and_then(Path::parent).map_or_else(|| PathBuf::from("."), Path::to_path_buf)
}

fn main() -> ExitCode {
    let mut args = std::env::args_os();
    let _prog = args.next();
    let Some(out_arg) = args.next() else {
        eprintln!("usage: fid-spike-gpui-export <out-dir>");
        return ExitCode::from(2);
    };
    if args.next().is_some() {
        eprintln!("usage: fid-spike-gpui-export <out-dir>");
        return ExitCode::from(2);
    }
    let out_dir = PathBuf::from(out_arg);
    let repo_root = locate_repo_root();

    match export_audit_matrix(&repo_root, &out_dir) {
        Ok(summary) => {
            println!(
                "exported {} frames and {} status pairs to {} (manifest={})",
                summary.frames_exported,
                summary.status_pairs_exported,
                out_dir.display(),
                summary.manifest_digest
            );
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("fid-spike-gpui-export error: {err}");
            ExitCode::from(1)
        }
    }
}
