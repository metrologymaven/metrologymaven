//! `rdl-denylist <folder of records> <output file>`: writes the denylist of `UNC.RDL.LINT` for the
//! `.json` records in the folder. A record that is not valid stops it, and nothing is written.

use fid_rdl::denylist::denylist;
use fid_rdl::RdlDataset;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn run(folder: &Path, out: &Path) -> Result<usize, String> {
    let read = |e: std::io::Error| format!("{}: {e}", folder.display());
    let mut paths = Vec::new();
    for entry in std::fs::read_dir(folder).map_err(read)? {
        let path = entry.map_err(read)?.path();
        if path.extension().is_some_and(|x| x == "json") {
            paths.push(path);
        }
    }
    paths.sort();
    if paths.is_empty() {
        // An empty list would let everything through.
        return Err(format!("{}: no records", folder.display()));
    }
    let records = paths.iter().map(|p| {
        let bytes = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
        RdlDataset::from_json(&bytes).map_err(|e| format!("record_invalid: {}: {e}", p.display()))
    });
    let records: Vec<RdlDataset> = records.collect::<Result<_, _>>()?;
    let bytes = denylist(&records).map_err(|_| "the list has no canonical form".to_owned())?;
    std::fs::write(out, bytes).map_err(|e| format!("{}: {e}", out.display()))?;
    Ok(records.len())
}

fn main() -> ExitCode {
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let [folder, out] = args.as_slice() else {
        eprintln!("usage: rdl-denylist <folder of records> <output file>");
        return ExitCode::from(2);
    };
    match run(folder, out) {
        Ok(n) => {
            println!("{n} records: {}", out.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("rdl-denylist: {e}");
            ExitCode::from(2)
        }
    }
}
