//! Metrology Maven native desktop studio binary (`D-070`, `ECO.APPS.POLICY`).
//!
//! Thin `app`-layer composition entry point (`<= 60` lines) delegating all host logic,
//! shell state, 3D rendering, geometry ingest, and deterministic `D0` inspection to
//! `fid-desktop-host` (`viewer` layer).

#![forbid(unsafe_code)]

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = fid_desktop_host::run_cli(&args);
    ExitCode::from(code)
}
