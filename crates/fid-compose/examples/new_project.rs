//! Creates an empty project folder, as `CORE.STO.LAYOUT` lays it out. No `fid` command creates a
//! project yet; everything that happens in the project afterwards goes through commands.
//!
//! `cargo run --release -p fid-compose --example new_project -- DIR`
use std::{path::Path, process::ExitCode};

fn main() -> ExitCode {
    let Some(dir) = std::env::args().nth(1) else {
        eprintln!("usage: new_project DIR");
        return ExitCode::from(2);
    };
    match fid_store::Store::create(Path::new(&dir)) {
        Ok(_) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
