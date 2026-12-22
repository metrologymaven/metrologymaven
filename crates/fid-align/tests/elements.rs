//! ALN.DATUM.ELEM.LEVELS AC-1 to AC-6 and ALN.DATUM.ELEM.CMD AC-1 to AC-4 on
//! `fixtures/aln/datum/elem`, whose pose is planted by `make_elements.py`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_align::{
    rps_run::{Actor, Feature, Sources},
    runs::ELEMENTS_CMD,
    workspace::Workspace,
    PrincipalKind,
};
use fid_align_solve::{
    dof::UnconstrainedPolicy::{self, KeepParent, Reject},
    elements::{solve_elements, ElemOutput, PrioritisedPair},
    feat_dev::{deviation, DevOptions, FeaturePair, FittedFeature as M, NominalFeature as N},
    FitStatus, StopCriteria,
};
use fid_canon::{digest_bytes, parse, CValue as V};
use fid_fit::contract::FittedFeature as F;
use fid_geo_frame::{Rigid, Transform};
use fid_uuid::Uuid;

type P3 = [f64; 3];

fn at<'a>(v: &'a V, k: &str) -> &'a V {
    if let V::Obj(o) = v {
        &o[k]
    } else {
        panic!("{v:?}")
    }
}
fn arr(v: &V) -> &[V] {
    if let V::Arr(a) = v {
        a
    } else {
        panic!("{v:?}")
    }
}
fn num(v: &V) -> f64 {
    if let V::Num(x) = v {
        *x
    } else {
        panic!("{v:?}")
    }
}
fn s(v: &V) -> &str {
    if let V::Str(s) = v {
        s
    } else {
        panic!("{v:?}")
    }
}
fn vec3(v: &V) -> P3 {
    std::array::from_fn(|k| num(&arr(v)[k]))
}
fn file(name: &str) -> V {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/aln/datum/elem/");
    parse(&std::fs::read(format!("{dir}{name}.json")).unwrap()).unwrap()
}
fn planted(doc: &V) -> Rigid {
    let p = at(doc, "pose");
    Rigid::new(std::array::from_fn(|i| vec3(&arr(at(p, "r"))[i])), vec3(at(p, "t"))).unwrap()
}
fn pairs(doc: &V, key: &str) -> Vec<PrioritisedPair> {
    let of = |row: &V, k: &str| arr(at(row, k)).iter().map(vec3).collect::<Vec<_>>();
    arr(at(doc, key))
        .iter()
        .enumerate()
        .map(|(index, row)| {
            let (m, n) = (of(row, "measured"), of(row, "nominal"));
            let (measured, nominal) = match s(at(row, "type")) {
                "plane" => (
                    M::Plane { centroid: m[0], normal: m[1], support_radius: 0.05 },
                    N::Plane { point: n[0], normal: n[1] },
                ),
                "cylinder" => (
                    M::Cylinder { point: m[0], axis: m[1], diameter: 0.01 },
                    N::Cylinder { point: n[0], axis: n[1], diameter: 0.01, length: 0.04 },
                ),
                "sphere" => (M::Sphere { centre: m[0], diameter: 0.01 }, N::Sphere { centre: n[0], diameter: 0.01 }),
                _ => (M::Point { position: m[0] }, N::Point { position: n[0] }),
            };
            let pair = FeaturePair { index, measured, nominal };
            PrioritisedPair { pair, priority: num(at(row, "priority")) as u32, weight: 1.0, length_scale: None }
        })
        .collect()
}
fn solve(pairs: &[PrioritisedPair], policy: UnconstrainedPolicy) -> ElemOutput {
    let out = solve_elements(pairs, policy, &Rigid::IDENTITY, &StopCriteria::default()).unwrap();
    assert_eq!(out.status, FitStatus::Ok);
    out
}
fn dofs(out: &ElemOutput) -> Vec<(usize, usize, bool)> {
    out.per_pair.iter().map(|d| (d.nominal, d.effective, d.redundant)).collect()
}
fn deviations(p: &PrioritisedPair, pose: &Rigid) -> Vec<f64> {
    deviation(&p.pair, pose, &DevOptions::default()).unwrap().values
}
fn place(pose: &Rigid, p: P3) -> P3 {
    Transform::Rigid(*pose).apply_point(&p).unwrap()
}
fn near(a: &Rigid, b: &Rigid, by: f64) -> bool {
    let parts = |r: &Rigid| r.r().into_iter().flatten().chain(r.t()).collect::<Vec<_>>();
    parts(a).iter().zip(parts(b)).all(|(x, y)| (x - y).abs() <= by)
}

#[test]
fn a_plane_a_cylinder_and_a_point_give_the_planted_pose() {
    let doc = file("plane_cyl_point");
    let out = solve(&pairs(&doc, "pairs"), Reject);
    // Gauss-Newton on an exact fit: a handful of steps for each level.
    assert!(out.levels.iter().all(|l| l.iterations <= 6), "{:?}", out.levels);
    assert!(near(&out.pose, &planted(&doc), 1e-9), "{:?}", out.pose);
    assert_eq!(dofs(&out), [(3, 3, false), (4, 2, false), (3, 1, false)]);
    assert!(out.free_dof.is_empty() && out.stopped_level().is_none());
    assert_eq!(out.levels.iter().map(|l| l.priority).collect::<Vec<_>>(), [1, 2, 3]);
    assert!(out.history.len() >= 3 && out.diagnostics.is_some());
}

/// AC-2, and that the lower levels do move the part: with noise the cylinder still lies on its nominal
/// axis at the plane, and the point still turns the part.
#[test]
fn a_lower_level_disturbs_no_higher_one() {
    let doc = file("plane_cyl_point");
    let all = pairs(&doc, "noisy");
    let (one, three) = (solve(&all[..1], KeepParent), solve(&all, Reject));
    for (a, b) in deviations(&all[0], &one.pose).iter().zip(deviations(&all[0], &three.pose)) {
        assert!((a - b).abs() <= 1e-12, "{a:e} {b:e}");
    }
    let two = solve(&all[..2], KeepParent);
    for (a, b) in deviations(&all[1], &two.pose).iter().zip(deviations(&all[1], &three.pose)) {
        // The turn about the nominal axis takes the noise of the measured axis along.
        assert!((a - b).abs() <= 2e-5, "{a:e} {b:e}");
    }
    assert_eq!(dofs(&three), [(3, 3, false), (4, 2, false), (3, 1, false)]);
    assert!(near(&three.pose, &planted(&doc), 5e-4), "{:?}", three.pose);
    assert!(!near(&two.pose, &three.pose, 1e-3), "the point turns the part");
}

#[test]
fn a_sphere_moves_along_the_line_of_two_planes() {
    let doc = file("two_planes_sphere");
    let all = pairs(&doc, "pairs");
    let (planes, out) = (solve(&all[..2], KeepParent), solve(&all, Reject));
    assert!(near(&out.pose, &planted(&doc), 1e-9));
    assert_eq!(dofs(&out), [(3, 3, false), (3, 2, false), (3, 1, false)]);
    assert_eq!((planes.levels.len(), planes.free_dof.len()), (1, 1));
    // The line of the planes z = 0 and y = 0 is x.
    let M::Sphere { centre, .. } = all[2].pair.measured else { panic!() };
    let (a, b) = (place(&planes.pose, centre), place(&out.pose, centre));
    assert!((a[0] - b[0]).abs() > 1e-5 && (a[1] - b[1]).abs() < 1e-12 && (a[2] - b[2]).abs() < 1e-12, "{a:?} {b:?}");
}

#[test]
fn refusals_and_what_stays_free() {
    let doc = file("plane_cyl_point");
    let mut all = pairs(&doc, "pairs");
    let start = Rigid::IDENTITY;
    let stop = StopCriteria::default();
    // AC-5.
    let e = solve_elements(&all[..1], Reject, &start, &stop).unwrap_err();
    assert_eq!(e.code(), "underconstrained");
    let shown = e.to_string();
    assert_eq!((shown.matches("translation").count(), shown.matches("rotation").count()), (2, 1), "{shown}");
    let kept = solve(&all[..1], KeepParent);
    assert_eq!(kept.free_dof.len(), 3);
    assert!(deviations(&all[0], &kept.pose).iter().all(|d| d.abs() < 1e-12));
    // The motion has no turn about z and no shift in the plane: with the rotation vector w = (wx, wy, 0)
    // the matrix is symmetric in x and y, and the shift part of the screw is V^-1 t.
    let (r, t) = (kept.pose.r(), kept.pose.t());
    assert!((r[1][0] - r[0][1]).abs() <= 1e-15, "{r:?}");
    let angle = r[2][2].acos();
    let axis = [r[2][1] - r[1][2], r[0][2] - r[2][0]].map(|x| x / (2.0 * angle.sin()));
    let u = [axis[0], axis[1], 0.0];
    let cross = |a: P3, b: P3| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let (once, h) = (cross(u, t), angle / 2.0);
    let twice = cross(u, once);
    let v: P3 = std::array::from_fn(|k| t[k] - h * once[k] + (1.0 - h / h.tan()) * twice[k]);
    // Free here are shifts and a turn through the point of the plane nearest to the origin, which is on z.
    assert!(v[0].abs() <= 1e-15 && v[1].abs() <= 1e-15, "{v:?}");

    // AC-4, before anything is solved.
    let N::Cylinder { .. } = all[1].pair.nominal else { panic!() };
    let cylinder = all[1].pair.nominal;
    all[2].pair = FeaturePair { index: 2, measured: all[0].pair.measured, nominal: cylinder };
    let e = solve_elements(&all, Reject, &start, &stop).unwrap_err();
    assert_eq!((e.code(), e.to_string().as_str()), ("pair_type_mismatch", "pair_type_mismatch{2}"));
    all.truncate(2);
    all[0].priority = 0;
    assert_eq!(solve_elements(&all, Reject, &start, &stop).unwrap_err().code(), "invalid_pairs");
    assert_eq!(solve_elements(&[], Reject, &start, &stop).unwrap_err().code(), "invalid_pairs");
    all[0].priority = 1;
    all[1].weight = f64::NAN;
    assert_eq!(solve_elements(&all, KeepParent, &start, &stop).unwrap_err().code(), "invalid_weight");
    all[1].weight = 1.0;
    let one = StopCriteria { max_iterations: 1, ..stop };
    let out = solve_elements(&all, KeepParent, &start, &one).unwrap();
    assert_eq!((out.status, out.stopped_level()), (FitStatus::NotConverged, Some(1)));
}

#[test]
fn a_second_parallel_plane_is_redundant() {
    let all = pairs(&file("parallel_planes"), "pairs");
    let out = solve(&all, KeepParent);
    assert_eq!(dofs(&out), [(3, 3, false), (3, 0, true)]);
    assert_eq!((out.levels[1].verdict, out.levels[1].iterations), (None, 0));
    assert!(near(&out.pose, &solve(&all[..1], KeepParent).pose, 1e-15));
}

// ------------------------------------------------------------------ the command

const ACTOR: Actor<'static> = Actor { principal: "user:a", kind: PrincipalKind::Human };

fn key(n: u8) -> Uuid {
    Uuid::parse(&format!("0190a3b2-0000-7000-8000-0000000000{n:02x}")).unwrap()
}
/// The features of plane_cyl_point: measured 0x10 to 0x12, nominal 0x20 to 0x22.
fn sources(doc: &V) -> Sources {
    let mut out = Sources::default();
    for (n, row) in arr(at(doc, "pairs")).iter().enumerate() {
        for (first, side) in [(0x10, "measured"), (0x20, "nominal")] {
            let f: Vec<P3> = arr(at(row, side)).iter().map(vec3).collect();
            let feature = match s(at(row, "type")) {
                "plane" => F::Plane { p: f[0], n: f[1] },
                "cylinder" => F::Cylinder { p: f[0], d: f[1], r: 0.005 },
                _ => F::Point { c: f[0] },
            };
            let digest = digest_bytes(format!("{feature:?}").as_bytes()).0.into();
            out.features.insert(key(first + n as u8), Feature { digest, feature, extent: Some(0.05) });
        }
    }
    out
}
fn params(rows: &[(u8, u8, u32)], policy: &str) -> V {
    let row =
        |(m, n, p): &(u8, u8, u32)| format!(r#"{{"measured":"{}","nominal":"{}","priority":{p}}}"#, key(*m), key(*n));
    let rows = rows.iter().map(row).collect::<Vec<_>>().join(",");
    parse(format!(r#"{{"pairs":[{rows}],"unconstrained":"{policy}"}}"#).as_bytes()).unwrap()
}

#[test]
fn the_command_records_the_degrees_of_freedom() {
    let doc = file("plane_cyl_point");
    let sources = sources(&doc);
    let mut w = Workspace::default();
    let good = params(&[(0x10, 0x20, 1), (0x11, 0x21, 2), (0x12, 0x22, 3)], "reject");
    let run = |w: &mut Workspace, id: Option<u8>, p: &V| w.run_solver(ELEMENTS_CMD, id.map(key), p, &sources, ACTOR);
    // AC-3.
    let tried = run(&mut w, None, &good).unwrap();
    assert_eq!((w.journal().len(), w.model.len()), (0, 0));
    // AC-1.
    let made = run(&mut w, Some(1), &good).unwrap();
    assert_eq!((w.journal().len(), w.model.len()), (1, 1));
    assert_eq!(at(&tried, "transform"), at(&made, "transform"));
    let effective: Vec<f64> = arr(at(&made, "per_pair_dof")).iter().map(|d| num(at(d, "effective_dof"))).collect();
    assert_eq!((effective, arr(at(&made, "free_dof")).len()), (vec![3.0, 2.0, 1.0], 0));
    let a = w.model.get(&key(1)).unwrap();
    assert_eq!(a.inputs().len(), 6);
    let Transform::Rigid(pose) = *a.transform() else { panic!() };
    assert!(near(&pose, &planted(&doc), 1e-9));
    // AC-4: the same bytes, here and on another platform.
    let mut again = Workspace::default();
    again.replay_run(&w.journal()[0], &sources).unwrap();
    assert_eq!(again.journal(), w.journal());
    assert_eq!(
        digest_bytes(&w.journal()[0]).to_string(),
        "sha256:85f0a0fd73d2ba46d6788a23ca6943fcf7b232704d9713c5f91f2c5d356ab07f"
    );

    // AC-2 and the refusals of the command.
    let rows = [(0x10, 0x21, 1), (0x11, 0x20, 2)];
    for (p, code) in [
        (params(&rows, "keep_parent"), "pair_type_mismatch"),
        (params(&[(0x10, 0x20, 0)], "keep_parent"), "invalid_pairs"),
        (params(&[], "keep_parent"), "invalid_pairs"),
        (params(&[(0x10, 0x20, 1)], "reject"), "underconstrained"),
        (params(&[(0x10, 0x40, 1)], "reject"), "element_not_found"),
        (params(&[(0x10, 0x20, 1)], "hope"), "invalid_params"),
    ] {
        assert_eq!(run(&mut w, Some(2), &p).unwrap_err().code, code);
    }
    assert_eq!((w.journal().len(), w.model.len()), (1, 1));
}

/// Below a parent the free directions stay where the parent has them.
#[test]
fn a_parent_is_the_start() {
    let doc = file("plane_cyl_point");
    let sources = sources(&doc);
    let mut w = Workspace::default();
    let all = params(&[(0x10, 0x20, 1), (0x11, 0x21, 2), (0x12, 0x22, 3)], "reject");
    w.run_solver(ELEMENTS_CMD, Some(key(1)), &all, &sources, ACTOR).unwrap();
    let V::Obj(mut one) = params(&[(0x10, 0x20, 1)], "keep_parent") else { panic!() };
    one.insert("parent".into(), V::Str(key(1).to_string()));
    w.run_solver(ELEMENTS_CMD, Some(key(2)), &V::Obj(one), &sources, ACTOR).unwrap();
    // The parent is there already, so nothing is left to do.
    let Transform::Rigid(local) = *w.model.get(&key(2)).unwrap().transform() else { panic!() };
    assert!(near(&local, &Rigid::IDENTITY, 1e-12), "{local:?}");
}
