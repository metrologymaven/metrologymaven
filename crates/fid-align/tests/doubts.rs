//! What is doubtful about a run whose status is `ok` (`fid_align::doubts`, D-131): a scan in the wrong place of its
//! part, a motion that nothing holds, a scan of a small piece. And what is no doubt: a dent, a hole or a warp.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use fid_align::{
    doubts::{
        is_note, COVERS_PART, FEW_DIRECTIONS, HELD_BY_LOCK, LOCK_BESIDE, LOCK_UNSEEN, NOT_CHECKED, NOT_TRIED,
        SYMMETRIC, WEAKLY_HELD,
    },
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
const STAY: &str = r#","stay":true"#;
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
    // It finds the way back itself, says so, and names the place that it left.
    let made = run(&mut Workspace::default(), BESTFIT_CMD, 0x10, "", &s);
    assert_eq!((string(&made, "status"), codes(&made)), ("ok", vec!["moved_to_better_place"]));
    let V::Num(rms) = get(&made, "rms_m") else { panic!() };
    let V::Num(was) = get(&list(&made, "replaced")[0], "rms_m") else { panic!() };
    assert!(*rms < 1e-5 && *was > 1e-3, "{rms} {was}");
    let said = string(&list(&made, "doubts")[0], "text");
    assert!(said.contains("180 degrees from the place") && said.contains("--stay"), "{said}");

    let mut w = Workspace::default();
    let made = run(&mut w, BESTFIT_CMD, 0x10, STAY, &s);
    assert_eq!((string(&made, "status"), codes(&made)), ("ok", vec!["better_place"]));
    let said = string(&list(&made, "doubts")[0], "text");
    assert!(said.contains("made differently") && said.contains("--stay false"), "{said}");
    assert!(w.has_doubt(key(0x10), "better_place") && w.stamp(key(0x10)).unwrap().warnings().contains(&"better_place"));
    // The next step finds the place; the fit from there is good, and the search was not from here.
    let place = run(&mut w, PREALIGN_CMD, 0x11, "", &s);
    assert_eq!((string(&place, "status"), codes(&place)), ("ok", vec![]));
    let good = run(&mut w, BESTFIT_CMD, 0x12, &format!(r#","parent":"{}""#, key(0x11)), &s);
    assert_eq!((codes(&good), w.has_doubt(key(0x12), "better_place")), (vec![], false));
    // A place given by numbers on top of the wrong one keeps the doubt, and so does a fit on top of that.
    let unit = "[1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1]";
    let p = format!(
        r#"{{"form":"matrix4","order":"row_major","direction":"data_to_reference","length_unit":"mm","matrix":{unit},"parent":"{}"}}"#,
        key(0x10)
    );
    w.run_solver(SET_MATRIX, Some(key(0x13)), &parse(p.as_bytes()).unwrap(), &s, ACTOR).unwrap();
    assert!(w.has_doubt(key(0x13), "better_place"));
    let again = run(&mut w, BESTFIT_CMD, 0x14, &format!(r#"{STAY},"parent":"{}""#, key(0x13)), &s);
    assert_eq!(codes(&again), ["better_place"]);
    // What it says later is what it said at once, with the run it comes from.
    let shown = w.statement(key(0x13));
    let warnings = list(&shown, "warnings");
    let of = |c: &str| {
        warnings.iter().filter(|w| string(w, "code") == c).map(|w| string(w, "alignment")).collect::<Vec<_>>()
    };
    assert_eq!(of("better_place"), [key(0x10).to_string()]);

    // An event of a version that did not judge is solved again to the same bytes, and has no doubts.
    // It says that it passed a better position, too, which this version keeps for when it was better by 1 %.
    let old = String::from_utf8(common::unnamed(&w.journal()[0])).unwrap();
    let old = old.replace("\"warnings\":[]", "\"warnings\":[\"converged_above_best\"]").into_bytes();
    let mut then = Workspace::default();
    then.replay_run(&old, &s).unwrap();
    assert_eq!(then.journal(), std::slice::from_ref(&old));
    assert!(!then.has_doubt(key(0x10), "better_place"));
    // One of this version is refused when the doubt was taken out of it.
    let mut then = Workspace::default();
    let forged = String::from_utf8(w.journal()[0].clone()).unwrap().replace("\"better_place\"", "\"fine\"");
    assert_eq!(then.replay_run(forged.as_bytes(), &s).unwrap_err().code, "replay_mismatch");
    for e in w.journal() {
        then.restore_run(e).unwrap();
    }
    assert!(then.has_doubt(key(0x13), "better_place") && !then.has_doubt(key(0x12), "better_place"));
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
        // A dent is named, and is no doubt about the place.
        let said = match name {
            "dent" => vec!["far_points"],
            "from above" => vec!["part_not_scanned"],
            _ => vec![],
        };
        assert_eq!((string(&made, "status"), codes(&made)), ("ok", said), "{name}: {made:?}");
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
    assert_eq!(codes(&made)[0], WEAKLY_HELD);
    let doubt = &list(&made, "doubts")[0];
    assert_eq!(string(doubt, "lock"), "rx");
    assert!(string(doubt, "text").contains("--dof-locks rx"), "{doubt:?}");
    let cut = run(&mut w, BESTFIT_CMD, 0x11, r#","max_iterations":2"#, &s);
    assert_eq!(string(&cut, "status"), "not_converged");
    let why = w.why_unusable(key(0x11)).unwrap();
    assert!(why.contains("--dof-locks rx"), "{why}");
    // The lock settles it, and a note says that no point shows whether its value is right.
    let locked = run(&mut w, BESTFIT_CMD, 0x12, r#","dof_locks":["rx"]"#, &s);
    assert_eq!((string(&locked, "status"), codes(&locked)), ("ok", vec![HELD_BY_LOCK]));
    assert_eq!(string(&list(&locked, "doubts")[0], "level"), "note");
}

/// A lock that holds a value that is wrong by little: the points say so, with how far they lie beside it. One that holds
/// the right value is no doubt, also where the part has a dent.
#[test]
fn a_lock_that_holds_a_wrong_value_is_named() {
    let seen = scan(&step(), 6000, 21, 1e-5);
    let fit = |by: P3, dent: bool, lock: &str| {
        let deep = |p: &P3| 5e-4 * (1.0 - (((p[0] - 0.02).powi(2) + (p[1] - 0.02).powi(2)) / 1e-4)).max(0.0);
        let points: Vec<P3> = seen
            .iter()
            .map(|p| [p[0] + by[0], p[1] + by[1], p[2] + by[2] - if dent { deep(p) } else { 0.0 }])
            .collect();
        run(
            &mut Workspace::default(),
            BESTFIT_CMD,
            0x10,
            &format!(r#","dof_locks":["{lock}"]"#),
            &project(step(), &points),
        )
    };
    let size = {
        let b = step().mesh.aabb().unwrap();
        (0..3).map(|k| (b.max()[k] - b.min()[k]).powi(2)).sum::<f64>().sqrt()
    };
    for (k, lock) in ["tx", "ty", "tz"].iter().enumerate() {
        let mut by = [1e-4; 3];
        by[k] = 0.007 * size;
        let made = fit(by, false, lock);
        assert_eq!((string(&made, "status"), list(&made, "warnings").len()), ("ok", 0));
        assert_eq!(codes(&made).first(), Some(&LOCK_BESIDE), "{lock}: {made:?}");
        let doubt = &list(&made, "doubts")[0];
        let V::Num(moved) = get(doubt, "moved_m") else { panic!() };
        assert!((0.9..1.5).contains(&(moved / by[k])), "{lock}: {moved} for {}", by[k]);
        assert!(string(doubt, "text").contains("Check the value that is locked"), "{doubt:?}");
        by[k] = 0.0;
        for dent in [false, true] {
            let made = fit(by, dent, lock);
            assert!(!codes(&made).contains(&LOCK_BESIDE), "{lock}, dent {dent}: {made:?}");
        }
    }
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
    let made = run(&mut w, BESTFIT_CMD, 0x10, "", &s);
    assert_eq!((codes(&made), string(&list(&made, "doubts")[0], "level")), (vec![FEW_DIRECTIONS], "note"));
    // It clears nothing that came before it.
    let far: Vec<P3> = points.iter().map(half_turn).collect();
    let mut w = Workspace::default();
    let made = run(&mut w, BESTFIT_CMD, 0x10, STAY, &project(part(), &far));
    assert!(!is_note(codes(&made)[0]), "{made:?}");

    let points = scan(&part(), 4000, 6, 1e-5);
    s = project(part(), &points);
    let mut w = Workspace::default();
    assert_eq!(codes(&run(&mut w, BESTFIT_CMD, 0x10, "", &s)), Vec::<&str>::new());
    let moved: Vec<P3> = points.iter().map(half_turn).collect();
    w.recompute(&[key(1)], Arc::new(project(part(), &moved))).unwrap();
    assert!(w.has_doubt(key(0x10), NOT_CHECKED));
}

/// A plate with a corner cut off, so that nothing maps it onto itself.
fn plate(t: f64) -> Surface {
    let p = [[0.0, 0.0], [0.1, 0.0], [0.1, 0.045], [0.08, 0.06], [0.0, 0.06]];
    let n = 5u64;
    let v: Vec<P3> = [0.0, t].iter().flat_map(|z| p.iter().map(|q| [q[0], q[1], *z])).collect();
    let mut f: Vec<[u64; 3]> = vec![];
    for i in 1..4u64 {
        f.push([0, i + 1, i]);
        f.push([n, n + i, n + i + 1]);
    }
    for i in 0..n {
        let j = (i + 1) % n;
        f.push([i, j, j + n]);
        f.push([i, j + n, i + n]);
    }
    surface(&v, &f)
}
/// A block with a step.
fn step() -> Surface {
    let p = [[0.0, 0.0], [0.08, 0.0], [0.08, 0.012], [0.05, 0.012], [0.05, 0.03], [0.0, 0.03]];
    let n = 6u64;
    let d = 0.05;
    let v: Vec<P3> = [0.0, d].iter().flat_map(|y| p.iter().map(|q| [q[0], *y, q[1]])).collect();
    let mut f: Vec<[u64; 3]> = vec![];
    for t in [[0u64, 1, 2], [0, 2, 3], [0, 3, 5], [3, 4, 5]] {
        f.push(t);
        f.push([t[0] + n, t[2] + n, t[1] + n]);
    }
    for i in 0..n {
        let j = (i + 1) % n;
        f.push([i, j + n, j]);
        f.push([i, i + n, j + n]);
    }
    surface(&v, &f)
}

/// Dents and bumps are what people scan for. The fit settles there, and nothing is said against it.
#[test]
fn a_dent_or_a_bump_of_any_size_lets_the_fit_settle() {
    let points = scan(&step(), 3000, 7, 1e-5);
    for by in [-6e-4, -4.5e-4, -2e-4, 3.5e-4, 4.5e-4] {
        let dent = |p: &P3| {
            let d = ((p[0] - 0.025).powi(2) + (p[1] - 0.02).powi(2)).sqrt() / 0.008;
            let deep = if p[2] > 0.0299 && d < 1.0 { by * (1.0 - d * d) } else { 0.0 };
            [p[0] + 5e-4, p[1] - 4e-4, p[2] + deep + 6e-4]
        };
        let moved: Vec<P3> = points.iter().map(dent).collect();
        for metric in ["point_to_plane", "point_to_point"] {
            let more = format!(r#","metric":"{metric}""#);
            let made = run(&mut Workspace::default(), BESTFIT_CMD, 0x10, &more, &project(step(), &moved));
            assert_eq!((string(&made, "status"), codes(&made)), ("ok", vec![]), "{by} {metric}");
        }
    }
}

/// A thin plate from above: its few points on the narrow sides seem to look up, as those around them do, and are in the
/// right place all the same. Without them and on a warped plate, nothing holds the part sideways.
#[test]
fn a_thin_plate_is_no_poor_fit_and_says_when_it_can_slide() {
    let all = scan(&plate(0.0016), 8000, 8, 5e-6);
    let above: Vec<P3> = all.iter().filter(|p| p[2] > 8e-4).take(600).copied().collect();
    let made = run(&mut Workspace::default(), BESTFIT_CMD, 0x10, "", &project(plate(0.0016), &above));
    assert_eq!((string(&made, "status"), codes(&made)), ("ok", vec!["few_points_hold"]), "sideways");
    let warp = |p: &P3| [p[0], p[1], p[2] + 2e-4 * (p[0] / 0.05 - 1.0).powi(2)];
    let mut few: Vec<P3> = all.iter().filter(|p| p[2] > 0.00158).map(warp).collect();
    few.extend(all.iter().filter(|p| p[2] < 0.0015 && p[2] > 1e-4).take(20).map(warp));
    let s = project(plate(0.0016), &few);
    let made = run(&mut Workspace::default(), BESTFIT_CMD, 0x10, "", &s);
    assert_eq!(codes(&made), [WEAKLY_HELD], "{made:?}");
    let said = string(&list(&made, "doubts")[0], "text");
    assert!(said.contains("shift along (") && said.contains("fits about as well"), "{said}");
    let locked = run(&mut Workspace::default(), BESTFIT_CMD, 0x10, r#","dof_locks":["tx","ty","rz"]"#, &s);
    assert!(codes(&locked).iter().all(|c| is_note(c)), "{locked:?}");
}

/// Scans in lines, as of a touch probe that is drawn over the part: the points of one line show no direction, and those
/// next to it do.
#[test]
fn a_scan_in_lines_is_no_poor_fit() {
    let mut points = Vec::new();
    let mut c = Cursor::new(Address { seed: 11, stream: 3 }, 0);
    for line in 0..60 {
        for i in 0..400 {
            let (x, y) = (0.0502 + 0.0001 * f64::from(i % 290), 0.0005 + 0.0008 * f64::from(line));
            let off = 2e-6 * (2.0 * c.uniform_f64() - 1.0);
            points.push([x, y, 0.012 + off]);
            points.push([x - 0.0495, y, 0.03 + off]);
            points.push([0.08 + off, y, 0.0119 * f64::from(i) / 400.0]);
            points.push([x, off, 0.0119 * f64::from(line) / 60.0]);
        }
    }
    // Four of the faces have lines.
    let made = run(&mut Workspace::default(), BESTFIT_CMD, 0x10, "", &project(step(), &points));
    assert_eq!((string(&made, "status"), codes(&made)), ("ok", vec!["part_not_scanned"]), "{made:?}");
}

/// A fit to some faces takes the points that belong to them, and is judged by those. All the others pulled it away.
#[test]
fn a_fit_to_some_faces_takes_their_points() {
    let points = scan(&step(), 6000, 12, 1e-5);
    let normal = |s: &Surface, t: [u64; 3]| {
        let [a, b, c] = t.map(|v| s.mesh.vertices().point(v).unwrap());
        let (u, v): (P3, P3) = (std::array::from_fn(|k| b[k] - a[k]), std::array::from_fn(|k| c[k] - a[k]));
        [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]]
    };
    // What looks up, to one end and to one side.
    let part = step();
    let chosen: Vec<String> = (0u64..)
        .zip(part.mesh.triangles().map(|t| normal(&part, t)))
        .filter(|(_, n)| n[2] > 1e-9 || n[0] > 1e-9 || n[1] < -1e-9)
        .map(|(i, _)| i.to_string())
        .collect();
    let chosen = format!(r#","reference_selection":[{}]"#, chosen.join(","));
    for (by, metric) in [(3e-4, "point_to_plane"), (3e-4, "point_to_point"), (3e-3, "point_to_plane")] {
        let moved: Vec<P3> = points.iter().map(|p| [p[0] + by, p[1] - by, p[2] + 0.5 * by]).collect();
        let s = project(step(), &moved);
        let mut w = Workspace::default();
        let made = run(&mut w, BESTFIT_CMD, 0x10, &format!(r#"{chosen},"metric":"{metric}""#), &s);
        assert_eq!((string(&made, "status"), codes(&made)), ("ok", vec![NOT_TRIED]), "{by} {metric}: {made:?}");
        assert_eq!(string(&made, "algorithm"), format!("align.bestfit.{metric}@1.2.0"));
        let pose = w.model.get(&key(0x10)).unwrap().transform();
        for (p, q) in points.iter().zip(&moved) {
            let r = pose.apply_point(q).unwrap();
            assert!((0..3).all(|k| (r[k] - p[k]).abs() < 2e-6), "{by} {metric}: {r:?} {p:?}");
        }
        let mut again = Workspace::default();
        again.replay_run(&w.journal()[0], &s).unwrap();
        assert_eq!(again.journal(), w.journal());
        // The report of a project that was opened comes back.
        let mut opened = Workspace::default();
        opened.restore_run(&w.journal()[0]).unwrap();
        opened.rehydrate(key(0x10), &s).unwrap();
    }
}

/// What a doubt goes along to does not depend on which of the alignments are still in the project.
#[test]
fn a_doubt_follows_the_place_and_nothing_else() {
    let points = scan(&shaft(100), 4000, 3, 1e-5);
    let s = project(shaft(100), &points);
    let below = |k: u8| format!(r#","parent":"{}""#, key(k));
    let edit = |w: &mut Workspace, command: &str, k: Option<Uuid>, p: String| {
        w.execute(command, k, &parse(p.as_bytes()).unwrap()).unwrap();
    };
    let unit = r#"{"form":"matrix4","order":"row_major","direction":"data_to_reference","length_unit":"mm","matrix":[1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1]}"#;
    let mut w = Workspace::default();
    // A weak turn that a lock took over stays weak, also for a frame when the alignment between is gone.
    run(&mut w, BESTFIT_CMD, 0x10, "", &s);
    run(&mut w, BESTFIT_CMD, 0x11, &format!(r#"{},"dof_locks":["rx"]"#, below(0x10)), &s);
    edit(
        &mut w,
        "align.create_frame@1",
        Some(key(0x20)),
        format!(r#"{{"name":"f","mode":"from_alignment","source":"{}"}}"#, key(0x11)),
    );
    assert!(w.has_doubt(key(0x11), WEAKLY_HELD) && w.has_doubt(key(0x20), WEAKLY_HELD));
    edit(&mut w, "align.delete_alignment@1", None, format!(r#"{{"alignment":"{}"}}"#, key(0x11)));
    assert!(w.has_doubt(key(0x20), WEAKLY_HELD));

    // The scan is 5 mm off, and the fit from there with a lock finds the place: that clears the poor start.
    let far: Vec<P3> = scan(&part(), 4000, 1, 1e-5).iter().map(half_turn).collect();
    let far = project(part(), &far);
    let mut w = Workspace::default();
    run(&mut w, BESTFIT_CMD, 0x10, STAY, &far);
    let mut turned = Workspace::default();
    std::mem::swap(&mut turned, &mut w);
    let place = r#"{"form":"matrix4","order":"row_major","direction":"data_to_reference","length_unit":"mm","matrix":[-1,0,0,101.6,0,-1,0,76.2,0,0,1,0,0,0,0,1]}"#;
    turned.run_solver(SET_MATRIX, Some(key(0x30)), &parse(place.as_bytes()).unwrap(), &far, ACTOR).unwrap();
    let good = run(&mut turned, BESTFIT_CMD, 0x31, &below(0x30), &far);
    assert_eq!(codes(&good), Vec::<&str>::new());

    // Below something else it has the doubts of that, and keeps them when that is deleted under it.
    turned.run_solver(SET_MATRIX, Some(key(0x32)), &parse(unit.as_bytes()).unwrap(), &far, ACTOR).unwrap();
    edit(
        &mut turned,
        "align.set_parent@1",
        None,
        format!(r#"{{"alignment":"{}","parent":"{}"}}"#, key(0x31), key(0x32)),
    );
    assert!(!turned.has_doubt(key(0x31), "better_place"));
    edit(
        &mut turned,
        "align.set_parent@1",
        None,
        format!(r#"{{"alignment":"{}","parent":"{}"}}"#, key(0x31), key(0x10)),
    );
    assert!(turned.has_doubt(key(0x31), "better_place"));
    edit(
        &mut turned,
        "align.delete_alignment@1",
        None,
        format!(r#"{{"alignment":"{}","mode":"re_parent"}}"#, key(0x10)),
    );
    assert!(turned.has_doubt(key(0x31), "better_place"));
}

/// A plain block fits after half a turn about each axis, which no distance shows. The answer says it without a search, and
/// so does what follows. A shaft whose turn is locked has only one place.
#[test]
fn a_part_that_fits_in_several_ways_says_so() {
    let block = || {
        let corner = |k: usize| std::array::from_fn(|i| if k >> i & 1 == 1 { [0.06, 0.04, 0.02][i] } else { 0.0 });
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
    };
    // Half a turn off, and only a corner was scanned: a perfect fit in the wrong place.
    let points = scan(&block(), 12000, 13, 1e-5).into_iter().filter(|p| p[0] < 0.03 && p[1] < 0.02);
    let points: Vec<P3> = points.map(|p| [0.06 - p[0], 0.04 - p[1], p[2]]).collect();
    let s = project(block(), &points);
    let mut w = Workspace::default();
    let made = run(&mut w, BESTFIT_CMD, 0x10, "", &s);
    assert_eq!((string(&made, "status"), codes(&made)), ("ok", vec!["fits_another_way", "part_not_scanned"]));
    // A quarter turn puts the corner onto another one, where the block does not look the same.
    let doubt = &list(&made, "doubts")[0];
    assert!(string(doubt, "text").contains("other ways") && string(doubt, "level") == "warning", "{doubt:?}");
    assert!(w.fits_another_way(key(0x10)) && w.stamp(key(0x10)).unwrap().warnings().contains(&"fits_another_way"));
    let made = run(&mut w, BESTFIT_CMD, 0x10 + 1, "", &project(block(), &scan(&block(), 6000, 13, 1e-5)));
    assert_eq!((string(&made, "status"), codes(&made)), ("ok", vec![SYMMETRIC]));
    // The whole block looks the same there, so that is no reason to act.
    let said = string(&list(&made, "doubts")[0], "text");
    assert!(said.contains("other positions, to 0.1 % of its size"), "{said}");
    assert!(!w.fits_another_way(key(0x11)) && w.stamp(key(0x11)).unwrap().notes().contains(&SYMMETRIC));
    let shown = w.statement(key(0x11));
    assert_eq!((list(&shown, "warnings").len(), string(&list(&shown, "notes")[0], "code")), (0, SYMMETRIC));
    assert_eq!(string(get(&shown, "other_poses"), "state"), "tried");
    // A plate with a shallow groove off its middle: turned round, few points show it, and the way back does.
    let groove = || {
        let p = [
            [0., 0.],
            [0.08, 0.],
            [0.08, 0.015],
            [0.055, 0.015],
            [0.055, 0.0138],
            [0.035, 0.0138],
            [0.035, 0.015],
            [0., 0.015],
        ];
        let v: Vec<P3> = [0.0, 0.05].iter().flat_map(|y| p.iter().map(|q| [q[0], *y, q[1]])).collect();
        let mut f: Vec<[u64; 3]> = Vec::new();
        for [a, b, c] in [[0u64, 5, 6], [0, 6, 7], [0, 1, 5], [1, 4, 5], [1, 2, 3], [1, 3, 4]] {
            f.extend([[a, b, c], [a + 8, c + 8, b + 8]]);
        }
        for i in 0..8 {
            let j = (i + 1) % 8;
            f.extend([[i, j + 8, j], [i, i + 8, j + 8]]);
        }
        surface(&v, &f)
    };
    let seen = scan(&groove(), 6000, 15, 1e-5);
    let round: Vec<P3> = seen.iter().map(|p| [0.08 - p[0], 0.05 - p[1], p[2]]).collect();
    let made = run(&mut Workspace::default(), BESTFIT_CMD, 0x10, "", &project(groove(), &round));
    assert_eq!((string(&made, "status"), codes(&made)), ("ok", vec!["moved_to_better_place"]));
    let made = run(&mut Workspace::default(), BESTFIT_CMD, 0x10, "", &project(groove(), &seen));
    assert_eq!(codes(&made), Vec::<&str>::new());
    let s = project(shaft(64), &scan(&shaft(64), 4000, 14, 1e-5));
    let locked = run(&mut Workspace::default(), BESTFIT_CMD, 0x10, r#","dof_locks":["rx"]"#, &s);
    assert_eq!(codes(&locked), [HELD_BY_LOCK]);
}

/// A round bar of 20 mm with a flat, `m` facets around it: only the flat holds the turn.
fn bar(m: usize, flat: f64) -> Surface {
    let from = flat.asin();
    let turn = std::f64::consts::TAU - 2.0 * from;
    let ring = |y: f64| {
        (0..m).map(move |k| {
            let (s, c) = (from + turn * k as f64 / (m - 1) as f64).sin_cos();
            [0.01 * c, y, 0.01 * s]
        })
    };
    let v: Vec<P3> = ring(0.0).chain(ring(0.05)).collect();
    let n = m as u64;
    let mut f: Vec<[u64; 3]> = (1..n - 1).flat_map(|i| [[0, i, i + 1], [n, n + i + 1, n + i]]).collect();
    for i in 0..n {
        let j = (i + 1) % n;
        f.extend([[i, j + n, j], [i, i + n, j + n]]);
    }
    surface(&v, &f)
}

/// What holds the turn of a round part is said: nothing but the facets of the mesh, also where they are so few that the
/// condition number does not show it, or some points on a flat. With a wide flat there is nothing to say.
#[test]
fn a_turn_that_rests_on_few_points_is_said() {
    let fit = |part: &dyn Fn() -> Surface| {
        let s = project(part(), &scan(&part(), 6000, 16, 1e-5));
        run(&mut Workspace::default(), BESTFIT_CMD, 0x10, "", &s)
    };
    let round = fit(&|| shaft(48));
    assert_eq!(codes(&round), [WEAKLY_HELD]);
    assert_eq!(string(&list(&round, "doubts")[0], "lock"), "rx");
    let narrow = fit(&|| bar(90, 0.3));
    // It can stand on either end, too.
    let both = vec!["few_points_hold", SYMMETRIC];
    assert_eq!((string(&narrow, "status"), codes(&narrow)), ("ok", both), "{narrow:?}");
    let said = &list(&narrow, "doubts")[0];
    let V::Num(n) = get(said, "held_by") else { panic!() };
    assert!((20.0..300.0).contains(n), "{n}");
    assert!(
        string(said, "text").contains("rotation about y") && string(said, "text").contains("rests on some"),
        "{said:?}"
    );
    assert_eq!(codes(&fit(&|| bar(90, 0.8))), [SYMMETRIC]);
}

/// An extruded profile in x, from 0 to `long`, of the corners `p` in y and z, that is convex.
fn bar_of(p: &[[f64; 2]], long: f64) -> Surface {
    let n = p.len() as u64;
    let v: Vec<P3> = [0.0, long].iter().flat_map(|x| p.iter().map(|q| [*x, q[0], q[1]])).collect();
    let mut f: Vec<[u64; 3]> = (1..n - 1).flat_map(|i| [[0, i + 1, i], [n, n + i, n + i + 1]]).collect();
    for i in 0..n {
        let j = (i + 1) % n;
        f.extend([[i, j, j + n], [i, j + n, i + n]]);
    }
    surface(&v, &f)
}

/// A sheet of `t` with a square hole of 10 mm off its middle.
fn sheet_with_hole(t: f64) -> Surface {
    let (x, y) = ([0.0, 0.06, 0.07, 0.2], [0.0, 0.03, 0.04, 0.12]);
    let at = |i: usize, j: usize, k: usize| (16 * k + 4 * j + i) as u64;
    let v: Vec<P3> = (0..32).map(|n| [x[n % 4], y[n / 4 % 4], if n > 15 { t } else { 0.0 }]).collect();
    let mut f = Vec::new();
    for (i, j) in (0..9).map(|n| (n % 3, n / 3)).filter(|c| *c != (1, 1)) {
        let [a, b, c, d] = [at(i, j, 1), at(i + 1, j, 1), at(i + 1, j + 1, 1), at(i, j + 1, 1)];
        f.extend([[a, b, c], [a, c, d], [a - 16, c - 16, b - 16], [a - 16, d - 16, c - 16]]);
    }
    let mut wall = |(i, j): (usize, usize), (k, l): (usize, usize)| {
        let (a, b) = (at(i, j, 0), at(k, l, 0));
        f.extend([[a, b, b + 16], [a, b + 16, a + 16]]);
    };
    for k in 0..3 {
        wall((k, 0), (k + 1, 0));
        wall((k + 1, 3), (k, 3));
        wall((3, k), (3, k + 1));
        wall((0, k + 1), (0, k));
    }
    for (a, b) in [((1, 1), (1, 2)), ((1, 2), (2, 2)), ((2, 2), (2, 1)), ((2, 1), (1, 1))] {
        wall(a, b);
    }
    surface(&v, &f)
}

/// What the scan does not show is no property of the part: a hole in a thin sheet, and the ends of a bar.
#[test]
fn a_part_looks_the_same_only_when_all_of_it_does() {
    // Nothing of the scan is near the hole or where it would be after half a turn.
    let sheet = || sheet_with_hole(5e-4);
    let near = |p: &P3, x: f64, y: f64| (p[0] - x).abs() < 0.02 && (p[1] - y).abs() < 0.02;
    let seen = scan(&sheet(), 9000, 31, 1e-6).into_iter();
    let seen: Vec<P3> = seen.filter(|p| !near(p, 0.065, 0.035) && !near(p, 0.135, 0.085)).collect();
    let made = run(&mut Workspace::default(), BESTFIT_CMD, 0x10, "", &project(sheet(), &seen));
    assert!(codes(&made).contains(&"fits_another_way") && !codes(&made).contains(&SYMMETRIC), "{made:?}");
    // The whole scan shows it.
    let made =
        run(&mut Workspace::default(), BESTFIT_CMD, 0x10, "", &project(sheet(), &scan(&sheet(), 9000, 32, 1e-6)));
    assert!(!codes(&made).contains(&SYMMETRIC), "{made:?}");

    // A bar without its ends, with a lock along it.
    let bar = || bar_of(&[[0.0, 0.0], [0.04, 0.0], [0.03, 0.03], [0.0, 0.03]], 0.2);
    let seen: Vec<P3> = scan(&bar(), 9000, 33, 1e-5).into_iter().filter(|p| (0.008..0.192).contains(&p[0])).collect();
    for by in [0.0, 5e-3] {
        let off: Vec<P3> = seen.iter().map(|p| [p[0] + by, p[1], p[2]]).collect();
        let made = run(&mut Workspace::default(), BESTFIT_CMD, 0x10, r#","dof_locks":["tx"]"#, &project(bar(), &off));
        assert!(codes(&made).contains(&LOCK_UNSEEN) && !codes(&made).contains(&SYMMETRIC), "{by}: {made:?}");
    }
}

/// The lock that is judged is the one that was given: a shaft that is locked along its axis is held there by its ends, and
/// its turn is not.
#[test]
fn each_lock_is_judged_by_itself() {
    let s = project(shaft(32), &scan(&shaft(32), 6000, 34, 1e-5));
    let made = run(&mut Workspace::default(), BESTFIT_CMD, 0x10, r#","dof_locks":["tx"]"#, &s);
    assert_eq!(codes(&made), [WEAKLY_HELD], "{made:?}");
    assert_eq!(string(&list(&made, "doubts")[0], "lock"), "rx");
    let made = run(&mut Workspace::default(), BESTFIT_CMD, 0x10, r#","dof_locks":["rx"]"#, &s);
    assert_eq!(codes(&made), [HELD_BY_LOCK], "{made:?}");
    // A small error of a lock on a part that is measured well.
    let off: Vec<P3> = scan(&step(), 6000, 35, 2e-6).iter().map(|p| [p[0], p[1], p[2] + 1e-4]).collect();
    let made = run(&mut Workspace::default(), BESTFIT_CMD, 0x10, r#","dof_locks":["tz"]"#, &project(step(), &off));
    assert!(codes(&made).contains(&LOCK_BESIDE), "{made:?}");
}

/// A fit that did not look for other places does not take back what one that did has found.
#[test]
fn a_better_place_stays_known_until_a_fit_looks_again() {
    let points: Vec<P3> = scan(&part(), 4000, 36, 1e-5).iter().map(half_turn).collect();
    let s = project(part(), &points);
    let mut w = Workspace::default();
    run(&mut w, BESTFIT_CMD, 0x10, STAY, &s);
    let faces: Vec<String> = (0..part().mesh.triangle_count()).map(|i| i.to_string()).collect();
    let more = format!(r#","reference_selection":[{}],"parent":"{}""#, faces.join(","), key(0x10));
    run(&mut w, BESTFIT_CMD, 0x11, &more, &s);
    assert!(w.has_doubt(key(0x11), "better_place"));
    // One that looks again, and starts there, leaves it. That it was far from the given place is said.
    let from = |k: u8, more: &str| format!(r#"{more},"parent":"{}""#, key(k));
    let made = run(&mut w, BESTFIT_CMD, 0x12, &from(0x11, r#","stay":false"#), &s);
    assert_eq!(codes(&made), ["moved_to_better_place"]);
    // That stays known in every fit from there, because it begins where the program has put the scan.
    let next = run(&mut w, BESTFIT_CMD, 0x13, &from(0x12, ""), &s);
    assert!(codes(&next).is_empty() && w.has_doubt(key(0x13), "moved_to_better_place"));
    assert!(w.stamp(key(0x13)).unwrap().warnings().contains(&"moved_to_better_place"));
    // And whoever told a fit to stay has chosen the place of those below it.
    let below = run(&mut w, BESTFIT_CMD, 0x14, &from(0x10, ""), &s);
    assert_eq!((string(&below, "start"), codes(&below)), ("chosen", vec!["better_place"]));
    assert!(!w.has_doubt(key(0x12), "better_place"));
}

/// A block with grooves across it: the cells between the lines `x` whose number is in `low` are lower by `deep`.
fn grooved(x: &[f64], low: &[(usize, f64)]) -> Surface {
    // The heights of all grooves are lines, too, so that the faces meet corner to corner.
    let mut z: Vec<f64> = low.iter().map(|(_, d)| 0.02 - d).chain([0.0, 0.02]).collect();
    z.sort_by(f64::total_cmp);
    z.dedup();
    let y = [0.0, 0.04];
    let (nx, nz) = (x.len(), z.len());
    let v: Vec<P3> = (0..nx * 2 * nz).map(|n| [x[n % nx], y[n / nx % 2], z[n / nx / 2]]).collect();
    let full = |i: i64, k: i64| {
        let (Ok(i), Ok(k)) = (usize::try_from(i), usize::try_from(k)) else { return false };
        i + 1 < nx && k + 1 < nz && z[k] < 0.02 - low.iter().find(|l| l.0 == i).map_or(0.0, |l| l.1) - 1e-9
    };
    let at = |i: usize, j: usize, k: usize| (i + nx * (j + 2 * k)) as u64;
    let mut f: Vec<[u64; 3]> = Vec::new();
    let mut quad = |q: [u64; 4]| f.extend([[q[0], q[1], q[2]], [q[0], q[2], q[3]]]);
    for (i, k) in (0..nx - 1).flat_map(|i| (0..nz - 1).map(move |k| (i, k))) {
        let (a, b) = (i as i64, k as i64);
        if !full(a, b) {
            continue;
        }
        let (l, h) = (k, k + 1);
        quad([at(i, 0, l), at(i + 1, 0, l), at(i + 1, 0, h), at(i, 0, h)]);
        quad([at(i, 1, l), at(i, 1, h), at(i + 1, 1, h), at(i + 1, 1, l)]);
        if !full(a, b - 1) {
            quad([at(i, 0, l), at(i, 1, l), at(i + 1, 1, l), at(i + 1, 0, l)]);
        }
        if !full(a, b + 1) {
            quad([at(i, 0, h), at(i + 1, 0, h), at(i + 1, 1, h), at(i, 1, h)]);
        }
        if !full(a - 1, b) {
            quad([at(i, 0, l), at(i, 0, h), at(i, 1, h), at(i, 1, l)]);
        }
        if !full(a + 1, b) {
            quad([at(i + 1, 0, l), at(i + 1, 1, l), at(i + 1, 1, h), at(i + 1, 0, h)]);
        }
    }
    surface(&v, &f)
}

/// The groove of a part is on the wrong side, and a shallow mark shows which way round it lies. Whoever picked the place is
/// right, and the fit must not turn the part round and hide the fault.
#[test]
fn a_fault_of_the_part_is_not_hidden_when_somebody_chose_the_place() {
    let x = [0.0, 0.012, 0.017, 0.043, 0.048, 0.0515, 0.0535, 0.06];
    for mark in [1e-4, 3e-4, 8e-4] {
        let nominal = || grooved(&x, &[(1, 2e-3), (5, mark)]);
        let seen = scan(&grooved(&x, &[(3, 2e-3), (5, mark)]), 12000, 41, 1e-5);
        let s = project(nominal(), &seen);
        let mut w = Workspace::default();
        let place = r#"{"form":"matrix4","order":"row_major","direction":"data_to_reference","length_unit":"mm","matrix":[1,0,0,0.1,0,1,0,-0.1,0,0,1,0.1,0,0,0,1]}"#;
        w.run_solver(SET_MATRIX, Some(key(0x20)), &parse(place.as_bytes()).unwrap(), &s, ACTOR).unwrap();
        let from = |k: u8| format!(r#","parent":"{}""#, key(k));
        let made = run(&mut w, BESTFIT_CMD, 0x21, &from(0x20), &s);
        assert_eq!((string(&made, "start"), codes(&made)[0]), ("chosen", "better_place"), "{mark}: {made:?}");
        let V::Num(most) = get(&made, "max_abs_m") else { panic!() };
        assert!(*most > 1.5e-3, "{mark}: the fault shows, {most}");
        // Both readings, and where: at one of the two places of the groove.
        let doubt = &list(&made, "doubts")[0];
        let said = string(doubt, "text");
        assert!(said.contains("180 degrees") && said.contains("made differently"), "{said}");
        let (V::Num(low), V::Num(high)) = (&list(doubt, "low_m")[0], &list(doubt, "high_m")[0]) else { panic!() };
        let is = |a: f64, b: f64| *low > a - 2e-3 && *high < b + 2e-3;
        assert!(is(0.012, 0.017) || is(0.043, 0.048), "{low} {high}");
        // A fit from there stays as well, also after the project was opened, and another place is a word away.
        let mut opened = Workspace::default();
        for e in w.journal() {
            opened.restore_run(e).unwrap();
        }
        let again = run(&mut opened, BESTFIT_CMD, 0x22, &from(0x21), &s);
        assert_eq!((string(&again, "start"), codes(&again)[0]), ("chosen", "better_place"));
        let other = run(&mut opened, BESTFIT_CMD, 0x23, &format!(r#"{},"stay":false"#, from(0x20)), &s);
        assert!(codes(&other).contains(&"moved_to_better_place"), "{other:?}");
        // From a start that nobody chose it goes, and a comparison has to say so.
        let open = run(&mut opened, BESTFIT_CMD, 0x24, "", &s);
        assert!(string(&open, "start") == "open" && codes(&open).contains(&"moved_to_better_place"), "{open:?}");
        assert!(opened.stamp(key(0x24)).unwrap().warnings().contains(&"moved_to_better_place"));
    }
}

/// Two files in different units come together in no fit. The refusal, or the doubt, says so.
#[test]
fn a_scan_in_another_unit_is_named() {
    let seen: Vec<P3> = scan(&part(), 4000, 42, 1e-5).iter().map(|p| p.map(|x| x / 25.4)).collect();
    let s = project(part(), &seen);
    for command in [BESTFIT_CMD, PREALIGN_CMD] {
        let p = parse(format!(r#"{{"measured":"{}","reference":"{}"}}"#, key(1), key(2)).as_bytes()).unwrap();
        let said = match Workspace::default().run_solver(command, Some(key(0x10)), &p, &s, ACTOR) {
            Ok(made) => {
                let all: Vec<_> = list(&made, "doubts").iter().map(|d| string(d, "text").to_owned()).collect();
                all.join(" ")
            }
            Err(e) => format!("{:?}", e.detail),
        };
        assert!(said.contains("25.4 times smaller") && said.contains("inches"), "{command}: {said}");
    }
}

/// A scan of another part lies badly everywhere, and no other place explains it.
#[test]
fn a_scan_of_another_part_is_a_poor_fit() {
    let s = project(part(), &scan(&step(), 6000, 43, 1e-5));
    let mut w = Workspace::default();
    let made = run(&mut w, BESTFIT_CMD, 0x10, "", &s);
    assert!(codes(&made).contains(&POOR_FIT) && w.is_poor_fit(key(0x10)), "{made:?}");
    assert!(w.stamp(key(0x10)).unwrap().warnings().contains(&POOR_FIT));
}

/// A sheet that only some points at its rim hold: that it can slide without lying worse is said, with how far from
/// 0.2 % of its size on, and without a figure below.
#[test]
fn how_far_a_sheet_can_slide_is_said() {
    let all = scan(&plate(0.0016), 12000, 44, 2e-6);
    let size = {
        let b = plate(0.0016).mesh.aabb().unwrap();
        (0..3).map(|k| (b.max()[k] - b.min()[k]).powi(2)).sum::<f64>().sqrt()
    };
    let slides = |bent: f64| {
        let warp = |p: &P3| [p[0], p[1], p[2] + bent * (p[0] / 0.05 - 1.0).powi(2)];
        let mut few: Vec<P3> = all.iter().filter(|p| p[2] > 0.00158).map(warp).collect();
        few.extend(all.iter().filter(|p| p[2] < 0.0015 && p[2] > 1e-4).take(20).map(warp));
        let mut w = Workspace::default();
        let made = run(&mut w, BESTFIT_CMD, 0x10, "", &project(plate(0.0016), &few));
        // Every warning goes along to a comparison and its report.
        let carried = w.stamp(key(0x10)).unwrap().warnings();
        let said = codes(&made).into_iter().filter(|c| !is_note(c));
        assert_eq!(said.collect::<Vec<_>>(), carried);
        let doubt = &list(&made, "doubts")[0];
        let by = match doubt {
            V::Obj(o) => o.get("beside_m").map_or(0.0, |x| if let V::Num(x) = x { *x } else { panic!() }),
            _ => panic!(),
        };
        (
            string(doubt, "code").to_owned(),
            string(doubt, "level").to_owned(),
            by / size,
            string(doubt, "text").to_owned(),
        )
    };
    // The more a sheet is bent against its reference, the less a few points at the rim tell.
    let (code, level, by, text) = slides(1e-4);
    assert_eq!((code.as_str(), level.as_str(), by), ("can_slide", "warning", 0.0), "{text}");
    assert!(text.contains("does not fix where the part lies along ("), "{text}");
    let (code, level, by, text) = slides(4e-4);
    assert_eq!((code.as_str(), level.as_str(), (by * 1e4).round()), (WEAKLY_HELD, "warning", 50.0), "{text}");
    assert!(text.contains("0.58 mm beside this place"), "{text}");
    assert_eq!(slides(1e-5).0, "few_points_hold");
}

/// How high a panel of 1.2 by 0.8 m with a crease lies.
fn height(x: f64, y: f64) -> f64 {
    0.09 * (1.0 - ((x - 0.56) / 0.7).powi(2)) * (1.0 - 0.5 * ((y - 0.42) / 0.5).powi(2))
        + 0.006 * ((y - 0.3 - 0.1 * x) / 0.025).tanh()
}

/// That panel, 1.2 mm thick, as a mesh of `n` by `n` places.
fn panel(n: usize) -> Surface {
    let side = |low: f64| {
        (0..=n * n + 2 * n).map(move |i| {
            let (x, y) = (1.2 * (i % (n + 1)) as f64 / n as f64, 0.8 * (i / (n + 1)) as f64 / n as f64);
            [x, y, height(x, y) - low]
        })
    };
    let v: Vec<P3> = side(0.0).chain(side(0.0012)).collect();
    let (row, under) = (n as u64 + 1, (n as u64 + 1).pow(2));
    let mut f = Vec::new();
    for (i, j) in (0..n as u64).flat_map(|j| (0..n as u64).map(move |i| (i, j))) {
        let (a, b, c, d) = (j * row + i, j * row + i + 1, (j + 1) * row + i + 1, (j + 1) * row + i);
        f.extend([[a, b, c], [a, c, d], [a + under, c + under, b + under], [a + under, d + under, c + under]]);
    }
    let mut wall = |a: u64, b: u64| f.extend([[b, a, a + under], [b, a + under, b + under]]);
    let last = n as u64 * row;
    for k in 0..n as u64 {
        wall(k, k + 1);
        wall(last + k + 1, last + k);
        wall((k + 1) * row, k * row);
        wall(k * row + n as u64, (k + 1) * row + n as u64);
    }
    surface(&v, &f)
}

/// The case of the review of 2026-12-23: a scan in lines of that panel, made by its script. The fit is 1.2 mm off along the
/// panel, by a turn together with a shift, and once only noted it.
#[test]
fn the_panel_that_slid_in_the_review_is_a_warning() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/aln/parts/scan-panel.txt");
    let text = std::fs::read_to_string(path).unwrap();
    let mm: Vec<f64> = text.split_whitespace().skip(1).map(|x| x.parse().unwrap()).collect();
    let seen: Vec<P3> = mm.chunks_exact(3).map(|p| [p[0] / 1e3, p[1] / 1e3, p[2] / 1e3]).collect();
    assert_eq!(seen.len(), 3712);
    let mut w = Workspace::default();
    let made = run(&mut w, BESTFIT_CMD, 0x10, "", &project(panel(100), &seen));
    assert_eq!((string(&made, "status"), codes(&made)), ("ok", vec!["can_slide"]), "{made:?}");
    assert_eq!(w.stamp(key(0x10)).unwrap().warnings(), ["can_slide"]);
}

/// A new doubt cannot be forgotten: every code of the source is among those that need words, and a stamp can carry it.
#[test]
fn every_doubt_is_listed() {
    let every: Vec<_> = fid_align::doubts::every().collect();
    let source = include_str!("../src/doubts.rs");
    let codes =
        source.lines().filter_map(|l| l.strip_prefix("pub const ")?.split_once(": &str = \"")?.1.split('"').next());
    let codes: Vec<_> = codes.collect();
    assert!(codes.len() >= 22 && codes.iter().all(|c| every.contains(c)), "{codes:?}");
    let stamp = fid_align::AlignmentStamp {
        alignment: key(1),
        digest: fid_types::Digest::from_bytes([3; 32]),
        status: fid_align::AlignmentStatus::Ok,
        root_transform_digest: fid_types::Digest::from_bytes([3; 32]),
        coarse: true,
        poor_fit: true,
        fits_another_way: true,
        old_origin: true,
        doubts: u32::MAX,
    };
    let mut carried = [stamp.warnings(), stamp.notes()].concat();
    let mut every = every;
    every.sort_unstable();
    carried.sort_unstable();
    assert_eq!(carried, every);
}
