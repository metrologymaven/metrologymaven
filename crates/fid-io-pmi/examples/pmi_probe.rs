//! Reads STEP files and prints every PMI item: number, class, kind, types, faces, values. A tool
//! for the people who work on the reader.
//!
//! `cargo run -p fid-io-pmi --example pmi_probe -- FILE...`

use fid_io_pmi::read_pmi;
use fid_io_reg::{Budget, LimitRequest, Principal};
use fid_io_step::{parse_with, resolve_header, HeaderOptions, ParseOptions};

fn main() {
    for path in std::env::args().skip(1) {
        println!("{path}");
        if let Err(e) = probe(&path) {
            println!("  error: {e}");
        }
    }
}

fn probe(path: &str) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let mut budget = Budget::new(Principal::Script, &LimitRequest::default()).map_err(|e| e.to_string())?;
    let file = parse_with(&bytes, &mut budget, &ParseOptions::default()).map_err(|e| e.to_string())?;
    let header = resolve_header(&file, &HeaderOptions::default()).map_err(|e| e.to_string())?;
    let graph = read_pmi(&file, &header).map_err(|e| e.to_string())?;
    for i in graph.items.values() {
        let types: Vec<&str> = i.types.iter().map(|t| t.as_str()).collect();
        let values: Vec<String> =
            i.values.iter().map(|v| format!("{} {}", v.lexeme.as_deref().unwrap_or("?"), v.unit.as_str())).collect();
        let why = i.unsupported.map_or("", |u| u.as_str());
        let notes: Vec<String> = i
            .notes
            .iter()
            .map(|n| n.text.as_ref().map_or(format!("#{}", n.entity), |t| t.to_untrusted().as_display().to_string()))
            .collect();
        println!(
            "  #{} {} {why} {} {} faces {:?} refs {:?} values {values:?} notes {notes:?}",
            i.entity,
            i.class.as_str(),
            i.kind.as_str(),
            types.join("+"),
            i.links,
            i.refs
        );
    }
    Ok(())
}
