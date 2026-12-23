//! The figures of D-131: how often a fit in the right place is called doubtful, and how often one in a wrong place is not.
//! Made-up scans of seven parts, 1,344 fits from a given place or, after a search, 210 and more. Takes minutes to an hour:
//!
//! `cargo test --release -p fid-align --test doubt_rates -- --ignored --nocapture` (`SEARCH=1` for those after a search,
//! `EACH=n` for the number of scans of each kind).
#![allow(clippy::unwrap_used, clippy::panic)]

use fid_align::{
    doubts,
    rps_run::{Actor, Cloud, Sources, Surface},
    runs::{BESTFIT_CMD, POOR_FIT, PREALIGN_CMD},
    workspace::Workspace,
    PrincipalKind,
};
use fid_canon::{parse, CValue as V};
use fid_geo_frame::{Rigid, Transform};
use fid_geo_index::PrimitiveBvh;
use fid_geo_types::{digest_mesh, digest_point_set, FrameRef, Mesh, PointSet};
use fid_num::rng::{Address, Cursor};
use fid_uuid::Uuid;
use std::{
    array::from_fn,
    collections::BTreeMap,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
};

type P3 = [f64; 3];
const ACTOR: Actor<'static> = Actor { principal: "user:a", kind: PrincipalKind::Human, session: None };

fn key(n: u8) -> Uuid {
    Uuid::parse(&format!("0190a3b2-0000-7000-8000-0000000000{n:02x}")).unwrap()
}
fn world() -> FrameRef {
    FrameRef::from_bytes([0; 16])
}
fn surface(points: &[P3], faces: &[[u64; 3]]) -> Surface {
    let mesh = Mesh::from_points(world(), points, faces).unwrap();
    let bvh = PrimitiveBvh::build(&mesh, &(0..mesh.triangle_count()).collect::<Vec<_>>(), 1).unwrap();
    Surface { digest: digest_mesh(&mesh).into(), mesh, bvh, frame: world() }
}
/// A profile in the xz plane, split into triangles as given, pushed along y.
fn prism(profile: &[[f64; 2]], caps: &[[u64; 3]], depth: f64) -> Surface {
    let n = profile.len() as u64;
    let points: Vec<P3> = [0.0, depth].iter().flat_map(|y| profile.iter().map(|[x, z]| [*x, *y, *z])).collect();
    let mut faces: Vec<[u64; 3]> = caps.iter().flat_map(|[a, b, c]| [[*a, *b, *c], [a + n, c + n, b + n]]).collect();
    for i in 0..n {
        let j = (i + 1) % n;
        faces.extend([[i, j + n, j], [i, i + n, j + n]]);
    }
    surface(&points, &faces)
}
/// An angle bracket with legs of 90 and 50 mm: no symmetry but the mirror across its middle, which no
/// rotation reproduces.
fn bracket() -> Surface {
    let profile = [[0.0, 0.0], [0.09, 0.0], [0.09, 0.012], [0.02, 0.012], [0.02, 0.05], [0.0, 0.05]];
    prism(&profile, &[[0, 1, 2], [0, 2, 3], [0, 3, 4], [0, 4, 5]], 0.04)
}
/// `n` points spread evenly over the surface, with uniform noise of `noise` metres on each axis.
fn scan(s: &Surface, n: usize, seed: u64, noise: f64) -> Vec<P3> {
    let mut c = Cursor::new(Address { seed, stream: 7 }, 0);
    let at = |i: u64| s.mesh.vertices().point(i).unwrap();
    let triangles: Vec<[P3; 3]> = s.mesh.triangles().map(|t| t.map(at)).collect();
    let area = |[a, b, c]: &[P3; 3]| {
        let (u, v): (P3, P3) = (from_fn(|k| b[k] - a[k]), from_fn(|k| c[k] - a[k]));
        let w = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        w.iter().map(|x| x * x).sum::<f64>().sqrt()
    };
    let total: f64 = triangles.iter().map(area).sum();
    (0..n)
        .map(|_| {
            let mut left = c.uniform_f64() * total;
            let hit = |t: &&[P3; 3]| {
                left -= area(t);
                left < 0.0
            };
            let [p, q, r] = triangles.iter().find(hit).unwrap_or(&triangles[0]);
            let (a, b) = (c.uniform_f64().sqrt(), c.uniform_f64());
            from_fn(|k| (1.0 - a) * p[k] + a * (1.0 - b) * q[k] + a * b * r[k] + noise * (2.0 * c.uniform_f64() - 1.0))
        })
        .collect()
}
/// The rotation of a unit quaternion along `q`, then a shift: where the scan was put.
fn pose(q: [f64; 4], t: P3) -> Rigid {
    let n = q.iter().map(|x| x * x).sum::<f64>().sqrt();
    let [w, x, y, z] = q.map(|v| v / n);
    let r = [
        [1. - 2. * (y * y + z * z), 2. * (x * y - w * z), 2. * (x * z + w * y)],
        [2. * (x * y + w * z), 1. - 2. * (x * x + z * z), 2. * (y * z - w * x)],
        [2. * (x * z - w * y), 2. * (y * z + w * x), 1. - 2. * (x * x + y * y)],
    ];
    Rigid::new(r, t).unwrap()
}
fn apply(p: &Rigid, x: P3) -> P3 {
    from_fn(|i| (0..3).map(|k| p.r()[i][k] * x[k]).sum::<f64>() + p.t()[i])
}
fn channel() -> Surface {
    // 80x50x15, channel 1.2 deep off centre and a step
    let p = [
        [0.0, 0.0],
        [0.08, 0.0],
        [0.08, 0.015],
        [0.055, 0.015],
        [0.055, 0.0138],
        [0.035, 0.0138],
        [0.035, 0.015],
        [0.0, 0.015],
    ];
    prism(&p, &[[0, 5, 6], [0, 6, 7], [0, 1, 5], [1, 4, 5], [1, 2, 3], [1, 3, 4]], 0.05)
}
fn stair() -> Surface {
    let p = [
        [0.0, 0.0],
        [0.12, 0.0],
        [0.12, 0.01],
        [0.07, 0.01],
        [0.07, 0.025],
        [0.03, 0.025],
        [0.03, 0.045],
        [0.0, 0.045],
    ];
    prism(&p, &[[0, 1, 3], [1, 2, 3], [0, 3, 5], [3, 4, 5], [0, 5, 7], [5, 6, 7]], 0.06)
}
const PROFILE: [(f64, f64); 6] = [(0.0, 0.0), (0.0, 0.012), (0.03, 0.012), (0.03, 0.02), (0.07, 0.016), (0.07, 0.0)];
fn boxed(h: P3) -> Surface {
    let corner = |k: usize| from_fn(|i| if k >> i & 1 == 1 { h[i] } else { 0.0 });
    let faces = [
        [0, 2, 1],
        [1, 2, 3],
        [4, 5, 6],
        [5, 7, 6],
        [0, 1, 4],
        [1, 5, 4],
        [2, 6, 3],
        [3, 6, 7],
        [0, 4, 2],
        [2, 4, 6],
        [1, 3, 5],
        [3, 7, 5],
    ];
    surface(&(0..8).map(corner).collect::<Vec<P3>>(), &faces)
}
/// A stepped shaft along x with `m` facets.
fn shaft(m: usize) -> Surface {
    let (mut v, mut f) = (vec![[0.0, 0.0, 0.0], [0.07, 0.0, 0.0]], vec![]);
    for (x, r) in &PROFILE[1..5] {
        for k in 0..m {
            let (s, c) = (std::f64::consts::TAU * k as f64 / m as f64).sin_cos();
            v.push([*x, r * c, r * s]);
        }
    }
    let id = |ring: usize, k: usize| (2 + ring * m + k % m) as u64;
    for k in 0..m {
        f.push([0, id(0, k + 1), id(0, k)]);
        f.push([1, id(3, k), id(3, k + 1)]);
        for r in 0..3 {
            f.push([id(r, k), id(r, k + 1), id(r + 1, k)]);
            f.push([id(r + 1, k), id(r, k + 1), id(r + 1, k + 1)]);
        }
    }
    surface(&v, &f)
}

/// A plate of 102 x 76 mm with a raised field and a slope.
fn freeform() -> Surface {
    let s = |t: f64| {
        let t = t.clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    let h = |x: f64, y: f64| {
        0.5 + 0.6 * s((x - 0.4) / 0.3) * s((1.7 - x) / 0.3) * s((y - 0.5) / 0.3) * s((2.4 - y) / 0.3)
            + 0.25 * s((x - 2.6) / 1.2) * s((y + 0.2) / 1.5)
    };
    let (nx, ny) = (81usize, 61usize);
    let n = (nx * ny) as u64;
    let mut v: Vec<P3> = vec![];
    for z in 0..2 {
        for j in 0..ny {
            for i in 0..nx {
                let (x, y) = (4.0 * i as f64 / 80.0, 3.0 * j as f64 / 60.0);
                v.push([x * 0.0254, y * 0.0254, if z == 0 { h(x, y) * 0.0254 } else { 0.0 }]);
            }
        }
    }
    let mut f: Vec<[u64; 3]> = vec![];
    let w = nx as u64;
    for j in 0..ny as u64 - 1 {
        for i in 0..w - 1 {
            let a = j * w + i;
            f.extend([
                [a, a + 1, a + w + 1],
                [a, a + w + 1, a + w],
                [n + a, n + a + w + 1, n + a + 1],
                [n + a, n + a + w, n + a + w + 1],
            ]);
        }
    }
    let mut ring: Vec<u64> = (0..w).collect();
    ring.extend((1..ny as u64).map(|j| j * w + w - 1));
    ring.extend((0..w - 1).rev().map(|i| (ny as u64 - 1) * w + i));
    ring.extend((1..ny as u64 - 1).rev().map(|j| j * w));
    for k in 0..ring.len() {
        let (a, b) = (ring[k], ring[(k + 1) % ring.len()]);
        f.extend([[a, n + a, n + b], [a, n + b, b]]);
    }
    surface(&v, &f)
}

/// Kinds of scans that lie nearly in place, and of those that start in a wrong one.
const NEAR: [&str; 10] = ["plain", "dent", "big bump", "warp", "wear", "hole", "30%", "corner", "one side", "clutter"];
const AWAY: [&str; 6] = ["half turn", "any turn", "8 degrees", "30% any turn", "corner half turn", "shift"];

/// A scan of the part: where each point belongs, `None` for one that is none of the part, and where the scanner saw it.
fn seen(part: &Surface, kind: &str, i: u64, seed: u64, few: bool) -> Vec<(Option<P3>, P3)> {
    let b = part.mesh.aabb().unwrap();
    let (lo, hi) = (b.min(), b.max());
    let size: P3 = from_fn(|k| hi[k] - lo[k]);
    let long = size.iter().map(|x| x * x).sum::<f64>().sqrt();
    let noise = [1e-6, 1e-5, 3e-5, 1e-5, 5e-6, 5e-5][i as usize % 6];
    let n = if few { 5000 } else { [8000, 3000, 30000, 8000, 15000, 5000][i as usize % 6] };
    let mut c = Cursor::new(Address { seed: seed + 1000, stream: 9 }, 0);
    let mut side = || 2.0 * c.uniform_f64() - 1.0;
    let share = |p: &P3| -> P3 { from_fn(|k| (p[k] - lo[k]) / size[k]) };
    let flip: [bool; 3] = from_fn(|_| side() > 0.0);
    let from_a_side = |p: &P3| -> P3 {
        let f = share(p);
        from_fn(|k| if flip[k] { 1.0 - f[k] } else { f[k] })
    };
    let kept = |p: &P3| match kind {
        "30%" | "30% any turn" => from_a_side(p)[0] < 0.33,
        "corner" | "corner half turn" => from_a_side(p)[0] < 0.45 && from_a_side(p)[1] < 0.5,
        "one side" => share(p)[2] > 0.02,
        _ => true,
    };
    let points: Vec<P3> = scan(part, n * 4, seed + 7, noise).into_iter().filter(kept).take(n).collect();
    let spot = points[points.len() * 37 / 100];
    let bent = |p: &P3| -> Option<P3> {
        let (far, u) = ((0..3).map(|k| (p[k] - spot[k]).powi(2)).sum::<f64>().sqrt(), share(p));
        let bump = |wide: f64, high: f64| high * long * (1.0 - (far / (wide * long)).powi(2)).max(0.0);
        Some(match kind {
            "dent" => [p[0], p[1], p[2] - bump(0.05, 3e-3)],
            "big bump" => [p[0], p[1], p[2] + bump(0.15, 0.01)],
            "warp" => [p[0], p[1], p[2] + 4e-3 * long * (2.0 * u[0] - 1.0).powi(2)],
            "wear" => [p[0] + 1e-3 * long * u[1], p[1] + 1e-3 * long * u[0], p[2]],
            "hole" if far <= 0.2 * long => return None,
            _ => *p,
        })
    };
    let mut all: Vec<_> = points.iter().filter_map(|p| Some((Some(*p), bent(p)?))).collect();
    if kind == "clutter" {
        // A table below the part.
        for _ in 0..all.len() / 20 {
            let at = |k: usize, r: f64| lo[k] - 0.3 * size[k] + if k == 2 { 0.0 } else { size[k] * 0.8 * (1.0 + r) };
            let p = from_fn(|k| at(k, side()));
            all.push((None, p));
        }
    }
    let few_mm = |by: f64, side: &mut dyn FnMut() -> f64| -> P3 { from_fn(|_| by * side()) };
    let (turn, shift) = match kind {
        "half turn" | "corner half turn" => {
            (from_fn(|k| f64::from(u8::from(k == 1 + i as usize % 3))), few_mm(1e-3, &mut side))
        }
        "any turn" | "30% any turn" => (from_fn(|_| side()), few_mm(5e-3, &mut side)),
        "8 degrees" => ([1.0, 0.12 * side(), 0.12 * side(), 0.12 * side()], few_mm(0.05 * long, &mut side)),
        "shift" => ([1.0, 0.0, 0.0, 0.0], [0.3 * long * side(), 0.3 * long * side(), 0.1 * long * side()]),
        _ => ([1.0, 4e-3 * side(), 4e-3 * side(), 4e-3 * side()], few_mm(3e-3 * long, &mut side)),
    };
    let (turn, middle): (_, P3) = (pose(turn, [0.0; 3]), from_fn(|k| 0.5 * (lo[k] + hi[k])));
    let put = |p: P3| -> P3 {
        let d = apply(&turn, from_fn(|k| p[k] - middle[k]));
        from_fn(|k| d[k] + middle[k] + shift[k])
    };
    all.into_iter().map(|(truth, p)| (truth, put(p))).collect()
}

#[test]
#[ignore = "takes minutes to an hour; gives the figures of D-131"]
fn how_often_a_doubt_is_right() {
    type Make = fn() -> Surface;
    let parts: [(&str, Make); 7] = [
        ("bracket", bracket),
        ("channel", channel),
        ("stair", stair),
        ("free-form", freeform),
        ("box", || boxed([0.06, 0.04, 0.02])),
        ("shaft", || shaft(64)),
        ("plate", || boxed([0.1, 0.06, 0.0015])),
    ];
    let search = std::env::var("SEARCH").is_ok();
    let each: u64 = std::env::var("EACH").map_or(if search { 6 } else { 12 }, |n| n.parse().unwrap());
    let kinds: Vec<&str> = match search {
        true => vec!["plain", "hole", "30%", "corner", "clutter"],
        false => NEAR.into_iter().chain(AWAY).collect(),
    };
    let jobs: Vec<_> =
        (0..7).flat_map(|p| kinds.iter().flat_map(move |k| (0..each).map(move |i| (p, *k, i)))).collect();
    let (next, counts) = (AtomicUsize::new(0), Mutex::new(BTreeMap::<(String, String), usize>::new()));
    let work = || {
        while let Some((n, (p, kind, i))) =
            Some(next.fetch_add(1, Ordering::Relaxed)).and_then(|n| Some((n, *jobs.get(n)?)))
        {
            let (name, make) = parts[p];
            let found = one(name, make(), kind, i, n as u64, search);
            println!("{name} | {kind} | {}", found.join(" "));
            let mut counts = counts.lock().unwrap();
            for f in found {
                *counts.entry((kind.to_string(), f.clone())).or_default() += 1;
                *counts.entry(("all".into(), f)).or_default() += 1;
            }
        }
    };
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(work);
        }
    });
    let counts = counts.into_inner().unwrap();
    for ((kind, found), n) in &counts {
        println!("{kind:16} {found:30} {n}");
    }
    // Only what D-131 promises of parts that lie where they belong and have nothing foreign on them.
    let bad = NEAR
        .iter()
        .filter(|k| **k != "clutter")
        .filter_map(|k| counts.get(&(k.to_string(), format!("right:{POOR_FIT}"))));
    assert_eq!(bad.sum::<usize>(), 0);
}

/// Fits one scan and says whether that was right, and with which doubts.
fn one(name: &str, part: Surface, kind: &str, i: u64, seed: u64, search: bool) -> Vec<String> {
    let points = seen(&part, kind, i, seed, search);
    let b = part.mesh.aabb().unwrap();
    let long = (0..3).map(|k| (b.max()[k] - b.min()[k]).powi(2)).sum::<f64>().sqrt();
    let set = PointSet::from_points(world(), &points.iter().map(|p| p.1).collect::<Vec<_>>()).unwrap();
    let mut s = Sources { surfaces: Some([(key(2), Arc::new(part))].into()), ..Default::default() };
    s.points.insert(key(1), Arc::new(Cloud { digest: digest_point_set(&set).into(), points: set }));
    let mut w = Workspace::default();
    let mut run = |command: &str, k: u8, more: &str| {
        let p = format!(r#"{{"measured":"{}","reference":"{}"{more}}}"#, key(1), key(2));
        w.run_solver(command, Some(key(k)), &parse(p.as_bytes()).unwrap(), &s, ACTOR)
    };
    let mut more = if name == "shaft" { r#","dof_locks":["rx"]"#.to_string() } else { String::new() };
    if search {
        if let Err(e) = run(PREALIGN_CMD, 0x10, r#","candidate_index":0"#) {
            return vec![format!("refused:{}", e.code)];
        }
        more += &format!(r#","parent":"{}""#, key(0x10));
    }
    let made = match run(BESTFIT_CMD, 0x11, &more) {
        Ok(V::Obj(o)) => o,
        Ok(_) => panic!(),
        Err(e) => return vec![format!("refused:{}", e.code)],
    };
    if made["status"] != V::Str("ok".into()) {
        return vec!["not_converged".into()];
    }
    let Transform::Rigid(pose) = fid_align::compose_to_root(&w.model, key(0x11)).unwrap() else { panic!() };
    let off = |(truth, p): &(Option<P3>, P3)| {
        let (truth, p) = (truth.as_ref()?, apply(&pose, *p));
        Some((0..3).map(|k| (p[k] - truth[k]).powi(2)).sum::<f64>().sqrt())
    };
    let off = points.iter().filter_map(off).fold(0.0, f64::max);
    let place = if off <= 1.5e-2 * long { "right" } else { "wrong" };
    let codes = [POOR_FIT, doubts::NOT_CHECKED, doubts::WEAKLY_HELD, doubts::COVERS_PART];
    let mut said: Vec<&str> = codes.into_iter().filter(|c| w.has_doubt(key(0x11), c)).collect();
    said.extend(w.fits_another_way(key(0x11)).then_some(fid_align::FITS_ANOTHER_WAY));
    if said.is_empty() {
        said.push("no doubt");
    }
    [place.to_string()].into_iter().chain(said.iter().map(|c| format!("{place}:{c}"))).collect()
}
