//! Acceptance criteria of spec node KRN.MZ.RND.CYL that do not need the RDL or the command layer
//! (AC-2, AC-3's refusal, AC-4's digests) and the requirements they exercise (REQ-001 to REQ-003).
//!
//! Expected values come from `fixtures/fit/make_mz_cyl_fixtures.py`: planted zones with six
//! contacts whose multipliers are found in exact rational arithmetic, and oval sections whose least
//! width follows from symmetry. `OUTPUT_PIN` is a regression pin of this crate's own output (not an
//! oracle); CI checks it on x86-64 Linux and Windows, ARM64 macOS and wasm32.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::result_large_err)]

use fid_fit::contract::{Constraint, Fit, FitError, FitParams, FittedFeature, Method, PointsView, StopReason, Weights};
use fid_fit::mz_cyl::{
    algorithm, encode, fit_mz_cylinder, mz_cylinder_command_row, output_digest, seq_config, to_fit_result, CylinderMz,
    MzCylinder, GLOBAL_REL_TOL, MAX_GAP,
};
use fid_kci::kci::{sha256, to_hex};
use fid_kci::{check, parse_card, CardRegistry, InputArity};
use fid_types::{Determinism, SideEffect};

const FIXTURE: &str = include_str!("../../../fixtures/fit/mz-cyl-v1/cases.txt");
const CARD: &str = include_str!("../cards/fit.cylinder.mz@1.0.0.toml");
const OUTPUT_PIN: &str = "13310656a1e07a9ebea5f8f86d0307ad718d7cde769ec580aae2d537f9a5ef12";

struct Case {
    name: String,
    fields: Vec<(String, String)>,
}

impl Case {
    fn text(&self, k: &str) -> &str {
        &self.fields.iter().find(|(key, _)| key == k).unwrap().1
    }
    fn get(&self, k: &str) -> Vec<f64> {
        self.text(k).split_whitespace().map(|t| f64::from_bits(u64::from_str_radix(t, 16).unwrap())).collect()
    }
    fn v3(&self, k: &str) -> [f64; 3] {
        self.get(k).try_into().unwrap()
    }
}

fn cases() -> Vec<Case> {
    let mut out: Vec<Case> = Vec::new();
    for l in FIXTURE.lines().filter(|l| !l.starts_with('#') && !l.is_empty() && *l != "end") {
        let (k, v) = l.split_once(' ').unwrap();
        if k == "case" {
            out.push(Case { name: v.to_string(), fields: Vec::new() });
        } else {
            out.last_mut().unwrap().fields.push((k.to_string(), v.to_string()));
        }
    }
    out
}

fn case(name: &str) -> Case {
    cases().into_iter().find(|c| c.name == name).unwrap()
}

fn contacts(c: &Case) -> Vec<usize> {
    c.text("contacts").split_whitespace().map(|x| x.parse().unwrap()).collect()
}

fn params() -> FitParams {
    FitParams::new(Method::MinimumZone)
}

fn fit(p: &[f64]) -> Result<MzCylinder, FitError> {
    fit_mz_cylinder(&PointsView::new(p, None).unwrap(), &params(), None, None)
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn norm(a: [f64; 3]) -> f64 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}

fn cylinder(m: &MzCylinder) -> ([f64; 3], [f64; 3], f64) {
    match m.feature {
        FittedFeature::Cylinder { p, d, r } => (p, d, r),
        ref o => panic!("{o:?}"),
    }
}

/// Rings of `per_ring` evenly spaced points at heights from `-half` to `half`.
fn rings(n: u32, per_ring: u32, half: f64, radius: impl Fn(f64, f64) -> f64) -> Vec<f64> {
    let mut p = Vec::new();
    for k in 0..n {
        let z = half * (2.0 * f64::from(k) / f64::from(n - 1) - 1.0);
        for i in 0..per_ring {
            let t = core::f64::consts::TAU * f64::from(i) / f64::from(per_ring);
            let r = radius(t, z / half);
            p.extend([r * t.cos(), r * t.sin(), z]);
        }
    }
    p
}

/// What holds for every fit: the width is the spread of the points about the cylinder reported, and
/// the proven bound is not above it.
fn consistent(name: &str, p: &[f64], m: &MzCylinder) {
    let (q, d, r) = cylinder(m);
    let size = p.iter().fold(0.0_f64, |s, x| s.max(x.abs()));
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for (x, res) in p.chunks_exact(3).zip(&m.residuals) {
        let h = norm(cross(sub([x[0], x[1], x[2]], q), d)) - r;
        assert!((h - res).abs() <= 4e-15 * size + 1e-16, "{name}: residual {res:e} against {h:e}");
        (lo, hi) = (lo.min(*res), hi.max(*res));
    }
    assert!((hi - lo - m.width).abs() <= 1e-15 * size.max(1.0), "{name}: {:e} {:e}", hi - lo, m.width);
    assert!((hi + lo).abs() <= 1e-15 * size.max(1.0), "{name}");
    assert!(m.lower_bound <= m.width && m.lower_bound >= 0.0, "{name}");
    assert!((m.r_outer - m.r_inner - m.width).abs() <= 1e-15 * size.max(1.0), "{name}");
    assert_eq!(m.local_optimum_only, m.width - m.lower_bound > MAX_GAP * m.width + 2e-12 * size, "{name}");
}

/// AC-2, REQ-001, REQ-003: the planted zones are found, certified on the planted contacts and
/// proven to be the least but for half a percent.
fn planted(c: &Case, m: &MzCylinder) {
    let width = c.get("width")[0];
    let (q, d, r) = cylinder(m);
    let far = c.name == "planted-1km";
    // AC-2 asks for 1e-9 m. Measured: 2e-17 m, and 1.1e-14 m at 1 km, where the points are rounded
    // to 1.1e-13 m.
    assert!((m.width - width).abs() <= if far { 1e-12 } else { 1e-15 }, "{}: {:e}", c.name, m.width - width);
    assert!((r - c.get("radius")[0]).abs() <= if far { 1e-11 } else { 1e-14 }, "{}", c.name);
    assert!(norm(cross(d, c.v3("axis"))) <= if far { 1e-9 } else { 1e-12 }, "{}", c.name);
    let off = norm(cross(sub(c.v3("point"), q), d));
    assert!(off <= if far { 1e-11 } else { 1e-13 }, "{}: {off:e}", c.name);
    assert_eq!(m.critical_points.iter().map(|l| l.point as usize).collect::<Vec<_>>(), contacts(c), "{}", c.name);
    assert!(m.certificate.is_some() && !m.local_optimum_only, "{}", c.name);
    assert!(m.width - m.lower_bound <= 0.5 * MAX_GAP * m.width, "{}: {:e}", c.name, m.lower_bound);
}

/// Oval sections: symmetry leaves fewer than six contacts with a say. The least width is 2 E.
fn oval(c: &Case, m: &MzCylinder) {
    let width = c.get("width")[0];
    assert!((m.width - width).abs() <= 1e-6 * width + 2e-17, "{}: {:e}", c.name, m.width - width);
    assert!(m.lower_bound <= width + 2e-17 && !m.local_optimum_only, "{}: {:e}", c.name, m.lower_bound);
}

/// Every fixture case, fitted once, and AC-4: the bytes are the same on every target.
#[test]
fn fixture_cases() {
    let (mut n, mut all) = ([0, 0], String::new());
    for c in cases() {
        let p = c.get("points");
        let m = fit(&p).unwrap_or_else(|e| panic!("{}: {e:?}", c.name));
        consistent(&c.name, &p, &m);
        if c.name.starts_with("planted-") {
            planted(&c, &m);
            n[0] += 1;
        } else {
            oval(&c, &m);
            n[1] += 1;
        }
        all.push_str(output_digest(&m).unwrap().as_str());
    }
    assert_eq!(n, [8, 2]);
    assert_eq!(to_hex(&sha256(all.as_bytes())), OUTPUT_PIN);
}

#[test]
fn a_second_fit_gives_the_same_bytes() {
    let p = case("planted-taper").get("points");
    assert_eq!(encode(&fit(&p).unwrap()).unwrap(), encode(&fit(&p).unwrap()).unwrap());
}

/// Where four or five contacts carry the minimum, or six that cannot be certified, there is no
/// certificate. The zone is still bracketed, and no axis near the fitted one is better.
#[test]
fn rings_without_a_certificate() {
    for (n, per_ring, lobes, taper, bend, contacts) in [
        (4, 12, 2.0, 0.3, 0.0, 4),
        (4, 12, 2.0, 0.3, 0.5, 5),
        (4, 24, 2.0, 1.0, 0.5, 6),
        // Six contacts, one of which carries nothing.
        (3, 12, 3.0, 0.0, 0.5, 5),
    ] {
        // The search takes ten times as many directions for these two.
        if cfg!(debug_assertions) && contacts != 5 {
            continue;
        }
        let name = format!("{n} {per_ring} {lobes} {taper} {bend}");
        let p = rings(n, per_ring, 0.03, |t, z| 0.02 + 2e-5 * ((lobes * t).cos() + taper * z + bend * t.cos() * z * z));
        let m = fit(&p).unwrap();
        consistent(&name, &p, &m);
        assert!(!m.local_optimum_only, "{name}: {:e} {:e}", m.width, m.lower_bound);
        assert_eq!((m.critical_points.len(), m.certificate.is_none()), (contacts, true), "{name}");
        let (q, d, _) = cylinder(&m);
        for k in 0..12 {
            let mut v = [0.0; 6];
            v[k % 6] = if k < 6 { 1e-6 } else { -1e-6 };
            let (q, d) = (sub(q, [v[0], v[1], v[2]]), sub(d, [v[3] * 30.0, v[4] * 30.0, v[5] * 30.0]));
            let rho = p.chunks_exact(3).map(|x| norm(cross(sub([x[0], x[1], x[2]], q), d)) / norm(d));
            let (lo, hi) = rho.fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), x| (a.min(x), b.max(x)));
            assert!(hi - lo >= m.width * (1.0 - 1e-9), "{name}: {:e} {:e}", hi - lo, m.width);
        }
    }
}

/// Short wavy rings, where the global check has work to do. The zone along the axis of the ring is
/// 0.39 mm wide. Tilting the shortest one makes up for most of its waviness and halves the width. The
/// directions across the ring see points almost in a line, where the exact circle's centre is very
/// far away and a plain difference of radii reads 0.
#[test]
fn global_check_on_short_rings() {
    let mut restarted = 0;
    for (k, expected) in [(1, 1.8199e-4), (3, 3.9004e-4)] {
        let p = rings(3, 24, 0.0005 * f64::from(k), |t, _| 0.02 + 2e-4 * (2.0 * t + 0.3).cos());
        let m = fit(&p).unwrap();
        consistent("short", &p, &m);
        assert!(!m.local_optimum_only, "{k}");
        assert!((m.width - expected).abs() <= 1e-8, "{k}: {:e}", m.width);
        restarted += m.global.unwrap().restarts;
    }
    assert!(restarted > 0, "no case restarted: the test no longer covers it");
}

/// A smooth surface measured closely. The points furthest out about the least-squares axis are not
/// the ones that touch the zone, so the solver has to ask for more points than it starts with.
#[test]
fn contacts_that_are_not_extreme_at_the_start() {
    let mut p = Vec::new();
    for i in 0..4000_u32 {
        let (t, z) = (f64::from(i) * 2.399_963, f64::from(i) / 2000.0 - 1.0);
        let r = 0.02 + 1e-4 * ((3.0 * t + 0.5).cos() + 0.7 * z + 2.0 * (t + 1.0).cos() * z * z);
        p.extend([r * t.cos(), r * t.sin(), 0.03 * z]);
    }
    let m = fit(&p).unwrap();
    consistent("smooth", &p, &m);
    assert!(m.certificate.is_some() && m.global.unwrap().restarts == 0);
}

/// Points on a cylinder but for rounding: the least-squares cylinder, without a certificate.
#[test]
fn perfect_cylinder() {
    let p = rings(4, 12, 0.03, |_, _| 0.02);
    let m = fit(&p).unwrap();
    assert!(m.width <= 1e-15 && m.certificate.is_none() && m.global.is_none() && !m.local_optimum_only);
    assert!((cylinder(&m).2 - 0.02).abs() <= 1e-16);
    let r = CylinderMz.fit(&PointsView::new(&p, None).unwrap(), &params(), None).unwrap();
    assert_eq!(r.diagnostics.stop, StopReason::ClosedForm);
}

/// REQ-002 and AC-3: 60 degrees of a cylinder with a threshold of 120, and points that hardly
/// reach along the axis.
#[test]
fn refusals() {
    let sector = |degrees: f64| {
        let mut p = Vec::new();
        for k in 0..5 {
            for i in 0..=20 {
                let t = degrees.to_radians() * f64::from(i) / 20.0;
                let r = 0.02 + 2e-6 * (5.0 * t + f64::from(k)).sin();
                p.extend([r * t.cos(), r * t.sin(), 0.01 * f64::from(k)]);
            }
        }
        p
    };
    let mut strict = params();
    strict.thresholds.min_coverage = 120.0_f64.to_radians();
    let p = sector(60.0);
    match fit_mz_cylinder(&PointsView::new(&p, None).unwrap(), &strict, None, None) {
        Err(FitError::InsufficientCoverage { n: 105, coverage, need }) => {
            assert!((coverage.to_degrees() - 60.0).abs() < 1.0 && (need.to_degrees() - 120.0).abs() < 1e-9);
        }
        o => panic!("{o:?}"),
    }
    let p = sector(130.0);
    assert!(fit_mz_cylinder(&PointsView::new(&p, None).unwrap(), &strict, None, None).is_ok());

    let flat = |half| rings(2, 24, half, |t, z| 0.02 + 1e-6 * (3.0 * t + z).cos());
    match fit(&flat(0.000_09)) {
        Err(FitError::IllConditionedMeasure { measure: "aspect", value }) => assert!((value - 0.009).abs() < 1e-5),
        o => panic!("{o:?}"),
    }
    assert!(fit(&flat(0.000_11)).is_ok());
}

#[test]
fn parameters_are_checked() {
    let p = case("planted-lobed").get("points");
    let bad = |f: &dyn Fn(&mut FitParams)| {
        let mut x = params();
        f(&mut x);
        fit_mz_cylinder(&PointsView::new(&p, None).unwrap(), &x, None, None).unwrap_err()
    };
    let field = |e: FitError| match e {
        FitError::InvalidParams { field } => field,
        e => panic!("{e:?}"),
    };
    assert_eq!(field(bad(&|x| x.method = Method::LeastSquares)), "method");
    assert_eq!(field(bad(&|x| x.weights = Weights::PerPoint(vec![1.0; p.len() / 3]))), "weights");
    assert_eq!(field(bad(&|x| x.constraints.push(Constraint::FixedAxisDirection([0.0, 0.0, 1.0])))), "constraints");
    assert!(matches!(fit(&p[..12]), Err(FitError::TooFewPoints { .. })));
}

/// The trait gives the same cylinder with the contacts as its support, and the proven gap.
#[test]
fn trait_fit() {
    let c = case("planted-mixed");
    let p = c.get("points");
    let v = PointsView::new(&p, None).unwrap();
    let m = fit(&p).unwrap();
    let r = CylinderMz.fit(&v, &params(), None).unwrap();
    assert_eq!(r.residuals, m.residuals);
    // Made canonical twice, which can change the last digit.
    let (FittedFeature::Cylinder { p: a, d: b, r: c1 }, (x, y, z)) = (r.feature, cylinder(&m)) else { panic!() };
    assert!(norm(sub(a, x)) <= 1e-15 && norm(sub(b, y)) <= 1e-15 && (c1 - z).abs() <= 1e-16);
    assert_eq!(r.algorithm, algorithm());
    let certificate = r.certificate.unwrap();
    assert_eq!(certificate.support, contacts(&c));
    assert_eq!(certificate.gap.to_bits(), (m.width - m.lower_bound).to_bits());
    assert_eq!(r.diagnostics.stop, StopReason::Exchange);
}

fn without_solver(p: &[f64]) -> MzCylinder {
    let mut cfg = seq_config();
    cfg.max_iter = 0;
    fit_mz_cylinder(&PointsView::new(p, None).unwrap(), &params(), None, Some(&cfg)).unwrap()
}

/// With a solver that may take no step, the global check alone comes as close to the planted width
/// as it is meant to.
#[test]
fn global_check_alone_finds_the_zone() {
    let p = case("planted-mixed").get("points");
    let m = without_solver(&p);
    consistent("no steps", &p, &m);
    assert!(m.certificate.is_none() && m.critical_points.is_empty() && m.global.unwrap().restarts > 0);
    assert!(m.width > 5e-5 && m.width <= 5e-5 * (1.0 + 1.1 * GLOBAL_REL_TOL), "{:e}", m.width);
    assert!(m.lower_bound <= 5e-5 && !m.local_optimum_only, "{:e}", m.lower_bound);
}

/// A square tube measured in two rings: the restarts end before the width is proven to 1 %. The
/// fit says so, and the trait's result refuses it.
#[test]
fn unproven_fits_are_flagged() {
    let p = rings(2, 16, 0.1, |t, _| 0.02 / (t + 0.001).cos().abs().max((t + 0.001).sin().abs()));
    let m = without_solver(&p);
    consistent("square", &p, &m);
    assert!(m.local_optimum_only, "{:e} {:e}", m.width, m.lower_bound);
    // The last axis the search found counts, although no start is left for it: without it 1.9982 mm.
    assert!(m.width < 1.988e-3, "{:e}", m.width);
    let e = to_fit_result(m).unwrap_err();
    assert!(matches!(e, FitError::FlaggedFit { local_optimum_only: true, .. }), "{e:?}");
}

/// Shafts 30 and 100 times as long as wide, and a narrow sector of one. Seen across, all points have
/// a zone of one diameter, and no search could prove one there with them: short slabs do (review of
/// #781).
#[test]
fn long_parts_are_proven() {
    for (half, turn, n) in [(0.6, 6.3, 60), (2.0, 6.3, 60), (0.2, 1.0, 80)] {
        let mut p = Vec::new();
        for i in 0..n {
            let (t, z) = (turn * (f64::from(i) * 0.618_033_988_749_894_9).fract(), f64::from(i) / f64::from(n - 1));
            let r = 0.02 + 2e-4 * ((3.0 * t + 0.4).cos() + 0.4 * (f64::from(i) * 12.9898).sin());
            p.extend([r * t.cos(), r * t.sin(), half * (2.0 * z - 1.0)]);
        }
        let m = fit(&p).unwrap();
        consistent("long", &p, &m);
        assert!(!m.local_optimum_only, "{half}: {:e} {:e} {:?}", m.width, m.lower_bound, m.global);
    }
}

/// Points on a ball have no good cylinder, and the search for one has to end. Its work is limited,
/// and the fit marked.
#[test]
#[cfg_attr(debug_assertions, ignore = "slow without optimisation")]
fn a_ball_ends_marked() {
    // Scattered, not evenly spread: there the least-squares cylinder to start from is refused.
    let mut state = 7_u64;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 11) as f64 / (1_u64 << 53) as f64 * 2.0 - 1.0
    };
    let mut p = Vec::new();
    for _ in 0..1500 {
        let (t, z) = (3.2 * next(), next());
        let r = (1.0 - z * z).sqrt();
        p.extend([0.01 * r * t.cos(), 0.01 * r * t.sin(), 0.01 * z]);
    }
    let m = fit(&p).unwrap();
    consistent("ball", &p, &m);
    assert!(m.local_optimum_only && m.width < 0.011, "{:e} {:e}", m.width, m.lower_bound);
}

#[test]
fn card_and_command_row() {
    let row = mz_cylinder_command_row().unwrap();
    assert_eq!(row.command.as_str(), "fit.mz_cylinder@1");
    assert_eq!((row.side_effect, row.dry_run, row.determinism), (SideEffect::W2, SideEffect::R1, Determinism::D0));
    assert!(row.validate().is_ok(), "{:?}", row.validate());
    for f in ["zone_width", "zone_width_lower_bound", "local_optimum_only", "certificate.digest"] {
        assert!(row.result.iter().any(|x| x.name == f), "{f}");
    }

    let card = parse_card(CARD).unwrap();
    assert_eq!((card.determinism.as_str(), card.input_arity), ("D0", InputArity::exactly(1)));
    assert_eq!(card.id, algorithm());
    let report = check(&[CylinderMz.algorithm_id()], core::slice::from_ref(&card.id));
    assert!(report.is_clean(), "{report:?}");
    CardRegistry::new(vec![card]).unwrap();
}
