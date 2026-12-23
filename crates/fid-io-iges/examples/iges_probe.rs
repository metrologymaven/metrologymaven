//! Reads IGES files and prints, one line per file, what became of them. A tool for the people
//! who work on the reader; the command for users is `IO.CAD.IGES.CMD`.
//!
//! `cargo run --release -p fid-io-iges --example iges_probe -- [--measure] [--mesh] FILE...`; `--mesh`
//! also says which faces have no mesh, which takes long on faces with many edges.

#[path = "../../fid-io-step/tests/common/measure.rs"]
mod measure;

use fid_io_iges::ent::{build, EntOptions};
use fid_io_iges::{parse_with, ParseOptions};
use fid_io_reg::{Budget, LimitRequest, Principal};
use std::collections::BTreeMap;
use std::time::Instant;

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut flag = |name: &str| {
        let before = args.len();
        args.retain(|a| a != name);
        args.len() < before
    };
    let (with_measure, with_mesh) = (flag("--measure"), flag("--mesh"));
    for path in args {
        println!(
            "{}",
            probe(&path, with_measure, with_mesh).unwrap_or_else(|e| format!("{{\"file\":{path:?},\"error\":{e:?}}}"))
        );
    }
}

fn probe(path: &str, with_measure: bool, with_mesh: bool) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let mut budget = Budget::new(Principal::Script, &LimitRequest::default()).map_err(|e| e.to_string())?;
    let t = Instant::now();
    let file = parse_with(&bytes, &mut budget, &ParseOptions::default()).map_err(|e| e.to_string())?;
    let parsed = t.elapsed();
    let id = |n: u32| {
        let mut b = [0u8; 16];
        b[..4].copy_from_slice(&n.to_le_bytes());
        b
    };
    let got = build(&file, &EntOptions::default(), &id, &mut budget, &|| false).map_err(|e| e.to_string())?;
    let total = t.elapsed();
    let mut bodies = Vec::new();
    for b in &got.bodies {
        let mut codes: BTreeMap<String, u64> = BTreeMap::new();
        for a in &b.built.adjustments {
            *codes.entry(a.code.as_str().into()).or_insert(0) += 1;
        }
        for d in b.built.validation.iter().flat_map(|v| &v.defects) {
            *codes.entry(format!("defect {}", d.kind().code())).or_insert(0) += 1;
        }
        let mut line = format!(
            "{{\"entity\":{},\"kind\":{:?},\"derived\":{},\"shells\":{},\"faces\":{},\"edges\":{},\"open\":{},\"gap\":{:e},\"codes\":{codes:?}",
            b.entity,
            b.built.kind.as_str(),
            b.side_derived,
            b.built.body.shells().len(),
            b.built.body.faces().len(),
            b.built.body.edges().len(),
            b.open_edges,
            b.largest_gap_m,
        );
        if b.open_edges > 0 {
            line += &format!(",\"open_at\":{:?}", open_at(&b.built.body));
        }
        let dark = if with_mesh { unmeshed(&b.built.body) } else { Vec::new() };
        if !dark.is_empty() {
            line += &format!(",\"not_meshed\":{dark:?}");
        }
        if with_measure {
            let origin = b.built.body.vertices().first().map_or([0.0; 3], |v| v.point());
            let m = measure::measure(&b.built.body, origin);
            line += &format!(
                ",\"exact\":{{\"area\":{:e},\"volume\":{:e},\"undecided\":{}}}",
                m.area,
                m.volume,
                m.undecided.len()
            );
        }
        if let Some((lo, hi)) = b.built.extent_m {
            line += &format!(",\"min\":{lo:?},\"max\":{hi:?}");
        }
        bodies.push(line + "}");
    }
    let mut left: BTreeMap<String, u64> = BTreeMap::new();
    for l in &got.left_out {
        *left.entry(format!("{}:{} {} {}", l.type_number, l.form, l.cause, l.detail)).or_insert(0) += 1;
    }
    let warnings: Vec<String> =
        got.warnings.iter().map(|w| format!("\"{} {:?} {:?}\"", w.code, w.entity.unwrap_or(0), w.values)).collect();
    Ok(format!(
        "{{\"file\":{path:?},\"bodies\":[{}],\"curves\":{},\"points\":{},\"left\":{left:?},\"warnings\":[{}],\"parse_ms\":{},\"total_ms\":{}}}",
        bodies.join(","),
        got.curves.len(),
        got.points.len(),
        warnings.join(","),
        parsed.as_millis(),
        total.as_millis()
    ))
}

/// The ends of the first edges with one use.
fn open_at(body: &fid_geo_cad::Body) -> Vec<[[f64; 3]; 2]> {
    let mut uses = vec![0; body.edges().len()];
    for c in body.coedges() {
        uses[c.edge().index()] += 1;
    }
    let point = |v| body.vertex(v).map_or([f64::NAN; 3], |v| v.point());
    let open = body.edges().iter().zip(uses).filter(|(_, n)| *n == 1);
    open.map(|(e, _)| [point(e.start()), point(e.end())]).take(8).collect()
}

/// Why faces have no mesh, with the mesh of their number.
fn unmeshed(body: &fid_geo_cad::Body) -> Vec<String> {
    use fid_geo_cad::{derive_pcurves, mesh_face, tessellate_edges, EdgeTessParams, FaceMeshParams, DEFAULT_TOL_M};
    let Ok(p) = derive_pcurves(body, DEFAULT_TOL_M) else { return vec!["no trimming curves".into()] };
    let Ok(edges) = EdgeTessParams::new(1e-4, 0.3) else { return Vec::new() };
    let Ok(params) = FaceMeshParams::new(1e-4) else { return Vec::new() };
    let e = match tessellate_edges(body, &p, &edges) {
        Ok(e) => e,
        Err(e) => return vec![format!("{e:?}")],
    };
    let mut out = Vec::new();
    for s in body.shells() {
        for &f in s.faces() {
            if let Err(e) = mesh_face(body, &p, &e, f, &params) {
                out.push(format!("{:?}", e.reason).chars().take(60).collect());
            }
        }
    }
    out
}
