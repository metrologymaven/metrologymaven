//! The figures of D-131: how often a best-fit ends in a wrong place, and what it says then and when it is right.
//!
//! `cargo test --release -p fid-align --test doubt_rates -- --ignored --nocapture`; `EACH=n` for the number of scans of each
//! part and kind, `SET=a` or `SET=b` for one set of parts, `KINDS=dent,bent` for some kinds of scans. The parts are in `fixtures/aln/parts`: those of set a come from
//! the reviews and were used to choose the rules, those of set b were made before and never looked at for it.
#![allow(clippy::unwrap_used, clippy::panic)]

use fid_align::{
    rps_run::{Actor, Cloud, Sources, Surface},
    runs::BESTFIT_CMD,
    workspace::Workspace,
    PrincipalKind,
};
use fid_canon::{parse, CValue as V};
use fid_geo_frame::Transform;
use fid_geo_index::PrimitiveBvh;
use fid_geo_types::{digest_mesh, digest_point_set, FrameRef, Mesh, PointSet};
use fid_num::rng::{Address, Cursor};
use fid_uuid::Uuid;
use std::{
    array::from_fn,
    collections::BTreeMap,
    path::Path,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
};

type P3 = [f64; 3];
const ACTOR: Actor<'static> = Actor { principal: "user:a", kind: PrincipalKind::Human, session: None };
/// What is scanned: all, what looks up, a piece, a piece of a corner, in lines, with a dent, bent, without a hole, with
/// something foreign on it.
const SCANS: [&str; 9] = ["whole", "above", "piece", "corner", "lines", "dent", "bent", "gap", "clutter"];
/// Where the scan starts: near, some degrees off, after a turn that the part nearly has, anywhere.
const STARTS: [&str; 4] = ["near", "rough", "turned", "any"];

fn key(n: u8) -> Uuid {
    Uuid::parse(&format!("0190a3b2-0000-7000-8000-0000000000{n:02x}")).unwrap()
}
fn sub(a: P3, b: P3) -> P3 {
    from_fn(|k| a[k] - b[k])
}
fn cross(a: P3, b: P3) -> P3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn length(a: P3) -> f64 {
    a.iter().map(|x| x * x).sum::<f64>().sqrt()
}

/// A part: the numbers of points and triangles, then the points in millimetres, then the triangles.
fn part(path: &Path) -> Surface {
    let text = std::fs::read_to_string(path).unwrap();
    let mut lines = text.lines().map(|l| l.split(' ').map(|x| x.parse::<f64>().unwrap()).collect::<Vec<_>>());
    let n = lines.next().unwrap()[0] as usize;
    let points: Vec<P3> = lines.by_ref().take(n).map(|l| from_fn(|k| l[k] * 1e-3)).collect();
    let faces: Vec<[u64; 3]> = lines.map(|l| from_fn(|k| l[k] as u64)).collect();
    let frame = FrameRef::from_bytes([0; 16]);
    let mesh = Mesh::from_points(frame, &points, &faces).unwrap();
    let bvh = PrimitiveBvh::build(&mesh, &(0..mesh.triangle_count()).collect::<Vec<_>>(), 1).unwrap();
    Surface { digest: digest_mesh(&mesh).into(), mesh, bvh, frame }
}

/// One scan: where each point belongs, `None` for one that is none of the part, and where it was seen.
struct Scan {
    truth: Vec<Option<P3>>,
    seen: Vec<P3>,
    /// The corners of the part and the middles of its triangles, where the part was when it was seen.
    corners: Vec<P3>,
    size: f64,
    noise: f64,
}

fn scan(part: &Surface, kind: &str, start: &str, i: u64, seed: u64) -> Scan {
    let mut c = Cursor::new(Address { seed, stream: 11 }, 0);
    let mut side = || 2.0 * c.uniform_f64() - 1.0;
    let b = part.mesh.aabb().unwrap();
    let (lo, hi) = (b.min(), b.max());
    let wide = sub(hi, lo);
    let size = length(wide);
    let noise = [5e-6, 2e-5, 5e-5][i as usize % 3];
    let n = [10_000, 4_000, 15_000, 800][(i / 3) as usize % 4];
    let corner = |v: u64| part.mesh.vertices().point(v).unwrap();
    let faces: Vec<([P3; 3], P3)> = part
        .mesh
        .triangles()
        .map(|t| t.map(corner))
        .map(|t| (t, cross(sub(t[1], t[0]), sub(t[2], t[0]))))
        .filter(|(_, n)| kind != "above" || n[2] > 0.15 * length(*n))
        .collect();
    let mut total = 0.0;
    let sums: Vec<f64> = faces
        .iter()
        .map(|(_, n)| {
            total += length(*n);
            total
        })
        .collect();
    let flip: [bool; 2] = [side() > 0.0, side() > 0.0];
    let spot: P3 = {
        let ([p, q, r], _) = faces[((side() + 1.0) * 0.499 * faces.len() as f64) as usize];
        from_fn(|k| (p[k] + q[k] + r[k]) / 3.0)
    };
    let long = (0..3).fold(0, |m, k| if wide[k] > wide[m] { k } else { m });
    let next = (0..3).filter(|k| *k != long).fold(3, |m, k| if m == 3 || wide[k] > wide[m] { k } else { m });
    let share = |p: &P3, k: usize, flip: bool| {
        let s = (p[k] - lo[k]) / wide[k];
        if flip {
            1.0 - s
        } else {
            s
        }
    };
    let (mut truth, mut points) = (Vec::new(), Vec::new());
    let mut tries = 0;
    while truth.len() < n && tries < 60 * n {
        tries += 1;
        let at = 0.5 * (side() + 1.0) * total;
        let ([p, q, r], up) = faces[sums.partition_point(|s| *s < at).min(faces.len() - 1)];
        let (u, v) = ((0.5 * (side() + 1.0)).sqrt(), 0.5 * (side() + 1.0));
        let mut x: P3 = from_fn(|k| (1.0 - u) * p[k] + u * (1.0 - v) * q[k] + u * v * r[k]);
        if kind == "lines" {
            // Onto lines across the part, twelve points apart.
            let apart = 12.0 * (total * 0.5 / n as f64 / 12.0).sqrt();
            let along = ((x[long] / apart).round() * apart).clamp(lo[long], hi[long]) - x[long];
            let level = up[long].abs() < 1e-6 * length(up);
            if level {
                x[long] += along;
                // Over a hole or a step the line has no point.
                if !faces.iter().any(|(t, _)| beside(x, *t) < 1e-7) {
                    continue;
                }
            }
        }
        let far = length(sub(x, spot)) / size;
        let taken = match kind {
            "piece" => share(&x, long, flip[0]) < 0.35,
            "corner" => share(&x, long, flip[0]) < 0.5 && share(&x, next, flip[1]) < 0.5,
            "gap" => far > 0.2,
            _ => true,
        };
        if !taken {
            continue;
        }
        let normal = up.map(|v| v / length(up));
        let by = match kind {
            "dent" if far < 0.06 => -3e-3 * size * (1.0 - (far / 0.06).powi(2)),
            "bent" => 2e-3 * size * (2.0 * share(&x, long, false) - 1.0).powi(2) * normal[next.min(2)].abs().max(0.2),
            _ => 0.0,
        };
        let was = x;
        x = from_fn(|k| x[k] + by * normal[k] + noise * side());
        truth.push(Some(was));
        points.push(x);
    }
    if kind == "clutter" {
        for _ in 0..n / 50 {
            truth.push(None);
            let p: P3 = from_fn(|k| spot[k] + 0.08 * size * side());
            points.push([p[0], p[1], hi[2] + 0.03 * size + 2e-3 * size * side()]);
        }
    }
    let middle: P3 = from_fn(|k| 0.5 * (lo[k] + hi[k]));
    let small = 1.5f64.to_radians();
    let (axis, angle, by): (P3, f64, f64) = match start {
        "near" => (from_fn(|_| side()), small * side(), 4e-3),
        "rough" => (from_fn(|_| side()), 8f64.to_radians() * side(), 0.04),
        "turned" => {
            let k = (side().abs() * 3.0) as usize % 3;
            let turns = [180.0, 180.0, 90.0, 60.0, 120.0, 72.0, 45.0f64];
            let turn = turns[(side().abs() * 7.0) as usize % 7];
            (from_fn(|j| f64::from(u8::from(j == k)) + 0.02 * side()), turn.to_radians(), 6e-3)
        }
        _ => (from_fn(|_| side()), core::f64::consts::PI * side(), 0.05),
    };
    let l = length(axis);
    let d = axis.map(|x| x / l);
    let (sin, cos) = angle.sin_cos();
    let shift: P3 = from_fn(|_| by * size * side());
    let put = |p: &P3| -> P3 {
        let q = sub(*p, middle);
        let (w, along) = (cross(d, q), (0..3).map(|k| q[k] * d[k]).sum::<f64>());
        from_fn(|k| cos * q[k] + sin * w[k] + (1.0 - cos) * along * d[k] + middle[k] + shift[k])
    };
    // The corners of a hole that goes through lie on the faces, and the middles of its wall do not.
    let middles =
        part.mesh.triangles().map(|t| t.map(corner)).map(|t| from_fn(|k| (t[0][k] + t[1][k] + t[2][k]) / 3.0));
    let corners = (0..part.mesh.vertices().len()).map(corner).chain(middles).map(|p| put(&p)).collect();
    Scan { seen: points.iter().map(put).collect(), corners, truth, size, noise }
}

/// The distance of `p` from a triangle.
fn beside(p: P3, [a, b, c]: [P3; 3]) -> f64 {
    let dot = |a: P3, b: P3| (0..3).map(|k| a[k] * b[k]).sum::<f64>();
    let up = cross(sub(b, a), sub(c, a));
    let l = length(up);
    if l > 0.0 && [(a, b), (b, c), (c, a)].iter().all(|(a, b)| dot(cross(sub(*b, *a), sub(p, *a)), up) >= 0.0) {
        return (dot(sub(p, a), up) / l).abs();
    }
    let edge = |(a, b): (P3, P3)| {
        let d = sub(b, a);
        let s = (dot(sub(p, a), d) / dot(d, d).max(1e-300)).clamp(0.0, 1.0);
        length(sub(p, from_fn(|k| a[k] + s * d[k])))
    };
    edge((a, b)).min(edge((b, c))).min(edge((c, a)))
}

/// Whether the part lies on itself when its corners are at `at`: then nobody can tell that place from the true one.
fn alike(part: &Surface, at: &[P3], limit: f64) -> bool {
    let corner = |v: u64| part.mesh.vertices().point(v).unwrap();
    let faces: Vec<_> = part.mesh.triangles().map(|t| t.map(corner)).collect();
    at.iter().all(|p| faces.iter().any(|t| beside(*p, *t) <= limit))
}

#[test]
#[ignore = "takes many minutes; gives the figures of D-131"]
fn how_often_a_fit_is_wrong_and_what_it_says() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/aln/parts");
    let set = std::env::var("SET").unwrap_or_default();
    let mut files: Vec<_> = std::fs::read_dir(folder).unwrap().map(|e| e.unwrap().path()).collect();
    files.retain(|p| p.extension().is_some_and(|e| e == "txt"));
    files.retain(|p| p.file_name().unwrap().to_str().unwrap().starts_with(&set));
    files.sort();
    let each: u64 = std::env::var("EACH").map_or(3, |n| n.parse().unwrap());
    let kinds = std::env::var("KINDS").unwrap_or_default();
    let mut jobs = Vec::new();
    for (f, kind, start) in
        (0..files.len()).flat_map(|f| SCANS.iter().flat_map(move |k| STARTS.iter().map(move |s| (f, *k, *s))))
    {
        jobs.extend((0..each).map(|i| (f, kind, start, i)));
    }
    let all: Vec<(usize, _)> = jobs.into_iter().enumerate().collect();
    let jobs: Vec<_> =
        all.into_iter().filter(|(_, j)| kinds.is_empty() || kinds.split(',').any(|k| k == j.1)).collect();
    let (next, counts) = (AtomicUsize::new(0), Mutex::new(BTreeMap::<String, usize>::new()));
    let work = || loop {
        let n = next.fetch_add(1, Ordering::Relaxed);
        let Some(&(n, (f, kind, start, i))) = jobs.get(n) else { break };
        let name = files[f].file_stem().unwrap().to_str().unwrap();
        // The number of the scan goes round the noises and the numbers of points for every part and kind.
        let (found, line) = one(&part(&files[f]), kind, start, i + n as u64 / each, n as u64);
        println!("{name} | {kind} | {start} | {i} | {n} | {line}");
        let mut counts = counts.lock().unwrap();
        for f in found {
            *counts.entry(format!("{} {start}: {f}", &name[..1])).or_default() += 1;
            *counts.entry(format!("{} all: {f}", &name[..1])).or_default() += 1;
        }
    };
    std::thread::scope(|s| (0..4).for_each(|_| drop(s.spawn(work))));
    for (what, n) in counts.into_inner().unwrap() {
        println!("= {what} {n}");
    }
}

/// Fits one scan and says whether that was right, and with which doubts.
fn one(part: &Surface, kind: &str, start: &str, i: u64, seed: u64) -> (Vec<String>, String) {
    let scan = scan(part, kind, start, i, seed);
    if scan.seen.len() < 100 {
        // The piece that was drawn has nothing of the part.
        return (Vec::new(), "nothing scanned".into());
    }
    let points = PointSet::from_points(part.frame, &scan.seen).unwrap();
    let mesh = part.mesh.clone();
    let bvh = PrimitiveBvh::build(&mesh, &(0..mesh.triangle_count()).collect::<Vec<_>>(), 1).unwrap();
    let surface = Surface { digest: part.digest, mesh, bvh, frame: part.frame };
    let mut s = Sources { surfaces: Some([(key(2), Arc::new(surface))].into()), ..Default::default() };
    s.points.insert(key(1), Arc::new(Cloud { digest: digest_point_set(&points).into(), points }));
    let metric = if i % 4 == 3 { "point_to_point" } else { "point_to_plane" };
    let p = format!(r#"{{"measured":"{}","reference":"{}","metric":"{metric}"}}"#, key(1), key(2));
    let mut w = Workspace::default();
    let made = match w.run_solver(BESTFIT_CMD, Some(key(9)), &parse(p.as_bytes()).unwrap(), &s, ACTOR) {
        Ok(V::Obj(o)) => o,
        Ok(_) => panic!(),
        Err(e) => return (vec![format!("refused {}", e.code)], format!("refused {}", e.code)),
    };
    let V::Arr(doubts) = &made["doubts"] else { panic!() };
    let code = |d: &V| match d {
        V::Obj(o) => match &o["code"] {
            V::Str(s) => s.clone(),
            _ => panic!(),
        },
        _ => panic!(),
    };
    let doubts: Vec<String> = doubts.iter().map(code).collect();
    if made["status"] != V::Str("ok".into()) {
        return (vec!["not_converged".into()], format!("not_converged {}", doubts.join(",")));
    }
    let Transform::Rigid(pose) = fid_align::compose_to_root(&w.model, key(9)).unwrap() else { panic!() };
    let pose = Transform::Rigid(pose);
    let off =
        scan.truth.iter().zip(&scan.seen).filter_map(|(t, p)| Some(length(sub(pose.apply_point(p).unwrap(), (*t)?))));
    let off = off.fold(0.0, f64::max);
    let at: Vec<P3> = scan.corners.iter().map(|p| pose.apply_point(p).unwrap()).collect();
    let place = match off <= 0.012 * scan.size + 6.0 * scan.noise {
        true => "right",
        false if alike(part, &at, 3e-3 * scan.size + 6.0 * scan.noise) => "wrong, but the part looks the same there",
        false => "wrong",
    };
    let mut found = vec![place.to_string()];
    let warned = doubts.iter().any(|d| !fid_align::doubts::is_note(d));
    let level = if warned {
        "a warning"
    } else if doubts.is_empty() {
        "nothing"
    } else {
        "notes only"
    };
    found.push(format!("{place}: {level}"));
    found.extend(doubts.iter().map(|d| format!("{place}: {d}")));
    let rms = if let V::Num(x) = made["rms_m"] { x } else { f64::NAN };
    (
        found,
        format!(
            "{place} | off {:.3} mm rms {:.4} noise {:.3} | {}",
            off * 1e3,
            rms * 1e3,
            scan.noise * 1e3,
            doubts.join(",")
        ),
    )
}
