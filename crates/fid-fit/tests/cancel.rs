//! `PointsView::asking` in the searches for circles, spheres and cylinders: whichever question is the first that is
//! answered with yes, the fit ends as cancelled. A solver, a start or a proof that fails for that reason must not be
//! taken for one that failed by itself, and no answer may come from half a search.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::result_large_err)]

use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use fid_fit::axis_span::{held_axis_span, mcc_axis_span, mic_axis_span};
use fid_fit::contract::{Constraint, Fit, FitError, FitParams, Method, PointsView};
use fid_fit::held_cyl::{fit_held_cylinder, Hold, Side, DEFAULT_REACH};
use fid_fit::mcc_cyl::fit_mcc_cylinder;
use fid_fit::mic_cirsph::{fit_mic_circle2d, fit_mic_sphere, MicParams};
use fid_fit::mic_cyl::fit_mic_cylinder;
use fid_fit::tan_cyl::{self, fit_tan_cylinder, TanCylinderParams};
use fid_fit::tan_rock::TanVariant;
use fid_fit::{mz_cyl, mz_line3, mz_sph};

type Run<'r> = &'r dyn Fn(&PointsView<'_>) -> Result<(), FitError>;

/// Points of a cylinder, of its section and of a sphere, 10 mm in radius, with a form of 10 um.
fn parts(n: usize) -> [Vec<f64>; 3] {
    let mut x = 88_172_645_463_325_252_u64;
    let mut u = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 11) as f64 / (1_u64 << 53) as f64
    };
    let mut out = [Vec::new(), Vec::new(), Vec::new()];
    for _ in 0..n {
        let t = u() * core::f64::consts::TAU;
        let r = 0.01 + 1e-5 * (3.0 * t).cos() + 2e-6 * (u() - 0.5);
        let (c, z) = (2.0 * u() - 1.0, 0.04 * u());
        let s = (1.0 - c * c).sqrt();
        out[0].extend([r * t.cos(), r * t.sin(), z]);
        out[1].extend([r * t.cos(), r * t.sin(), 0.0]);
        out[2].extend([r * s * t.cos(), r * s * t.sin(), r * c]);
    }
    out
}

/// How often `run` asks if it is never stopped. Stopped at each of some of these questions, it is cancelled.
fn stops_anywhere(name: &str, xyz: &[f64], run: Run<'_>) -> usize {
    let asked = AtomicUsize::new(0);
    let never = || {
        asked.fetch_add(1, Relaxed);
        false
    };
    run(&PointsView::new(xyz, None).unwrap().asking(&never)).unwrap_or_else(|e| panic!("{name}: {e}"));
    let all = asked.load(Relaxed);
    assert!(all > 0, "{name} never asks");
    // The first ones, the last ones and some between.
    let step = (all / 8).max(1);
    let some = (0..all.min(6)).chain((0..all).step_by(step)).chain(all.saturating_sub(4)..all);
    for from in some {
        let asked = AtomicUsize::new(0);
        let late = || asked.fetch_add(1, Relaxed) >= from;
        let got = run(&PointsView::new(xyz, None).unwrap().asking(&late));
        assert!(matches!(got, Err(FitError::Cancelled)), "{name}, question {from} of {all}: {got:?}");
        // It does not go on for long after that.
        assert!(asked.load(Relaxed) <= from + 40, "{name}, question {from}: {}", asked.load(Relaxed));
    }
    all
}

fn with(method: Method, c: Option<Constraint>) -> FitParams {
    let mut p = FitParams::new(method);
    p.constraints.extend(c);
    p
}

#[test]
fn a_search_ends_as_cancelled_wherever_it_is_stopped() {
    let [cylinder, circle, sphere] = parts(1200);
    let up = [0.0, 0.0, 1.0];
    let plane = Constraint::ProjectionPlane { p: [0.0; 3], n: up };
    let mic = MicParams::new(0.2, 1e-9);
    for held in [None, Some(Constraint::FixedAxisDirection(up))] {
        let p = with(Method::MaximumInscribed, held);
        stops_anywhere("inscribed cylinder", &cylinder, &|q| fit_mic_cylinder(q, &p, &mic, Some(1)).map(|_| ()));
        for variant in TanVariant::ALL {
            let p = with(Method::Tangential, held);
            let side = Some(tan_cyl::Side::Inner);
            let t = TanCylinderParams { variant: Some(*variant), side, side_tol: 1e-12, rock_tol: 1e-9, starts: 3 };
            stops_anywhere("tangent cylinder", &cylinder, &|q| fit_tan_cylinder(q, &p, &t, Some(1)).map(|_| ()));
        }
    }
    let p = with(Method::MinimumCircumscribed, None);
    stops_anywhere("circumscribed cylinder", &cylinder, &|q| fit_mcc_cylinder(q, &p, Some(1)).map(|_| ()));
    let p = with(Method::MinimumZone, None);
    stops_anywhere("zone cylinder", &cylinder, &|q| mz_cyl::fit_mz_cylinder(q, &p, Some(1), None).map(|_| ()));
    stops_anywhere("zone line", &cylinder, &|q| mz_line3::Line3Mz.fit(q, &p, None).map(|_| ()));
    stops_anywhere("zone sphere", &sphere, &|q| mz_sph::SphereMz.fit(q, &p, Some(1)).map(|_| ()));
    let p = with(Method::MaximumInscribed, Some(plane));
    stops_anywhere("inscribed circle", &circle, &|q| fit_mic_circle2d(q, &p, &mic, Some(1)).map(|_| ()));
    let p = with(Method::MaximumInscribed, None);
    stops_anywhere("inscribed sphere", &sphere, &|q| fit_mic_sphere(q, &p, &mic, Some(1)).map(|_| ()));
}

#[test]
fn held_cylinders_and_the_bounds_of_an_axis() {
    let [cylinder, ..] = parts(1500);
    let across = Hold::Across { normal: [1.0, 0.0, 0.0], near: [0.0, 0.0, 1.0], height: None };
    for side in [Side::Inscribed, Side::Circumscribed] {
        stops_anywhere("held cylinder", &cylinder, &|q| fit_held_cylinder(q, side, &across, DEFAULT_REACH).map(|_| ()));
    }
    let quiet = PointsView::new(&cylinder, None).unwrap();
    let held = fit_held_cylinder(&quiet, Side::Inscribed, &across, DEFAULT_REACH).unwrap();
    stops_anywhere("held axis", &cylinder, &|q| held_axis_span(q, &held, None).map(|_| ()));
    let (p, mic) = (with(Method::MaximumInscribed, None), MicParams::new(0.2, 1e-9));
    let m = fit_mic_cylinder(&quiet, &p, &mic, Some(1)).unwrap();
    stops_anywhere("inscribed axis", &cylinder, &|q| mic_axis_span(q, &p, &m, None).map(|_| ()));
    let p = with(Method::MinimumCircumscribed, None);
    let m = fit_mcc_cylinder(&quiet, &p, Some(1)).unwrap();
    stops_anywhere("circumscribed axis", &cylinder, &|q| mcc_axis_span(q, &p, &m, None).map(|_| ()));
}
