//! ALN.XFM.SCALE AC-1 to AC-5 on `fixtures/aln/xfm/pairs-similarity.json`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use fid_align::{
    rps_run::{Actor, Sources},
    workspace::Workspace,
    PrincipalKind, RUN_POINT_PAIRS,
};
use fid_align_solve::{point_pairs_rigid, point_pairs_similarity, SIMILARITY_ALGORITHM_ID};
use fid_canon::{digest_bytes, parse, CValue as V};
use fid_geo_frame::Transform;
use fid_uuid::Uuid;

type P3 = [f64; 3];
const ACTOR: Actor<'static> = Actor { principal: "user:a", kind: PrincipalKind::Human, session: None };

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
fn points(v: &V) -> Vec<P3> {
    arr(v).iter().map(|p| std::array::from_fn(|k| num(&arr(p)[k]))).collect()
}
fn cases() -> Vec<(f64, Vec<P3>, Vec<P3>)> {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/aln/xfm/pairs-similarity.json");
    let doc = parse(&std::fs::read(file).unwrap()).unwrap();
    let all = arr(at(&doc, "cases")).iter();
    all.map(|c| (num(at(c, "scale")), points(at(c, "measured")), points(at(c, "reference")))).collect()
}
fn key(n: usize) -> Uuid {
    Uuid::parse(&format!("0190a3b2-0000-7000-8000-0000000000{n:02x}")).unwrap()
}
fn params(m: &[P3], q: &[P3], more: &[(&str, V)]) -> V {
    let list = |p: &P3| V::Arr(p.iter().map(|x| V::Num(*x)).collect());
    let pair = |(m, q)| V::Obj([("measured".into(), list(m)), ("reference".into(), list(q))].into());
    let pairs = ("pairs".to_string(), V::Arr(m.iter().zip(q).map(pair).collect()));
    V::Obj(more.iter().map(|(k, v)| ((*k).to_string(), v.clone())).chain([pairs]).collect())
}

#[test]
fn every_scale_is_recovered_and_recorded() {
    let mut w = Workspace::default();
    let with_scale = [("scale", V::Bool(true))];
    for (n, (scale, m, q)) in cases().iter().enumerate() {
        let made = w
            .run_solver(RUN_POINT_PAIRS, Some(key(n)), &params(m, q, &with_scale), &Sources::default(), ACTOR)
            .unwrap();
        // AC-1: the scale to 1e-14, every target to 1e-12 m.
        assert!((num(at(&made, "scale")) / scale - 1.0).abs() <= 1e-14, "{scale}");
        let a = w.model.get(&key(n)).unwrap();
        assert_eq!(a.algorithm().to_string(), SIMILARITY_ALGORITHM_ID);
        for (m, q) in m.iter().zip(q) {
            let p = a.transform().apply_point(m).unwrap();
            assert!((0..3).all(|k| (p[k] - q[k]).abs() <= 1e-12), "{scale}: {p:?} {q:?}");
        }
        assert!(num(at(&made, "max_len_m")) <= 1e-12);
        // AC-2: both forms are on record.
        assert!((num(at(&made, "scale_ppm")) - (scale - 1.0) * 1e6).abs() < 1e-6);
        if *scale == 1.000012 {
            assert!((num(at(&made, "scale_ppm")) - 12.0).abs() < 1e-6);
        }
    }
    // AC-5: the same bytes, here and on another platform.
    let mut again = Workspace::default();
    let mut all = Vec::new();
    for event in w.journal() {
        again.replay_run(event, &Sources::default()).unwrap();
        all.extend(common::unnamed(event));
    }
    assert_eq!(again.journal(), w.journal());
    assert_eq!(
        digest_bytes(&all).to_string(),
        "sha256:0603e665a99607cc98377b16285cbb51c6ef412a3383f6a9986fe6658f3d2a0d"
    );
}

/// With noise no nearby scale, turn or shift is better, and the weights count.
#[test]
fn the_scale_is_the_least_squares_one() {
    let (_, m, mut q) = cases().remove(1);
    for (i, p) in q.iter_mut().enumerate() {
        p[i % 3] += if i % 2 == 0 { 1e-4 } else { -3e-4 };
    }
    let w: Vec<f64> = (0..m.len()).map(|i| 1.0 + i as f64).collect();
    let got = point_pairs_similarity(&m, &q, Some(&w)).unwrap();
    let (r, t, s) = (got.transform.rigid().r(), got.transform.rigid().t(), got.transform.s());
    let objective = |ds: f64, turn: P3, dt: P3| -> f64 {
        let mut sum = 0.0;
        for ((p, q), w) in m.iter().zip(&q).zip(&w) {
            let u: P3 = std::array::from_fn(|i| (0..3).map(|k| r[i][k] * p[k]).sum());
            let c = [turn[1] * u[2] - turn[2] * u[1], turn[2] * u[0] - turn[0] * u[2], turn[0] * u[1] - turn[1] * u[0]];
            sum += w * (0..3).map(|k| ((s + ds) * (u[k] + c[k]) + t[k] + dt[k] - q[k]).powi(2)).sum::<f64>();
        }
        sum
    };
    let least = objective(0.0, [0.0; 3], [0.0; 3]);
    for h in [1e-6, -1e-6] {
        assert!(objective(h, [0.0; 3], [0.0; 3]) > least);
        for k in 0..3 {
            let mut d = [0.0; 3];
            d[k] = h;
            assert!(objective(0.0, d, [0.0; 3]) > least && objective(0.0, [0.0; 3], d) > least);
        }
    }
}

#[test]
fn without_a_scale_nothing_changes_and_locks_exclude_it() {
    let (_, m, q) = cases().remove(1);
    let mut w = Workspace::default();
    let mut run = |n: usize, more: &[(&str, V)]| {
        w.run_solver(RUN_POINT_PAIRS, Some(key(n)), &params(&m, &q, more), &Sources::default(), ACTOR)
    };
    // AC-4.
    let rigid = point_pairs_rigid(&m, &q, None, None).unwrap().transform;
    for (n, more) in [(1, vec![]), (2, vec![("scale", V::Bool(false))])] {
        run(n, &more).unwrap();
    }
    // AC-3.
    let locks = [("scale", V::Bool(true)), ("dof_locks", V::Arr(vec![V::Str("rz".into())]))];
    assert_eq!(run(3, &locks).unwrap_err().code, "scale_with_locks_unsupported");
    assert_eq!(run(3, &[("scale", V::Num(1.0))]).unwrap_err().code, "bad_params");
    assert_eq!(w.journal().len(), 2);
    for n in [1, 2] {
        assert_eq!(*w.model.get(&key(n)).unwrap().transform(), Transform::Rigid(rigid));
    }
}
