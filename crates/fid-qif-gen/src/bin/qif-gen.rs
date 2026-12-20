//! qif-gen emit [directory] | qif-gen check [directory]. JSON report goes to stdout.
use fid_qif_gen::gate;
use std::{io::Write, path::PathBuf, process::ExitCode};
fn main() -> gate::Result<ExitCode> {
    let mut args = std::env::args_os().skip(1);
    let action = args.next().ok_or("pass emit or check")?;
    let root = args
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../fid-qif-model"));
    if action == "emit" {
        gate::write(&root, gate::generate()?)?;
        Ok(ExitCode::SUCCESS)
    } else if action == "check" {
        let (report, ok) = gate::check(&root)?;
        std::io::stdout().write_all(&report)?;
        Ok(if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE })
    } else {
        Err("pass emit or check".into())
    }
}
