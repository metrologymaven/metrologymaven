//! Build-time export of canonical `panels.json` (`fid.panels` v1) into `OUT_DIR/panels.json`
//! (`REQ-VIZ.SHELL.DOCK.HOST-005`, `AC-4`).
//!
//! Writes strictly into Cargo's `OUT_DIR` (never mutating tracked repository files during builds).

#![forbid(unsafe_code)]

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

/// Built-in demo panel entries sorted strictly ascending by `id`.
/// Kept in exact lockstep with `fid_shell::dock::host::DEMO_PANEL_*` and
/// `DockHost::register_demo_panels`.
const BUILT_IN_PANELS: &[(&str, &str, &str)] = &[
    ("fid-shell", "viz.results", "panel.viz.results.title"),
    ("fid-shell", "viz.tree", "panel.viz.tree.title"),
    ("fid-shell", "viz.viewport", "panel.viz.viewport.title"),
];

fn canonical_panels_json() -> String {
    let mut out = String::from(r#"{"format":"fid.panels","panels":["#);
    for (idx, (krate, id, title)) in BUILT_IN_PANELS.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(r#"{"crate":""#);
        out.push_str(krate);
        out.push_str(r#"","id":""#);
        out.push_str(id);
        out.push_str(r#"","title":""#);
        out.push_str(title);
        out.push_str(r#""}"#);
    }
    out.push_str(r#"],"version":1}"#);
    out
}

fn main() -> ExitCode {
    println!("cargo:rerun-if-changed=build.rs");
    let Some(out_dir) = env::var_os("OUT_DIR") else {
        eprintln!("fid-shell build.rs: OUT_DIR is not set");
        return ExitCode::FAILURE;
    };
    let dest = PathBuf::from(out_dir).join("panels.json");
    let payload = canonical_panels_json();
    if let Err(err) = fs::write(&dest, payload.as_bytes()) {
        eprintln!("fid-shell build.rs: failed writing {}: {err}", dest.display());
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
