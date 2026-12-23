//! Runs the alignments of a list: `align-oracle-driver DIR WORKERS`.
//!
//! `DIR/list` has a line `{"name", "part", "search", "params", "pairs"}` for each case; `pairs` are picked
//! points, `[seen, nominal]` in metres. `DIR/<part>.v` and `.f` are the nominal
//! mesh, `DIR/<name>.p` the scan and, for one that is a mesh, `DIR/<name>.f` its triangles: little-endian f64 metres and
//! u64 indexes, three each. One JSON line per case goes to the output, in the order in which they end.
use fid_align::{
    rps_run::{Actor, Cloud, Sources, Surface},
    runs::{BESTFIT_CMD, PICK_PAIRS, PREALIGN_CMD},
    workspace::Workspace,
    PrincipalKind,
};
use fid_canon::{parse, to_canonical_bytes, CValue as V};
use fid_geo_frame::Transform;
use fid_geo_index::PrimitiveBvh;
use fid_geo_types::{digest_mesh, digest_point_set, FrameRef, Mesh, PointSet};
use fid_uuid::Uuid;
use std::{
    path::Path,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
};

type Failed = Box<dyn std::error::Error>;
type Members = Vec<(&'static str, V)>;
const ACTOR: Actor<'static> = Actor { principal: "user:oracle", kind: PrincipalKind::Human, session: None };
const SCAN: u8 = 1;
const PART: u8 = 2;
const SEARCH: u8 = 3;
const CHOICE: u8 = 4;
const FIT: u8 = 5;

fn key(n: u8) -> Uuid {
    Uuid::parse(&format!("0190a3b2-0000-7000-8000-0000000000{n:02x}")).expect("an id")
}
fn words(path: &Path) -> Result<Vec<[u8; 8]>, Failed> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(bytes.chunks_exact(8).map(|c| c.try_into().expect("8 bytes")).collect())
}
fn points(path: &Path) -> Result<Vec<[f64; 3]>, Failed> {
    Ok(words(path)?.chunks_exact(3).map(|c| [c[0], c[1], c[2]].map(f64::from_le_bytes)).collect())
}
fn surface(at: &Path, corners: &Path) -> Result<Surface, Failed> {
    let world = FrameRef::from_bytes([0; 16]);
    let faces: Vec<_> = words(corners)?.chunks_exact(3).map(|c| [c[0], c[1], c[2]].map(u64::from_le_bytes)).collect();
    let mesh = Mesh::from_points(world, &points(at)?, &faces)?;
    let bvh = PrimitiveBvh::build(&mesh, &(0..mesh.triangle_count()).collect::<Vec<_>>(), 1)
        .map_err(|e| format!("no search structure: {e:?}"))?;
    Ok(Surface { digest: digest_mesh(&mesh).into(), mesh, bvh, frame: world })
}
fn text(o: &V, k: &str) -> String {
    match o {
        V::Obj(o) => match o.get(k) {
            Some(V::Str(s)) => s.clone(),
            _ => String::new(),
        },
        _ => String::new(),
    }
}

/// The search if it is asked for, then the best-fit from it, and what the program says of the result.
fn run(dir: &Path, case: &V) -> Result<Members, Failed> {
    let V::Obj(o) = case else { return Err("a case is an object".into()) };
    let at = |name: &str, kind: &str| dir.join(format!("{}.{kind}", text(case, name)));
    let part = surface(&at("part", "v"), &at("part", "f"))?;
    let mut surfaces = std::collections::BTreeMap::from([(key(PART), Arc::new(part))]);
    let (scan, faces) = (at("name", "p"), at("name", "f"));
    let set = PointSet::from_points(FrameRef::from_bytes([0; 16]), &points(&scan)?)?;
    let mut cloud = Cloud { digest: digest_point_set(&set).into(), points: set };
    if faces.exists() {
        // As the application hands over a mesh that was measured: its surface, and its vertices as the points.
        let mesh = surface(&scan, &faces)?;
        cloud = Cloud { digest: mesh.digest, points: mesh.mesh.vertices_to_point_set() };
        surfaces.insert(key(SCAN), Arc::new(mesh));
    }
    let mut sources = Sources { surfaces: Some(surfaces), ..Default::default() };
    sources.points.insert(key(SCAN), Arc::new(cloud));
    let mut w = Workspace::default();
    let mut call = |command: &str, to: u8, more: &[(&str, V)]| {
        let mut p = std::collections::BTreeMap::new();
        if command != PICK_PAIRS {
            p.insert("measured".to_string(), V::Str(key(SCAN).to_string()));
            p.insert("reference".to_string(), V::Str(key(PART).to_string()));
        }
        p.extend(more.iter().map(|(k, v)| (k.to_string(), v.clone())));
        w.run_solver(command, Some(key(to)), &V::Obj(p), &sources, ACTOR).map_err(|e| e.code.to_string())
    };
    let mut out: Members = Vec::new();
    let mut params: Vec<(&str, V)> = match o.get("params") {
        Some(V::Obj(p)) => p.iter().map(|(k, v)| (k.as_str(), v.clone())).collect(),
        _ => Vec::new(),
    };
    if o.get("search") == Some(&V::Bool(true)) {
        let found = match call(PREALIGN_CMD, SEARCH, &[]) {
            Ok(found) => found,
            Err(code) => return Ok(vec![("refused", V::Str(format!("search: {code}")))]),
        };
        // An answer with several positions is no start for a fit until somebody has chosen: take the first.
        let several = text(&found, "status") != "ok";
        if several {
            if let Err(code) = call(PREALIGN_CMD, CHOICE, &[("candidate_index", V::Num(0.0))]) {
                return Ok(vec![("refused", V::Str(format!("choice: {code}")))]);
            }
        }
        out.push(("search", V::Str(text(&found, "status"))));
        params.push(("parent", V::Str(key(if several { CHOICE } else { SEARCH }).to_string())));
    }
    if let Some(V::Arr(pairs)) = o.get("pairs").filter(|p| matches!(p, V::Arr(p) if !p.is_empty())) {
        // Points that a person has picked: [seen, nominal].
        let one = |pair: &V| match pair {
            V::Arr(p) if p.len() == 2 => {
                V::Obj([("measured", &p[0]), ("reference", &p[1])].map(|(k, v)| (k.to_string(), v.clone())).into())
            }
            _ => V::Null,
        };
        if let Err(code) = call(PICK_PAIRS, CHOICE, &[("pairs", V::Arr(pairs.iter().map(one).collect()))]) {
            return Ok(vec![("refused", V::Str(format!("pairs: {code}")))]);
        }
        params.push(("parent", V::Str(key(CHOICE).to_string())));
    }
    let made = match call(BESTFIT_CMD, FIT, &params) {
        Ok(made) => made,
        Err(code) => {
            out.push(("refused", V::Str(code)));
            return Ok(out);
        }
    };
    let Transform::Rigid(pose) = fid_align::compose_to_root(&w.model, key(FIT)).map_err(|e| format!("{e:?}"))? else {
        return Err("the pose is not rigid".into());
    };
    let row = |x: [f64; 3]| V::Arr(x.map(V::Num).to_vec());
    if let V::Obj(o) = &made {
        // Where the fit was before it went to a better place.
        if let Some(V::Arr(all)) = o.get("replaced") {
            let one = |v: &V| match v {
                V::Obj(o) => o.get("root_transform").cloned().unwrap_or(V::Null),
                _ => V::Null,
            };
            out.push(("replaced", V::Arr(all.iter().map(one).collect())));
        }
    }
    out.extend([
        ("status", V::Str(text(&made, "status"))),
        ("r", V::Arr(pose.r().map(row).to_vec())),
        ("t", row(pose.t())),
        ("statement", w.statement(key(FIT))),
        ("another", V::Bool(w.fits_another_way(key(FIT)))),
    ]);
    Ok(out)
}

fn main() -> Result<(), Failed> {
    let args: Vec<String> = std::env::args().collect();
    let [_, dir, workers] = args.as_slice() else { return Err("usage: align-oracle-driver DIR WORKERS".into()) };
    let (dir, list) = (Path::new(dir), std::fs::read_to_string(Path::new(dir).join("list"))?);
    let cases = list.lines().map(|l| parse(l.as_bytes())).collect::<Result<Vec<_>, _>>()?;
    let (next, print) = (AtomicUsize::new(0), Mutex::new(()));
    std::thread::scope(|s| {
        for _ in 0..workers.parse().unwrap_or(1) {
            s.spawn(|| {
                while let Some(case) = cases.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let start = std::time::Instant::now();
                    let mut out = match std::panic::catch_unwind(|| run(dir, case).map_err(|e| e.to_string())) {
                        Ok(Ok(out)) => out,
                        Ok(Err(e)) => vec![("broken", V::Str(e))],
                        Err(_) => vec![("panic", V::Bool(true))],
                    };
                    out.push(("name", V::Str(text(case, "name"))));
                    out.push(("seconds", V::Num(start.elapsed().as_secs_f64())));
                    let line = V::Obj(out.into_iter().map(|(k, v)| (k.to_string(), v)).collect());
                    let line = to_canonical_bytes(&line).expect("finite figures");
                    let _one = print.lock();
                    println!("{}", String::from_utf8_lossy(&line));
                }
            });
        }
    });
    Ok(())
}
