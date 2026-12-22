//! `KRN.MZ.RND.SPH`: the minimum-zone sphere against the oracle of
//! `fixtures/fit/make_mz_sph_fixtures.py`. AC-1 needs the TraCIM sets, which are not here.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::result_large_err)]

#[path = "common/synth.rs"]
mod synth;

use fid_fit::contract::{encode, Constraint, Fit, FitError, FitParams, FittedFeature, Method, PointsView, StopReason};
use fid_fit::mz_sph::{algorithm, command_row, fit_mz_sphere, MzSphere, MzSphereParams, SphereMz, SIDE_TOL};
use fid_kci::{check, parse_card};
use fid_testkit::Sha256Hasher;
use fid_types::{Determinism, SideEffect};
use std::f64::consts::PI;
use std::sync::OnceLock;
use synth::Case;

const CASES: &str = include_str!("../../../fixtures/fit/mz-sph-v1/cases.txt");
const SEED: u64 = 11;

fn params() -> FitParams {
    let mut p = FitParams::new(Method::MinimumZone);
    p.thresholds.min_coverage = PI / 3.0;
    p
}

fn run(xyz: &[f64], p: &FitParams) -> Result<MzSphere, FitError> {
    fit_mz_sphere(&PointsView::new(xyz, None).unwrap(), p, &MzSphereParams::default(), Some(SEED))
}

type Outcome = (Case, Result<MzSphere, FitError>);

fn results() -> &'static [Outcome] {
    static R: OnceLock<Vec<Outcome>> = OnceLock::new();
    R.get_or_init(|| {
        synth::load(CASES)
            .into_iter()
            .map(|c| {
                let r = run(&c.xyz, &params());
                (c, r)
            })
            .collect()
    })
}

/// AC-2, REQ-001 and REQ-003.
#[test]
fn the_planted_zone() {
    let mut seen = 0;
    for (c, r) in results().iter().filter(|(c, _)| c.has("width")) {
        seen += 1;
        let m = r.as_ref().unwrap_or_else(|e| panic!("{}: {e}", c.id));
        // The centred points carry the rounding of coordinates 1 km from the origin.
        let tol = if c.id.ends_with("far") { 1e-12 } else { 1e-14 };
        for (what, got, want) in
            [("width", m.width, "width"), ("outer", m.r_outer, "outer"), ("inner", m.r_inner, "inner")]
        {
            assert!((got - c.num(want)).abs() <= tol, "{} {what}: {got} {}", c.id, c.num(want));
        }
        let FittedFeature::Sphere { c: centre, r: mean } = &m.feature else { panic!() };
        for (x, y) in centre.iter().zip(c.nums("centre")) {
            assert!((x - y).abs() <= tol, "{}: {x} {y}", c.id);
        }
        assert!((mean - 0.5 * (m.r_outer + m.r_inner)).abs() < 1e-16);
        for (side, key) in [(0, "critical_outer"), (1, "critical_inner")] {
            let got: Vec<u32> = m.critical_points.iter().filter(|l| l.side == side).map(|l| l.point).collect();
            assert_eq!(got, c.ids(key), "{}", c.id);
        }
        assert!(!m.local_optimum_only && m.failed_starts == 0, "{}", c.id);
        let half = 0.5 * m.width + SIDE_TOL;
        assert!(m.residuals.len() == c.n() && m.residuals.iter().all(|x| x.abs() <= half));
    }
    assert_eq!(seen, 8);
}

/// AC-3 and REQ-002: a 20-degree cap against a threshold of 60 degrees.
#[test]
fn a_small_cap_is_refused() {
    let (c, r) = results().iter().find(|(c, _)| c.has("refused")).unwrap();
    let e = r.as_ref().unwrap_err();
    assert_eq!(e.code(), c.word("refused"));
    let FitError::InsufficientCoverage { n, coverage, need } = *e else { panic!("{e}") };
    assert_eq!((n, need), (400, PI / 3.0));
    assert!((coverage - PI / 9.0).abs() < 0.02, "{coverage}");
    // The same points pass a threshold of 15 degrees.
    let mut p = params();
    p.thresholds.min_coverage = PI / 12.0;
    assert_ne!(run(&c.xyz, &p).map_err(|e| e.code()).err(), Some("insufficient_coverage"));
}

/// Points on one sphere have a zone of rounding alone, and no certificate.
#[test]
fn an_exact_sphere() {
    let u = [1.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, -1.0];
    let xyz: Vec<f64> = u.iter().map(|x| 0.3 + 0.01 * x).collect();
    let m = run(&xyz, &params()).unwrap();
    assert!(m.width < 1e-15 && m.certificate.is_none() && m.critical_points.is_empty(), "{}", m.width);
    let r = SphereMz.fit(&PointsView::new(&xyz, None).unwrap(), &params(), None).unwrap();
    assert_eq!((r.diagnostics.stop, r.certificate), (StopReason::ClosedForm, None));
}

#[test]
fn refusals() {
    let c = &results()[0].0;
    let bad = |field| Some(FitError::InvalidParams { field });
    let mut p = params();
    p.constraints.push(Constraint::FixedRadius(0.01));
    assert_eq!(run(&c.xyz, &p).err(), bad("constraints"));
    assert_eq!(run(&c.xyz, &FitParams::new(Method::LeastSquares)).err(), bad("method"));
    let mut p = params();
    p.weights = fid_fit::contract::Weights::PerPoint(vec![1.0; c.n()]);
    assert_eq!(run(&c.xyz, &p).err(), bad("weights"));
    let view = PointsView::new(&c.xyz, None).unwrap();
    let none = MzSphereParams { starts: 0, ..MzSphereParams::default() };
    assert_eq!(fit_mz_sphere(&view, &params(), &none, None).err(), bad("starts"));
    assert_eq!(run(&c.xyz[..9], &params()).err(), Some(FitError::TooFewPoints { n: 3, need: 4 }));
}

/// AC-4: the bits of the trait's results on every target.
#[test]
fn output_bits() {
    let mut h = Sha256Hasher::new();
    for (c, r) in results().iter().filter(|(c, _)| c.has("width") && c.n() < 10_000) {
        let m = r.as_ref().unwrap();
        let got = SphereMz.fit(&PointsView::new(&c.xyz, None).unwrap(), &params(), Some(SEED)).unwrap();
        assert_eq!(got.feature, m.feature);
        h.update(&encode(&got).unwrap());
        h.update(m.certificate.as_ref().unwrap().digest().as_str().as_bytes());
    }
    assert_eq!(h.finish(), "sha256:d164e4b7e5cf0e4ae029ad69d28354315b76a7f6cf30d25e57ead7e2ee067e2c");
}

#[test]
fn card_and_row() {
    let id = parse_card(include_str!("../cards/fit.sphere.mz@1.0.0.toml")).unwrap().id;
    assert_eq!(id, algorithm());
    assert!(check(&[algorithm()], &[id]).is_clean());
    let r = command_row().unwrap();
    r.validate().unwrap();
    assert_eq!(r.command.as_str(), "fit.mz_sphere@1");
    assert_eq!((r.side_effect, r.dry_run, r.determinism), (SideEffect::W2, SideEffect::R1, Determinism::D0));
}

/// Solves the square system `a x = b` in place, by elimination with the largest pivot.
fn solve5(mut a: [[f64; 6]; 5]) -> Option<[f64; 5]> {
    for c in 0..5 {
        let p = (c..5).max_by(|&i, &j| a[i][c].abs().total_cmp(&a[j][c].abs()))?;
        a.swap(c, p);
        if a[c][c].abs() < 1e-13 {
            return None;
        }
        for r in (0..5).filter(|&r| r != c) {
            let k = a[r][c] / a[c][c];
            for j in c..6 {
                a[r][j] -= k * a[c][j];
            }
        }
    }
    Some(std::array::from_fn(|i| a[i][5] / a[i][i]))
}

/// The narrowest zone of all by trying every vertex: `|p|^2 - 2 p.c` is one number for the points of the
/// outer sphere and another for those of the inner one, five linear equations for five points.
fn enumerated(xyz: &[f64], near: &[f64], within: f64) -> f64 {
    let q: Vec<[f64; 3]> = xyz.chunks(3).map(|p| [p[0] * 100.0, p[1] * 100.0, p[2] * 100.0]).collect();
    let mut best = f64::INFINITY;
    for ids in 0u32..1 << q.len() {
        if ids.count_ones() != 5 {
            continue;
        }
        let set: Vec<usize> = (0..q.len()).filter(|i| ids >> i & 1 == 1).collect();
        for sides in 1u32..16 {
            // The first point is outer or inner; swapping all sides gives the same centre.
            let mut a = [[0.0; 6]; 5];
            for (k, &i) in set.iter().enumerate() {
                let p = q[i];
                a[k][..3].copy_from_slice(&[2.0 * p[0], 2.0 * p[1], 2.0 * p[2]]);
                a[k][if sides >> k & 1 == 1 { 3 } else { 4 }] = 1.0;
                a[k][5] = p.iter().map(|x| x * x).sum();
            }
            let Some(x) = solve5(a) else { continue };
            let c = &x[..3];
            if (0..3).map(|j| (c[j] / 100.0 - near[j]).powi(2)).sum::<f64>().sqrt() > within {
                continue;
            }
            let r = q.iter().map(|p| (0..3).map(|j| (p[j] - c[j]).powi(2)).sum::<f64>().sqrt());
            let (hi, lo) = r.fold((0.0, f64::INFINITY), |(h, l), r| (f64::max(h, r), f64::min(l, r)));
            best = f64::min(best, hi - lo);
        }
    }
    best / 100.0
}

/// Two sets of an independent review on which the seeded starts agree on a wrong minimum.
const AGREED_WRONGLY: [[f64; 36]; 2] = [
    [
        0.009828351933433451,
        0.0,
        6.018129868086488e-19,
        0.00486236485627274,
        0.008421862976001724,
        5.95467955752099e-19,
        -0.005123268899945145,
        0.008873762035542507,
        6.274194859489006e-19,
        -0.009647003726147036,
        1.181417223458856e-18,
        5.90708611729428e-19,
        -0.004854871095973729,
        -0.008408883402424088,
        5.945502347957225e-19,
        0.005023322831335866,
        -0.008700650366694464,
        6.151796226479286e-19,
        -0.0026333235954762893,
        0.008660802906797901,
        0.004553528623005649,
        0.004945160507360193,
        0.0052503932054888906,
        0.006881417024537957,
        0.007857695703732437,
        0.0011267535230026222,
        0.005999301442104725,
        -0.0011335464646561714,
        0.008280557435834215,
        0.005019069141706305,
        -0.003308174761895171,
        0.00561334682723522,
        0.007611321081195884,
        0.006923132642528386,
        -0.006008901495010994,
        0.0037571847543525832,
    ],
    [
        0.006403564726810696,
        0.0,
        0.00763147126858621,
        0.0031916127803597698,
        0.0055280354936692875,
        0.007607231994326701,
        -0.003234986897517278,
        0.005603161668319542,
        0.007710614514222831,
        -0.006388947791597174,
        7.824204462899031e-19,
        0.0076140514835327765,
        -0.0032161328330911165,
        -0.005570505470804244,
        0.007665675716193059,
        0.0032419738498857876,
        -0.005615263424811858,
        0.007727267965395738,
        0.003910902573987614,
        -4.627265831072455e-05,
        0.009162921154144786,
        -0.0028346288248372927,
        0.0012352184490354373,
        0.009505799648253363,
        0.0019409682372145496,
        -0.005902390303672932,
        0.007780326496070314,
        0.004360724574385665,
        0.00034332433162852796,
        0.00902333212087646,
        -0.0012802718105766194,
        0.0018845890859124647,
        0.009753717601373365,
        -0.003010328101833274,
        0.0022536804536189645,
        0.009221839831167498,
    ],
];

/// A result without the flag is the narrowest zone to within the `gap` that it states, and that gap is
/// small: against every vertex of the reviewed sets and of random caps with much form.
#[test]
fn a_clean_result_is_the_global_one() {
    let mut sets: Vec<Vec<f64>> = AGREED_WRONGLY.iter().map(|s| s.to_vec()).collect();
    let mut s = 1u64;
    let mut u = move || {
        s = s.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (s >> 11) as f64 / 2f64.powi(53)
    };
    for k in 0..200 {
        let (low, form) = if k % 2 == 0 { (0.0, 0.04) } else { (0.766, 0.008) };
        let mut q = Vec::new();
        for i in 0..12 {
            // Half of them on the rim, so that the cap is as wide as it should be.
            let z = if i < 6 { low } else { low + (1.0 - low) * u() };
            let a = if i < 6 { f64::from(i) * PI / 3.0 } else { 2.0 * PI * u() };
            let r = 0.01 * (1.0 + form * (2.0 * u() - 1.0));
            let w = (1.0 - z * z).sqrt();
            q.extend([r * w * a.cos(), r * w * a.sin(), r * z]);
        }
        sets.push(q);
    }
    let mut p = params();
    p.thresholds.min_coverage = 0.3;
    let (mut clean, mut flagged, mut worst, mut gap) = (0, 0, 0.0_f64, 0.0_f64);
    for (k, q) in sets.iter().enumerate() {
        let m = match run(q, &p) {
            Ok(m) => m,
            // A flat cap with this much form has no sphere to start from.
            Err(FitError::Coplanar { .. } | FitError::InsufficientCoverage { .. }) if k >= 2 => continue,
            Err(e) => panic!("{k}: {e}"),
        };
        let FittedFeature::Sphere { c, .. } = &m.feature else { panic!() };
        if m.local_optimum_only {
            flagged += 1;
            continue;
        }
        clean += 1;
        let best = enumerated(q, c, 0.008);
        assert!(m.width - best <= m.gap + 1e-14, "{k}: {} against {best}, gap {}", m.width, m.gap);
        worst = worst.max((m.width - best) / m.width);
        gap = gap.max(m.gap / m.width);
    }
    println!("{clean} clean, {flagged} flagged, worst {worst:e}, largest gap {gap:e}");
    assert!(clean >= 150 && flagged == 0 && worst < 1e-12 && gap <= 1.001e-6, "{clean} {flagged} {worst:e} {gap:e}");
}

/// Good parts and even patterns: down to a form of a few rounding errors there is a clean result, no
/// wider than the zone about the centre of the part.
#[test]
fn good_parts_are_proven() {
    for form in [1e-3, 1e-6, 1e-9, 1e-12, 1e-14] {
        for (rows, per_row) in [(5u32, 8u32), (9, 24), (31, 60)] {
            let mut q = Vec::new();
            for i in 0..rows {
                for j in 0..per_row {
                    let (a, b) =
                        (PI * f64::from(i + 1) / f64::from(rows + 1), 2.0 * PI * f64::from(j) / f64::from(per_row));
                    let r = 0.0125 * (1.0 + form * (3.0 * b).cos() * (2.0 * a).sin());
                    q.extend([r * a.sin() * b.cos() + 0.2, r * a.sin() * b.sin(), r * a.cos() - 0.1]);
                }
            }
            let m = run(&q, &params()).unwrap_or_else(|e| panic!("{form:e} {rows}: {e}"));
            assert!(!m.local_optimum_only, "{form:e} {rows}");
            assert!(
                m.width <= 0.025 * form + 1e-15 && m.gap <= 1.001e-6 * m.width + 1e-15,
                "{form:e} {rows}: {}",
                m.width
            );
        }
    }
}
