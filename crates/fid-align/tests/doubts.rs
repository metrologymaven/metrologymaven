//! What is doubtful about a run whose status is `ok` (`fid_align::doubts`, D-131): a scan in the wrong place of its
//! part, a motion that nothing holds, a scan of a small piece. And what is no doubt: a dent, a hole or a warp.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use fid_align::{
    doubts::{COVERS_PART, NOT_CHECKED, WEAKLY_HELD},
    rps_run::{Actor, Cloud, Sources, Surface},
    runs::{BESTFIT_CMD, POOR_FIT, PREALIGN_CMD},
    workspace::Workspace,
    PrincipalKind,
};
use fid_canon::{parse, CValue as V};
use fid_geo_index::PrimitiveBvh;
use fid_geo_types::{digest_mesh, digest_point_set, FrameRef, Mesh, PointSet};
use fid_num::rng::{Address, Cursor};
use fid_uuid::Uuid;
use std::sync::Arc;

type P3 = [f64; 3];
const SET_MATRIX: &str = "align.set_matrix@1";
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
/// `n` points spread evenly over the surface, with uniform noise of `noise` metres on each axis.
fn scan(s: &Surface, n: usize, seed: u64, noise: f64) -> Vec<P3> {
    let mut c = Cursor::new(Address { seed, stream: 7 }, 0);
    let at = |i: u64| s.mesh.vertices().point(i).unwrap();
    let triangles: Vec<[P3; 3]> = s.mesh.triangles().map(|t| t.map(at)).collect();
    let area = |[a, b, c]: &[P3; 3]| {
        let (u, v): (P3, P3) = (std::array::from_fn(|k| b[k] - a[k]), std::array::from_fn(|k| c[k] - a[k]));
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
            std::array::from_fn(|k| {
                (1.0 - a) * p[k] + a * (1.0 - b) * q[k] + a * b * r[k] + noise * (2.0 * c.uniform_f64() - 1.0)
            })
        })
        .collect()
}
fn get<'a>(v: &'a V, k: &str) -> &'a V {
    let V::Obj(o) = v else { panic!() };
    o.get(k).unwrap_or(&V::Null)
}
const PROFILE: [(f64, f64); 6] = [(0.0, 0.0), (0.0, 0.012), (0.03, 0.012), (0.03, 0.02), (0.07, 0.016), (0.07, 0.0)];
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
/// A plate of 102 x 76 mm with a raised field and a slope, that no half turn takes onto itself.
fn part() -> Surface {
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

const MIDDLE: P3 = [0.0508, 0.0381, 0.01];

/// A project with one scan and one mesh.
fn project(part: Surface, points: &[P3]) -> Sources {
    let points = PointSet::from_points(world(), points).unwrap();
    let mut s = Sources { surfaces: Some([(key(2), Arc::new(part))].into()), ..Default::default() };
    s.points.insert(key(1), Arc::new(Cloud { digest: digest_point_set(&points).into(), points }));
    s
}
fn run(w: &mut Workspace, command: &str, k: u8, more: &str, s: &Sources) -> V {
    let p = format!(r#"{{"measured":"{}","reference":"{}"{more}}}"#, key(1), key(2));
    w.run_solver(command, Some(key(k)), &parse(p.as_bytes()).unwrap(), s, ACTOR).unwrap()
}
fn list<'a>(v: &'a V, k: &str) -> &'a [V] {
    let V::Arr(a) = get(v, k) else { panic!("{k}: {v:?}") };
    a
}
fn string<'a>(v: &'a V, k: &str) -> &'a str {
    let V::Str(s) = get(v, k) else { panic!("{k}: {v:?}") };
    s
}
fn codes(v: &V) -> Vec<&str> {
    list(v, "doubts").iter().map(|d| string(d, "code")).collect()
}
fn half_turn(p: &P3) -> P3 {
    [2.0 * MIDDLE[0] - p[0], 2.0 * MIDDLE[1] - p[1], p[2]]
}

/// The case that was reported: the scan lies half a turn off, and the fit settles 4 mm away with `ok`.
#[test]
fn a_fit_that_settles_in_the_wrong_place_says_so_and_so_does_all_that_follows() {
    let part = part();
    let points: Vec<P3> = scan(&part, 4000, 1, 1e-5).iter().map(half_turn).collect();
    let s = project(part, &points);
    let mut w = Workspace::default();
    let made = run(&mut w, BESTFIT_CMD, 0x10, "", &s);
    assert_eq!((string(&made, "status"), codes(&made)), ("ok", vec![POOR_FIT]));
    let said = string(&list(&made, "doubts")[0], "text");
    assert!(said.contains("wrong place") && said.contains("fid align run-prealign"), "{said}");
    assert!(w.is_poor_fit(key(0x10)) && w.stamp(key(0x10)).unwrap().warnings().contains(&POOR_FIT));
    // The next step finds the place; the fit from there is good, and the search was not from here.
    let place = run(&mut w, PREALIGN_CMD, 0x11, "", &s);
    assert_eq!((string(&place, "status"), codes(&place)), ("ok", vec![]));
    let good = run(&mut w, BESTFIT_CMD, 0x12, &format!(r#","parent":"{}""#, key(0x11)), &s);
    assert_eq!((codes(&good), w.is_poor_fit(key(0x12))), (vec![], false));
    // A place given by numbers on top of the wrong one keeps the doubt, and so does a fit on top of that.
    let unit = "[1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1]";
    let p = format!(
        r#"{{"form":"matrix4","order":"row_major","direction":"data_to_reference","length_unit":"mm","matrix":{unit},"parent":"{}"}}"#,
        key(0x10)
    );
    w.run_solver(SET_MATRIX, Some(key(0x13)), &parse(p.as_bytes()).unwrap(), &s, ACTOR).unwrap();
    assert!(w.is_poor_fit(key(0x13)));
    let again = run(&mut w, BESTFIT_CMD, 0x14, &format!(r#","parent":"{}""#, key(0x13)), &s);
    assert_eq!(codes(&again), [POOR_FIT]);
    // What it says later is what it said at once, with the run it comes from.
    let shown = w.statement(key(0x13));
    let warnings = list(&shown, "warnings");
    let of = |c: &str| {
        warnings.iter().filter(|w| string(w, "code") == c).map(|w| string(w, "alignment")).collect::<Vec<_>>()
    };
    assert_eq!(of(POOR_FIT), [key(0x10).to_string()]);

    // An event of a version that did not judge is solved again to the same bytes, and has no doubts.
    // It says that it passed a better position, too, which this version keeps for when it was better by 1 %.
    let old = String::from_utf8(common::unnamed(&w.journal()[0])).unwrap();
    let old = old.replace("\"warnings\":[]", "\"warnings\":[\"converged_above_best\"]").into_bytes();
    let mut then = Workspace::default();
    then.replay_run(&old, &s).unwrap();
    assert_eq!(then.journal(), std::slice::from_ref(&old));
    assert!(!then.is_poor_fit(key(0x10)));
    // One of this version is refused when the doubt was taken out of it.
    let mut then = Workspace::default();
    let forged = String::from_utf8(w.journal()[0].clone()).unwrap().replace("\"poor_fit\"", "\"fine\"");
    assert_eq!(then.replay_run(forged.as_bytes(), &s).unwrap_err().code, "replay_mismatch");
    for e in w.journal() {
        then.restore_run(e).unwrap();
    }
    assert!(then.is_poor_fit(key(0x13)) && !then.is_poor_fit(key(0x12)));
    assert_eq!(then.journal(), w.journal());
}

/// Parts are not perfect. Only the place counts.
#[test]
fn a_dent_a_hole_and_a_warp_are_no_doubt() {
    let points = scan(&part(), 6000, 2, 1e-5);
    let from = |p: &P3| ((p[0] - 0.03).powi(2) + (p[1] - 0.03).powi(2)).sqrt();
    let dent = |p: &P3| [p[0], p[1], p[2] + 1e-3 * (1.0 - (from(p) / 0.015).powi(2)).max(0.0)];
    let warp = |p: &P3| [p[0], p[1], p[2] + 5e-4 * (p[0] / MIDDLE[0] - 1.0).powi(2)];
    let cases: [(&str, Vec<P3>); 4] = [
        ("dent", points.iter().map(dent).collect()),
        ("warp", points.iter().map(warp).collect()),
        ("hole", points.iter().filter(|p| from(p) > 0.02).copied().collect()),
        ("from above", points.iter().filter(|p| p[2] > 1e-3).copied().collect()),
    ];
    for (name, points) in cases {
        let made = run(&mut Workspace::default(), BESTFIT_CMD, 0x10, "", &project(part(), &points));
        assert_eq!((string(&made, "status"), codes(&made)), ("ok", vec![]), "{name}: {made:?}");
        assert!(list(&made, "warnings").is_empty(), "{name}: {made:?}");
    }
}

/// Only the facets of the mesh hold the turn of a shaft. The answer names the lock, also when the fit did not settle.
#[test]
fn a_shaft_that_can_turn_says_which_lock_it_needs() {
    let points = scan(&shaft(180), 4000, 3, 1e-5);
    let s = project(shaft(180), &points);
    let mut w = Workspace::default();
    let made = run(&mut w, BESTFIT_CMD, 0x10, "", &s);
    assert_eq!(codes(&made), [WEAKLY_HELD]);
    let doubt = &list(&made, "doubts")[0];
    assert_eq!(string(doubt, "lock"), "rx");
    assert!(string(doubt, "text").contains("--dof-locks rx"), "{doubt:?}");
    let cut = run(&mut w, BESTFIT_CMD, 0x11, r#","max_iterations":2"#, &s);
    assert_eq!(string(&cut, "status"), "not_converged");
    let why = w.why_unusable(key(0x11)).unwrap();
    assert!(why.contains("--dof-locks rx"), "{why}");
    let locked = run(&mut w, BESTFIT_CMD, 0x12, r#","dof_locks":["rx"]"#, &s);
    assert_eq!((string(&locked, "status"), codes(&locked)), ("ok", vec![]));
}

/// A piece of a part can fit perfectly in a wrong place, which no distance shows. So the piece itself is the doubt, and
/// a fit does not clear it.
#[test]
fn a_scan_of_a_small_piece_stays_a_doubt() {
    let points: Vec<P3> = scan(&part(), 16000, 4, 1e-5).into_iter().filter(|p| p[0] < 0.02).collect();
    let s = project(part(), &points);
    let mut w = Workspace::default();
    let place = run(&mut w, PREALIGN_CMD, 0x10, r#","candidate_index":0"#, &s);
    assert!(codes(&place).contains(&COVERS_PART), "{place:?}");
    run(&mut w, BESTFIT_CMD, 0x11, &format!(r#","parent":"{}""#, key(0x10)), &s);
    assert!(w.has_doubt(key(0x11), COVERS_PART));
    assert!(w.stamp(key(0x11)).unwrap().warnings().contains(&COVERS_PART));
}

/// Where nothing can be told, that is said: too few points, and a fit that was calculated again.
#[test]
fn what_nobody_checked_is_said() {
    let points = scan(&part(), 60, 5, 0.0);
    let mut s = project(part(), &points);
    let mut w = Workspace::default();
    assert_eq!(codes(&run(&mut w, BESTFIT_CMD, 0x10, "", &s)), [NOT_CHECKED]);

    let points = scan(&part(), 4000, 6, 1e-5);
    s = project(part(), &points);
    let mut w = Workspace::default();
    assert_eq!(codes(&run(&mut w, BESTFIT_CMD, 0x10, "", &s)), Vec::<&str>::new());
    let moved: Vec<P3> = points.iter().map(half_turn).collect();
    w.recompute(&[key(1)], Arc::new(project(part(), &moved))).unwrap();
    assert!(w.has_doubt(key(0x10), NOT_CHECKED));
}
