//! Acceptance criteria of spec node KRN.ENV.TAN.LINE that do not need the command layer, and the
//! constrained L2 plane of KRN.ENV.TAN.PLANE with a free normal.
//!
//! Expected values come from `fixtures/fit/make_tan_line_fixtures.py`: 60-digit Decimal, every normal
//! that can hold an optimum tried on the definition of the objective, no hull and no exchange.
//! `output_bits` is a regression pin of this crate's output, which CI checks on x86-64, ARM64 and wasm32.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::result_large_err)]

use std::collections::BTreeMap;

use fid_fit::contract::{encode, Constraint, Fit, FitError, FitParams, FittedFeature, Method, PointsView, Weights};
use fid_fit::tan_line::{algorithm_id, command_row, fit_tan_line, TanLine, TanLineParams, TanLineResult};
use fid_fit::tan_plane::{fit_tan_plane, output_digest, Optimality, TanPlane, TanPlaneParams};
use fid_fit::tan_rock::{encode_report, MaterialSide, TanVariant};
use fid_kci::{check, parse_card};
use fid_testkit::Sha256Hasher;

const LINES: &str = include_str!("../../../fixtures/fit/tan-line-v1/cases.txt");
const PLANES: &str = include_str!("../../../fixtures/fit/tan-l2-v1/cases.txt");
const CARDS: [&str; 3] = [
    include_str!("../cards/fit.line2.tan_minimax@1.0.0.toml"),
    include_str!("../cards/fit.line2.tan_l2@1.0.0.toml"),
    include_str!("../cards/fit.line2.tan_l1@1.0.0.toml"),
];
const VARIANTS: [(&str, TanVariant); 3] =
    [("minimax", TanVariant::ExternalMinimax), ("l1", TanVariant::ConstrainedL1), ("l2", TanVariant::ConstrainedL2)];

type Case = BTreeMap<String, String>;

fn cases(text: &str) -> Vec<Case> {
    let mut out = vec![Case::new()];
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        if line == "end" {
            out.push(Case::new());
            continue;
        }
        let (key, rest) = line.split_once(' ').unwrap();
        out.last_mut().unwrap().insert(key.to_string(), rest.to_string());
    }
    out.pop();
    out
}

fn hex(words: &str) -> Vec<f64> {
    words.split(' ').map(|w| f64::from_bits(u64::from_str_radix(w, 16).unwrap())).collect()
}

fn v3(v: &[f64]) -> [f64; 3] {
    [v[0], v[1], v[2]]
}

/// Objective, outward normal in space and the contact sets.
fn expected(words: &str) -> (f64, [f64; 3], Vec<Vec<u32>>) {
    let t: Vec<&str> = words.split(' ').collect();
    let v = hex(&t[..4].join(" "));
    let sets = t[4].split(';').map(|s| s.split(',').map(|i| i.parse().unwrap()).collect()).collect();
    (v[0], v3(&v[1..]), sets)
}

fn setup(c: &Case, variant: Option<TanVariant>) -> (Vec<f64>, FitParams, TanLineParams) {
    let mut p = FitParams::new(Method::Tangential);
    if let Some(v) = c.get("plane").map(|v| hex(v)) {
        p.constraints.push(Constraint::ProjectionPlane { p: v3(&v), n: v3(&v[3..]) });
    }
    let t = TanLineParams { variant, outward: v3(&hex(&c["outward"])), side_tol: 1e-12, rock_tol: 1e-9 };
    (hex(&c["points"]), p, t)
}

fn run(c: &Case, v: TanVariant) -> TanLineResult {
    let (xyz, p, t) = setup(c, Some(v));
    fit_tan_line(&PointsView::new(&xyz, None).unwrap(), &p, &t).unwrap_or_else(|e| panic!("{} {v}: {e:?}", c["case"]))
}

/// A sum over points a hundred metres away has a rounding of its own.
fn tolerance(xyz: &[f64], objective: f64, n: usize) -> f64 {
    let far = xyz.iter().fold(0.0, |a: f64, x| a.max(x.abs()));
    1e-12 * objective + 8.0 * f64::EPSILON * far * n as f64
}

/// AC-1: the exact optimum of every variant, every point on the material side.
#[test]
fn lines_are_the_exact_optima() {
    for c in cases(LINES) {
        for (name, v) in VARIANTS {
            let (at, r) = (format!("{} {name}", c["case"]), run(&c, v));
            let (objective, normal, sets) = expected(&c[name]);
            let xyz = hex(&c["points"]);
            let n = xyz.len() / 3;
            assert!(
                (r.objective - objective).abs() <= tolerance(&xyz, objective, n),
                "{at}: {} {objective}",
                r.objective
            );
            assert!(sets.contains(&r.contacts), "{at}: {:?} {sets:?}", r.contacts);
            assert_eq!((r.optimality, r.max_violation), (Optimality::Global, 0.0), "{at}");
            assert!(r.depths.iter().all(|d| *d >= 0.0) && r.depths.len() == n);
            for i in &r.contacts {
                assert!(r.depths[*i as usize] < 1e-13, "{at}");
            }
            // The normal, in the frame of `ls_lin`.
            let (_, p, _) = setup(&c, None);
            let (_, e1, e2) = fid_fit::ls_lin::projection_frame(&p).unwrap();
            for k in 0..3 {
                let got = r.outward[0] * e1[k] + r.outward[1] * e2[k];
                assert!(sets.len() > 1 || (got - normal[k]).abs() < 1e-11, "{at}: {got} {}", normal[k]);
            }
            if let Some(low) = r.lower_bound {
                assert!(v == TanVariant::ConstrainedL2 && low <= r.objective && r.objective - low < 1e-9 * objective);
            }
            assert_eq!(r.algorithm, algorithm_id(v));
        }
    }
}

/// AC-2: two equal crests make one two-point set. Three crests of which the middle one is the highest
/// rock to either side under L1. The leaf says that of the minimax too, but the reference shows that the
/// narrowest strip stands level on the middle crest alone.
#[test]
fn crests() {
    let all = cases(LINES);
    let named = |name: &str| all.iter().find(|c| c["case"] == name).unwrap();
    let r = run(named("two-crests"), TanVariant::ExternalMinimax);
    assert_eq!((r.contacts.as_slice(), r.rock.candidates.len(), r.rock.rocking), (&[1, 7][..], 1, false));
    let r = run(named("three-crests"), TanVariant::ConstrainedL1);
    let sets: Vec<&[u32]> = r.rock.candidates.iter().map(|c| c.contacts.as_slice()).collect();
    assert_eq!((sets, r.rock.rocking), (vec![&[1, 4][..], &[4, 7][..]], true));
    assert_eq!(r.contacts, [1, 4]);
    let r = run(named("three-crests"), TanVariant::ExternalMinimax);
    assert_eq!((r.contacts.as_slice(), r.rock.rocking), (&[4][..], false));
}

/// KRN.ENV.TAN.PLANE with constrained L2: the exact optimum and its proof.
#[test]
fn planes_are_the_exact_optima() {
    for c in cases(PLANES) {
        let xyz = hex(&c["points"]);
        let pts = PointsView::new(&xyz, None).unwrap();
        let side = MaterialSide::outward(v3(&hex(&c["outward"]))).unwrap();
        let tp = TanPlaneParams::new(Some(TanVariant::ConstrainedL2), side, 1e-12, 1e-9);
        let p = FitParams::new(Method::Tangential);
        let r = fit_tan_plane(&pts, &p, &tp, None).unwrap_or_else(|e| panic!("{}: {e:?}", c["case"]));
        let (objective, normal, sets) = expected(&c["l2"]);
        assert!((r.objective - objective).abs() <= 1e-9 * objective, "{}: {} {objective}", c["case"], r.objective);
        assert_eq!((sets.len(), &sets[0]), (1, &r.contacts), "{}", c["case"]);
        let FittedFeature::Plane { n, .. } = r.feature else { panic!() };
        assert!((0..3).all(|k| (n[k] - normal[k]).abs() < 1e-11), "{}: {n:?} {normal:?}", c["case"]);
        let low = r.lower_bound.unwrap();
        assert!(low <= r.objective && r.objective - low < 1e-9 * objective, "{}: {low}", c["case"]);
        assert_eq!((r.optimality, r.max_violation, r.seed), (Optimality::Global, 0.0, None));
        assert!(!r.rock.rocking && r.certificate.is_none());
        let summary = TanPlane::new(tp).unwrap().fit(&pts, &p, None).unwrap();
        let gap = summary.certificate.unwrap().gap;
        assert!((0.0..1e-10).contains(&gap), "{gap}");
    }
}

/// AC-1 up to 20 000 points of a crowned, a hollow and a rough edge, all of them on the hull of the
/// first: no turned line is better.
#[test]
fn many_points() {
    for n in [20usize, 1000, 20_000] {
        for kind in 0..3 {
            let mut xyz = Vec::with_capacity(3 * n);
            for i in 0..n {
                let x = i as f64 / (n - 1) as f64 - 0.4;
                let y = match kind {
                    0 => -2e-5 * x * x,
                    1 => 2e-5 * x * x,
                    _ => 1e-5 * (i as f64 * 2.399_963).sin(),
                };
                xyz.extend([0.05 * x, y, 0.0]);
            }
            let pts = PointsView::new(&xyz, None).unwrap();
            for (name, v) in VARIANTS {
                let t = TanLineParams { variant: Some(v), outward: [0.0, 1.0, 0.0], side_tol: 1e-12, rock_tol: 1e-9 };
                let p = FitParams::new(Method::Tangential);
                let r = fit_tan_line(&pts, &p, &t).unwrap_or_else(|e| panic!("{n} {kind} {name}: {e:?}"));
                assert_eq!(r.max_violation, 0.0);
                let a = r.outward[0].atan2(r.outward[1]);
                for turn in [-1e-3, -1e-6, -1e-8, 1e-8, 1e-6, 1e-3] {
                    let mut p = p.clone();
                    let d = [(a + turn).cos(), -(a + turn).sin(), 0.0];
                    p.constraints.push(Constraint::FixedAxisDirection(d));
                    let other = fit_tan_line(&pts, &p, &t).unwrap();
                    assert_eq!(other.optimality, Optimality::ClosedForm);
                    let slack = 1e-15 * n as f64;
                    assert!(other.objective >= r.objective - slack, "{n} {kind} {name} {turn}");
                }
            }
        }
    }
}

/// The contract summary: a line whose residuals have the sides of its direction.
#[test]
fn the_summary_has_the_sides_of_the_line() {
    for c in cases(LINES) {
        let (xyz, p, t) = setup(&c, Some(TanVariant::ConstrainedL1));
        let pts = PointsView::new(&xyz, None).unwrap();
        let fit = TanLine::new(t).unwrap();
        let (r, full) = (fit.fit(&pts, &p, Some(1)).unwrap(), fit_tan_line(&pts, &p, &t).unwrap());
        assert_eq!((&r.feature, &r.algorithm), (&full.feature, &fit.algorithm_id()));
        let FittedFeature::Line2 { p: at, d } = r.feature else { panic!() };
        let (p0, e1, e2) = fid_fit::ls_lin::projection_frame(&p).unwrap();
        for (q, e) in xyz.chunks_exact(3).zip(&r.residuals) {
            let on = |e: [f64; 3]| (0..3).map(|k| (q[k] - p0[k]) * e[k]).sum::<f64>();
            let left = d[0] * (on(e2) - at[1]) - d[1] * (on(e1) - at[0]);
            assert!((left - e).abs() < 1e-13, "{}: {left} {e}", c["case"]);
        }
    }
}

/// AC-3 and the other refusals.
#[test]
fn refusals() {
    let all = cases(LINES);
    let (xyz, p, t) = setup(&all[0], None);
    let pts = PointsView::new(&xyz, None).unwrap();
    let field = |p: &FitParams, t: &TanLineParams| match fit_tan_line(&pts, p, t) {
        Err(FitError::InvalidParams { field }) => field,
        r => panic!("{r:?}"),
    };
    assert_eq!(field(&p, &t), "variant");
    assert_eq!(TanLine::new(t).unwrap_err(), FitError::InvalidParams { field: "variant" });
    let t = TanLineParams { variant: Some(TanVariant::ConstrainedL2), ..t };
    assert_eq!(field(&FitParams::new(Method::LeastSquares), &t), "method");
    assert_eq!(field(&p, &TanLineParams { side_tol: -1.0, ..t }), "side_tol");
    assert_eq!(field(&p, &TanLineParams { rock_tol: 2.0, ..t }), "rock_tol");
    assert_eq!(field(&p, &TanLineParams { outward: [0.0, 0.0, 1.0], ..t }), "material_side");
    let with = |c: Constraint| {
        let mut p = p.clone();
        p.constraints.push(c);
        p
    };
    assert_eq!(field(&with(Constraint::FixedRadius(1.0)), &t), "constraints");
    let along = with(Constraint::FixedAxisDirection(t.outward));
    assert!(["material_side"].contains(&field(&along, &t)) || xyz.is_empty());
    let mut weighted = p.clone();
    weighted.weights = Weights::PerPoint(vec![1.0; xyz.len() / 3]);
    assert_eq!(field(&weighted, &t), "weights");
    let few = |xyz: &[f64], v| {
        let t = TanLineParams { variant: Some(v), ..t };
        fit_tan_line(&PointsView::new(xyz, None).unwrap(), &p, &t).unwrap_err().code()
    };
    assert_eq!(few(&xyz[..3], TanVariant::ConstrainedL1), "too_few_points");
    // Seen along the edge there is no side; and points as thick as long have no proof for L2.
    let up = [0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1e-3, 0.5, 0.0];
    let t = TanLineParams { outward: [0.0, 1.0, 0.0], ..t };
    for v in [TanVariant::ExternalMinimax, TanVariant::ConstrainedL1] {
        let t = TanLineParams { variant: Some(v), ..t };
        let e = fit_tan_line(&PointsView::new(&up, None).unwrap(), &p, &t);
        assert!(e.is_err() || e.unwrap().outward[1] < 0.01, "{v}");
    }
    let square = [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.5, 0.2, 0.0];
    let e = fit_tan_line(&PointsView::new(&square, None).unwrap(), &p, &t).unwrap_err();
    assert_eq!(e, FitError::NotCertifiable { variant: TanVariant::ConstrainedL2 });
}

/// AC-4 for the lines and the L2 planes.
#[test]
fn output_bits() {
    let mut h = Sha256Hasher::new();
    for c in cases(LINES) {
        for (_, v) in VARIANTS {
            let (xyz, p, t) = setup(&c, Some(v));
            let pts = PointsView::new(&xyz, None).unwrap();
            h.update(&encode(&TanLine::new(t).unwrap().fit(&pts, &p, None).unwrap()).unwrap());
            h.update(&encode_report(&run(&c, v).rock).unwrap());
        }
    }
    for c in cases(PLANES) {
        let xyz = hex(&c["points"]);
        let side = MaterialSide::outward(v3(&hex(&c["outward"]))).unwrap();
        let tp = TanPlaneParams::new(Some(TanVariant::ConstrainedL2), side, 1e-12, 1e-9);
        let pts = PointsView::new(&xyz, None).unwrap();
        let r = fit_tan_plane(&pts, &FitParams::new(Method::Tangential), &tp, None).unwrap();
        h.update(output_digest(&r).unwrap().as_str().as_bytes());
    }
    assert_eq!(h.finish(), "sha256:c735ec3c06b6f294da9b0361cbe5fc9e8d0f01fa6a2f7588361a1945010d6df2");
}

#[test]
fn cards_and_row() {
    let ids = TanVariant::ALL.iter().map(|v| algorithm_id(*v)).collect::<Vec<_>>();
    let cards = CARDS.map(|t| parse_card(t).unwrap().id);
    assert!(check(&ids, &cards).is_clean());
    let row = command_row().unwrap();
    row.validate().unwrap();
    assert_eq!(row.command.as_str(), "fit.tan_line2@1");
}
