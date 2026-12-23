//! Reads STEP files and prints what became of their PMI: the classes of the items, the
//! unsupported types, and every dimension, datum and tolerance by its list. A tool for the people who work on the
//! reader.
//!
//! `cargo run -p fid-io-pmi --example dim_probe -- [-v] FILE...`

use fid_io_pmi::dat::map_datums;
use fid_io_pmi::dim::{map_dimensions, AuthoredValue, Remark};
use fid_io_pmi::tol::map_tolerances;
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

fn show(remarks: &[Remark]) {
    for r in remarks {
        println!("        remark #{} {}: {}", r.entity, r.what, r.text.as_display());
    }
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
    let dims = map_dimensions(&graph, &Digest::from_bytes([0; 32])).map_err(|e| e.to_string())?;
    let o = &dims;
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
    for u in &o.unused {
        let texts: Vec<_> = u.texts.iter().map(|t| t.as_display().to_string()).collect();
        println!("    unused #{} {} {} because of #{} {:?} {texts:?}", u.entity, u.kind, u.cause, u.because, u.values);
    }
    let datums = map_datums(&graph, &Digest::from_bytes([0; 32])).map_err(|e| e.to_string())?;
    let o = &datums;
    println!("  datums: {}, systems: {}, unsupported: {}", o.datums.len(), o.systems.len(), o.unsupported.len());
    for u in &o.unsupported {
        let name = u.name.as_ref().map(|n| n.as_display().to_string()).unwrap_or_default();
        println!("    #{} {} {} because of #{} {name}", u.entity, u.kind.as_str(), u.cause, u.because);
    }
    if all {
        for d in &o.datums {
            let features: Vec<_> = d.features.iter().map(|f| format!("#{} {:?}", f.entity, f.faces)).collect();
            println!("    #{} {} itself {:?} {} {:?}", d.entity, d.label, d.faces, features.join(", "), d.doubts);
            show(&d.remarks);
            for t in &d.targets {
                let value = |v: &AuthoredValue| format!("{} {}", v.quantity.text(), v.quantity.unit().symbol());
                let sizes: String = t.sizes.iter().map(|(n, v)| format!(" {n} {}", value(v))).collect();
                let at = t.placement.as_ref().map(|p| p.point.each_ref().map(value));
                println!(
                    "      #{} {} {}{sizes} at {at:?} {:?} {:?}",
                    t.entity,
                    t.target.id(),
                    t.form,
                    t.faces,
                    t.doubts
                );
                show(&t.remarks);
            }
        }
        for s in &o.systems {
            let one = |m: &fid_io_pmi::dat::BoxMember| format!("{}{:?}", m.label.as_str(), m.modifiers);
            let reduced = |b: &fid_io_pmi::dat::DatumBox| b.reduced.map_or(String::new(), |r| format!(" {r:?}"));
            let one_box =
                |b: &fid_io_pmi::dat::DatumBox| b.members.iter().map(one).collect::<Vec<_>>().join("-") + &reduced(b);
            let boxes: Vec<_> = s.boxes.iter().map(one_box).collect();
            println!("    #{} {} {:?}", s.entity, boxes.join(" | "), s.doubts);
            show(&s.remarks);
        }
    }
    let tolerances = map_tolerances(&graph, &datums, &Digest::from_bytes([0; 32])).map_err(|e| e.to_string())?;
    let o = &tolerances;
    println!("  tolerances: {}, unsupported: {}, unused: {}", o.tolerances.len(), o.unsupported.len(), o.unused.len());
    for u in o.unsupported.iter().chain(&o.unused) {
        let name = u.name.as_ref().map(|n| n.as_display().to_string()).unwrap_or_default();
        println!("    #{} {} {} because of #{} {name}", u.entity, u.kind.as_str(), u.cause, u.because);
    }
    if all {
        for t in &o.tolerances {
            println!("    #{} {:?} {:?} {:?} asks {:?}", t.entity, t.kind, t.faces, t.doubts, t.asks);
            for s in &t.segments {
                println!(
                    "      #{} {} {} {:?} {:?} system {:?}",
                    s.entity,
                    s.value.quantity.text(),
                    s.value.quantity.unit().symbol(),
                    s.segment.zone_shape,
                    s.segment.material,
                    s.system
                );
            }
            show(&t.remarks);
        }
    }
    println!("  callouts that agree: {}", dims.callouts.len() + datums.callouts.len() + tolerances.callouts.len());
    let left = fid_io_pmi::texts::texts_left(&graph, &dims, &datums, &tolerances);
    println!("  texts told nowhere: {}", left.len());
    for t in &left {
        let text = t.text.as_ref().map_or("not read".to_string(), |t| t.as_display().to_string());
        println!("    #{} on #{} {}", t.entity, t.on, text.chars().take(100).collect::<String>());
    }
    Ok(())
}
