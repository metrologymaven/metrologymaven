//! Reads STEP files and prints, one line per file, what became of them. A tool for the people
//! who work on the reader; `fid import cad-step` is the command for users.
//!
//! `cargo run --release -p fid-io-step --example step_probe -- [--measure] FILE...`

#[path = "../tests/common/measure.rs"]
mod measure;

use fid_io_reg::{Budget, LimitRequest, Principal};
use fid_io_step::{build_bodies, parse_with, read_products, resolve_header, BrepOptions, HeaderOptions, ParseOptions};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let with_measure = args.first().is_some_and(|a| a == "--measure");
    if with_measure {
        args.remove(0);
    }
    for path in args {
        println!("{}", probe(&path, with_measure).unwrap_or_else(|e| format!("{{\"file\":{path:?},\"error\":{e:?}}}")));
    }
}

fn probe(path: &str, with_measure: bool) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let mut budget = Budget::new(Principal::Script, &LimitRequest::default()).map_err(|e| e.to_string())?;
    let t = Instant::now();
    let file = parse_with(&bytes, &mut budget, &ParseOptions::default()).map_err(|e| e.to_string())?;
    let header = resolve_header(&file, &HeaderOptions::default()).map_err(|e| e.to_string())?;
    let parsed = t.elapsed();
    let id = |n: u64| {
        let mut b = [0u8; 16];
        b[..8].copy_from_slice(&n.to_le_bytes());
        b
    };
    let built = build_bodies(&file, &header, &BrepOptions::default(), &id, &mut budget, &|| false)
        .map_err(|e| e.to_string())?;
    let total = t.elapsed();
    let numbers: BTreeSet<u64> = built.bodies.iter().map(|b| b.entity).collect();
    let tree = read_products(&file, &header, &numbers, &mut budget).map_err(|e| e.to_string())?;
    let placed: usize = tree.instances.iter().filter_map(|i| tree.parts.get(&i.part)).map(|p| p.bodies.len()).sum();
    let mut bodies = Vec::new();
    for b in &built.bodies {
        let mut codes: BTreeMap<String, u64> = BTreeMap::new();
        for a in &b.adjustments {
            *codes.entry(a.code.as_str().into()).or_insert(0) += 1;
        }
        for (_, why) in &b.blind {
            *codes.entry(format!("blind {why}")).or_insert(0) += 1;
        }
        if !b.turned.is_empty() {
            codes.insert("turned".into(), b.turned.len() as u64);
        }
        if !b.unsure.is_empty() {
            codes.insert("unsure".into(), b.unsure.len() as u64);
        }
        for o in &b.omitted {
            *codes.entry(format!("omitted {} {} {}", o.cause, o.detail, o.because_type)).or_insert(0) += 1;
        }
        match &b.validation {
            Ok(v) => {
                for d in &v.defects {
                    *codes.entry(format!("defect {}", d.kind().code())).or_insert(0) += 1;
                }
                for u in &v.unchecked {
                    *codes.entry(format!("unchecked {} {}", u.check.code(), u.reason)).or_insert(0) += 1;
                }
            }
            Err(e) => {
                codes.insert(format!("validation {e}"), 1);
            }
        }
        let mut line = format!(
            "{{\"entity\":{},\"kind\":{:?},\"shells\":{},\"faces\":{},\"edges\":{},\"vertices\":{},\"tol\":{:e},\"codes\":{codes:?}",
            b.entity,
            b.kind.as_str(),
            b.body.shells().len(),
            b.body.faces().len(),
            b.body.edges().len(),
            b.body.vertices().len(),
            b.tolerance_m
        );
        if !b.unsure.is_empty() {
            line += &format!(",\"unsure\":{:?}", b.unsure.iter().collect::<Vec<_>>());
        }
        if with_measure {
            let origin = b.body.vertices().first().map_or([0.0; 3], |v| v.point());
            let m = measure::measure(&b.body, origin);
            line += &format!(",\"area\":{:e},\"volume\":{:e},\"undecided\":{}", m.area, m.volume, m.undecided.len());
        }
        if let Some((lo, hi)) = b.extent_m {
            line += &format!(",\"min\":{lo:?},\"max\":{hi:?}");
        }
        bodies.push(line + "}");
    }
    let empty: Vec<String> = built
        .empty
        .iter()
        .map(|o| {
            format!(
                "{:?}",
                format!("#{} {} {} {} #{} {}", o.entity, o.type_name, o.cause, o.detail, o.because, o.because_type)
            )
        })
        .collect();
    Ok(format!(
        "{{\"file\":{path:?},\"elements\":{placed},\"bodies\":[{}],\"empty\":[{}],\"unused\":{:?},\"parse_ms\":{},\"total_ms\":{}}}",
        bodies.join(","),
        empty.join(","),
        built.unused,
        parsed.as_millis(),
        total.as_millis()
    ))
}
