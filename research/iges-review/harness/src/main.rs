#[path = "/home/user/mm-review-iges/crates/fid-io-step/tests/common/measure.rs"]
mod measure;
use fid_geo_cad::{derive_pcurves, mesh_face, tessellate_edges, EdgeTessParams, FaceMeshParams, DEFAULT_TOL_M, EntityIx};
use fid_geo_cad::tess::face::VertexRef;
use fid_io_iges::ent::{build, EntOptions};
use fid_io_iges::{parse_with, ParseOptions};
use fid_io_reg::{Budget, LimitRequest, Principal};
use std::collections::BTreeMap;
use std::io::Write;
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    // h CHORD_M OUTDIR|- FILE...   (CHORD_M 0 = no mesh and no measure)
    let chord: f64 = a[0].parse().unwrap();
    for p in &a[2..] { println!("{}", one(p, chord, &a[1])); let _ = std::io::stdout().flush(); }
}
fn js(s: &str) -> String { format!("{:?}", s).replace("\\'", "'").replace("\\u{", "u{") }
fn one(path: &str, chord: f64, out: &str) -> String {
    let t = std::time::Instant::now();
    let bytes = std::fs::read(path).unwrap();
    let mut budget = Budget::new(Principal::Script, &LimitRequest::default()).unwrap();
    let file = match parse_with(&bytes, &mut budget, &ParseOptions::default()) { Ok(f) => f,
        Err(e) => return format!("{{\"file\":{},\"stage\":\"parse\",\"error\":{},\"ms\":{}}}", js(path), js(&e.to_string()), t.elapsed().as_millis()) };
    let id = |n: u32| { let mut b = [0u8; 16]; b[..4].copy_from_slice(&n.to_le_bytes()); b };
    let got = match build(&file, &EntOptions::default(), &id, &mut budget, &|| false) { Ok(g) => g,
        Err(e) => return format!("{{\"file\":{},\"stage\":\"build\",\"error\":{},\"ms\":{}}}", js(path), js(&e.to_string()), t.elapsed().as_millis()) };
    let ms = t.elapsed().as_millis();
    let mut bodies = vec![];
    for (bi, b) in got.bodies.iter().enumerate() {
        let body = &b.built.body;
        let mut s = format!("{{\"entity\":{},\"kind\":{},\"derived\":{},\"blanked\":{},\"shells\":{},\"faces\":{},\"edges\":{},\"open\":{},\"gap\":{:e},\"omitted\":{}",
            b.entity, js(b.built.kind.as_str()), b.side_derived, b.blanked, body.shells().len(), body.faces().len(), body.edges().len(), b.open_edges, b.largest_gap_m, b.built.omitted.len());
        let mut codes: BTreeMap<String, u64> = BTreeMap::new();
        for a in &b.built.adjustments { *codes.entry(a.code.as_str().into()).or_insert(0) += 1; }
        match &b.built.validation { Ok(v) => for d in &v.defects { *codes.entry(format!("defect {}", d.kind().code())).or_insert(0) += 1; }, Err(e) => { codes.insert(format!("invalidated {e}"), 1); } }
        s += &format!(",\"codes\":{codes:?}");
        if let Some((lo, hi)) = b.built.extent_m { s += &format!(",\"min\":{lo:?},\"max\":{hi:?}"); }
        if chord > 0.0 {
            let o = body.vertices().first().map_or([0.0; 3], |v| v.point());
            match std::panic::catch_unwind(|| measure::measure(body, o)) {
                Ok(m) => s += &format!(",\"area\":{:e},\"volume\":{:e},\"undecided\":{}", m.area, m.volume, m.undecided.len()),
                Err(_) => s += ",\"measure_panic\":1",
            }
            let mut tris: Vec<[[f64; 3]; 3]> = vec![]; let mut bad = vec![];
            if let Ok(p) = derive_pcurves(body, DEFAULT_TOL_M) {
                match tessellate_edges(body, &p, &EdgeTessParams::new(chord, 0.15).unwrap()) {
                    Ok(e) => for f in body.faces() {
                        let Some(EntityIx::Face(ix)) = body.lookup(f.id()) else { continue };
                        match mesh_face(body, &p, &e, ix, &FaceMeshParams::new(chord).unwrap()) {
                            Ok(m) => { let q: Vec<[f64;3]> = m.verts().iter().map(|v| match v { VertexRef::Boundary{index,..} => e.points[*index as usize], VertexRef::Interior{xyz,..} => *xyz }).collect();
                                for t in m.tris() { tris.push([q[t[0] as usize], q[t[1] as usize], q[t[2] as usize]]); } }
                            Err(e) => bad.push(format!("{:?}", e.reason).chars().take(40).collect::<String>()),
                        } },
                    Err(e) => bad.push(format!("{e:?}")),
                }
            } else { bad.push("pcurves".into()); }
            s += &format!(",\"tris\":{},\"unmeshed\":{bad:?}", tris.len());
            if out != "-" {
                let name = std::path::Path::new(path).file_name().unwrap().to_string_lossy().to_string();
                let mut v = Vec::with_capacity(tris.len() * 72);
                for t in &tris { for q in t { for x in q { v.extend(x.to_le_bytes()); } } }
                std::fs::write(format!("{out}/{name}.{bi}.tri"), v).unwrap();
            }
        }
        bodies.push(s + "}");
    }
    let mut left: BTreeMap<String, u64> = BTreeMap::new();
    for l in &got.left_out { *left.entry(format!("{}:{} {} {}", l.type_number, l.form, l.cause, l.detail)).or_insert(0) += 1; }
    let warn: Vec<String> = got.warnings.iter().map(|w| js(&format!("{} {} {:?}", w.code, w.entity.unwrap_or(0), w.values))).collect();
    let entries = file.directory.len();
    format!("{{\"file\":{},\"bodies\":[{}],\"curves\":{},\"points\":{},\"left\":{left:?},\"warnings\":[{}],\"entries\":{},\"fates\":{},\"mpu\":{:e},\"ms\":{}}}", js(path), bodies.join(","), got.curves.len(), got.points.len(), warn.join(","), entries, got.fates.len(), got.metres_per_unit, ms)
}
