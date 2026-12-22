//! Reads STEP files and prints what became of their PMI: the classes of the items, the
//! unsupported types, and every dimension and datum by its list. A tool for the people who work on the
//! reader.
//!
//! `cargo run -p fid-io-pmi --example dim_probe -- [-v] FILE...`

use fid_io_pmi::dat::map_datums;
use fid_io_pmi::dim::map_dimensions;
use fid_io_pmi::{read_pmi, PmiClass, PmiGraph};
use fid_io_reg::{Budget, LimitRequest, Principal};
use fid_io_step::{parse_with, resolve_header, HeaderOptions, ParseOptions};
use fid_types::Digest;
use std::collections::BTreeMap;

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let all = args.first().is_some_and(|a| a == "-v");
    if all {
        args.remove(0);
    }
    for path in args {
        println!("== {path}");
        if let Err(e) = probe(&path, all) {
            println!("  error: {e}");
        }
    }
}

fn unsupported_types(graph: &PmiGraph) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for i in graph.with_class(PmiClass::Unsupported) {
        let names: Vec<&str> = i.types.iter().map(|t| t.as_str()).collect();
        *out.entry(names.join("+")).or_insert(0) += 1;
    }
    out
}

fn probe(path: &str, all: bool) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let mut budget = Budget::new(Principal::Script, &LimitRequest::default()).map_err(|e| e.to_string())?;
    let file = parse_with(&bytes, &mut budget, &ParseOptions::default()).map_err(|e| e.to_string())?;
    let header = resolve_header(&file, &HeaderOptions::default()).map_err(|e| e.to_string())?;
    let graph = read_pmi(&file, &header).map_err(|e| e.to_string())?;
    let count = |c| graph.count(c);
    println!(
        "  items: {} semantic, {} graphic only, {} unsupported",
        count(PmiClass::Semantic),
        count(PmiClass::GraphicOnly),
        count(PmiClass::Unsupported)
    );
    for (t, n) in unsupported_types(&graph) {
        println!("    {n} x {t}");
    }
    // The digest only names the IDs, which are not printed.
    let o = map_dimensions(&graph, &Digest::from_bytes([0; 32])).map_err(|e| e.to_string())?;
    println!(
        "  dimensions: {} characteristics, {} basic, {} untoleranced, {} unsupported",
        o.characteristics.len(),
        o.basics.len(),
        o.untoleranced.len(),
        o.unsupported.len()
    );
    for u in &o.unsupported {
        let name = u.name.as_ref().map(|n| n.as_display().to_string()).unwrap_or_default();
        println!("    #{} {} because of #{} {name}", u.entity, u.cause, u.because);
    }
    if all {
        for m in &o.characteristics {
            let value = m.value.as_ref().map(|v| format!("{} {}", v.quantity.text(), v.quantity.unit().symbol()));
            let limits = m.characteristic.parts().dimension.as_ref().map(|d| &d.limits);
            println!("    #{} {value:?} {limits:?} {:?} {:?}", m.entity, m.faces, m.doubts);
        }
        for (list, what) in [(&o.basics, "basic"), (&o.untoleranced, "untoleranced")] {
            for p in list {
                let value = p.value.as_ref().map(|v| format!("{} {}", v.quantity.text(), v.quantity.unit().symbol()));
                println!("    #{} {what} {:?} {value:?} {:?} {:?}", p.entity, p.kind, p.faces, p.doubts);
            }
        }
    }
    let o = map_datums(&graph, &Digest::from_bytes([0; 32])).map_err(|e| e.to_string())?;
    println!("  datums: {}, systems: {}, unsupported: {}", o.datums.len(), o.systems.len(), o.unsupported.len());
    for u in &o.unsupported {
        let name = u.name.as_ref().map(|n| n.as_display().to_string()).unwrap_or_default();
        println!("    #{} {} {} because of #{} {name}", u.entity, u.kind.as_str(), u.cause, u.because);
    }
    if all {
        for d in &o.datums {
            println!("    #{} {} {:?} {:?}", d.entity, d.label, d.features, d.doubts);
            for t in &d.targets {
                println!("      #{} {} {} {:?} {:?} {:?}", t.entity, t.target.id(), t.form, t.sizes, t.faces, t.doubts);
            }
        }
        for s in &o.systems {
            let one = |m: &fid_io_pmi::dat::BoxMember| format!("{}{:?}", m.label.as_str(), m.modifiers);
            let boxes: Vec<_> =
                s.boxes.iter().map(|b| b.members.iter().map(one).collect::<Vec<_>>().join("-")).collect();
            println!("    #{} {} {:?}", s.entity, boxes.join(" | "), s.doubts);
        }
    }
    Ok(())
}
