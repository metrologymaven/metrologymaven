//! The area of every torus face of STEP files as the inside test of the kernel has it, one line of JSON per
//! face. `tools/real-parts/torus_faces.py` compares it with another program. A tool for the people who work on
//! the kernel.
//!
//! `cargo run --release -p fid-io-step --example torus_faces -- FILE...`

use fid_geo_cad::{classify_uv, derive_pcurves, Body, EntityIx, Face, Pcurves, TrimClass, TrimIndex, DEFAULT_TOL_M};
use fid_geo_nurbs::{AnalyticSurface, Surface};
use fid_io_reg::{Budget, LimitRequest, Principal};
use fid_io_step::{build_bodies, parse_with, resolve_header, BrepOptions, HeaderOptions, ParseOptions};
use std::collections::BTreeMap;
use std::f64::consts::TAU;

/// Points in each direction, in the box around the bounds and in all of the torus.
const FINE: usize = 160;

fn main() {
    for path in std::env::args().skip(1) {
        if let Err(e) = file(&path) {
            println!("{{\"file\":{path:?},\"error\":{e:?}}}");
        }
    }
}

fn file(path: &str) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let mut budget = Budget::new(Principal::Script, &LimitRequest::default()).map_err(|e| e.to_string())?;
    let file = parse_with(&bytes, &mut budget, &ParseOptions::default()).map_err(|e| e.to_string())?;
    let header = resolve_header(&file, &HeaderOptions::default()).map_err(|e| e.to_string())?;
    let id = |n: u64| {
        let mut b = [0u8; 16];
        b[..8].copy_from_slice(&n.to_le_bytes());
        b
    };
    let built = build_bodies(&file, &header, &BrepOptions::default(), &id, &mut budget, &|| false)
        .map_err(|e| e.to_string())?;
    for b in &built.bodies {
        let pcurves = derive_pcurves(&b.body, DEFAULT_TOL_M).map_err(|e| e.to_string())?;
        for f in b.body.faces() {
            if let Some(AnalyticSurface::Torus(_)) = f.surface().as_analytic() {
                let found = face(&b.body, &pcurves, f).unwrap_or_else(|e| format!("\"error\":{e:?}"));
                println!("{{\"file\":{path:?},\"body\":{},\"face\":{},{found}}}", b.entity, f.id());
            }
        }
    }
    Ok(())
}

/// The box around the bounds of a face in its chart, at most one period in each direction.
fn around(index: &TrimIndex) -> [[f64; 2]; 2] {
    let mut of = [[f64::INFINITY, f64::NEG_INFINITY]; 2];
    for g in index.segments() {
        for (k, range) in of.iter_mut().enumerate() {
            *range = [range[0].min(g.bbox[0][k]), range[1].max(g.bbox[1][k])];
        }
    }
    of.map(|[lo, hi]| if hi - lo > TAU - 1e-6 || lo > hi { [lo.min(0.0), lo.min(0.0) + TAU] } else { [lo, hi] })
}

fn face(body: &Body, pcurves: &Pcurves, f: &Face) -> Result<String, String> {
    let Some(EntityIx::Face(ix)) = body.lookup(f.id()) else { return Err("no such face".into()) };
    let index = TrimIndex::build(body, pcurves, ix).map_err(|e| e.to_string())?;
    if let Some(u) = index.undecidable() {
        return Err(format!("undecidable: {}", u.code()));
    }
    let Some(torus) = f.surface().as_analytic() else { return Err("no torus".into()) };
    let element = |u: f64, v: f64| {
        let d = torus.eval(u, v, 1).ok()?;
        let (a, b) = (d.su?, d.sv?);
        let c = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
        Some(c.iter().map(|x| x * x).sum::<f64>().sqrt())
    };
    let bounds = around(&index);
    // `[inside, not told]` over a grid, without what `skip` has.
    let sum = |[[u0, u1], [v0, v1]]: [[f64; 2]; 2], skip: &dyn Fn(f64, f64) -> bool| {
        let (du, dv) = ((u1 - u0) / FINE as f64, (v1 - v0) / FINE as f64);
        let mut out = [0.0; 2];
        for i in 0..FINE * FINE {
            let (u, v) = (u0 + ((i / FINE) as f64 + 0.5) * du, v0 + ((i % FINE) as f64 + 0.5) * dv);
            if skip(u, v) {
                continue;
            }
            let part = element(u, v).unwrap_or(f64::NAN) * du * dv;
            match classify_uv(&index, u, v, DEFAULT_TOL_M) {
                Ok(TrimClass::Inside) => out[0] += part,
                Ok(TrimClass::Outside) => {}
                _ => out[1] += part,
            }
        }
        out
    };
    let near = sum(bounds, &|_, _| false);
    let [bu, bv] = bounds;
    let within = |x: f64, [lo, hi]: [f64; 2]| (x - lo).rem_euclid(TAU) <= hi - lo;
    let far = sum([[0.0, TAU]; 2], &|u, v| within(u, bu) && within(v, bv));
    // Where the edges start; the comparison finds the face in the other program by them.
    let mut starts = Vec::new();
    let mut last = None;
    for g in index.segments() {
        if last != Some(g.coedge_ix) {
            last = Some(g.coedge_ix);
            let p = torus.eval(g.a[0], g.a[1], 0).map_err(|e| e.to_string())?.p;
            starts.push(p.map(|x| (x * 1e9).round() / 1e6));
        }
    }
    // The seam edges, each by the first of its two uses: from where to where it runs.
    let mut uses = BTreeMap::new();
    for g in index.segments().iter().filter(|g| g.seam) {
        let edge = body.coedge(g.coedge_ix).map(|c| c.edge().index());
        let (first, at) = uses.entry(edge).or_insert((g.coedge_ix, [[f64::INFINITY, f64::NEG_INFINITY]; 2]));
        for (k, range) in at.iter_mut().enumerate().filter(|_| *first == g.coedge_ix) {
            *range = [range[0].min(g.bbox[0][k]), range[1].max(g.bbox[1][k])];
        }
    }
    let seams: Vec<_> = uses.into_values().map(|(_, [u, v])| [u[0], u[1], v[0], v[1]]).collect();
    Ok(format!(
        "\"area_mm2\":{},\"not_told_mm2\":{},\"box\":{bounds:?},\"seams\":{seams:?},\"starts_mm\":{starts:?}",
        (near[0] + far[0]) * 1e6,
        (near[1] + far[1]) * 1e6
    ))
}
