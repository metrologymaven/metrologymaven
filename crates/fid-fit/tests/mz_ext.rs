//! Acceptance criteria of the spec nodes KRN.MZ.EXT.CONE, .PLAN, .ELL and .CURVE that need no command: planted
//! zones from `fixtures/fit/make_mz_ext_fixtures.py`, refusals, and random parts against a random walk with
//! distances of its own.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::result_large_err)]

use std::collections::BTreeMap;
use std::f64::consts::{FRAC_PI_2, PI, TAU};

use fid_fit::contract::{encode, Fit, FitError, FitParams, FittedFeature, Method, PointsView, Weights};
use fid_fit::ls_rect::Corner;
use fid_fit::ls_slot::SlotOptions;
use fid_fit::mz_cone::{fit_mz_cone, ConeMz, MzCone, MzConeOptions};
use fid_fit::mz_curve::{fit_mz_curve, Curve2dMz, CurveOptions, MzCurve, Nominal, Placement};
use fid_fit::mz_ell::{fit_mz_ellipse, EllipseMz, MzEllipse, MzEllipseOptions};
use fid_fit::mz_plan::{fit_mz_rectangle, fit_mz_slot, MzOutline, RectangleMz, SlotMz};
use fid_testkit::Sha256Hasher;

const CONES: &str = include_str!("../../../fixtures/fit/mz-cone-v1/cases.txt");
const OUTLINES: &str = include_str!("../../../fixtures/fit/mz-plan-v1/cases.txt");
const ELLIPSES: &str = include_str!("../../../fixtures/fit/mz-ell-v1/cases.txt");
const CURVES: &str = include_str!("../../../fixtures/fit/mz-curve-v1/cases.txt");
const REVIEW: &str = include_str!("../../../fixtures/fit/mz-review-v1/points.txt");
/// Largest difference of a width from the planted one, metres. The leaves ask for 1e-8 and 1e-9.
const TOL: f64 = 2e-15;
/// The same of a place, a length or an angle that the contacts fix.
const PLACE: f64 = 1e-12;

type Case = BTreeMap<String, String>;
type V3 = [f64; 3];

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

fn mz() -> FitParams {
    FitParams::new(Method::MinimumZone)
}

fn fixed(c: &Case) -> Option<f64> {
    c.get("fixed").map(|x| hex(x)[0])
}

fn cone(c: &Case) -> MzCone {
    let xyz = hex(&c["points"]);
    let options = MzConeOptions { fixed_half_angle: fixed(c), ..Default::default() };
    fit_mz_cone(&PointsView::new(&xyz, None).unwrap(), &mz(), &options, Some(6)).unwrap()
}

fn outline(c: &Case) -> MzOutline {
    let xyz = hex(&c["points"]);
    let pts = PointsView::new(&xyz, None).unwrap();
    if c["kind"] == "slot" {
        return fit_mz_slot(&pts, &mz(), &SlotOptions { width: fixed(c), ..Default::default() }).unwrap();
    }
    let corner = match c["corner"].as_str() {
        "sharp" => Corner::Sharp,
        "free" => Corner::Free,
        _ => Corner::Fixed(fixed(c).unwrap()),
    };
    fit_mz_rectangle(&pts, &mz(), corner).unwrap()
}

fn ellipse(c: &Case) -> MzEllipse {
    let xyz = hex(&c["points"]);
    fit_mz_ellipse(&PointsView::new(&xyz, None).unwrap(), &mz(), &MzEllipseOptions::default(), Some(8)).unwrap()
}

fn nominal(c: &Case) -> Nominal {
    let corners = hex(&c["nominal"]).chunks_exact(2).map(|p| [p[0], p[1]]).collect();
    Nominal { corners, closed: c["closed"] == "1" }
}

fn curve(c: &Case) -> MzCurve {
    let xyz = hex(&c["points"]);
    fit_mz_curve(&PointsView::new(&xyz, None).unwrap(), &mz(), &nominal(c), &CurveOptions::new(1e-3), Some(2)).unwrap()
}

fn close(name: &str, got: &[f64], want: &[f64], tol: f64) {
    assert_eq!(got.len(), want.len(), "{name}");
    for (k, (a, b)) in got.iter().zip(want).enumerate() {
        assert!((a - b).abs() <= tol, "{name} {k}: {a} {b} {:e}", a - b);
    }
}

fn labels(l: &[fid_solv::cert::RowLabel]) -> String {
    l.iter().map(|l| format!("{}:{}", l.point, l.side)).collect::<Vec<_>>().join(" ")
}

/// The width, the start and the contacts of a case.
fn common(c: &Case, width: f64, start: f64, contacts: &[fid_solv::cert::RowLabel], certified: bool, residuals: &[f64]) {
    let name = &c["case"];
    // An answer that the contacts do not fix alone may be wider by some 1e-9 of the width (`cheb` step 6).
    let room = if certified { TOL } else { TOL + 3e-9 * width };
    close(name, &[width], &hex(&c["width"]), room);
    assert!(width <= start + TOL, "{name}: the least-squares feature has {start}");
    let most = residuals.iter().fold(0.0, |a: f64, b| a.max(b.abs()));
    assert_eq!(width, 2.0 * most, "{name}");
    if c["full"] == "1" {
        assert_eq!(labels(contacts), c["contacts"], "{name}");
        assert!(certified, "{name}");
    }
}

fn sign(got: &[f64], want: &[f64]) -> f64 {
    got.iter().zip(want).map(|(a, b)| a * b).sum::<f64>().signum()
}

#[test]
fn planted_cones() {
    let mut full = 0;
    for c in cases(CONES) {
        let (m, name) = (cone(&c), &c["case"]);
        common(&c, m.width, m.start_width, &m.critical_points, m.certificate.is_some(), &m.residuals);
        assert!(!m.local_optimum_only && m.agreed == m.starts && m.starts == 8, "{name}");
        assert!(fixed(&c).is_none_or(|a| a == m.half_angle));
        if c["full"] == "0" {
            // Lobes: the least-squares cone of evenly spaced points is the planted one.
            assert!(m.critical_points.len() >= 6, "{name}");
        }
        let r = hex(&c["ref"]);
        close(name, &m.axis, &r[..3], PLACE);
        close(name, &[m.half_angle], &r[6..], PLACE);
        // The planted place on the axis.
        let w: V3 = std::array::from_fn(|k| r[3 + k] - m.point[k]);
        let along: f64 = (0..3).map(|k| w[k] * m.axis[k]).sum();
        for k in 0..3 {
            assert!((w[k] - along * m.axis[k]).abs() < PLACE, "{name}");
        }
        full += 1;
    }
    assert_eq!(full, 10);
}

#[test]
fn planted_outlines() {
    for c in cases(OUTLINES) {
        let (m, name) = (outline(&c), &c["case"]);
        common(&c, m.zone_width, m.start_width, &m.critical_points, m.certificate.is_some(), &m.residuals);
        assert!(!m.local_optimum_only && m.agreed == m.starts, "{name}");
        // Only the width of sharp corners has a proof.
        let sharp = c.get("corner").is_some_and(|x| x == "sharp");
        let open = m.zone_width - m.lower_bound;
        assert!(
            if sharp { (0.0..1e-8 * m.zone_width + 1e-14).contains(&open) } else { m.lower_bound == 0.0 },
            "{name}"
        );
        if c["full"] == "0" {
            continue;
        }
        let r = hex(&c["ref"]);
        close(name, &m.centre, &r[..2], PLACE);
        let d = [m.angle.cos(), m.angle.sin()];
        let s = sign(&d, &r[2..4]);
        close(name, &d.map(|x| s * x), &r[2..4], PLACE);
        let mut lengths = vec![m.length, m.width];
        lengths.extend(m.corner_radius);
        close(name, &lengths, &r[4..], PLACE);
    }
}

#[test]
fn planted_ellipses() {
    for c in cases(ELLIPSES) {
        let (m, name) = (ellipse(&c), &c["case"]);
        common(&c, m.width, m.start_width, &m.critical_points, m.certificate.is_some(), &m.residuals);
        assert!(!m.local_optimum_only && m.agreed == m.starts && m.starts == 8, "{name}");
        let r = hex(&c["ref"]);
        close(name, &m.centre, &r[..2], PLACE);
        let d = [m.angle.cos(), m.angle.sin()];
        let s = sign(&d, &r[2..4]);
        close(name, &d.map(|x| s * x), &r[2..4], 20.0 * PLACE);
        close(name, &[m.a, m.b], &r[4..], PLACE);
    }
}

/// AC-1 of the curve, and AC-2: the nominal where it is given.
#[test]
fn planted_curves() {
    for c in cases(CURVES) {
        let (m, name) = (curve(&c), &c["case"]);
        common(&c, m.width, m.start_width, &m.critical_points, m.certificate.is_some(), &m.residuals);
        assert!(!m.local_optimum_only && m.agreed == m.starts && m.starts == 8 && m.coverage > 0.9, "{name}");
        let r = hex(&c["ref"]);
        close(name, &m.shift, &r[..2], PLACE);
        close(name, &[m.turn], &r[2..], 20.0 * PLACE);
        // The placed corners are the turned and shifted ones, and one more where the curve is closed.
        let FittedFeature::Polyline { vertices } = &m.feature else { panic!() };
        let given = nominal(&c);
        assert_eq!(vertices.len(), given.corners.len() + usize::from(given.closed));
        let (sn, cs) = r[2].sin_cos();
        for (v, p) in given.corners.iter().zip(vertices) {
            let want = [cs * v[0] - sn * v[1] + r[0], sn * v[0] + cs * v[1] + r[1], 0.0];
            close(name, p, &want, PLACE);
        }
        let xyz = hex(&c["points"]);
        let fixed = CurveOptions { placement: Placement::Fixed, min_coverage: 0.0, ..CurveOptions::new(1e-3) };
        let m = fit_mz_curve(&PointsView::new(&xyz, None).unwrap(), &mz(), &given, &fixed, None).unwrap();
        assert!((m.shift, m.turn, m.starts) == ([0.0; 2], 0.0, 0) && m.certificate.is_none(), "{name}");
        let n = given.corners.len();
        let far = xyz.chunks_exact(3).fold(0.0, |far: f64, p| {
            let least = (0..n - usize::from(!given.closed)).fold(f64::INFINITY, |least: f64, i| {
                let (a, b) = (given.corners[i], given.corners[(i + 1) % n]);
                let d = [b[0] - a[0], b[1] - a[1]];
                let t = ((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / (d[0] * d[0] + d[1] * d[1]);
                let t = t.clamp(0.0, 1.0);
                least.min((p[0] - a[0] - t * d[0]).hypot(p[1] - a[1] - t * d[1]))
            });
            far.max(least)
        });
        assert!((m.width - 2.0 * far).abs() < 1e-15, "{name}: {} {far}", m.width);
    }
}

fn random(seed: u64) -> impl FnMut() -> f64 {
    let mut x = seed | 1;
    move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// Whether steps of random size about `x` make `f` less by more than a part `1e-7`: the least that a walk of
/// 20 000 steps finds.
fn walk(x: &[f64], scale: f64, u: &mut impl FnMut() -> f64, f: impl Fn(&[f64]) -> f64) -> f64 {
    let (mut at, mut best) = (x.to_vec(), f(x));
    for _ in 0..20_000 {
        let h = scale * 10f64.powf(-6.0 * u());
        let y: Vec<f64> = at.iter().map(|x| x + h * (2.0 * u() - 1.0)).collect();
        let v = f(&y);
        if v < best {
            (at, best) = (y, v);
        }
    }
    best
}

/// The largest distance from a cone, by the angle of a point seen from the apex.
fn cone_form(q: &[f64], x: &[f64]) -> f64 {
    let d = [x[3], x[4], 1.0];
    let n = (d[0] * d[0] + d[1] * d[1] + 1.0).sqrt();
    q.chunks_exact(3).fold(0.0, |m: f64, p| {
        let w = [p[0] - x[0], p[1] - x[1], p[2] - x[2]];
        let len = (w[0] * w[0] + w[1] * w[1] + w[2] * w[2]).sqrt();
        let c = (w[0] * d[0] + w[1] * d[1] + w[2] * d[2]) / n / len;
        m.max((len * (c.acos() - x[5]).sin()).abs())
    })
}

#[test]
fn a_walk_finds_no_better_cone() {
    let mut u = random(21);
    for k in 0..12 {
        let (al, form) = ((10.0 + 45.0 * u()).to_radians(), if k % 2 == 0 { 1e-5 } else { 3e-5 });
        let mut p = Vec::new();
        for _ in 0..60 + 10 * k {
            let (t, z) = (TAU * u(), 0.01 + 0.02 * u());
            let e = form * (u() - 0.5);
            let rho = z * al.tan() + e * al.cos();
            p.extend([rho * t.cos(), rho * t.sin(), z - e * al.sin()]);
        }
        let m = fit_mz_cone(&PointsView::new(&p, None).unwrap(), &mz(), &MzConeOptions::default(), None).unwrap();
        assert!(!m.local_optimum_only && m.certificate.is_some(), "{k}");
        let FittedFeature::Cone { apex, d, half_angle } = m.feature else { panic!() };
        let x = [apex[0], apex[1], apex[2], d[0] / d[2], d[1] / d[2], half_angle];
        let here = 2.0 * cone_form(&p, &x);
        assert!((here - m.width).abs() < 1e-14, "{k}: {here} {}", m.width);
        let best = 2.0 * walk(&x, form, &mut u, |x| cone_form(&p, x));
        assert!(best > m.width - 1e-14, "{k}: {best} {}", m.width);
    }
}

/// The distance from a rounded box in its own frame.
fn box_distance(x: f64, y: f64, p: f64, q: f64, r: f64) -> f64 {
    let (ex, ey) = (x.abs() - p, y.abs() - q);
    ex.max(0.0).hypot(ey.max(0.0)) + ex.max(ey).min(0.0) - r
}

/// `x` is the centre, the angle, the lengths `p`, `q` and `r`; the last `held` of them stay as they are.
fn outline_form(pts: &[f64], x: &[f64]) -> f64 {
    let (sn, cs) = x[2].sin_cos();
    if x[3] < 0.0 || x[4] < 0.0 || x[5] < 0.0 {
        return f64::INFINITY;
    }
    pts.chunks_exact(3).fold(0.0, |m: f64, p| {
        let (u, v) = (p[0] - x[0], p[1] - x[1]);
        m.max(box_distance(cs * u + sn * v, cs * v - sn * u, x[3], x[4], x[5]).abs())
    })
}

/// Points about a rounded box of half lengths `p`, `q` and radius `r`, by angle.
fn around((p, q, r): (f64, f64, f64), n: usize, form: f64, turn: f64, u: &mut impl FnMut() -> f64) -> Vec<f64> {
    let mut out = Vec::new();
    for i in 0..n {
        let a = TAU * (i as f64 + u()) / n as f64;
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..60 {
            let m = 0.5 * (lo + hi);
            if box_distance(m * a.cos(), m * a.sin(), p, q, r) < 0.0 {
                lo = m;
            } else {
                hi = m;
            }
        }
        let m = lo + form * (u() - 0.5);
        out.extend([m * (a + turn).cos(), m * (a + turn).sin(), 0.0]);
    }
    out
}

#[test]
fn a_walk_finds_no_better_outline() {
    let mut u = random(22);
    let (mut one, mut flagged) = (0, 0);
    for k in 0..40 {
        let form = if k % 8 < 4 { 1e-5 } else { 3e-4 };
        let kind = ["slot", "sharp", "fixed", "free"][k % 4];
        let (q0, r0) = match kind {
            "slot" => (0.0, 0.006),
            "sharp" => (0.008, 0.0),
            _ => (0.006, 0.005),
        };
        let p = around((0.02, q0, r0), 150, form, 3.0 * u(), &mut u);
        let pts = PointsView::new(&p, None).unwrap();
        let m = match kind {
            "slot" => fit_mz_slot(&pts, &mz(), &SlotOptions::default()),
            "sharp" => fit_mz_rectangle(&pts, &mz(), Corner::Sharp),
            "fixed" => fit_mz_rectangle(&pts, &mz(), Corner::Fixed(r0)),
            _ => fit_mz_rectangle(&pts, &mz(), Corner::Free),
        }
        .unwrap();
        one += u32::from(m.one_segment);
        flagged += u32::from(m.local_optimum_only);
        let r = m.corner_radius.unwrap_or(0.5 * m.width);
        let q = if kind == "slot" { 0.0 } else { 0.5 * m.width - r };
        let p0 = if kind == "slot" { 0.5 * m.length } else { 0.5 * m.length - r };
        let x = [m.centre[0], m.centre[1], m.angle, p0, q, r];
        let here = 2.0 * outline_form(&p, &x);
        assert!((here - m.zone_width).abs() < 1e-14, "{k}: {here} {}", m.zone_width);
        let best = 2.0
            * walk(&x, form, &mut u, |y| {
                let mut y = y.to_vec();
                match kind {
                    "slot" => y[4] = 0.0,
                    "sharp" | "fixed" => y[5] = r,
                    _ => {}
                }
                outline_form(&p, &y)
            });
        // Settling costs up to 2e-9 of the width.
        assert!(best > m.zone_width * (1.0 - 5e-9) - 1e-15, "{k} {kind}: {best} {}", m.zone_width);
        assert!(best >= m.lower_bound, "{k}");
        if kind == "sharp" {
            assert!(m.zone_width - m.lower_bound < 0.01 * m.zone_width, "{k}: {m:?}");
        }
    }
    assert!(one > 5 && flagged < 4, "{one} {flagged}");
}

#[test]
fn a_walk_finds_no_better_ellipse() {
    let mut u = random(23);
    for k in 0..12 {
        let (ratio, form) = (0.3 + 0.6 * u(), if k % 2 == 0 { 1e-5 } else { 1e-4 });
        let mut p = Vec::new();
        for _ in 0..40 + 10 * k {
            let t = TAU * u();
            let (nx, ny) = (ratio * t.cos(), t.sin());
            let e = form * (u() - 0.5) / nx.hypot(ny);
            p.extend([0.02 * t.cos() + e * nx, 0.02 * ratio * t.sin() + e * ny, 0.0]);
        }
        let m = fit_mz_ellipse(&PointsView::new(&p, None).unwrap(), &mz(), &MzEllipseOptions::default(), None).unwrap();
        assert!(!m.local_optimum_only && m.certificate.is_some(), "{k}");
        // The foot by bisection of the slope of the squared distance.
        let form_of = |x: &[f64]| {
            let (sn, cs) = x[2].sin_cos();
            p.chunks_exact(3).fold(0.0, |m: f64, q| {
                let (du, dv) = (q[0] - x[0], q[1] - x[1]);
                let (a, b) = ((cs * du + sn * dv).abs(), (cs * dv - sn * du).abs());
                let (mut lo, mut hi) = (0.0, FRAC_PI_2);
                for _ in 0..45 {
                    let t = 0.5 * (lo + hi);
                    let (s, c) = t.sin_cos();
                    if (x[3] * c - a) * -x[3] * s + (x[4] * s - b) * x[4] * c < 0.0 {
                        lo = t;
                    } else {
                        hi = t;
                    }
                }
                let (s, c) = (0.5 * (lo + hi)).sin_cos();
                m.max((x[3] * c - a).hypot(x[4] * s - b))
            })
        };
        let x = [m.centre[0], m.centre[1], m.angle, m.a, m.b];
        let here = 2.0 * form_of(&x);
        assert!((here - m.width).abs() < 1e-14, "{k}: {here} {}", m.width);
        let best = 2.0 * walk(&x, form, &mut u, form_of);
        assert!(best > m.width - 1e-14, "{k}: {best} {}", m.width);
    }
}

#[test]
fn refusals() {
    let mut u = random(24);
    let mut need = mz();
    // AC-2 of the cone: 45 degrees seen, 90 asked for.
    let mut p = Vec::new();
    for _ in 0..400 {
        let (t, z) = (PI / 4.0 * u(), 0.01 + 0.03 * u());
        let rho = 0.5 * z + 1e-7 * (u() - 0.5);
        p.extend([rho * t.cos(), rho * t.sin(), z]);
    }
    let pts = PointsView::new(&p, None).unwrap();
    need.thresholds.min_coverage = FRAC_PI_2;
    let e = fit_mz_cone(&pts, &need, &MzConeOptions::default(), None).unwrap_err();
    assert!(matches!(e, FitError::InsufficientCoverage { .. }), "{e}");
    need.thresholds.min_coverage = PI / 6.0;
    let m = fit_mz_cone(&pts, &need, &MzConeOptions::default(), None).unwrap();
    assert!((m.coverage - PI / 4.0).abs() < 0.03 && m.width <= 1.0001e-7, "{m:?}");

    // AC-2 of the ellipse: 60 degrees seen, 180 asked for.
    let arc: Vec<f64> = (0..200)
        .flat_map(|i| {
            let t = PI / 3.0 * f64::from(i) / 199.0;
            [0.02 * t.cos(), 0.01 * t.sin() + 1e-8 * u(), 0.0]
        })
        .collect();
    let arc = PointsView::new(&arc, None).unwrap();
    need.thresholds.min_coverage = PI;
    let e = fit_mz_ellipse(&arc, &need, &MzEllipseOptions::default(), None).unwrap_err();
    assert!(matches!(e, FitError::InsufficientCoverage { .. }), "{e}");
    // A circle has no axes.
    let ring: Vec<f64> =
        (0..90).flat_map(|i| [0.02 * (f64::from(i) * 0.07).cos(), 0.02 * (f64::from(i) * 0.07).sin(), 0.0]).collect();
    let ring = PointsView::new(&ring, None).unwrap();
    let e = fit_mz_ellipse(&ring, &mz(), &MzEllipseOptions::default(), None).unwrap_err();
    assert!(matches!(e, FitError::IllConditionedMeasure { measure: "axis_ratio", .. }), "{e}");

    // AC-2 of the outlines: nothing on the right side (segment 1 of a rectangle with sharp corners).
    let sides = around((0.02, 0.008, 0.0), 200, 1e-6, 0.0, &mut u);
    let open: Vec<f64> = sides.chunks_exact(3).filter(|p| p[0] < 0.0199).flatten().copied().collect();
    let open = PointsView::new(&open, None).unwrap();
    let e = fit_mz_rectangle(&open, &mz(), Corner::Sharp).unwrap_err();
    assert!(matches!(e, FitError::UnderSampled { .. }), "{e}");

    // AC-3 of the curve: a tenth of the wing, half of it asked for.
    let all = cases(CURVES);
    let (xyz, given) = (hex(&all[0]["points"]), nominal(&all[0]));
    let some = PointsView::new(&xyz, None).unwrap();
    let near = CurveOptions { placement: Placement::Fixed, ..CurveOptions::new(2e-4) };
    let tenth: Vec<f64> = given.corners[36..45]
        .windows(2)
        .flat_map(|w| {
            (0..20).flat_map(|k| {
                let t = f64::from(k) / 19.0;
                [w[0][0] + t * (w[1][0] - w[0][0]), w[0][1] + t * (w[1][1] - w[0][1]), 0.0]
            })
        })
        .collect();
    for options in [near, CurveOptions::new(2e-4)] {
        let e = fit_mz_curve(&PointsView::new(&tenth, None).unwrap(), &mz(), &given, &options, None).unwrap_err();
        assert!(matches!(e, FitError::InsufficientCoverage { coverage, .. } if coverage < 0.2), "{e}");
    }
    for (options, field) in [
        (CurveOptions::new(0.0), "curve.gate"),
        (CurveOptions { min_coverage: 1.5, ..near }, "curve.min_coverage"),
        (CurveOptions { starts: 256, ..near }, "curve.starts"),
    ] {
        let e = fit_mz_curve(&some, &mz(), &given, &options, None).unwrap_err();
        assert_eq!(e, FitError::InvalidParams { field });
    }
    // The parameters.
    let ls = FitParams::new(Method::LeastSquares);
    let mut weights = mz();
    weights.weights = Weights::PerPoint(vec![1.0; 400]);
    for params in [&ls, &weights] {
        assert!(fit_mz_cone(&pts, params, &MzConeOptions::default(), None).is_err());
        assert!(fit_mz_ellipse(&pts, params, &MzEllipseOptions::default(), None).is_err());
        assert!(fit_mz_slot(&pts, params, &SlotOptions::default()).is_err());
        assert!(fit_mz_rectangle(&pts, params, Corner::Sharp).is_err());
    }
    let many = MzConeOptions { starts: 1000, ..Default::default() };
    assert_eq!(fit_mz_cone(&pts, &mz(), &many, None).unwrap_err(), FitError::InvalidParams { field: "cone.starts" });
}

fn review(key: &str) -> Vec<f64> {
    let line = REVIEW.lines().find_map(|l| l.strip_prefix(key)).unwrap();
    line.split_whitespace().map(|x| x.parse().unwrap()).collect()
}

/// Every contact is at the limit of the zone, on its side.
fn touches(name: &str, m: &MzOutline) {
    assert!(!m.critical_points.is_empty(), "{name}");
    for l in &m.critical_points {
        let e = m.residuals[l.point as usize] * if l.side == 0 { 1.0 } else { -1.0 };
        assert!(e >= 0.5 * m.zone_width * (1.0 - 1.1e-6), "{name}: {l:?} {e} {}", m.zone_width);
    }
}

/// Outlines of the review: one for which the conic solver fails, and two whose programs gave weight to points
/// inside the zone.
#[test]
fn contacts_touch() {
    for key in ["program", "contact"] {
        let xyz = review(key);
        let m = fit_mz_rectangle(&PointsView::new(&xyz, None).unwrap(), &mz(), Corner::Sharp).unwrap();
        assert!(m.zone_width - m.lower_bound < 0.01 * m.zone_width || m.local_optimum_only, "{key}: {m:?}");
        touches(key, &m);
    }
    let given = review("fixed");
    let pts = PointsView::new(&given[1..], None).unwrap();
    touches("fixed", &fit_mz_rectangle(&pts, &mz(), Corner::Fixed(given[0])).unwrap());
    let mut u = random(26);
    for k in 0..150 {
        let p = around((0.02, 0.008, 0.0), 40 + k, 10f64.powf(-5.0 - 2.0 * u()), 3.0 * u(), &mut u);
        let m = fit_mz_rectangle(&PointsView::new(&p, None).unwrap(), &mz(), Corner::Sharp).unwrap();
        touches("random", &m);
        assert!(m.zone_width - m.lower_bound < 0.01 * m.zone_width);
    }
}

/// A nominal that is nearly the same after a quarter turn: the place of the least squares is not the one with
/// the narrowest zone (review of e023eaa9), which every place has to be asked for.
#[test]
fn nearly_symmetric_curves() {
    let square = |w: f64| Nominal { corners: vec![[-1.0, -w], [1.0, -w], [1.0, w], [-1.0, w]], closed: true };
    let mut p = Vec::new();
    for i in 0..80 {
        let t = -0.95 + 1.9 * f64::from(i / 4) / 19.0;
        let (x, y) = if (i / 4) % 10 == 5 { (0.999, 1.0) } else { (0.9996, 0.9994) };
        p.extend(match i % 4 {
            0 => [x, t, 0.0],
            1 => [-x, t, 0.0],
            2 => [t, y, 0.0],
            _ => [t, -y, 0.0],
        });
    }
    let pts = PointsView::new(&p, None).unwrap();
    let options = CurveOptions::new(0.1);
    let m = fit_mz_curve(&pts, &mz(), &square(0.999), &options, None).unwrap();
    assert!((m.width - 1.2e-3).abs() < 1e-9 && m.places >= 2, "{m:?}");
    assert!((m.turn.sin().abs() - 1.0).abs() < 1e-3, "{}", m.turn);
    let c = review("corners");
    let nominal = Nominal { corners: c.chunks_exact(2).map(|c| [c[0], c[1]]).collect(), closed: true };
    let options = CurveOptions::new(0.4);
    let xyz = review("square");
    let m = fit_mz_curve(&PointsView::new(&xyz, None).unwrap(), &mz(), &nominal, &options, None).unwrap();
    assert!(m.width < 8.4835e-4, "{}", m.width);

    // Random ones: no walk from any of the four quarters finds less.
    let mut u = random(27);
    for k in 0..12 {
        let (w, form) = (1.0 - 1e-3 * u(), 1e-3);
        let turn = 6.0 * u();
        let p = around((1.0, w, 0.0), 80, form, turn, &mut u);
        let nominal = square(w);
        let m = fit_mz_curve(&PointsView::new(&p, None).unwrap(), &mz(), &nominal, &options, None).unwrap();
        let form_of = |x: &[f64]| outline_form(&p, &[x[0], x[1], x[2], 1.0, w, 0.0]);
        let mut least = f64::INFINITY;
        for quarter in 0..4 {
            let x = [m.shift[0], m.shift[1], m.turn + FRAC_PI_2 * f64::from(quarter)];
            least = least.min(2.0 * walk(&x, form, &mut u, form_of));
        }
        assert!(least > m.width * (1.0 - 1e-6), "{k}: {least} {}", m.width);
    }
}

/// 24 equal lobes, and one small bump that tells them apart: more places are nearly as good than are
/// searched. The best of them is searched, wherever the part lies, and the fit says that others were not.
#[test]
fn more_places_than_are_searched() {
    let r = |a: f64| 1.0 + 0.03 * (24.0 * a).cos() + 0.006 * (0.5 + 0.5 * a.cos()).powi(20);
    let nominal = Nominal {
        corners: (0..720).map(|i| TAU * f64::from(i) / 720.0).map(|a| [r(a) * a.cos(), r(a) * a.sin()]).collect(),
        closed: true,
    };
    let options = CurveOptions { starts: 3, ..CurveOptions::new(0.1) };
    for k in 0..24 {
        let turn = TAU * f64::from(k) / 24.0 + 0.01;
        let p: Vec<f64> = (0..400)
            .flat_map(|i| {
                let a = f64::from(i) * 2.399_963_229_728_653;
                let r = r(a) + 0.001 * (f64::from(i) * 1.7).sin();
                [r * (a + turn).cos(), r * (a + turn).sin(), 0.0]
            })
            .collect();
        let m = fit_mz_curve(&PointsView::new(&p, None).unwrap(), &mz(), &nominal, &options, None).unwrap();
        assert!((0.5 * (m.turn - turn)).sin().abs() < 2e-3, "{k}: {} instead of {turn}", m.turn);
        // The form is 0.002 wide, and the corners cut each lobe by up to 0.00016. A wrong place gives 0.007.
        assert!(m.width < 0.0024, "{k}: {}", m.width);
        assert_eq!(m.places, 12, "{k}");
        assert!(m.left_out > 0 && m.local_optimum_only, "{k}: {}", m.left_out);
    }
}

/// Nearly round cams with lobes of some micrometres, turned by more and by less than a step of the scan: the zone is
/// that at the planted place or narrower, or the fit says that it may not be.
#[test]
fn nearly_round_cams() {
    let (n, count) = (720usize, 100usize);
    let mut marked = 0;
    for (lobes, e) in [(4.0, 3e-6), (3.0, 1e-5), (3.0, 3e-5), (2.0, 1e-4)] {
        let corners: Vec<[f64; 2]> = (0..n)
            .map(|i| TAU * i as f64 / n as f64)
            .map(|a| (a, 0.05 + e * (lobes * a).cos() + 0.3 * e * a.sin()))
            .map(|(a, r)| [r * a.cos(), r * a.sin()])
            .collect();
        for turn in [0.0f64, 0.01, 0.1, 1.0] {
            let form = |j: usize| 0.03 * e * ((j * j) as f64).sin();
            let p: Vec<f64> = (0..count)
                .flat_map(|j| {
                    let t = (j as f64 + 0.37) * n as f64 / count as f64;
                    let (i, part) = (t as usize, t.fract());
                    let (a, b) = (corners[i % n], corners[(i + 1) % n]);
                    let at = TAU * t / n as f64;
                    let x = a[0] + part * (b[0] - a[0]) + form(j) * at.cos();
                    let y = a[1] + part * (b[1] - a[1]) + form(j) * at.sin();
                    [turn.cos() * x - turn.sin() * y, turn.sin() * x + turn.cos() * y, 0.0]
                })
                .collect();
            let planted = 2.0 * (0..count).map(|j| form(j).abs()).fold(0.0, f64::max);
            let nominal = Nominal { corners: corners.clone(), closed: true };
            let pts = PointsView::new(&p, None).unwrap();
            let m = fit_mz_curve(&pts, &mz(), &nominal, &CurveOptions::new(3e-3), None).unwrap();
            assert!(m.width <= planted * (1.0 + 1e-3), "{lobes} {e} {turn}: {:e} {planted:e}", m.width);
            marked += usize::from(m.local_optimum_only);
        }
    }
    assert!((1..16).contains(&marked), "{marked}");
}

/// Straight edges with a groove, measured in part and beside their place: the slide is searched. The zone is the planted
/// one, or the fit says that it may not be.
#[test]
fn edges_with_a_groove() {
    let mut marked = 0;
    for (deep, wide) in [(2e-5, 1e-3), (1e-4, 3e-3)] {
        let c = [[-0.05, 0.0], [0.015, 0.0], [0.015, -deep], [0.015 + wide, -deep], [0.015 + wide, 0.0], [0.05, 0.0]];
        let nominal = Nominal { corners: c.to_vec(), closed: false };
        let mut at = vec![0.0];
        for w in c.windows(2) {
            at.push(at[at.len() - 1] + (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]));
        }
        for (part, off) in [(1.0, 0.003), (0.8, 0.002), (0.8, 0.02)] {
            let p: Vec<f64> = (0..100)
                .flat_map(|j| {
                    let s = part * (f64::from(j) + 0.5) / 100.0 * at[5];
                    let i = at.partition_point(|x| *x <= s) - 1;
                    let (a, b, l) = (c[i], c[i + 1], at[i + 1] - at[i]);
                    let (t, e) = ((s - at[i]) / l, 1e-7 * f64::from(j * j + 1).sin());
                    let d = [(b[0] - a[0]) / l, (b[1] - a[1]) / l];
                    [a[0] + t * l * d[0] - e * d[1] + off, a[1] + t * l * d[1] + e * d[0], 0.0]
                })
                .collect();
            let pts = PointsView::new(&p, None).unwrap();
            let m = fit_mz_curve(&pts, &mz(), &nominal, &CurveOptions::new(5e-3), None).unwrap();
            assert!(m.width < 2.1e-7 || m.local_optimum_only, "{deep} {part} {off}: {:e}", m.width);
            marked += usize::from(m.width >= 2.1e-7);
        }
    }
    assert!(marked <= 1, "{marked}");
}

/// Curves that move along themselves have a zone and no place; and a gate that is wide by mistake.
#[test]
fn curves_with_play() {
    let mut u = random(28);
    for corners in [180, 360, 720] {
        let round = Nominal {
            corners: (0..corners)
                .map(|i| {
                    let a = TAU * f64::from(i) / f64::from(corners);
                    [a.cos(), a.sin()]
                })
                .collect(),
            closed: true,
        };
        for (n, form) in [(90, 1e-3), (90, 1e-5), (900, 1e-4)] {
            let p: Vec<f64> = (0..n)
                .flat_map(|_| {
                    let (a, r) = (TAU * u(), 1.0 + form * (u() - 0.5));
                    [r * a.cos(), r * a.sin(), 0.0]
                })
                .collect();
            let (pts, options) = (PointsView::new(&p, None).unwrap(), CurveOptions::new(0.2));
            let m = fit_mz_curve(&pts, &mz(), &round, &options, None).unwrap();
            assert!(m.loose, "{corners} {n} {form}");
            // The band about a circle of radius 1, from walks of its centre; the corners cut this much off.
            let cut = 2.0 * (1.0 - (0.5 * TAU / f64::from(corners)).cos());
            let far = |x: &[f64]| {
                p.chunks_exact(3).map(|p| ((p[0] - x[0]).hypot(p[1] - x[1]) - 1.0).abs()).fold(0.0, f64::max)
            };
            let least = 2.0 * walk(&[0.0, 0.0], form, &mut u, far);
            assert!((m.width - least).abs() <= cut + 1e-3 * least, "{corners} {n} {form}: {:e} {least:e}", m.width);
            // A result that cannot say that the place is loose is not given.
            let e = Curve2dMz { nominal: round.clone(), options }.fit(&pts, &mz(), None).unwrap_err();
            assert!(matches!(e, FitError::IllConditionedMeasure { measure: "play", .. }), "{e}");
        }
    }
    // A cam whose lift is a hundredth of its radius is held, by its form alone.
    let cam = |a: f64| 1.0 + 0.01 * (0.5 + 0.5 * a.cos()).powi(3);
    let at = |a: f64| [cam(a) * a.cos(), cam(a) * a.sin()];
    let nominal = Nominal { corners: (0..720).map(|i| at(TAU * f64::from(i) / 720.0)).collect(), closed: true };
    let p: Vec<f64> = (0..400)
        .flat_map(|_| {
            let (a, e) = (TAU * u(), 1.0 + 1e-5 * (u() - 0.5));
            let [x, y] = at(a).map(|x| e * x);
            [x * 0.3f64.cos() - y * 0.3f64.sin(), x * 0.3f64.sin() + y * 0.3f64.cos(), 0.0]
        })
        .collect();
    let m = fit_mz_curve(&PointsView::new(&p, None).unwrap(), &mz(), &nominal, &CurveOptions::new(0.1), None).unwrap();
    // The corners cut 1e-5 off the round.
    assert!(!m.loose && (m.turn - 0.3).abs() < 1e-3 && m.width < 4e-5, "{} {}", m.turn, m.width);
    let line = Nominal { corners: vec![[0.0, 0.0], [1.0, 0.0]], closed: false };
    let p: Vec<f64> = (0..50).flat_map(|i| [0.1 + 0.016 * f64::from(i), 1e-4 * u(), 0.0]).collect();
    let m = fit_mz_curve(&PointsView::new(&p, None).unwrap(), &mz(), &line, &CurveOptions::new(0.1), None).unwrap();
    // The narrowest strip has two of the points on one side.
    let mut least = f64::INFINITY;
    for a in p.chunks_exact(3) {
        for b in p.chunks_exact(3).filter(|b| b[0] > a[0]) {
            let l = (b[0] - a[0]).hypot(b[1] - a[1]);
            let d = p.chunks_exact(3).map(|p| ((b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])) / l);
            let (low, high) = d.fold((0.0f64, 0.0f64), |(l, h), d| (l.min(d), h.max(d)));
            least = least.min(high - low);
        }
    }
    assert!(m.loose && (m.width - least).abs() < 1e-12, "{} {least}", m.width);

    let (sides, n) = (5000, 2000);
    let oval = |a: f64| [a.cos(), 0.5 * a.sin()];
    let corners = (0..sides).map(|i| oval(TAU * f64::from(i) / f64::from(sides))).collect();
    let p: Vec<f64> = (0..n).flat_map(|_| oval(TAU * u())).collect::<Vec<_>>();
    let p: Vec<f64> = p.chunks_exact(2).flat_map(|p| [p[0], p[1], 0.0]).collect();
    let fixed = CurveOptions { placement: Placement::Fixed, ..CurveOptions::new(1000.0) };
    let t = std::time::Instant::now();
    let nominal = Nominal { corners, closed: true };
    let m = fit_mz_curve(&PointsView::new(&p, None).unwrap(), &mz(), &nominal, &fixed, None).unwrap();
    assert!((m.coverage - 1.0).abs() < 1e-12 && t.elapsed().as_secs() < 20, "{} {:?}", m.coverage, t.elapsed());
}

/// Exact shapes, for which the zone is a matter of rounding.
#[test]
fn perfect_shapes() {
    let mut p = Vec::new();
    for i in 0..60 {
        let (t, z) = (0.61 * f64::from(i), 0.01 + 5e-4 * f64::from(i));
        p.extend([0.5 * z * t.cos(), 0.5 * z * t.sin(), z]);
    }
    let r = ConeMz.fit(&PointsView::new(&p, None).unwrap(), &mz(), None).unwrap();
    assert!(r.certificate.is_none() && r.stats.max - r.stats.min < 1e-15);
    let side = |t: f64| if t < 0.5 { [t * 0.04 - 0.01, -0.005, 0.0] } else { [0.03 - (t - 0.5) * 0.04, 0.005, 0.0] };
    let mut p: Vec<f64> = (0..40).flat_map(|i| side(f64::from(i) / 40.0 + 0.01)).collect();
    p.extend((1..9).flat_map(|i| [-0.01, 0.00111 * f64::from(i) - 0.005, 0.0]));
    p.extend((1..9).flat_map(|i| [0.0092 + 0.0008, 0.00111 * f64::from(i) - 0.005, 0.0]));
    let r = RectangleMz { corner: Corner::Sharp }.fit(&PointsView::new(&p, None).unwrap(), &mz(), None);
    assert!(r.is_err() || r.unwrap().stats.max < 1e-15);
}

/// The same bits on every target: x86-64, ARM64 and wasm32 run this.
#[test]
fn output_bits() {
    let digest = |text: &str| {
        let mut h = Sha256Hasher::new();
        for c in cases(text) {
            let xyz = hex(&c["points"]);
            let pts = PointsView::new(&xyz, None).unwrap();
            let r = match c["kind"].as_str() {
                "cone" => fid_fit::mz_cone::to_fit_result(cone(&c)),
                "ellipse" => EllipseMz.fit(&pts, &mz(), Some(8)),
                "slot" => {
                    let options = SlotOptions { width: fixed(&c), ..Default::default() };
                    SlotMz { options }.fit(&pts, &mz(), None)
                }
                "curve" => {
                    Curve2dMz { nominal: nominal(&c), options: CurveOptions::new(1e-3) }.fit(&pts, &mz(), Some(2))
                }
                _ => fid_fit::mz_plan::to_fit_result(outline(&c)),
            };
            h.update(&encode(&r.unwrap()).unwrap());
        }
        h.finish().to_string()
    };
    let got = [CONES, OUTLINES, ELLIPSES, CURVES].map(digest);
    assert_eq!(got, PINS);
}

const PINS: [&str; 4] = [
    "sha256:895c0e8c78b7610f479c022a1d8d1b2f8f743067f8fc70ad6026a3c3e7ac4b10",
    "sha256:3c1c499636b44f176e788bc1bf6c08ac1d7cf651dac7977e0651c748cdbca309",
    "sha256:fa5f6a6b26def8c9d4169599cc804f7dced6dd32039efb2736ef30794787f84d",
    "sha256:018eb38cb7dd5f4f82328120191583c1ddb00b890525dfa4b26681d79ed4f350",
];

/// `cargo test --release -p fid-fit --test mz_ext -- --ignored --nocapture`
#[test]
#[ignore]
fn time() {
    let mut u = random(25);
    for n in [1_000, 10_000, 50_000] {
        let mut cone = Vec::new();
        let mut oval = Vec::new();
        for _ in 0..n {
            let (t, z, e) = (TAU * u(), 0.01 + 0.02 * u(), 1e-5 * (u() - 0.5));
            cone.extend([(0.5 * z + e) * t.cos(), (0.5 * z + e) * t.sin(), z]);
            oval.extend([(0.02 + e) * t.cos(), 0.01 * t.sin(), 0.0]);
        }
        let slot = around((0.02, 0.0, 0.006), n, 1e-5, 0.3, &mut u);
        let sharp = around((0.02, 0.008, 0.0), n, 1e-5, 0.3, &mut u);
        let round = around((0.02, 0.006, 0.004), n, 1e-5, 0.3, &mut u);
        let clock = |name: &str, p: &[f64], f: &dyn Fn(&PointsView<'_>) -> u32| {
            let t = std::time::Instant::now();
            let programs = f(&PointsView::new(p, None).unwrap());
            eprintln!("{n} {name}: {:?}, {programs} programs", t.elapsed());
        };
        let ls = FitParams::new(Method::LeastSquares);
        let start =
            |p: &PointsView<'_>| fid_fit::ls_cone::fit_cone(p, &ls, &Default::default(), None).unwrap().best_index;
        clock("cone, the start alone", &cone, &start);
        clock("cone", &cone, &|p| fit_mz_cone(p, &mz(), &MzConeOptions::default(), None).unwrap().iterations);
        clock("ellipse", &oval, &|p| fit_mz_ellipse(p, &mz(), &MzEllipseOptions::default(), None).unwrap().iterations);
        clock("slot", &slot, &|p| fit_mz_slot(p, &mz(), &SlotOptions::default()).unwrap().iterations);
        clock("sharp", &sharp, &|p| fit_mz_rectangle(p, &mz(), Corner::Sharp).unwrap().iterations);
        // A cam of 2000 corners.
        let cam = |a: f64| 0.02 + 0.003 * a.cos() + 0.001 * (2.0 * a).sin();
        let corners: Vec<[f64; 2]> = (0..2000)
            .map(|i| {
                let a = TAU * f64::from(i) / 2000.0;
                [cam(a) * a.cos(), cam(a) * a.sin()]
            })
            .collect();
        let near: Vec<f64> = (0..n)
            .flat_map(|_| {
                let a = TAU * u();
                let r = cam(a) + 1e-5 * (u() - 0.5);
                [r * (a + 0.02).cos() + 1e-3, r * (a + 0.02).sin(), 0.0]
            })
            .collect();
        let nominal = Nominal { corners, closed: true };
        let options = CurveOptions::new(1e-3);
        clock("curve", &near, &|p| fit_mz_curve(p, &mz(), &nominal, &options, None).unwrap().iterations);
        clock("free", &round, &|p| fit_mz_rectangle(p, &mz(), Corner::Free).unwrap().iterations);
    }
}
