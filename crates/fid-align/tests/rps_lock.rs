//! ALN.RPS.LOCK AC-1 to AC-5 on `fixtures/aln/rps/body-rps6`, whose pose is planted by `make_body_rps6.py`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use fid_align::{
    rps_run::{Actor, Cloud, Sources},
    runs::LOCKS_CMD,
    workspace::{EditError, Workspace},
    PrincipalKind,
};
use fid_canon::{parse, CValue as V};
use fid_uuid::Uuid;
use std::sync::Arc;

type P3 = [f64; 3];
const ACTOR: Actor<'static> = Actor { principal: "user:a", kind: PrincipalKind::Human, session: None };

fn key(n: u8) -> Uuid {
    Uuid::parse(&format!("0190a3b2-0000-7000-8000-0000000000{n:02x}")).unwrap()
}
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
fn vec3(v: &V) -> P3 {
    std::array::from_fn(|k| num(&arr(v)[k]))
}
fn body() -> V {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/aln/rps/body-rps6/body.json");
    parse(&std::fs::read(file).unwrap()).unwrap()
}
fn params(points: Vec<V>, mode: &str) -> V {
    V::Obj([("points".into(), V::Arr(points)), ("mode".into(), V::Str(mode.into()))].into())
}
/// The point with other locks.
fn locked(p: &V, axes: &[&str]) -> V {
    let V::Obj(o) = p else { panic!() };
    let mut o = o.clone();
    o.insert("locks".into(), V::Arr(axes.iter().map(|a| V::Str((*a).into())).collect()));
    V::Obj(o)
}
fn run(w: &mut Workspace, p: &V) -> Result<V, EditError> {
    w.run_solver(LOCKS_CMD, Some(key(0x10 + w.journal().len() as u8)), p, &Sources::default(), ACTOR)
}
fn mismatch(points: Vec<V>, mode: &str, says: &str) {
    let mut w = Workspace::default();
    let e = run(&mut w, &params(points, mode)).unwrap_err();
    assert_eq!((e.code.as_str(), w.journal().len()), ("rps_dof_mismatch", 0));
    assert!(format!("{:?}", e.detail).contains(says), "{:?}", e.detail);
}

#[test]
fn six_locks_are_met_and_the_pose_is_the_planted_one() {
    let doc = body();
    let points = arr(at(&doc, "exact")).to_vec();
    let mut w = Workspace::default();
    let made = run(&mut w, &params(points.clone(), "exact")).unwrap();
    assert_eq!((num(at(&made, "locks")), num(at(&made, "rank"))), (6.0, 6.0));
    let a = w.model.iter().next().unwrap().clone();
    for (m, n) in arr(at(&doc, "corners_measured")).iter().zip(arr(at(&doc, "corners"))) {
        let (p, n) = (a.transform().apply_point(&vec3(m)).unwrap(), vec3(n));
        assert!((0..3).all(|k| (p[k] - n[k]).abs() <= 1e-12), "{p:?} {n:?}");
    }
    // Three entries for each point: the locked ones are zero, the others say what the fixture put there.
    let report = w.reports.get(&a.report().id).unwrap();
    assert_eq!((report.len(), report.stats().n_used(), report.stats().n_rejected()), (15, 6, 9));
    assert!(report.stats().max_abs().unwrap().value() <= 1e-12);
    let loose = report.entries(0, 15).filter(|e| !e.used).map(|e| e.residual.value().abs()).fold(0.0, f64::max);
    assert!((1e-3..=5.1e-3).contains(&loose), "{loose}");
    let mut again = Workspace::default();
    again.replay_run(&w.journal()[0], &Sources::default()).unwrap();
    assert_eq!(again.journal(), w.journal());
    // AC-5: the event in every byte, computed on x86-64 and checked on aarch64 too.
    assert_eq!(
        fid_canon::digest_bytes(&common::unnamed(&w.journal()[0])).to_string(),
        "sha256:f24782fe99afa3a381cecb682064bf0035e3a7f4e2fa1d15c8f2369b15e7a663"
    );

    // AC-2: a seventh lock is one too many, but can be balanced.
    let mut seven = points.clone();
    seven[1] = locked(&seven[1], &["Y", "Z"]);
    mismatch(seven.clone(), "exact", "7 locks of rank 6, 1 more than 6");
    let balanced = run(&mut w, &params(seven, "least_squares")).unwrap();
    assert_eq!(at(&balanced, "status"), &V::Str("ok".into()));
    // AC-3: six locks along z hold three degrees of freedom only.
    let mut six = points.clone();
    six.push(points[0].clone());
    if let V::Obj(o) = &mut six[5] {
        o.insert("name".into(), V::Str("sixth".into()));
    }
    let six: Vec<V> = six.iter().map(|p| locked(p, &["z"])).collect();
    mismatch(six.clone(), "exact", "6 locks of rank 3, 3 short of 6");
    mismatch(six, "least_squares", "rank 3");
    mismatch(points[..3].to_vec(), "least_squares", "4 locks of rank 4, 2 short of 6");
    let mut none = points;
    none[2] = locked(&none[2], &[]);
    let e = run(&mut w, &params(none, "exact")).unwrap_err();
    assert_eq!((e.code.as_str(), e.detail), ("empty_lock_set", V::Str("surface_1".into())));
}

/// AC-4: with noise and eight locks no small turn or shift makes the sum of the squares smaller.
#[test]
fn eight_locks_are_balanced() {
    let doc = body();
    let points = arr(at(&doc, "noisy")).to_vec();
    let mut w = Workspace::default();
    let made = run(&mut w, &params(points.clone(), "least_squares")).unwrap();
    let a = w.model.iter().next().unwrap();
    let report = w.reports.get(&a.report().id).unwrap();
    assert_eq!((report.len(), report.stats().n_used()), (15, 8));
    let objective = |turn: P3, shift: P3| -> f64 {
        let mut sum = 0.0;
        for p in &points {
            let (q, n) = (a.transform().apply_point(&vec3(at(p, "measured"))).unwrap(), vec3(at(p, "nominal")));
            let c = [turn[1] * q[2] - turn[2] * q[1], turn[2] * q[0] - turn[0] * q[2], turn[0] * q[1] - turn[1] * q[0]];
            for (k, axis) in ["x", "y", "z"].iter().enumerate() {
                if arr(at(p, "locks")).contains(&V::Str((*axis).into())) {
                    sum += (q[k] + c[k] + shift[k] - n[k]).powi(2);
                }
            }
        }
        sum
    };
    let least = objective([0.0; 3], [0.0; 3]);
    let rms = report.stats().rms().unwrap().value();
    assert!((rms - (least / 8.0).sqrt()).abs() < 1e-15 && (1e-6..2e-4).contains(&rms), "{rms:e}");
    assert_eq!(num(at(&made, "rms_m")), rms);
    for k in 0..6 {
        for h in [1e-6, -1e-6] {
            let mut d = [0.0; 6];
            d[k] = h;
            assert!(objective([d[0], d[1], d[2]], [d[3], d[4], d[5]]) > least, "{k}");
        }
    }
}

/// The axes are those of a named frame, and a measured point may be one of the project.
#[test]
fn locks_follow_their_frame() {
    use fid_geo_types::{digest_point_set, FrameRef, PointSet};
    let doc = body();
    let mut w = Workspace::default();
    // x of this frame is z of the root, y is x and z is y.
    let frame = r#"{"mode":"nested","name":"turned","rotation":[[0,1,0],[0,0,1],[1,0,0]]}"#;
    w.execute("align.create_frame@1", Some(key(0x90)), &parse(frame.as_bytes()).unwrap()).unwrap();
    let mut points: Vec<V> = arr(at(&doc, "exact")).to_vec();
    let turned = |a: &V| match a {
        V::Str(s) if s == "x" => "y",
        V::Str(s) if s == "y" => "z",
        _ => "x",
    };
    points = points.iter().map(|p| locked(p, &arr(at(p, "locks")).iter().map(turned).collect::<Vec<_>>())).collect();
    let hole = vec3(at(&points[0], "measured"));
    let set = PointSet::from_points(FrameRef::from_bytes([0; 16]), &[hole]).unwrap();
    let mut sources = Sources::default();
    sources.points.insert(key(1), Arc::new(Cloud { digest: digest_point_set(&set).into(), points: set }));
    if let V::Obj(o) = &mut points[0] {
        o.insert("measured".into(), V::Obj([("element".into(), V::Str(key(1).to_string()))].into()));
    }
    let V::Obj(mut p) = params(points, "exact") else { panic!() };
    p.insert("rps_frame".into(), V::Str("turned".into()));
    w.run_solver(LOCKS_CMD, Some(key(2)), &V::Obj(p.clone()), &sources, ACTOR).unwrap();
    let a = w.model.get(&key(2)).unwrap();
    assert_eq!(a.inputs().len(), 1);
    for (m, n) in arr(at(&doc, "corners_measured")).iter().zip(arr(at(&doc, "corners"))) {
        let (p, n) = (a.transform().apply_point(&vec3(m)).unwrap(), vec3(n));
        assert!((0..3).all(|k| (p[k] - n[k]).abs() <= 1e-12), "{p:?} {n:?}");
    }
    p.insert("rps_frame".into(), V::Str("nowhere".into()));
    let e = w.run_solver(LOCKS_CMD, Some(key(3)), &V::Obj(p), &sources, ACTOR).unwrap_err();
    assert_eq!(e.code, "frame_not_found");
}

/// REQ-007: a slot whose nominal lies farther from the hole than it was measured cannot be reached by any turn.
/// The run ends at its limit and says so; the alignment is there, but not usable.
#[test]
fn locks_that_cannot_be_met_do_not_converge() {
    let point = |name: &str, m: &str, n: &str, locks: &str| {
        format!(r#"{{"name":"{name}","measured":{m},"nominal":{n},"locks":[{locks}]}}"#)
    };
    let points = [
        point("hole", "[0,0,0]", "[0,0,0]", r#""x","y""#),
        point("slot", "[1,0,0]", "[0.5,1.2,0]", r#""y""#),
        point("s1", "[0,0,0]", "[0,0,0]", r#""z""#),
        point("s2", "[1,0,0]", "[0.5,1.2,0]", r#""z""#),
        point("s3", "[0,1,0]", "[-1,0.4,0]", r#""z""#),
    ];
    let p = parse(format!(r#"{{"points":[{}]}}"#, points.join(",")).as_bytes()).unwrap();
    let mut w = Workspace::default();
    let made = run(&mut w, &p).unwrap();
    assert_eq!(at(&made, "status"), &V::Str("not_converged".into()), "{made:?}");
    assert_eq!(num(at(&made, "iterations")), 50.0);
}
