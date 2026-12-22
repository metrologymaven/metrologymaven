//! Zones and envelopes of parts as they are measured: few points, evenly spaced in rings or placed at
//! random, with form from a tenth of a micrometre down to a nanometre on 12.5 mm. The fits whose
//! certificate needs a vertex refused most of them; `fid_fit::radial` has the reasons.
//!
//! The circles are compared with the exact Voronoi and Welzl solutions. For the spheres and cylinders
//! a search that shares nothing with the fits, random steps that are kept when they help, tries to
//! find a better centre or axis.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::result_large_err)]

use fid_fit::contract::{FitParams, FittedFeature, Method, PointsView, V3};
use fid_fit::mcc_cvx::{fit_mcc_circle2d, fit_mcc_sphere};
use fid_fit::mcc_cyl::fit_mcc_cylinder;
use fid_fit::mic_cirsph::{fit_mic_circle2d, fit_mic_sphere, MicParams};
use fid_fit::mic_cyl::fit_mic_cylinder;
use fid_fit::mz_circ::{fit_mz_circle2, MzCircle2Params};
use fid_fit::mz_sph::{fit_mz_sphere, MzSphereParams};
use fid_fit::vor::mz_circle2d_xy;
use fid_fit::xchk::{hull_region, mcc_circle2d_welzl, mcc_sphere_welzl, mic_circle2d_vor};
use std::f64::consts::TAU;

const R: f64 = 0.0125;
/// Peak to valley of the form, metres.
const FORMS: [f64; 3] = [1e-7, 1e-8, 1e-9];

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// `n` points around a circle, evenly or at random.
fn circle(rng: &mut Rng, n: usize, even: bool, form: f64) -> Vec<f64> {
    (0..n)
        .flat_map(|i| {
            let t = if even { TAU * i as f64 / n as f64 } else { TAU * rng.next() };
            let r = R + form * rng.next();
            [0.3 + r * t.cos(), -0.1 + r * t.sin(), 0.0]
        })
        .collect()
}

fn sphere(rng: &mut Rng, n: usize, form: f64) -> Vec<f64> {
    (0..n)
        .flat_map(|_| {
            let (t, h) = (TAU * rng.next(), 2.0 * rng.next() - 1.0);
            let (q, r) = ((1.0 - h * h).sqrt(), R + form * rng.next());
            [0.3 + r * q * t.cos(), r * q * t.sin(), 0.2 + r * h]
        })
        .collect()
}

/// Rings of `n` evenly spaced points over 30 mm.
fn rings(rng: &mut Rng, n: usize, m: usize, form: f64) -> Vec<f64> {
    let mut out = Vec::new();
    for j in 0..m {
        for i in 0..n {
            let t = TAU * i as f64 / n as f64;
            let r = R + form * rng.next();
            out.extend([0.3 + r * t.cos(), r * t.sin(), 0.03 * j as f64 / (m - 1) as f64]);
        }
    }
    out
}

fn params(m: Method) -> FitParams {
    FitParams::new(m)
}

fn mic() -> MicParams {
    MicParams::new(0.2, 1e-9)
}

fn xy(q: &[f64]) -> Vec<[f64; 2]> {
    q.chunks_exact(3).map(|p| [p[0], p[1]]).collect()
}

/// The three circles of every set are the exact ones.
#[test]
fn circles_are_the_exact_ones() {
    let mut rng = Rng(88_172_645_463_325_252);
    for form in FORMS {
        for n in [8, 12, 24, 100] {
            for even in [true, false] {
                let q = circle(&mut rng, n, even, form);
                let v = PointsView::new(&q, None).unwrap();
                let at = format!("{n} {even} {form:e}");
                let mz =
                    fit_mz_circle2(&v, &params(Method::MinimumZone), &MzCircle2Params::default(), None).expect(&at);
                let want = mz_circle2d_xy(&xy(&q)).unwrap();
                assert!((mz.width - want.width).abs() < 1e-15, "{n} {even} {form:e}: {} {}", mz.width, want.width);
                assert!(!mz.local_optimum_only);

                let mc = fit_mcc_circle2d(&v, &params(Method::MinimumCircumscribed)).expect(&at);
                let want = mcc_circle2d_welzl(&xy(&q), 1).unwrap();
                let FittedFeature::Circle2 { r, .. } = mc.feature else { panic!() };
                assert!((r - want.radius).abs() < 1e-15);

                // Eight random points can leave the largest circle outside their middle.
                if n == 8 && !even {
                    continue;
                }
                let mi = fit_mic_circle2d(&v, &params(Method::MaximumInscribed), &mic(), None).expect(&at);
                let hull = hull_region(&xy(&q)).unwrap();
                let want = mic_circle2d_vor(&xy(&q), &hull, 1e-9).unwrap();
                let FittedFeature::Circle2 { r, .. } = mi.feature else { panic!() };
                assert!(r <= want.radius + 1e-15 && r >= want.radius - mi.gap, "{r} {want:?} {}", mi.gap);
                assert!(!mi.local_optimum_only && mi.gap <= f64::max(0.011 * form, 1.1e-9 * R));
            }
        }
    }
}

/// The largest and the smallest distance of the points from the centre or the axis `x`: two places
/// on an axis at `z` 0 and 30 mm.
fn span(q: &[f64], x: &[f64]) -> (f64, f64) {
    let (mut hi, mut lo) = (0.0_f64, f64::INFINITY);
    for p in q.chunks_exact(3) {
        let rho = if let [a, b, c, d] = *x {
            let u = [c - a, d - b, 0.03];
            let w = [p[0] - a, p[1] - b, p[2]];
            let s = (w[0] * u[0] + w[1] * u[1] + w[2] * u[2]) / (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]);
            let e: V3 = [w[0] - s * u[0], w[1] - s * u[1], w[2] - s * u[2]];
            (e[0] * e[0] + e[1] * e[1] + e[2] * e[2]).sqrt()
        } else {
            p.iter().zip(x).map(|(p, x)| (p - x) * (p - x)).sum::<f64>().sqrt()
        };
        hi = hi.max(rho);
        lo = lo.min(rho);
    }
    (hi, lo)
}

/// The least value of `f` that random steps from `x` find.
fn descend(rng: &mut Rng, mut x: Vec<f64>, mut step: f64, f: impl Fn(&[f64]) -> f64) -> f64 {
    let mut best = f(&x);
    while step > 1e-13 {
        let mut helped = false;
        for _ in 0..60 {
            let y: Vec<f64> = x.iter().map(|x| x + step * (2.0 * rng.next() - 1.0)).collect();
            let v = f(&y);
            if v < best {
                (best, x, helped) = (v, y, true);
            }
        }
        if !helped {
            step *= 0.5;
        }
    }
    best
}

/// The value of a fit is not beaten by more than its gap.
fn holds(rng: &mut Rng, what: &str, x: &[f64], form: f64, (value, gap): (f64, f64), f: impl Fn(&[f64]) -> f64) {
    for _ in 0..2 {
        let from = x.iter().map(|x| x + 4.0 * form * (2.0 * rng.next() - 1.0)).collect();
        let found = descend(rng, from, form, &f);
        assert!(found >= value - gap - 1e-15, "{what}: {found} beats {value} by more than {gap}");
    }
}

#[test]
fn spheres_are_not_beaten() {
    let mut rng = Rng(362_436_069);
    for form in FORMS {
        for n in [12, 25, 60] {
            let q = sphere(&mut rng, n, form);
            let v = PointsView::new(&q, None).unwrap();
            let start = [0.3, 0.0, 0.2];
            let mz = fit_mz_sphere(&v, &params(Method::MinimumZone), &MzSphereParams::default(), None).unwrap();
            assert!(!mz.local_optimum_only && mz.width <= form && mz.gap <= 0.011 * form);
            holds(&mut rng, "mz", &start, form, (mz.width, mz.gap), |x| {
                let (hi, lo) = span(&q, x);
                hi - lo
            });
            let mc = fit_mcc_sphere(&v, &params(Method::MinimumCircumscribed)).unwrap();
            let pts: Vec<V3> = q.chunks_exact(3).map(|p| [p[0], p[1], p[2]]).collect();
            let FittedFeature::Sphere { r, .. } = mc.feature else { panic!() };
            assert!((r - mcc_sphere_welzl(&pts, 1).unwrap().radius).abs() < 1e-15);
            if n >= 25 {
                let mi = fit_mic_sphere(&v, &params(Method::MaximumInscribed), &mic(), None).unwrap();
                let FittedFeature::Sphere { r, .. } = mi.feature else { panic!() };
                holds(&mut rng, "mi", &start, form, (-r, mi.gap), |x| -span(&q, x).1);
            }
        }
    }
}

#[test]
fn cylinders_are_not_beaten() {
    let mut rng = Rng(521_288_629);
    for form in FORMS {
        for (n, m) in [(8, 3), (12, 4)] {
            let q = rings(&mut rng, n, m, form);
            let v = PointsView::new(&q, None).unwrap();
            let start = [0.3, 0.0, 0.3, 0.0];
            let at = format!("{n} x {m}, {form:e}");
            let mc = fit_mcc_cylinder(&v, &params(Method::MinimumCircumscribed), None).expect(&at);
            assert!(mc.cross_check_passed && !mc.local_optimum_only);
            let FittedFeature::Cylinder { r, .. } = mc.feature else { panic!() };
            holds(&mut rng, "mc", &start, form, (r, mc.gap), |x| span(&q, x).0);
            let mi = fit_mic_cylinder(&v, &params(Method::MaximumInscribed), &mic(), None).expect(&at);
            let FittedFeature::Cylinder { r, .. } = mi.feature else { panic!() };
            holds(&mut rng, "mi", &start, form, (-r, mi.gap), |x| -span(&q, x).1);
        }
    }
}
