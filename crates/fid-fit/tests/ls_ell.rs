//! Acceptance criteria of spec node KRN.LSQ.PLAN2D.ELL that do not need the command layer: AC-1
//! (fit part), AC-2 (fit part), AC-3 (output digests), AC-4, and the requirements they exercise
//! (REQ-001 to -004).
//!
//! Expected values come from `fixtures/fit/make_ell_fixtures.py`: the least-squares ellipse of
//! each rounded point set computed by Gauss-Newton in 60-digit Decimal with Eberly foot points,
//! the propagated noise of its parameters, and the ellipse-specific algebraic start by a Decimal
//! generalised eigenproblem (no libm, independent of this crate), plus hand-labelled error cases.
//! `OUTPUT_PIN` is a regression pin of this crate's own output (not an oracle); CI checks it on
//! x86-64 Linux and Windows, ARM64 macOS and wasm32.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::result_large_err)]

use fid_fit::contract::{
    encode, Constraint, Fit, FitError, FitParams, FitResult, FittedFeature, Method, PointsView, Weights,
};
use fid_fit::ls_ell::{
    ellipse_command_row, fit_ellipse, foot_point, EllipseFit, EllipseLs, EllipseOptions, DEFAULT_RATIO_TOL,
    FOOT_MAX_ITER, FOOT_TOL_M,
};
use fid_fit::ls_lin::projection_frame;
use fid_kci::{check, parse_card, InputArity};
use fid_num::NumError;
use fid_testkit::Sha256Hasher;
use fid_types::{Determinism, SideEffect};
use std::sync::OnceLock;

const FIXTURE: &str = include_str!("../../../fixtures/fit/ell-v1/cases.txt");
const CARD: &str = include_str!("../cards/fit.ellipse.ls@1.0.0.toml");

/// Tolerances against the Decimal reference (the same minimum computed two ways), each about 10
/// times the worst difference on the fixture (printed by `ac1_matches_reference`). Centre
/// distance and semi-axis differences relative to the reference `a`.
/// (Worst: centre 2.7e-11, a 2.6e-11, b 6.7e-12; the Levenberg-Marquardt cost stop.)
const TOL_LEN_REL: f64 = 3e-10;
/// Major-axis direction, radians (as lines; worst 1.5e-11).
const TOL_DIR: f64 = 2e-10;
/// Residual RMS, relative (worst 2.5e-13; the noise-free case absolutely, times 1e6).
const TOL_RMS_REL: f64 = 3e-12;
/// The algebraic start against the Decimal start (printed by
/// `ac1_objective_not_above_algebraic_start`): lengths relative to `a` (worst 6.2e-16),
/// direction in radians (worst 5.8e-15), objective relative (worst 1.2e-12).
const TOL_START_LEN_REL: f64 = 1e-14;
const TOL_START_DIR: f64 = 6e-14;
const TOL_START_SSE_REL: f64 = 1e-11;

fn hexes(s: &str) -> Vec<f64> {
    s.split_whitespace().map(|t| f64::from_bits(u64::from_str_radix(t, 16).unwrap())).collect()
}

#[derive(Debug)]
struct Case {
    name: String,
    fields: Vec<(String, String)>,
}

impl Case {
    fn get(&self, k: &str) -> Option<Vec<f64>> {
        self.fields.iter().find(|(key, _)| key == k).map(|(_, v)| hexes(v))
    }
    fn v3(&self, k: &str) -> [f64; 3] {
        let v = self.get(k).unwrap();
        [v[0], v[1], v[2]]
    }
    fn one(&self, k: &str) -> f64 {
        self.get(k).unwrap()[0]
    }
    fn text(&self, k: &str) -> Option<&str> {
        self.fields.iter().find(|(key, _)| key == k).map(|(_, v)| v.as_str())
    }
    fn is_fit(&self) -> bool {
        self.text("expect") == Some("start")
    }
    fn ac1(&self) -> bool {
        self.text("ac1") == Some("yes")
    }
}

fn parse() -> Vec<Case> {
    let mut out = Vec::new();
    let mut cur: Option<Case> = None;
    for l in FIXTURE.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
        if let Some(rest) = l.strip_prefix("case ") {
            let w: Vec<&str> = rest.split_whitespace().collect();
            assert_eq!(w[1..], ["kind", "ellipse"]);
            cur = Some(Case { name: w[0].to_string(), fields: Vec::new() });
        } else if l == "end" {
            out.push(cur.take().unwrap());
        } else {
            let (k, v) = l.split_once(' ').unwrap_or((l, ""));
            cur.as_mut().unwrap().fields.push((k.to_string(), v.to_string()));
        }
    }
    out
}

fn params(c: &Case) -> FitParams {
    let mut p = FitParams::new(Method::LeastSquares);
    if let Some(v) = c.get("plane") {
        p.constraints.push(Constraint::ProjectionPlane { p: [v[0], v[1], v[2]], n: [v[3], v[4], v[5]] });
    }
    if let Some(t) = c.text("max_iter") {
        p.nlls.max_iter = t.parse().unwrap();
    }
    p
}

fn options(c: &Case) -> EllipseOptions {
    let mut o = EllipseOptions::default();
    if let Some(v) = c.get("ratio_tol") {
        o.ratio_tol = v[0];
    }
    o
}

fn run_with(c: &Case, p: &FitParams, o: &EllipseOptions) -> Result<EllipseFit, FitError> {
    let pts_v = c.get("points").unwrap();
    let pts = PointsView::new(&pts_v, None).unwrap();
    fit_ellipse(&pts, p, o)
}

fn outcomes() -> &'static [(Case, Result<EllipseFit, FitError>)] {
    static ALL: OnceLock<Vec<(Case, Result<EllipseFit, FitError>)>> = OnceLock::new();
    ALL.get_or_init(|| {
        parse()
            .into_iter()
            .map(|c| {
                let r = run_with(&c, &params(&c), &options(&c));
                (c, r)
            })
            .collect()
    })
}

fn fits() -> impl Iterator<Item = (&'static Case, &'static EllipseFit)> {
    outcomes()
        .iter()
        .filter(|(c, _)| c.is_fit())
        .map(|(c, r)| (c, r.as_ref().unwrap_or_else(|e| panic!("{}: {e:?}", c.name))))
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn norm(a: [f64; 3]) -> f64 {
    dot(a, a).sqrt()
}

/// Angle between two lines, radians (test-side std math).
fn line_angle(a: [f64; 3], b: [f64; 3]) -> f64 {
    norm(cross(a, b)).atan2(dot(a, b).abs())
}

/// `(c, n, d, a, b)` of a fitted ellipse.
type Ell = ([f64; 3], [f64; 3], [f64; 3], f64, f64);

fn ellipse(f: &FitResult) -> Ell {
    match f.feature {
        FittedFeature::Ellipse { c, n, d, a, b } => (c, n, d, a, b),
        ref other => panic!("{other:?}"),
    }
}

/// `(3D centre, 3D major-axis direction)` of a plane ellipse, through the projection frame.
fn in_space(c: &Case, centre: [f64; 2], angle: f64) -> ([f64; 3], [f64; 3]) {
    let (p0, e1, e2) = projection_frame(&params(c)).unwrap();
    let x = [0, 1, 2].map(|k| p0[k] + centre[0] * e1[k] + centre[1] * e2[k]);
    let d = [0, 1, 2].map(|k| angle.cos() * e1[k] + angle.sin() * e2[k]);
    (x, d)
}

/// REQ-001, REQ-004 and AC-1's fitting part: every fit matches the Decimal least-squares ellipse.
#[test]
fn ac1_matches_reference() {
    let mut worst = [0.0f64; 5];
    let mut n = 0;
    for (c, f) in fits() {
        let (cen, _, d, a, b) = ellipse(f.result());
        let ra = c.one("ref_a");
        let dc = norm(sub(cen, c.v3("ref_c"))) / ra;
        let da = (a - ra).abs() / ra;
        let db = (b - c.one("ref_b")).abs() / ra;
        let dd = line_angle(d, c.v3("ref_d"));
        // The noise-free case's RMS is rounding noise (about 1e-17 m): compared absolutely.
        let drms = if c.name == "exact" {
            (f.result().stats.rms - c.one("ref_rms")).abs() * 1e6
        } else {
            (f.result().stats.rms - c.one("ref_rms")).abs() / c.one("ref_rms")
        };
        assert!(dc <= TOL_LEN_REL, "{}: centre {dc:e}", c.name);
        assert!(da <= TOL_LEN_REL, "{}: a {da:e}", c.name);
        assert!(db <= TOL_LEN_REL, "{}: b {db:e}", c.name);
        assert!(dd <= TOL_DIR, "{}: direction {dd:e}", c.name);
        assert!(drms <= TOL_RMS_REL, "{}: rms {drms:e}", c.name);
        for (w, x) in worst.iter_mut().zip([dc, da, db, dd, drms]) {
            *w = w.max(x);
        }
        n += 1;
    }
    println!(
        "worst centre {:e} a {:e} b {:e} direction {:e} rms {:e}",
        worst[0], worst[1], worst[2], worst[3], worst[4]
    );
    assert_eq!(n, 13);
}

/// AC-1: on every AC-1 case (b/a from 0.2 to 0.98, full and half arcs, 1 um noise) every
/// parameter is within 3 sigma of the planted value, sigma the propagated noise of the Decimal
/// reference: the centre along the planted major and minor axes, `a`, `b` and the major-axis
/// angle.
#[test]
fn ac1_within_three_sigma_of_truth() {
    let mut n = 0;
    let mut worst = 0.0f64;
    for (c, f) in fits().filter(|(c, _)| c.ac1()) {
        let (cen, nrm, d, a, b) = ellipse(f.result());
        let td = c.v3("truth_d");
        let tm = cross(nrm, td);
        let dc = sub(cen, c.v3("truth_c"));
        let devs = [
            (dot(dc, td).abs(), c.one("sigma_major"), "centre along major"),
            (dot(dc, tm).abs(), c.one("sigma_minor"), "centre along minor"),
            ((a - c.one("truth_a")).abs(), c.one("sigma_a"), "a"),
            ((b - c.one("truth_b")).abs(), c.one("sigma_b"), "b"),
            (line_angle(d, td), c.one("sigma_angle"), "angle"),
        ];
        for (dev, sigma, what) in devs {
            assert!(sigma > 0.0 && dev <= 3.0 * sigma, "{}: {what} {:.3} sigma", c.name, dev / sigma);
            worst = worst.max(dev / sigma);
        }
        n += 1;
    }
    println!("worst deviation {worst:.3} sigma");
    assert_eq!(n, 12);
}

/// AC-1's second clause and REQ-001's start: the fit's sum of squared orthogonal residuals is not
/// greater than that at the algebraic start (this crate's start, and the Decimal reference's),
/// and the start matches the Decimal ellipse-specific direct fit. The noise-free case, whose
/// objective is rounding noise (about 1e-35 m^2) at the start and the fit alike, is checked
/// absolutely.
#[test]
fn ac1_objective_not_above_algebraic_start() {
    let mut n = 0;
    let mut worst = [0.0f64; 5];
    for (c, f) in fits() {
        if c.name == "exact" {
            assert!(f.sse() <= 1e-30 && f.start_sse() <= 1e-30, "{}: {:e} {:e}", c.name, f.sse(), f.start_sse());
        } else {
            assert!(f.sse() <= f.start_sse(), "{}: {:e} > {:e}", c.name, f.sse(), f.start_sse());
            assert!(f.sse() <= c.one("start_sse"), "{}", c.name);
        }
        let s = f.start();
        let (sc, sd) = in_space(c, s.centre(), s.angle());
        let ra = c.one("ref_a");
        let d = [
            norm(sub(sc, c.v3("start_c"))) / ra,
            (s.a() - c.one("start_a")).abs() / ra,
            (s.b() - c.one("start_b")).abs() / ra,
            line_angle(sd, c.v3("start_d")),
            if c.name == "exact" { 0.0 } else { (f.start_sse() - c.one("start_sse")).abs() / c.one("start_sse") },
        ];
        assert!(d[0] <= TOL_START_LEN_REL, "{}: start centre {:e}", c.name, d[0]);
        assert!(d[1] <= TOL_START_LEN_REL, "{}: start a {:e}", c.name, d[1]);
        assert!(d[2] <= TOL_START_LEN_REL, "{}: start b {:e}", c.name, d[2]);
        assert!(d[3] <= TOL_START_DIR, "{}: start direction {:e}", c.name, d[3]);
        assert!(d[4] <= TOL_START_SSE_REL, "{}: start sse {:e}", c.name, d[4]);
        for (w, x) in worst.iter_mut().zip(d) {
            *w = w.max(x);
        }
        let sse: f64 = f.result().residuals.iter().map(|r| r * r).sum();
        assert!((f.sse() - sse).abs() <= 1e-12 * sse, "{}: sse is the residuals'", c.name);
        n += 1;
    }
    println!(
        "worst start centre {:e} a {:e} b {:e} direction {:e} sse {:e}",
        worst[0], worst[1], worst[2], worst[3], worst[4]
    );
    assert_eq!(n, 13);
}

/// The noise-free case: the start (points on one conic, the null-vector branch) and the fit both
/// recover the planted ellipse.
#[test]
fn exact_ellipse_is_recovered() {
    let (c, f) = fits().find(|(c, _)| c.name == "exact").unwrap();
    for (e, what) in [(f.start(), "start"), (f.ellipse(), "fit")] {
        let (x, d) = in_space(c, e.centre(), e.angle());
        let ta = c.one("truth_a");
        assert!(norm(sub(x, c.v3("truth_c"))) <= 1e-12 * ta, "{what}");
        assert!((e.a() - ta).abs() <= 1e-12 * ta, "{what}");
        assert!((e.b() - c.one("truth_b")).abs() <= 1e-12 * ta, "{what}");
        assert!(line_angle(d, c.v3("truth_d")) <= 1e-11, "{what}");
    }
    assert!(f.result().stats.rms <= 1e-15, "{}", f.result().stats.rms);
}

/// REQ-004: the plane report agrees with the feature in space; semi-axes `a >= b`, orientation in
/// `[0, pi)`, the plane normal, and the residual statistics.
#[test]
fn plane_report_matches_feature() {
    for (c, f) in fits() {
        let e = f.ellipse();
        let (cen, nrm, d, a, b) = ellipse(f.result());
        assert!(e.a() >= e.b() && e.b() > 0.0, "{}", c.name);
        assert!((0.0..core::f64::consts::PI).contains(&e.angle()), "{}", c.name);
        assert_eq!((a, b), (e.a(), e.b()), "{}", c.name);
        let (x, dd) = in_space(c, e.centre(), e.angle());
        assert!(norm(sub(x, cen)) <= 1e-15 * (1.0 + norm(cen)), "{}", c.name);
        assert!(line_angle(dd, d) <= 1e-15, "{}", c.name);
        let (_, e1, e2) = projection_frame(&params(c)).unwrap();
        assert!(line_angle(nrm, cross(e1, e2)) <= 1e-15, "{}", c.name);
        let s = &f.result().stats;
        assert_eq!(s.n, 200);
        assert!(s.rms > 0.0 && s.max >= s.min, "{}", c.name);
    }
}

/// REQ-002: every reported residual comes from a foot point whose tangent residual (with its
/// rounding bound) is at most 1e-12 m.
#[test]
fn req2_tangent_residuals_within_tolerance() {
    assert_eq!(FOOT_MAX_ITER, 50);
    for (c, f) in fits() {
        assert!(f.max_tangent_residual() <= FOOT_TOL_M, "{}: {:e}", c.name, f.max_tangent_residual());
    }
}

fn nerr(detail: &'static str) -> NumError {
    NumError::Domain { op: "fit.ls_ell", detail }
}

/// Brute-force distance from `(x, y)` to the ellipse (test-side std trigonometry): the minimum
/// over a fine grid of parameter angles refined by golden-section search.
fn brute_distance(a: f64, b: f64, x: f64, y: f64) -> f64 {
    let d = |t: f64| {
        let (dx, dy) = (x - a * t.cos(), y - b * t.sin());
        (dx * dx + dy * dy).sqrt()
    };
    let m = 20_000;
    let mut best = (f64::INFINITY, 0.0);
    for i in 0..m {
        let t = core::f64::consts::TAU * i as f64 / m as f64;
        let v = d(t);
        if v < best.0 {
            best = (v, t);
        }
    }
    let h = core::f64::consts::TAU / m as f64;
    let (mut lo, mut hi) = (best.1 - h, best.1 + h);
    for _ in 0..200 {
        let m1 = lo + (hi - lo) * 0.381_966_011_250_105;
        let m2 = hi - (hi - lo) * 0.381_966_011_250_105;
        if d(m1) < d(m2) {
            hi = m2;
        } else {
            lo = m1;
        }
    }
    d(0.5 * (lo + hi))
}

/// REQ-002 on [`foot_point`] directly: every branch (minor axis, centre, major axis inside and
/// outside the evolute's cusp, general quadrants, swapped axes, far and near points) yields a
/// foot on the ellipse with an outward unit normal, the brute-force distance and a tangent
/// residual within the tolerance; and the error paths.
#[test]
fn foot_point_branches_and_errors() {
    let (a, b) = (2.0, 0.75);
    let cusp = (a * a - b * b) / a;
    let pts = [
        (0.0, 0.3, "minor axis inside"),
        (0.0, -3.0, "minor axis outside"),
        (0.0, 0.0, "centre"),
        (0.5 * cusp, 0.0, "major axis inside the cusp"),
        (-0.5 * cusp, 0.0, "major axis inside the cusp, negative"),
        (cusp * 1.0000001, 0.0, "major axis beyond the cusp"),
        (5.0, 0.0, "major axis outside"),
        (1.2, 0.4, "first quadrant inside"),
        (-1.9, 0.5, "second quadrant"),
        (-1.0, -1.5, "third quadrant outside"),
        (0.3, -0.01, "near the major axis inside"),
        (40.0, 12.0, "far"),
        (a * 0.6, b * 0.8, "on the ellipse"),
    ];
    for (x, y, what) in pts {
        for swap in [false, true] {
            let (aa, bb, xx, yy) = if swap { (b, a, y, x) } else { (a, b, x, y) };
            let ft = foot_point(aa, bb, xx, yy, 1e-12).unwrap_or_else(|e| panic!("{what} {swap}: {e:?}"));
            let [px, py] = ft.point;
            let [nx, ny] = ft.normal;
            assert!((px * px / (aa * aa) + py * py / (bb * bb) - 1.0).abs() <= 1e-14, "{what} {swap}: on ellipse");
            assert!(((nx * nx + ny * ny).sqrt() - 1.0).abs() <= 1e-15, "{what} {swap}: unit normal");
            // Outward: the normal points along the gradient of x^2 / a^2 + y^2 / b^2.
            assert!(nx * px / (aa * aa) + ny * py / (bb * bb) > 0.0, "{what} {swap}: outward");
            let inside = xx * xx / (aa * aa) + yy * yy / (bb * bb) < 1.0;
            let bd = brute_distance(aa, bb, xx, yy);
            assert!((ft.distance.abs() - bd).abs() <= 1e-9 * (1.0 + bd), "{what} {swap}: {} vs {bd}", ft.distance);
            if bd > 1e-9 {
                assert_eq!(ft.distance < 0.0, inside, "{what} {swap}: sign");
            }
            assert!(ft.tangent_residual <= 1e-12, "{what} {swap}: {:e}", ft.tangent_residual);
            assert!(ft.iterations <= FOOT_MAX_ITER);
            let closed = xx == 0.0 || yy == 0.0;
            assert_eq!(ft.iterations == 0, closed, "{what} {swap}: closed form iff on an axis");
        }
    }
    // The centre's two co-vertices tie; `+b` is taken.
    assert_eq!(foot_point(a, b, 0.0, 0.0, 1e-12).unwrap().point, [0.0, b]);
    for (aa, bb, x, y, tol) in [
        (0.0, 1.0, 0.5, 0.5, 1e-12),
        (1.0, -1.0, 0.5, 0.5, 1e-12),
        (f64::NAN, 1.0, 0.5, 0.5, 1e-12),
        (1.0, 1.0, f64::INFINITY, 0.5, 1e-12),
        (1.0, 1.0, 0.5, f64::NAN, 1e-12),
        (1.0, 1.0, 0.5, 0.5, 0.0),
        (1.0, 1.0, 0.5, 0.5, f64::INFINITY),
    ] {
        assert_eq!(foot_point(aa, bb, x, y, tol), Err(nerr("foot_point_input")));
    }
    // A tolerance below the rounding floor cannot be met (fail closed).
    assert_eq!(foot_point(a, b, 1.2, 0.4, 1e-30), Err(nerr("foot_point_not_converged")));
    assert_eq!(foot_point(a, b, 5.0, 0.0, 1e-30).map(|f| f.iterations), Ok(0), "vertex: exact");
    assert_eq!(foot_point(a, b, 0.5 * cusp, 0.0, 1e-30), Err(nerr("foot_point_not_converged")));
    // A point so far out that the rounding floor of the foot-point equation is above the
    // tolerance (8 u * x * a = 3.6e-11 > 1e-12): refused, not accepted (fail closed).
    assert_eq!(foot_point(a, b, 1e4, 3e3, 1e-12), Err(nerr("foot_point_not_converged")));
    // An overflowing tangent equation (closed-form branch), and an overflowing start angle.
    assert_eq!(foot_point(1e10, 1.0, 1e300, 0.0, 1e-12), Err(nerr("foot_point_degenerate")));
    assert!(matches!(foot_point(1e10, 1.0, 1e300, 1e300, 1e-12), Err(NumError::Infinite { .. })));
}

fn encode_err(e: &FitError) -> String {
    match e {
        FitError::TooFewPoints { n, need } => format!("too_few_points n={n} need={need}"),
        FitError::Collinear { n, rank, .. } => format!("collinear n={n} rank={rank}"),
        FitError::IllConditionedMeasure { measure, .. } => format!("{} {measure}", e.code()),
        FitError::NotConverged { .. } => "not_converged".to_string(),
        e => format!("{e:?}"),
    }
}

/// Hand-labelled error cases: too few points, collinear points, the iteration limit, and AC-2's
/// circle.
#[test]
fn error_cases() {
    let mut n = 0;
    for (c, r) in outcomes().iter().filter(|(c, _)| !c.is_fit()) {
        let e = r.as_ref().map(|_| ()).unwrap_err();
        assert_eq!(encode_err(e), c.text("expect").unwrap(), "{}", c.name);
        n += 1;
    }
    assert_eq!(n, 4);
}

/// AC-2 (REQ-003), fit part: a circle with `ratio_tol = 1e-4` is `IllConditioned{measure:
/// "axis_ratio"}` with `b / a` of the start (the Decimal start's within 1e-9), also through the
/// `Fit` trait (default `ratio_tol`); the boundary is inclusive: `ratio_tol = 1 - b / a` refuses
/// and the next smaller value passes the start check.
#[test]
fn ac2_near_circle_is_refused() {
    let (c, r) = outcomes().iter().find(|(c, _)| c.name == "circle").unwrap();
    assert_eq!(options(c).ratio_tol, 1e-4);
    let value = match r {
        Err(FitError::IllConditionedMeasure { measure: "axis_ratio", value }) => *value,
        other => panic!("{other:?}"),
    };
    assert_eq!(r.as_ref().unwrap_err().code(), "ill_conditioned");
    assert!((value - c.one("start_ratio")).abs() <= 1e-9, "{value} vs {}", c.one("start_ratio"));
    assert!(value < 1.0 && 1.0 - value <= 1e-4);
    let pts_v = c.get("points").unwrap();
    let pts = PointsView::new(&pts_v, None).unwrap();
    let t = EllipseLs.fit(&pts, &params(c), None);
    assert_eq!(t, Err(FitError::IllConditionedMeasure { measure: "axis_ratio", value }));
    // Inclusive boundary (1 - value is exact: value is in [0.5, 1]).
    let at = EllipseOptions { ratio_tol: 1.0 - value };
    assert_eq!(run_with(c, &params(c), &at), Err(FitError::IllConditionedMeasure { measure: "axis_ratio", value }));
    let below = EllipseOptions { ratio_tol: f64::from_bits((1.0 - value).to_bits() - 1) };
    let r = run_with(c, &params(c), &below);
    println!("ratio_tol just below 1 - b/a: b/a {:?}", r.as_ref().map(|f| f.ellipse().b() / f.ellipse().a()));
    assert!(!matches!(r, Err(FitError::IllConditionedMeasure { value: v, .. }) if v == value), "start check: {r:?}");
}

/// REQ-003 on the final ellipse: a `ratio_tol` that the start passes but the fitted ellipse does
/// not (exactly `1 - b / a` of the fit) refuses with the fit's ratio.
#[test]
fn req3_final_ratio_is_checked() {
    let mut n = 0;
    for (c, f) in fits() {
        let rf = f.ellipse().b() / f.ellipse().a();
        let rs = f.start().b() / f.start().a();
        if rs < rf && rf >= 0.5 {
            let o = EllipseOptions { ratio_tol: 1.0 - rf };
            let r = run_with(c, &params(c), &o);
            assert_eq!(r, Err(FitError::IllConditionedMeasure { measure: "axis_ratio", value: rf }), "{}", c.name);
            n += 1;
        }
    }
    assert!(n >= 1, "no case with the start farther from a circle than the fit");
}

/// Rule 1 and the options: unsupported parameters are refused; `ratio_tol` must be finite and
/// in `[0, 1)` (0 is accepted).
#[test]
fn unsupported_params_are_refused() {
    let (c, _) = outcomes().iter().find(|(c, _)| c.name == "r0.5-full").unwrap();
    let o = EllipseOptions::default();
    assert_eq!(o.ratio_tol, DEFAULT_RATIO_TOL);
    for k in [Constraint::FixedRadius(0.01), Constraint::FixedAxisDirection([0.0, 0.0, 1.0])] {
        let mut p = params(c);
        p.constraints.push(k);
        assert_eq!(run_with(c, &p, &o), Err(FitError::InvalidParams { field: "constraints" }));
    }
    let mut p = params(c);
    p.weights = Weights::PerPoint(vec![1.0; 200]);
    assert_eq!(run_with(c, &p, &o), Err(FitError::InvalidParams { field: "weights" }));
    let mut p = params(c);
    p.method = Method::MinimumZone;
    assert_eq!(run_with(c, &p, &o), Err(FitError::InvalidParams { field: "method" }));
    for bad in [f64::NAN, -1e-300, 1.0, 2.0, f64::INFINITY, f64::NEG_INFINITY] {
        let ob = EllipseOptions { ratio_tol: bad };
        assert_eq!(run_with(c, &params(c), &ob), Err(FitError::InvalidParams { field: "ellipse.ratio_tol" }));
    }
    // The case's b / a is 0.5, so 0.5 itself refuses (inclusive) and 0.49 does not.
    assert!(matches!(
        run_with(c, &params(c), &EllipseOptions { ratio_tol: 0.5 }),
        Err(FitError::IllConditionedMeasure { measure: "axis_ratio", .. })
    ));
    for good in [0.0, -0.0, 0.49] {
        assert!(run_with(c, &params(c), &EllipseOptions { ratio_tol: good }).is_ok(), "{good}");
    }
    // A plane given explicitly as z = 0 is the default plane.
    let mut p = params(c);
    p.constraints.push(Constraint::ProjectionPlane { p: [0.0; 3], n: [0.0, 0.0, 1.0] });
    assert_eq!(
        run_with(c, &p, &o).unwrap(),
        *outcomes().iter().find(|(d, _)| d.name == c.name).unwrap().1.as_ref().unwrap()
    );
}

/// The fit-level condition limit is `thresholds.cond_max`.
#[test]
fn cond_limit_is_a_parameter() {
    let (c, f) = fits().find(|(c, _)| c.name == "r0.98-half").unwrap();
    let k = f.result().diagnostics.cond;
    let mut p = params(c);
    p.thresholds.cond_max = 1.0;
    assert_eq!(run_with(c, &p, &EllipseOptions::default()), Err(FitError::IllConditioned { cond: Some(k) }));
}

/// Points exactly on a hyperbola (to rounding): the start's null vector is not an ellipse.
#[test]
fn hyperbola_start_is_refused() {
    let mut pts = Vec::new();
    for i in 0..40 {
        let t = -1.0 + i as f64 / 20.0;
        let (ch, sh) = (t.cosh(), t.sinh());
        pts.extend_from_slice(&[0.01 * ch, 0.01 * sh, 0.0]);
    }
    let view = PointsView::new(&pts, None).unwrap();
    let r = fit_ellipse(&view, &FitParams::new(Method::LeastSquares), &EllipseOptions::default());
    assert_eq!(r, Err(FitError::IllConditioned { cond: None }));
}

/// REQ-004 and the contract: diagnostics, the algorithm ID, deterministic results and the seed
/// ignored; the `Fit` trait returns the same result as `fit_ellipse`.
#[test]
fn diagnostics_and_determinism() {
    for (c, f) in fits() {
        let d = &f.result().diagnostics;
        assert_eq!(d.rank, 5, "{}", c.name);
        assert!(d.cond >= 1.0 && d.grad_norm.is_finite(), "{}: {d:?}", c.name);
        assert_eq!(f.result().algorithm.to_string(), "fit.ellipse.ls@1.0.0");
        assert_eq!(f.result().residuals.len(), 200);
        assert!(f.result().certificate.is_none());
        let pts_v = c.get("points").unwrap();
        let pts = PointsView::new(&pts_v, None).unwrap();
        assert_eq!(&run_with(c, &params(c), &options(c)).unwrap(), f, "{}", c.name);
        assert_eq!(&EllipseLs.fit(&pts, &params(c), Some(7)).unwrap(), f.result(), "{}", c.name);
    }
    assert_eq!(EllipseLs.algorithm_id().to_string(), "fit.ellipse.ls@1.0.0");
}

/// AC-4 (REQ-KRN.LSQ-009, KRN.MAN.CARD): the spec card and its check; the command data row
/// (W2, dry run R1, D0) with `ellipse.ratio_tol`.
#[test]
fn ac4_card_and_command_row() {
    let card = parse_card(CARD).unwrap();
    assert_eq!(card.determinism, "D0");
    assert_eq!(card.input_arity, InputArity::exactly(1));
    let report = check(&[EllipseLs.algorithm_id()], &[card.id]);
    assert!(report.is_clean(), "{report:?}");
    let row = ellipse_command_row().unwrap();
    row.validate().unwrap();
    assert_eq!(row.command.as_str(), "fit.ls_ellipse@1");
    assert_eq!((row.side_effect, row.dry_run, row.determinism), (SideEffect::W2, SideEffect::R1, Determinism::D0));
    let p = row.params.iter().find(|f| f.name == "ellipse.ratio_tol").unwrap();
    assert!(p.required);
    for name in ["ellipse.centre", "ellipse.angle", "ellipse.max_tangent_residual", "feature.a", "feature.b"] {
        assert!(row.result.iter().any(|f| f.name == name), "{name}");
    }
}

/// AC-3, digest part: the canonical encoding of every result (and every error) is pinned,
/// recorded from a local x86-64 run and checked by CI on x86-64 Linux and Windows, ARM64 macOS
/// and wasm32 under wasmtime.
///
/// Re-recorded for decision D-057 (previous value
/// `sha256:87a43a0910e9197c63aeed1066308ff9e2291e9dbabc29e086a9649ea7994b05`): a direction whose
/// `red::norm2` is within `UNIT_DIRECTION_TOL` of 1 is returned unchanged instead of being divided
/// again, so directions lose the last-place change of a second normalisation and the iterations
/// that start from them follow slightly different paths.
const OUTPUT_PIN: &str = "sha256:122503b30f5c46c8f14435867f1e94f5425e916da5d24bc6ed5419e31e073c4b";

#[test]
fn ac3_output_digest_pinned() {
    let mut h = Sha256Hasher::new();
    for (c, r) in outcomes() {
        h.update(c.name.as_bytes());
        match r {
            Ok(f) => {
                h.update(&encode(f.result()).unwrap());
                let e = f.ellipse();
                let s = f.start();
                for x in
                    [e.centre()[0], e.centre()[1], e.angle(), s.centre()[0], s.centre()[1], s.a(), s.b(), s.angle()]
                {
                    h.update(&x.to_bits().to_le_bytes());
                }
                for x in [f.start_sse(), f.sse(), f.max_tangent_residual()] {
                    h.update(&x.to_bits().to_le_bytes());
                }
            }
            Err(e) => h.update(format!("{e:?}").as_bytes()),
        }
    }
    assert_eq!(h.finish(), OUTPUT_PIN, "output bits changed on {}", std::env::consts::ARCH);
}

/// Noise-free points on an ellipse (test-side construction): `n` points at parameter angles
/// `phase + span * (i + 0.5) / n`, rotated by `theta` and moved to `centre`, in the plane z = 0.
fn synth(a: f64, b: f64, theta: f64, centre: [f64; 2], span: f64, n: usize) -> Vec<f64> {
    let mut v = Vec::new();
    for i in 0..n {
        let t = 0.3 + span * (i as f64 + 0.5) / n as f64;
        let (x, y) = (a * t.cos(), b * t.sin());
        v.extend_from_slice(&[
            centre[0] + theta.cos() * x - theta.sin() * y,
            centre[1] + theta.sin() * x + theta.cos() * y,
            0.0,
        ]);
    }
    v
}

fn fit_synth(v: &[f64], o: &EllipseOptions) -> Result<EllipseFit, FitError> {
    fit_ellipse(&PointsView::new(v, None).unwrap(), &FitParams::new(Method::LeastSquares), o)
}

/// Angle difference modulo pi, in [0, pi/2].
fn angle_diff(x: f64, y: f64) -> f64 {
    let d = (x - y).rem_euclid(core::f64::consts::PI);
    d.min(core::f64::consts::PI - d)
}

/// Near-singular and extreme configurations (noise-free, recovered to rounding): thin ellipses,
/// a ratio just outside the default `ratio_tol` (and one just inside, refused), orientations at
/// 0 and near pi, a quarter arc, and sizes from 1 um to 100 m.
#[test]
fn near_singular_and_extreme_configurations() {
    let pi = core::f64::consts::PI;
    let cases = [
        (0.02, 0.0002, 0.7, [0.01, -0.02], 2.0 * pi, "b/a 0.01"),
        (0.02, 0.02 * 0.9985, 0.7, [0.0, 0.0], 2.0 * pi, "b/a 0.9985"),
        (0.02, 0.01, 0.0, [0.0, 0.0], 2.0 * pi, "theta 0"),
        (0.02, 0.01, pi - 1e-9, [0.0, 0.0], 2.0 * pi, "theta near pi"),
        (0.02, 0.01, 1.0, [0.0, 0.0], 0.5 * pi, "quarter arc"),
        (2e-6, 1e-6, 1.0, [3e-6, 0.0], 2.0 * pi, "1 um"),
        (100.0, 40.0, 2.0, [5.0, 7.0], 2.0 * pi, "100 m"),
    ];
    for (a, b, theta, centre, span, what) in cases {
        let v = synth(a, b, theta, centre, span, 64);
        let f = fit_synth(&v, &EllipseOptions::default()).unwrap_or_else(|e| panic!("{what}: {e:?}"));
        let e = f.ellipse();
        let tol = 1e-9 * a;
        assert!((e.a() - a).abs() <= tol && (e.b() - b).abs() <= tol, "{what}: {} {}", e.a(), e.b());
        assert!((e.centre()[0] - centre[0]).abs() <= tol && (e.centre()[1] - centre[1]).abs() <= tol, "{what}");
        assert!(angle_diff(e.angle(), theta) <= 1e-6, "{what}: {}", e.angle());
        assert!(f.max_tangent_residual() <= FOOT_TOL_M, "{what}");
    }
    let v = synth(0.02, 0.02 * 0.9995, 0.7, [0.0, 0.0], 2.0 * pi, 64);
    assert!(matches!(
        fit_synth(&v, &EllipseOptions::default()),
        Err(FitError::IllConditionedMeasure { measure: "axis_ratio", value }) if (value - 0.9995).abs() < 1e-9
    ));
}

/// Invariance to the in-plane motions the fit must ignore: rotating and translating a noisy
/// fixture case in its plane gives the same semi-axes and RMS, the moved centre and the rotated
/// orientation (to the solver's convergence).
#[test]
fn invariant_to_in_plane_motion() {
    let (c, f) = fits().find(|(c, _)| c.name == "r0.5-half").unwrap();
    let pts = c.get("points").unwrap();
    let (rot, shift) = (2.3f64, [0.37, -1.25]);
    let mut moved = Vec::new();
    for p in pts.chunks_exact(3) {
        moved.extend_from_slice(&[
            shift[0] + rot.cos() * p[0] - rot.sin() * p[1],
            shift[1] + rot.sin() * p[0] + rot.cos() * p[1],
            p[2],
        ]);
    }
    let g = fit_synth(&moved, &EllipseOptions::default()).unwrap();
    let (e, m) = (f.ellipse(), g.ellipse());
    let tol = 1e-8 * e.a();
    assert!((m.a() - e.a()).abs() <= tol && (m.b() - e.b()).abs() <= tol);
    let cx = shift[0] + rot.cos() * e.centre()[0] - rot.sin() * e.centre()[1];
    let cy = shift[1] + rot.sin() * e.centre()[0] + rot.cos() * e.centre()[1];
    assert!((m.centre()[0] - cx).abs() <= tol && (m.centre()[1] - cy).abs() <= tol);
    assert!(angle_diff(m.angle(), e.angle() + rot) <= 1e-7, "{} {}", m.angle(), e.angle() + rot);
    assert!((g.result().stats.rms - f.result().stats.rms).abs() <= 1e-6 * f.result().stats.rms);
}

/// A documented limit, pinned: REQ-002's absolute 1e-12 m tangent tolerance is below the rounding
/// resolution of the foot-point equation for ellipses of about 1 km (8 unit roundoffs of terms of
/// size a^2 / s, scaled back, exceed it), so the fit fails closed with a numeric
/// `foot_point_not_converged` instead of returning a fit whose feet miss the tolerance. 300 m
/// still fits. (Proposed in the leaf's Open questions: a tolerance relative to the size.)
#[test]
fn req2_kilometre_ellipse_fails_closed() {
    let pi = core::f64::consts::PI;
    let ok = fit_synth(&synth(300.0, 120.0, 1.0, [0.0, 0.0], 2.0 * pi, 64), &EllipseOptions::default()).unwrap();
    assert!(ok.max_tangent_residual() <= FOOT_TOL_M);
    let r = fit_synth(&synth(1000.0, 400.0, 1.0, [0.0, 0.0], 2.0 * pi, 64), &EllipseOptions::default());
    assert_eq!(r, Err(FitError::Num(nerr("foot_point_not_converged"))));
}

/// REQ-KRN.OUT-004 / REQ-KRN.OUT.POL-006 (the `fid-filter` API-surface review of `fit_ellipse`):
/// the fit excludes, reweights and reorders nothing. Every input point gets exactly one residual,
/// in input order: residual `i` is the signed foot-point distance of input point `i` to the
/// reported plane ellipse (recomputed here from the input, the frame and the report).
#[test]
fn residuals_one_per_point_in_input_order() {
    for (c, f) in fits() {
        let pts = c.get("points").unwrap();
        let (p0, e1, e2) = projection_frame(&params(c)).unwrap();
        let e = f.ellipse();
        let (ct, st) = (e.angle().cos(), e.angle().sin());
        let res = &f.result().residuals;
        assert_eq!(res.len(), pts.len() / 3, "{}", c.name);
        for (i, p) in pts.chunks_exact(3).enumerate() {
            let w = sub([p[0], p[1], p[2]], p0);
            let (du, dv) = (dot(w, e1) - e.centre()[0], dot(w, e2) - e.centre()[1]);
            let (x, y) = (ct * du + st * dv, ct * dv - st * du);
            let ft = foot_point(e.a(), e.b(), x, y, 1e-9 * e.a()).unwrap();
            assert!(
                (ft.distance - res[i]).abs() <= 1e-12 * e.a(),
                "{} point {i}: {} vs {}",
                c.name,
                ft.distance,
                res[i]
            );
        }
    }
}
