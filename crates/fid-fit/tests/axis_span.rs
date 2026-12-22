//! `REQ-KRN.ENV.MIC.CYL-006` and `REQ-KRN.ENV.MCC.CYL-006`: the bounds on the axis against a search that
//! knows nothing of them. The search walks through the axes that are within the gap, tells them apart by plain
//! distances of points from lines, and looks for the largest shift and tilt it can reach.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::result_large_err)]

use fid_fit::axis_span::{mcc_axis_span, mic_axis_span, AxisBound, AxisSpan};
use fid_fit::contract::{Constraint, FitError, FitParams, FittedFeature, Method, PointsView, V3};
use fid_fit::mcc_cyl::{fit_mcc_cylinder, MccCylinder};
use fid_fit::mic_cirsph::MicParams;
use fid_fit::mic_cyl::{fit_mic_cylinder, MicCylinder};
use fid_fit::mic_tr::DIRS2;
use std::f64::consts::TAU;

struct Rng(u64);

impl Rng {
    fn unit(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }
    fn sym(&mut self) -> f64 {
        2.0 * self.unit() - 1.0
    }
}

fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn norm(a: V3) -> f64 {
    dot(a, a).sqrt()
}
fn add(a: V3, k: f64, b: V3) -> V3 {
    [a[0] + k * b[0], a[1] + k * b[1], a[2] + k * b[2]]
}
fn unit(a: V3) -> V3 {
    a.map(|x| x / norm(a))
}

/// Points on `n` rings and angles of a bore or shaft of the radius `r` (metres), the length `len`, tilted, with
/// the form `form(angle, z in 0..1, rng)` on top of the radius.
fn part(rings: usize, per: usize, r: f64, len: f64, form: impl Fn(f64, f64, &mut Rng) -> f64) -> Vec<f64> {
    let d = unit([0.2, -0.3, 1.0]);
    let e1 = unit(cross([0.0, 1.0, 0.0], d));
    let e2 = cross(d, e1);
    let mut rng = Rng(77);
    let mut xyz = Vec::new();
    for k in 0..rings {
        let z = k as f64 / (rings - 1) as f64;
        for j in 0..per {
            let t = core::f64::consts::TAU * (j as f64 + 0.37 * k as f64) / per as f64;
            let rho = r + form(t, z, &mut rng);
            let p = add(add(add([0.1, 0.05, -0.02], len * z, d), rho * t.cos(), e1), rho * t.sin(), e2);
            xyz.extend(p);
        }
    }
    xyz
}

/// What the walk needs of the set.
struct Truth<'a> {
    xyz: &'a [f64],
    p: V3,
    d: V3,
    inner: bool,
    level: f64,
    parallel: bool,
    /// Start axis, half length and inradius of the region.
    region: Option<(V3, V3, f64)>,
}

impl Truth<'_> {
    fn holds(&self, a: V3, b: V3) -> bool {
        let u = unit(add(b, -1.0, a));
        let ok = |x: &[f64]| {
            let rho = norm(cross(add([x[0], x[1], x[2]], -1.0, a), u));
            if self.inner {
                rho >= self.level
            } else {
                rho <= self.level
            }
        };
        if let Some((c, t, inradius)) = self.region {
            // The crossings of the planes through the first and the last point along the start axis.
            let e1 = unit(if t[0].abs() < 0.9 { cross(t, [1.0, 0.0, 0.0]) } else { cross(t, [0.0, 1.0, 0.0]) });
            let e2 = cross(t, e1);
            let z = self.xyz.chunks_exact(3).map(|x| dot(add([x[0], x[1], x[2]], -1.0, c), t));
            let (lo, hi) = z.fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), z| (l.min(z), h.max(z)));
            for z in [lo, hi] {
                let w = add(a, (z - dot(add(a, -1.0, c), t)) / dot(u, t), u);
                let w = add(w, -1.0, c);
                // The circle in the polygon: a part of the region.
                if norm([dot(w, e1), dot(w, e2), 0.0]) > inradius {
                    return false;
                }
            }
        }
        self.xyz.chunks_exact(3).all(ok)
    }

    /// The largest shift over `lo..hi` along the axis and the largest tilt that the walk finds.
    fn walk(&self, lo: f64, hi: f64, ends: (f64, f64), tilt: bool, seed: u64) -> f64 {
        let e1 =
            unit(if self.d[0].abs() < 0.9 { cross(self.d, [1.0, 0.0, 0.0]) } else { cross(self.d, [0.0, 1.0, 0.0]) });
        let e2 = cross(self.d, e1);
        let (za, zb) = ends;
        let at = |u: &[f64; 4]| {
            let a = add(add(add(self.p, za, self.d), u[0], e1), u[1], e2);
            let b = add(add(add(self.p, zb, self.d), u[2], e1), u[3], e2);
            (a, b)
        };
        if self.parallel {
            // In the plane: how far along each of 3600 rays.
            let far = |k: u32| {
                let t = core::f64::consts::TAU * f64::from(k) / 3600.0;
                let (mut lo, mut hi) = (0.0, self.level);
                for _ in 0..60 {
                    let m = 0.5 * (lo + hi);
                    let (x, y) = (m * t.cos(), m * t.sin());
                    let (a, b) = at(&[x, y, x, y]);
                    if self.holds(a, b) {
                        lo = m;
                    } else {
                        hi = m;
                    }
                }
                lo
            };
            return (0..3600).map(far).fold(0.0, f64::max);
        }
        let score = |u: &[f64; 4], w: &[f64; 2]| {
            let e = |z: f64| {
                let s = (z - za) / (zb - za);
                [(1.0 - s) * u[0] + s * u[2], (1.0 - s) * u[1] + s * u[3]]
            };
            if tilt {
                return ((u[2] - u[0]) * w[0] + (u[3] - u[1]) * w[1]) / (zb - za);
            }
            let (p, q) = (e(lo), e(hi));
            (p[0] * w[0] + p[1] * w[1]).max(q[0] * w[0] + q[1] * w[1])
        };
        // The same without a direction.
        let whole = |u: &[f64; 4]| {
            let e = |z: f64| {
                let s = (z - za) / (zb - za);
                ((1.0 - s) * u[0] + s * u[2]).hypot((1.0 - s) * u[1] + s * u[3])
            };
            if tilt {
                (u[2] - u[0]).hypot(u[3] - u[1]) / (zb - za)
            } else {
                e(lo).max(e(hi))
            }
        };
        // Along random lines to where the set ends, then to a place on that line ever nearer to the better
        // end. Half of the lines are along the difference of two places seen, as long sets need.
        let mut best: f64 = 0.0;
        let mut rng = Rng(seed);
        for w in DIRS2.iter().step_by(4) {
            let (mut u, mut seen) = ([0.0; 4], vec![[0.0; 4]]);
            let (mut most, mut top): (f64, [f64; 4]) = (0.0, [0.0; 4]);
            for k in 0..500 {
                let mut v = [rng.sym(), rng.sym(), rng.sym(), rng.sym()];
                let pick = |rng: &mut Rng| seen[(rng.unit() * seen.len() as f64) as usize];
                if k % 2 == 1 {
                    let (a, b) = (pick(&mut rng), pick(&mut rng));
                    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]];
                    let n = d.iter().map(|x| x * x).sum::<f64>().sqrt();
                    if n > 0.0 {
                        v = d.map(|x| x / n);
                    }
                }
                if score(&v, w) < 0.0 && !(tilt && k % 4 == 0) {
                    v = v.map(|x| -x);
                }
                let along = |t: f64| [u[0] + t * v[0], u[1] + t * v[1], u[2] + t * v[2], u[3] + t * v[3]];
                let inside = |t: f64| {
                    let (a, b) = at(&along(t));
                    self.holds(a, b)
                };
                // Out until it ends, then back.
                let mut hi = 1e-13;
                while inside(hi) && hi < 1.0 {
                    hi *= 4.0;
                }
                let mut lo = 0.0;
                for _ in 0..22 {
                    let m = 0.5 * (lo + hi);
                    if inside(m) {
                        lo = m;
                    } else {
                        hi = m;
                    }
                }
                let end = score(&along(lo), w);
                if end > most {
                    (most, top) = (end, along(lo));
                }
                let t = lo * (1.0 - rng.unit() * (1.0 - k as f64 / 500.0).powi(3));
                let to = along(t);
                if score(&to, w) >= score(&u, w) - 0.1 * most * (1.0 - k as f64 / 500.0) && inside(t) {
                    u = to;
                    seen.push(to);
                    if seen.len() > 40 {
                        seen.remove(0);
                    }
                }
            }
            // From there by small steps of any direction, most along those that helped.
            let (mut s, mut step, mut last) = (whole(&top), 0.1, [0.0; 4]);
            for _ in 0..4000 {
                let size = step * top.iter().fold(0.0, |m: f64, x| m.max(x.abs()));
                let k = if rng.unit() < 0.3 { 1.0 + rng.unit() } else { 0.0 };
                let to: [f64; 4] = core::array::from_fn(|j| top[j] + size * rng.sym() + k * last[j]);
                let (a, b) = at(&to);
                let t = whole(&to);
                if t > s && self.holds(a, b) {
                    last = core::array::from_fn(|j| to[j] - top[j]);
                    (top, s, step) = (to, t, (1.5 * step).min(0.3));
                } else {
                    step *= 0.97;
                    if step < 1e-5 {
                        step = 0.1;
                    }
                }
            }
            best = best.max(s);
        }
        best
    }
}

fn cylinder(f: &FittedFeature) -> (V3, V3, f64) {
    let FittedFeature::Cylinder { p, d, r } = *f else { panic!("{f:?}") };
    (p, d, r)
}

/// Compares the bound with the walk. `loose` is how much larger it may be.
fn compare(name: &str, t: &Truth<'_>, b: &AxisBound, zone: Option<(f64, f64)>, loose: f64) {
    let z = t.xyz.chunks_exact(3).map(|x| dot(add([x[0], x[1], x[2]], -1.0, t.p), t.d));
    let ends = z.fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), z| (l.min(z), h.max(z)));
    let check = |what: &str, found: f64, bound: f64| {
        eprintln!("{name} {what}: found {found:.4e} bound {bound:.4e} ratio {:.3}", bound / found);
        assert!(found <= bound, "{name} {what}: {found} {bound}");
        assert!(bound <= loose * found + 1e-13, "{name} {what}: {found} {bound}");
    };
    check("shift", t.walk(ends.0, ends.1, ends, false, 1), b.shift_m);
    if let Some((lo, hi)) = zone {
        check("zone", t.walk(lo, hi, ends, false, 2), b.projected_shift_m.unwrap());
    }
    if !t.parallel {
        check("tilt", t.walk(0.0, 0.0, ends, true, 3).atan(), b.tilt_rad);
    } else {
        assert_eq!(b.tilt_rad, 0.0);
    }
    eprintln!("{name}: {b:?}");
}

fn mic_fit(xyz: &[f64], params: &FitParams) -> Result<MicCylinder, FitError> {
    fit_mic_cylinder(&PointsView::new(xyz, None).unwrap(), params, &MicParams::new(0.2, 1e-9), Some(5))
}

fn mcc_fit(xyz: &[f64], params: &FitParams) -> Result<MccCylinder, FitError> {
    fit_mcc_cylinder(&PointsView::new(xyz, None).unwrap(), params, Some(5))
}

/// The projected zone of the tests: from the end of the part outwards by its length.
fn projected(p: V3, d: V3, len: f64) -> ([V3; 2], (f64, f64)) {
    ([add(p, 0.5 * len, d), add(p, 1.5 * len, d)], (0.5 * len, 1.5 * len))
}

fn bore(name: &str, xyz: &[f64], len: f64, gap: Option<f64>, dir: Option<V3>, loose: f64) -> AxisBound {
    let mut params = FitParams::new(Method::MaximumInscribed);
    params.constraints.extend(dir.map(Constraint::FixedAxisDirection));
    let mut m = mic_fit(xyz, &params).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert!(!m.local_optimum_only, "{name}");
    if let Some(g) = gap {
        // Any larger gap is true as well, and asks for a larger set.
        m.gap = m.gap.max(g);
    }
    let (p, d, r) = cylinder(&m.feature);
    let (z, at) = projected(p, d, len);
    let t0 = std::time::Instant::now();
    let s = mic_axis_span(&PointsView::new(xyz, None).unwrap(), &params, &m, Some(z)).unwrap();
    eprintln!("{name}: {:?}", t0.elapsed());
    let b = *s.bound().unwrap_or_else(|| panic!("{name}: {s:?}"));
    let region = m.trust_region.axis().map(|a| (m.trust_region.centre(), a, m.trust_region.inradius_m()));
    let truth = Truth { xyz, p, d, inner: true, level: r - m.gap, parallel: dir.is_some(), region };
    compare(name, &truth, &b, Some(at), loose);
    b
}

fn shaft(name: &str, xyz: &[f64], len: f64, gap: Option<f64>, dir: Option<V3>, loose: f64) -> AxisBound {
    let mut params = FitParams::new(Method::MinimumCircumscribed);
    params.constraints.extend(dir.map(Constraint::FixedAxisDirection));
    let mut m = mcc_fit(xyz, &params).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert!(!m.local_optimum_only, "{name}");
    if let Some(g) = gap {
        // Any larger gap is true as well, and asks for a larger set.
        m.gap = m.gap.max(g);
    }
    let (p, d, r) = cylinder(&m.feature);
    let (z, at) = projected(p, d, len);
    let t0 = std::time::Instant::now();
    let s = mcc_axis_span(&PointsView::new(xyz, None).unwrap(), &params, &m, Some(z)).unwrap();
    eprintln!("{name}: {:?}", t0.elapsed());
    let b = *s.bound().unwrap_or_else(|| panic!("{name}: {s:?}"));
    let truth = Truth { xyz, p, d, inner: false, level: r + m.gap, parallel: dir.is_some(), region: None };
    compare(name, &truth, &b, Some(at), loose);
    b
}

/// Random form of 10 micrometres.
fn rough(_: f64, _: f64, rng: &mut Rng) -> f64 {
    1e-5 * rng.sym()
}

/// The tilt of the parts of [`part`].
fn nominal() -> V3 {
    unit([0.2, -0.3, 1.0])
}

const GAPS: [Option<f64>; 3] = [None, Some(1e-7), Some(1e-6)];

#[test]
fn ordinary_parts() {
    let xyz = part(6, 20, 0.01, 0.04, rough);
    for gap in GAPS {
        bore(&format!("bore {gap:?}"), &xyz, 0.04, gap, None, 1.6);
        shaft(&format!("shaft {gap:?}"), &xyz, 0.04, gap, None, 1.6);
        bore(&format!("bore fixed {gap:?}"), &xyz, 0.04, gap, Some(nominal()), 1.3);
        shaft(&format!("shaft fixed {gap:?}"), &xyz, 0.04, gap, Some(nominal()), 1.3);
    }
}

#[test]
fn short_holes() {
    for len in [0.01, 0.004, 0.0015] {
        let xyz = part(4, 24, 0.01, len, rough);
        for gap in GAPS {
            bore(&format!("short bore {len} {gap:?}"), &xyz, len, gap, None, 1.6);
        }
    }
}

#[test]
fn few_contacts() {
    let xyz = part(3, 4, 0.01, 0.03, rough);
    for gap in GAPS {
        bore(&format!("few bore {gap:?}"), &xyz, 0.03, gap, None, 1.6);
        shaft(&format!("few shaft {gap:?}"), &xyz, 0.03, gap, None, 1.6);
    }
}

/// Every point is a contact, to rounding.
#[test]
fn even_wear() {
    let xyz = part(5, 24, 0.01, 0.03, |_, _, _| 2e-5);
    for gap in GAPS {
        bore(&format!("even bore {gap:?}"), &xyz, 0.03, gap, None, 1.6);
        shaft(&format!("even shaft {gap:?}"), &xyz, 0.03, gap, None, 1.6);
    }
}

/// Three high places that leave barely more than half a turn free: the axis moves away from them easily.
#[test]
fn contacts_nearly_on_one_side() {
    let near = |t: f64, at: f64| (t - at).rem_euclid(core::f64::consts::TAU) < 0.12;
    let xyz = part(5, 60, 0.01, 0.03, |t, _, _| if near(t, 0.0) || near(t, 1.5) || near(t, 3.1) { 0.0 } else { 2e-4 });
    for gap in GAPS {
        bore(&format!("one side {gap:?}"), &xyz, 0.03, gap, None, 1.6);
        bore(&format!("one side fixed {gap:?}"), &xyz, 0.03, gap, Some(nominal()), 1.6);
    }
}

/// A bore with a slot: no points for a sixth of the turn, and the slot's walls farther out.
#[test]
fn a_keyhole() {
    let xyz = part(5, 40, 0.01, 0.03, |t, _, rng| if t.cos() > 0.87 { 0.006 } else { 5e-6 * rng.sym() });
    for gap in GAPS {
        bore(&format!("keyhole {gap:?}"), &xyz, 0.03, gap, None, 1.6);
    }
}

/// An oval has two contacts on every ring: across them only the curvature holds the axis.
#[test]
fn ovals() {
    let xyz = part(5, 36, 0.01, 0.03, |t, _, _| 1e-4 * (2.0 * t).cos());
    for gap in GAPS {
        bore(&format!("oval bore {gap:?}"), &xyz, 0.03, gap, None, 1.6);
        shaft(&format!("oval shaft {gap:?}"), &xyz, 0.03, gap, None, 1.6);
    }
}

/// Random small clouds with any gap: the bound holds, whatever the shape.
#[test]
fn random_clouds() {
    let mut rng = Rng(4);
    let (mut proven, mut open, mut others) = (0, 0, 0);
    for k in 0..80 {
        let (rings, per) = (2 + k % 4, if k % 5 == 4 { 16 + k % 7 } else { 4 + k % 7 });
        let len = [0.05, 0.02, 0.008][k % 3];
        let form = [1e-3, 1e-4, 1e-5][k / 3 % 3];
        // Uneven form; even wear, whose places all touch to a hundredth of the form; and three high places
        // within little more than half a turn.
        let high = |t: f64| (0..3).any(|i| (t - (1.1 + 0.03 * k as f64) * f64::from(i)).rem_euclid(TAU) < 0.25);
        let xyz = part(rings, per, 0.01, len, |t, _, r| match k % 5 {
            3 => 0.01 * form * r.sym(),
            4 => (if high(t) { 0.0 } else { form }) + 0.1 * form * r.sym(),
            // `part` starts its own numbers anew: the part is told apart here.
            _ => form * (r.sym() + 0.5 * (t * (1 + k % 4) as f64 + k as f64).sin()),
        });
        let gap = [None, Some(0.01 * form), Some(0.1 * form)][(rng.unit() * 3.0) as usize];
        let name = format!("cloud {k} {gap:?}");
        let inner = k % 2 == 0;
        let ok = if inner {
            let params = FitParams::new(Method::MaximumInscribed);
            matches!(mic_fit(&xyz, &params), Ok(m) if !m.local_optimum_only)
        } else {
            let params = FitParams::new(Method::MinimumCircumscribed);
            match mcc_fit(&xyz, &params) {
                Ok(mut m) if !m.local_optimum_only && !m.suspect_axis => {
                    m.gap = m.gap.max(gap.unwrap_or(0.0));
                    let s = mcc_axis_span(&PointsView::new(&xyz, None).unwrap(), &params, &m, None).unwrap();
                    // A cylinder across the part that is as good: no number.
                    let across = matches!(s, AxisSpan::NotProven("other_direction"));
                    others += u32::from(across);
                    !across
                }
                _ => false,
            }
        };
        if !ok {
            open += 1;
            continue;
        }
        proven += 1;
        // A search that stops at its limits, or at the wall of the region, may be far too wide.
        if inner {
            bore(&name, &xyz, len, gap, None, f64::INFINITY);
        } else {
            shaft(&name, &xyz, len, gap, None, f64::INFINITY);
        }
    }
    eprintln!("{proven} bounds, {open} without, {others} of them for another direction");
    assert!(proven > 40 && others > 0, "{proven} {open} {others}");
}

/// What has no number says why; the parameters are checked.
#[test]
fn no_number() {
    let xyz = part(4, 12, 0.01, 0.03, rough);
    let pts = PointsView::new(&xyz, None).unwrap();
    let (inner, outer) = (FitParams::new(Method::MaximumInscribed), FitParams::new(Method::MinimumCircumscribed));
    let (mut a, mut b) = (mic_fit(&xyz, &inner).unwrap(), mcc_fit(&xyz, &outer).unwrap());
    let nan = Some([[0.0; 3], [f64::NAN, 0.0, 0.0]]);
    let bad = |field| FitError::InvalidParams { field };
    assert_eq!(mic_axis_span(&pts, &inner, &a, nan).unwrap_err(), bad("projected"));
    assert_eq!(mcc_axis_span(&pts, &outer, &b, nan).unwrap_err(), bad("projected"));
    assert_eq!(mic_axis_span(&pts, &outer, &a, None).unwrap_err(), bad("method"));
    assert_eq!(mcc_axis_span(&pts, &inner, &b, None).unwrap_err(), bad("method"));
    a.local_optimum_only = true;
    b.suspect_axis = true;
    let none = AxisSpan::NotProven("fit_not_proven");
    assert_eq!(mic_axis_span(&pts, &inner, &a, None).unwrap(), none);
    assert_eq!(mcc_axis_span(&pts, &outer, &b, None).unwrap(), none);
    assert!(none.bound().is_none());
}

/// A gap that lets the axis reach the end of the trust region is said to be limited by it.
#[test]
fn the_region_is_named() {
    let xyz = part(4, 12, 0.01, 0.03, rough);
    let pts = PointsView::new(&xyz, None).unwrap();
    let inner = FitParams::new(Method::MaximumInscribed);
    let mut m = mic_fit(&xyz, &inner).unwrap();
    m.gap = 3e-3;
    let s = mic_axis_span(&pts, &inner, &m, None).unwrap();
    let b = s.bound().unwrap();
    assert!(b.region_limited && b.shift_m >= 1.9e-3, "{b:?}");
}

/// `cargo test --release -p fid-fit --test axis_span -- --ignored --nocapture`
#[test]
#[ignore]
fn time() {
    for per in [40, 400, 4000] {
        let xyz = part(25, per, 0.01, 0.04, rough);
        let pts = PointsView::new(&xyz, None).unwrap();
        let mut params = FitParams::new(Method::MaximumInscribed);
        let t = std::time::Instant::now();
        let m = mic_fit(&xyz, &params).unwrap();
        let t1 = t.elapsed();
        let s = mic_axis_span(&pts, &params, &m, None).unwrap();
        eprintln!("bore {} points: fit {t1:?}, bound {:?} {s:?}", 25 * per, t.elapsed() - t1);
        params.method = Method::MinimumCircumscribed;
        let t = std::time::Instant::now();
        let m = mcc_fit(&xyz, &params).unwrap();
        let t1 = t.elapsed();
        let s = mcc_axis_span(&pts, &params, &m, None).unwrap();
        eprintln!("shaft {} points: fit {t1:?}, bound {:?} {s:?}", 25 * per, t.elapsed() - t1);
    }
}

/// The review of a99ce579: on very small bores a point can stand inside the fitted cylinder by more than `gap`.
/// The set then has to reach down to the radius that the axis really has. It was empty, and an empty set
/// counted as a proof of 0.
#[test]
fn small_bores() {
    let mut seen = 0;
    for (seed, r) in
        [(218u64, 1e-4), (229, 1e-4), (198, 3e-5), (198, 1e-5)].into_iter().chain((1..60).map(|s| (s, 1e-5)))
    {
        let mut g = Rng(seed * 977 + 5);
        let (rings, per) = (2 + (g.unit() * 4.0) as usize, 4 + (g.unit() * 14.0) as usize);
        let len = 20.0 + 60.0 * g.unit();
        let form = 10f64.powf(-6.0 + 4.0 * g.unit());
        let mut xyz = Vec::new();
        for k in 0..rings {
            for j in 0..per {
                let t = core::f64::consts::TAU * (j as f64 + 0.31 * k as f64) / per as f64;
                let rho = 1.0 + form * g.sym();
                let z = len * (k as f64 / (rings - 1) as f64 - 0.5);
                xyz.extend([rho * t.cos() * r, rho * t.sin() * r, z * r]);
            }
        }
        let params = FitParams::new(Method::MaximumInscribed);
        let Ok(m) = mic_fit(&xyz, &params) else { continue };
        if m.local_optimum_only {
            continue;
        }
        let (p, d, rad) = cylinder(&m.feature);
        let s = mic_axis_span(&PointsView::new(&xyz, None).unwrap(), &params, &m, None).unwrap();
        let b = s.bound().unwrap_or_else(|| panic!("{seed} {r}: {s:?}"));
        // An axis that is moved to the side by the gap has lost no more than that.
        assert!(b.shift_m >= m.gap, "{seed} {r}: {b:?}");
        // The gap counts the point that stands inside the cylinder of the contacts (review of a99ce579).
        assert!(m.gap >= m.max_violation, "{seed} {r}: {:e} {:e}", m.gap, m.max_violation);
        seen += usize::from(m.max_violation > m.gap - m.max_violation);
        // In units of the radius, for the steps of the walk.
        let scaled: Vec<f64> = xyz.iter().map(|x| x / r).collect();
        let (tr, p) = (&m.trust_region, p.map(|x| x / r));
        let region = tr.axis().map(|a| (tr.centre().map(|x| x / r), a, tr.inradius_m() / r));
        let level = (rad - m.max_violation - m.gap) / r;
        let t = Truth { xyz: &scaled, p, d, inner: true, level, parallel: false, region };
        let z = scaled.chunks_exact(3).map(|x| dot(add([x[0], x[1], x[2]], -1.0, p), d));
        let ends = z.fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), z| (l.min(z), h.max(z)));
        let found = r * t.walk(ends.0, ends.1, ends, false, 1);
        assert!(found <= b.shift_m, "{seed} {r}: {found:e} {b:?}");
    }
    assert!(seen > 0, "no bore with a violation above the gap");
}

/// An oblong bore whose two sides open a little to one end: the set runs along it to the wall of the region
/// on the far side, where it adds nothing to the bound.
#[test]
fn a_wall_on_the_other_side_is_named() {
    let mut rng = Rng(11);
    let (mut touched, mut free) = (0, 0);
    for _ in 0..300 {
        let (cl, cr) = (0.3 * rng.unit(), 0.3 * rng.unit());
        let taper = 1e-3 * 10f64.powf(-2.0 * rng.unit()) * if rng.unit() < 0.5 { -1.0 } else { 1.0 };
        let mut flat = Vec::new();
        for i in 0..=30 {
            let a = -cl + (cl + cr) * f64::from(i) / 30.0;
            flat.extend([[a, 1.0 + taper * a], [a, -1.0 - taper * a]]);
        }
        for i in 1..24 {
            let t = core::f64::consts::PI * f64::from(i) / 24.0;
            flat.extend([[cr + t.sin(), t.cos()], [-cl - t.sin(), t.cos()]]);
        }
        let xyz: Vec<f64> =
            flat.iter().flat_map(|p| [0.0, 0.02].map(|z| [0.01 * p[0], 0.01 * p[1], z])).flatten().collect();
        let mut params = FitParams::new(Method::MaximumInscribed);
        params.constraints.push(Constraint::FixedAxisDirection([0.0, 0.0, 1.0]));
        let pts = PointsView::new(&xyz, None).unwrap();
        let share = 0.05 + 0.25 * rng.unit();
        let Ok(mut m) = fit_mic_cylinder(&pts, &params, &MicParams::new(share, 1e-9), Some(5)) else { continue };
        if m.local_optimum_only {
            continue;
        }
        m.gap = m.gap.max(1e-2 * 10f64.powf(-6.0 + 3.5 * rng.unit()));
        let s = mic_axis_span(&pts, &params, &m, None).unwrap();
        let b = s.bound().unwrap();
        // The start axis is on the line of symmetry, and the region ends where a facet crosses that.
        let centre = xyz.chunks_exact(3).map(|p| p[0]).sum::<f64>() / (xyz.len() / 3) as f64;
        let c = m.trust_region.centre();
        let level = cylinder(&m.feature).2 - m.gap;
        let on_wall = [c[0], c[1], -c[0], -c[1]].iter().any(|off| {
            [1.0, -1.0].iter().any(|side| {
                let x = centre + off + side * m.trust_region.inradius_m() * (1.0 - 1e-9);
                off.abs() > 1e-9 && flat.iter().all(|p| (0.01 * p[0] - x).hypot(0.01 * p[1]) >= level)
            })
        });
        touched += u32::from(on_wall && b.region_limited);
        free += u32::from(!b.region_limited);
        assert!(b.region_limited || !on_wall, "{m:?} {b:?}");
    }
    assert!(touched > 5 && free > 5, "{touched} {free}");
}

/// The bound for points with errors: the axis for points that are each up to `U` away is in the bound for
/// `gap + 2 U` (the note on errors in KRN.ENV.MIC.CYL).
#[test]
fn errors_of_the_points() {
    let mut rng = Rng(31);
    let (mut used, mut seen): (f64, u32) = (0.0, 0);
    for k in 0..24 {
        let u = [1e-6, 1e-5][k % 2];
        let xyz = part(4, 9 + k % 5, 0.01, 0.03, |t, z, _| 3e-5 * (t * 2.0 + k as f64 + 4.0 * z).sin());
        let moved: Vec<f64> = xyz
            .chunks_exact(3)
            .flat_map(|p| {
                let d = unit([rng.sym(), rng.sym(), rng.sym()]);
                add([p[0], p[1], p[2]], u, d)
            })
            .collect();
        let pts = PointsView::new(&xyz, None).unwrap();
        let inner = FitParams::new(Method::MaximumInscribed);
        let outer = FitParams::new(Method::MinimumCircumscribed);
        let (bound, a, b) = if k % 4 < 2 {
            let (mut m, t) = (mic_fit(&xyz, &inner).unwrap(), mic_fit(&moved, &inner).unwrap());
            m.gap += 2.0 * u;
            (mic_axis_span(&pts, &inner, &m, None).unwrap(), cylinder(&m.feature), (cylinder(&t.feature), t.gap))
        } else {
            let (mut m, t) = (mcc_fit(&xyz, &outer).unwrap(), mcc_fit(&moved, &outer).unwrap());
            m.gap += 2.0 * u;
            (mcc_axis_span(&pts, &outer, &m, None).unwrap(), cylinder(&m.feature), (cylinder(&t.feature), t.gap))
        };
        let ((p, d, r), ((q, e, s), gap)) = (a, b);
        let AxisSpan::Proven(bound) = bound else {
            // The fit itself is flagged.
            assert_eq!(bound, AxisSpan::NotProven("fit_not_proven"), "{k}");
            continue;
        };
        seen += 1;
        assert!((r - s).abs() <= u + gap + 1e-9, "{k}: the radius");
        let mut far: f64 = 0.0;
        for x in xyz.chunks_exact(3) {
            let z = dot(add([x[0], x[1], x[2]], -1.0, p), d);
            let here = add(p, z, d);
            let there = add(q, dot(add(here, -1.0, q), d) / dot(e, d), e);
            far = far.max(norm(add(there, -1.0, here)));
        }
        assert!(far <= bound.shift_m, "{k}: {far:e} {bound:?}");
        used = used.max(far / bound.shift_m);
    }
    assert!(used > 0.05 && seen > 16, "{used} {seen}");
}
