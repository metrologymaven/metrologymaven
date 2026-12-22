//! `REQ-KRN.ENV.MIC.CYL-007` and `REQ-KRN.ENV.MCC.CYL-007`: cylinders whose axis higher datums hold, against
//! plain searches of the few variables that are left, and parts with known contacts.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::result_large_err)]

use fid_fit::axis_span::held_axis_span;
use fid_fit::contract::{FitError, FitParams, FittedFeature, Method, PointsView, V3};
use fid_fit::held_cyl::{fit_held_cylinder, HeldCylinder, Hold, Side, DEFAULT_REACH};
use fid_fit::mic_cirsph::MicParams;
use fid_fit::mic_cyl::fit_mic_cylinder;

fn random(mut s: u64) -> impl FnMut() -> f64 {
    move || {
        s = s.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        2.0 * ((s >> 11) as f64 / 2f64.powi(53)) - 1.0
    }
}

fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn add(a: V3, k: f64, b: V3) -> V3 {
    [a[0] + k * b[0], a[1] + k * b[1], a[2] + k * b[2]]
}
fn unit(a: V3) -> V3 {
    let n = dot(a, a).sqrt();
    a.map(|x| x / n)
}

/// The radius of the cylinder about the axis through `p` along `d`, by its definition.
fn radius(q: &[f64], side: Side, p: V3, d: V3) -> f64 {
    let d = unit(d);
    let rho = q.chunks_exact(3).map(|x| {
        let c = cross([x[0] - p[0], x[1] - p[1], x[2] - p[2]], d);
        dot(c, c).sqrt()
    });
    match side {
        Side::Inscribed => rho.fold(f64::INFINITY, f64::min),
        Side::Circumscribed => rho.fold(0.0, f64::max),
    }
}

/// Points of a cylinder of the radius `r` about the axis through `p` along `d`, `len` long, with form.
fn part(p: V3, d: V3, r: f64, len: f64, n: u32, form: f64, u: &mut impl FnMut() -> f64) -> Vec<f64> {
    let d = unit(d);
    let e1 = unit(if d[2].abs() < 0.9 { cross(d, [0.0, 0.0, 1.0]) } else { cross(d, [1.0, 0.0, 0.0]) });
    let e2 = cross(d, e1);
    let mut q = Vec::new();
    for i in 0..n {
        let t = 2.399_963_229_7 * f64::from(i);
        let rho = r + form * u();
        let z = len * (f64::from(i) / f64::from(n - 1) - 0.5);
        q.extend(add(add(add(p, z, d), rho * t.cos(), e1), rho * t.sin(), e2));
    }
    q
}

fn better(side: Side, a: f64, b: f64) -> f64 {
    if side == Side::Inscribed {
        a - b
    } else {
        b - a
    }
}

fn check(name: &str, q: &[f64], m: &HeldCylinder, gap: f64) {
    let r = radius(q, m.side, m.point, m.direction);
    let far = q.iter().fold(0.0, |a: f64, x| a.max(x.abs()));
    assert!((r - m.radius).abs() < 1e-14 + 8.0 * f64::EPSILON * far, "{name}: {r} {}", m.radius);
    // The limits can end the search on a few parts whose axis can slide: the gap is larger then, and true.
    assert!(m.gap <= gap || !m.finished, "{name}: gap {:e}", m.gap);
    assert!(!m.contacts.is_empty() && m.residuals.len() * 3 == q.len());
    let bad = m.residuals.iter().any(|x| if m.side == Side::Inscribed { *x < 0.0 } else { *x > 0.0 });
    assert!(!bad, "{name}: a point on the wrong side");
}

const SIDES: [Side; 2] = [Side::Inscribed, Side::Circumscribed];

/// One free variable: 200 001 places along the line or the circle, none of them better by more than the gap,
/// and the best of them not worse by more than their spacing allows.
#[test]
fn along_and_around() {
    let mut u = random(1);
    for k in 0..60 {
        let d = unit([0.3 * u(), 0.3 * u(), 1.0]);
        let side = SIDES[k % 2];
        let centre = [0.05 * u(), 0.05 * u(), 0.01 * u()];
        let w = unit(cross(d, [u(), u(), u()]));
        let place = add(centre, 0.04, w);
        let form = [1e-3, 1e-4, 1e-5][k % 3];
        // The hole is a little beside its place.
        let real = add(add(place, 3e-4 * u(), w), 3e-4 * u(), cross(d, w));
        let q = part(real, d, 0.01, 0.02, 12 + (k as u32 % 30), form, &mut u);
        let pts = PointsView::new(&q, None).unwrap();
        let s = cross(d, w);
        for around in [true, false] {
            let hold = if around {
                Hold::Around { direction: d.map(|x| 2.0 * x), centre, place }
            } else {
                Hold::Along { direction: d, place, slide: add(s, 0.7, d) }
            };
            let name = format!("{k} {side:?} {around}");
            let m = fit_held_cylinder(&pts, side, &hold, DEFAULT_REACH).unwrap_or_else(|e| panic!("{name}: {e}"));
            check(&name, &q, &m, 1.1e-11);
            assert_eq!((m.free, m.direction.map(|x| (x * 1e12).round())), (1, d.map(|x| (x * 1e12).round())));
            let at = |t: f64| {
                if around {
                    let a = t / 0.04;
                    add(add(centre, 0.04 * a.cos(), w), 0.04 * a.sin(), s)
                } else {
                    add(place, t, s)
                }
            };
            let mut best = f64::NEG_INFINITY;
            let step = 0.004 / 1e5;
            for i in -100_000..=100_000 {
                best = best.max(better(side, radius(&q, side, at(f64::from(i) * step), d), m.radius));
            }
            assert!(best <= m.gap + 1e-15, "{name}: {best:e} {:e}", m.gap);
            assert!(best >= -step, "{name}: {best:e}");
            // The axis is where the hold says.
            let off = add(m.point, -1.0, centre);
            let off = add(off, -dot(off, d), d);
            let want = if around { dot(off, off).sqrt() } else { dot(off, w) };
            assert!((want - 0.04).abs() < 1e-14, "{name}: {want}");

            // How far another axis can be, for the gap of the fit and for larger ones.
            let off = add(m.point, -1.0, centre);
            let here = if around { 0.04 * dot(off, s).atan2(dot(off, w)) } else { dot(off, s) };
            for more in [0.0, 1e-7, 1e-5] {
                let mut wide = m.clone();
                wide.gap += more;
                let bound = held_axis_span(&pts, &wide, Some([place, centre])).unwrap();
                let b = bound.bound().unwrap();
                let mut far: f64 = 0.0;
                for i in -20_000..=20_000 {
                    // Dense near the axis, and as far out as the gap can take it.
                    let x = f64::from(i) / 20_000.0;
                    let t = here + 0.004 * x * x * x;
                    let p = at(t);
                    if t.abs() < 0.0045 && better(side, radius(&q, side, p, d), m.radius) >= -wide.gap {
                        let off = add(p, -1.0, m.point);
                        let off = add(off, -dot(off, d), d);
                        far = far.max(dot(off, off).sqrt());
                    }
                }
                assert!(far <= b.shift_m, "{name}: {far:e} {b:?}");
                assert!(b.region_limited || b.shift_m <= 1.3 * far + 1e-7, "{name} {more:e}: {far:e} {b:?}");
                assert!(b.projected_shift_m.unwrap() <= 1.000_001 * b.shift_m && b.tilt_rad < 1e-14);
            }
        }
        let m = fit_held_cylinder(&pts, side, &Hold::At { direction: d, place }, DEFAULT_REACH).unwrap();
        check("at", &q, &m, 0.0);
        assert!(
            (m.radius - radius(&q, side, place, d)).abs() < 1e-15 && m.free == 0 && m.boundary_distance_m.is_none()
        );
    }
}

/// Two and three free variables: a random walk with steps of every size finds nothing better.
#[test]
fn across() {
    let mut u = random(2);
    let (mut loose, mut of) = (0, 0);
    for k in 0..60 {
        let normal = unit([0.2 * u(), 0.2 * u(), 1.0]);
        let near = unit(cross(normal, [u(), u(), u()]));
        let side = SIDES[k % 2];
        // The bore is turned by up to 2 degrees about the normal, and leans by up to a tenth of a degree.
        let d = unit(add(add(near, 0.03 * u(), cross(normal, near)), 0.002 * u(), normal));
        let real = [0.05 * u(), 0.05 * u(), 0.03 + 0.001 * u()];
        let form = [1e-3, 1e-4, 1e-5][k % 3];
        let q = part(real, d, 0.01, 0.03, 16 + (k as u32 % 40), form, &mut u);
        let pts = PointsView::new(&q, None).unwrap();
        // The plane that holds it passes a little beside the middle of the part.
        let height = (k % 4 > 1).then_some(add(real, 2e-4 * u(), normal));
        let name = format!("{k} {side:?} {form:e} {}", height.is_some());
        let hold = Hold::Across { normal, near, height };
        let m = fit_held_cylinder(&pts, side, &hold, DEFAULT_REACH);
        let m = match m {
            Err(FitError::UnboundedEnvelope { .. }) if height.is_some() => continue,
            m => m.unwrap_or_else(|e| panic!("{name}: {e}")),
        };
        check(&name, &q, &m, 1.1e-11);
        assert!(dot(m.direction, normal).abs() < 1e-14 && dot(m.direction, near) > 0.99, "{name}");
        assert_eq!(m.free, if height.is_some() { 2 } else { 3 });
        if let Some(h) = height {
            assert!((dot(m.point, normal) - dot(h, normal)).abs() < 1e-14, "{name}");
        }
        let across = cross(normal, m.direction);
        let mut best: f64 = f64::NEG_INFINITY;
        for i in 0..60_000 {
            let s = 0.003 * 10f64.powf(-9.0 * f64::from(i % 1000) / 1000.0);
            let up = if height.is_some() { 0.0 } else { s * u() };
            let p = add(add(m.point, up, normal), s * u(), across);
            let v = add(m.direction, 60.0 * s * u(), across);
            best = best.max(better(side, radius(&q, side, p, v), m.radius));
        }
        assert!(best <= m.gap + 1e-15, "{name}: {best:e} {:e}", m.gap);

        for more in [0.0, 1e-6] {
            let mut wide = m.clone();
            wide.gap += more;
            let s = held_axis_span(&pts, &wide, None).unwrap();
            let b = s.bound().unwrap();
            // Any axis of the hold that is as good: a walk that goes outward.
            let z = q.chunks_exact(3).map(|x| dot(add([x[0], x[1], x[2]], -1.0, m.point), m.direction));
            let (lo, hi) = z.fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), z| (l.min(z), h.max(z)));
            let (mut far, mut turn): (f64, f64) = (0.0, 0.0);
            let (mut now, mut best, mut step) = ([0.0; 3], 0.0, 1e-4);
            for i in 0..48_000 {
                if i % 3000 == 0 {
                    (now, best, step) = ([0.0; 3], 0.0, 1e-4);
                }
                let up = if height.is_some() { 0.0 } else { step * u() };
                let to = [now[0] + up, now[1] + step * u(), now[2] + 60.0 * step * u()];
                let p = add(add(m.point, to[0], normal), to[1], across);
                let v = unit(add(m.direction, to[2], across));
                // Its places in the planes across the axis at both ends.
                let end = |z: f64| {
                    let t = z / dot(v, m.direction);
                    let off = add(add(p, t, v), -1.0, add(m.point, z, m.direction));
                    dot(off, off).sqrt()
                };
                let e = end(lo).max(end(hi));
                if e > best && better(side, radius(&q, side, p, v), m.radius) >= -wide.gap {
                    (now, best, step) = (to, e, 1.5 * step);
                    far = far.max(e);
                    turn = f64::max(turn, dot(cross(v, m.direction), cross(v, m.direction)).sqrt().asin());
                } else {
                    step = if step < 1e-13 { 1e-4 } else { 0.95 * step };
                }
            }
            assert!(far <= b.shift_m && turn <= b.tilt_rad, "{name}: {far:e} {turn:e} {b:?}");
            loose += u32::from(b.resolved && !b.region_limited && b.shift_m > 2.0 * far);
            of += 1;
        }
    }
    // The walk loses its way in the long thin sets that only curvature holds; elsewhere it comes near.
    assert!(of > 60 && 20 * loose < of, "{loose} of {of}");
}

/// Bores whose contacts are planted square to the normal: the free fit finds the same axis, and so does the
/// held one, which may not be better.
#[test]
fn a_planted_cross_bore() {
    let mut u = random(3);
    for k in 0..12 {
        let near = unit([1.0, 0.2 * u(), 0.0]);
        let d = unit([near[0], near[1] + 0.02 * u(), 0.0]);
        let (p, r) = ([0.01, 0.02, 0.05], 0.006);
        let s = cross([0.0, 0.0, 1.0], d);
        let mut q = Vec::new();
        for j in 0..9 {
            for i in 0..24 {
                let a = std::f64::consts::TAU * f64::from(i) / 24.0;
                let touch = (j == 1 && i % 8 == 0) || (j == 7 && i % 8 == 4);
                let rho = if touch { r } else { r + 2e-5 + 3e-6 * u() };
                let z = 0.004 * f64::from(j) - 0.016;
                q.extend(add(add(add(p, z, d), rho * a.cos(), s), rho * a.sin(), [0.0, 0.0, 1.0]));
            }
        }
        let pts = PointsView::new(&q, None).unwrap();
        let hold = Hold::Across { normal: [0.0, 0.0, 1.0], near, height: None };
        let m = fit_held_cylinder(&pts, Side::Inscribed, &hold, DEFAULT_REACH).unwrap();
        check("planted", &q, &m, 1e-11);
        assert!((m.radius - r).abs() < 1e-14, "{k}: {}", m.radius - r);
        assert!(dot(cross(m.direction, d), cross(m.direction, d)).sqrt() < 1e-10);
        assert!((m.point[2] - 0.05).abs() < 1e-12);
        let params = FitParams::new(Method::MaximumInscribed);
        let free = fit_mic_cylinder(&pts, &params, &MicParams::new(0.2, 1e-9), Some(0)).unwrap();
        let FittedFeature::Cylinder { r: free_r, .. } = free.feature else { panic!() };
        assert!((free_r - m.radius).abs() < 1e-13);
        let s = m.summary().unwrap();
        assert_eq!(s.algorithm.to_string(), "fit.cylinder.mi_held@1.0.0");
        assert!(s.stats.min == 0.0 && s.certificate.unwrap().gap <= 1e-11);
    }
}

#[test]
fn refusals() {
    let mut u = random(4);
    let up = [0.0, 0.0, 1.0];
    let q = part([0.0; 3], up, 0.01, 0.03, 40, 1e-5, &mut u);
    let pts = PointsView::new(&q, None).unwrap();
    let at = Hold::At { direction: up, place: [0.0; 3] };
    let run = |hold: Hold, reach: f64| fit_held_cylinder(&pts, Side::Inscribed, &hold, reach);
    for reach in [0.0, -1.0, 1.5, f64::NAN] {
        assert_eq!(run(at, reach).unwrap_err(), FitError::InvalidParams { field: "reach" });
    }
    let bad = Hold::At { direction: up, place: [f64::NAN, 0.0, 0.0] };
    assert_eq!(run(bad, 0.5).unwrap_err(), FitError::InvalidParams { field: "hold" });
    let zero = Hold::At { direction: [0.0; 3], place: [0.0; 3] };
    assert_eq!(run(zero, 0.5).unwrap_err(), FitError::InvalidDirection);
    // The direction to slide in, or to look along, is the one that is held.
    let slide = Hold::Along { direction: up, place: [0.0; 3], slide: up };
    assert_eq!(run(slide, 0.5).unwrap_err(), FitError::InvalidDirection);
    let near = Hold::Across { normal: up, near: up, height: None };
    assert_eq!(run(near, 0.5).unwrap_err(), FitError::InvalidDirection);
    // Half a bore is open to a side.
    let half: Vec<f64> = q.chunks_exact(3).filter(|p| p[0] > 0.001).flatten().copied().collect();
    let half = PointsView::new(&half, None).unwrap();
    let slide = Hold::Along { direction: up, place: [0.0; 3], slide: [1.0, 0.0, 0.0] };
    let e = fit_held_cylinder(&half, Side::Inscribed, &slide, 0.5).unwrap_err();
    assert!(matches!(e, FitError::UnboundedEnvelope { .. }), "{e}");
}

/// `cargo test --release -p fid-fit --test held_cyl -- --ignored --nocapture`
#[test]
#[ignore]
fn time() {
    let mut u = random(5);
    for n in [1_000, 10_000, 100_000] {
        let q = part([0.0, 0.0, 0.03], [1.0, 0.01, 0.0], 0.01, 0.04, n, 1e-5, &mut u);
        let pts = PointsView::new(&q, None).unwrap();
        for side in SIDES {
            let hold = Hold::Across { normal: [0.0, 0.0, 1.0], near: [1.0, 0.0, 0.0], height: None };
            let t = std::time::Instant::now();
            let m = fit_held_cylinder(&pts, side, &hold, 0.5).unwrap();
            eprintln!("{n} {side:?}: {:?} gap {:e} boxes {} programs {}", t.elapsed(), m.gap, m.boxes, m.programs);
        }
    }
}

/// The review of a55cfa2d: a hold that leaves only rounding once it is made square is refused, whatever the
/// direction, and one that is nearly so gives an axis that obeys it to rounding.
#[test]
fn nearly_empty_holds() {
    let mut u = random(6);
    for k in 0..60 {
        let d = [0.3 + 0.01 * f64::from(k), -0.2, 0.9];
        let q = part([0.01, 0.02, 0.0], d, 0.005, 0.02, 30, 1e-5, &mut u);
        let pts = PointsView::new(&q, None).unwrap();
        for side in SIDES {
            for f in [1.0, 0.37, -3.1] {
                let near = d.map(|x| f * x);
                let e =
                    fit_held_cylinder(&pts, side, &Hold::Across { normal: d, near, height: None }, 0.5).unwrap_err();
                assert_eq!(e, FitError::InvalidDirection);
                let along = Hold::Along { direction: d, place: [0.01, 0.02, 0.0], slide: near };
                assert_eq!(fit_held_cylinder(&pts, side, &along, 0.5).unwrap_err(), FitError::InvalidDirection);
                let around = Hold::Around { direction: d, centre: [0.0; 3], place: near };
                let e = fit_held_cylinder(&pts, side, &around, 0.5).unwrap_err();
                assert_eq!(e, FitError::InvalidParams { field: "hold" });
            }
            // Two thousandths beside the normal.
            let n = unit([-0.2, 0.5 * f64::from(k % 3), 0.4]);
            let axis = unit(cross(n, d));
            let q = part([0.01, 0.02, 0.0], axis, 0.005, 0.02, 30, 1e-5, &mut u);
            let pts = PointsView::new(&q, None).unwrap();
            let hold = Hold::Across { normal: n, near: add(n, 2e-3, axis), height: None };
            let m = fit_held_cylinder(&pts, side, &hold, 0.5).unwrap();
            assert!(dot(m.direction, n).abs() < 1e-15, "{}", dot(m.direction, n));
            assert!((radius(&q, side, m.point, m.direction) - m.radius).abs() < 1e-16);
        }
    }
}

/// Points on the axis, short parts, far centres and other sizes.
#[test]
fn corners() {
    let mut u = random(7);
    let up = [0.0, 0.0, 1.0];
    // The held axis goes through a point: it counts as 0 away.
    let q = part([0.0; 3], up, 0.01, 0.03, 30, 1e-5, &mut u);
    let pts = PointsView::new(&q, None).unwrap();
    let place = [q[0], q[1], 0.0];
    let at = Hold::At { direction: up, place };
    let m = fit_held_cylinder(&pts, Side::Circumscribed, &at, 0.5).unwrap();
    let far = q.chunks_exact(3).map(|x| (x[0] - place[0]).hypot(x[1] - place[1])).fold(0.0, f64::max);
    assert!((m.radius - far).abs() < 1e-16, "{} {far}", m.radius);
    assert!(fit_held_cylinder(&pts, Side::Inscribed, &at, 0.5).is_err());

    // A centre 10 km away: the circle is a line to all purposes.
    let q = part([0.0; 3], up, 0.01, 0.03, 30, 1e-5, &mut u);
    let pts = PointsView::new(&q, None).unwrap();
    let place = [0.0; 3];
    for side in SIDES {
        let far = Hold::Around { direction: up, centre: [-1e4, 0.0, 0.0], place };
        let line = Hold::Along { direction: up, place, slide: [0.0, 1.0, 0.0] };
        let (a, b) =
            (fit_held_cylinder(&pts, side, &far, 0.5).unwrap(), fit_held_cylinder(&pts, side, &line, 0.5).unwrap());
        assert!((a.radius - b.radius).abs() < 2e-11, "{} {}", a.radius, b.radius);
        // A result of another hold is not taken for one of this.
        let mut wrong = b.clone();
        wrong.hold = at;
        let e = held_axis_span(&pts, &wrong, None).unwrap_err();
        assert_eq!(e, FitError::InvalidParams { field: "fit" });
        let mut wrong = b.clone();
        wrong.radius *= 1.001;
        assert!(held_axis_span(&pts, &wrong, None).is_err());
        assert!((b.seen_radius - 0.01).abs() < 1e-5 && b.finished);
    }

    // Two rings a tenth of a radius apart: the smallest lying cylinder is hardly held. What cannot be proven
    // has a large gap and is said to be unfinished, and no angle is more than a quarter turn.
    for (len, reach) in [(0.0011, 0.5), (0.0011, 1.0), (0.004, 1.0)] {
        let axis = [1.0, 0.0, 0.0];
        let mut q = Vec::new();
        for x in [-0.5 * len, 0.5 * len] {
            for i in 0..12 {
                let a = std::f64::consts::TAU * f64::from(i) / 12.0;
                q.extend([x, 0.01 * a.cos() + 1e-5 * u(), 0.01 * a.sin()]);
            }
        }
        let pts = PointsView::new(&q, None).unwrap();
        let hold = Hold::Across { normal: up, near: axis, height: None };
        match fit_held_cylinder(&pts, Side::Circumscribed, &hold, reach) {
            Err(FitError::UnboundedEnvelope { .. }) => {}
            r => {
                let m = r.unwrap_or_else(|e| panic!("{len} {reach}: {e}"));
                assert!(m.gap <= m.radius && (m.finished || m.gap > 1e-11), "{m:?}");
                let s = held_axis_span(&pts, &m, None).unwrap();
                assert!(s.bound().is_none_or(|b| b.tilt_rad <= std::f64::consts::FRAC_PI_2), "{s:?}");
            }
        }
    }
    for scale in [1e-3, 1e3] {
        let q: Vec<f64> = q.iter().map(|x| x * scale + 5.0 * scale).collect();
        let pts = PointsView::new(&q, None).unwrap();
        let hold = Hold::Along { direction: up, place: [5.0 * scale; 3], slide: [1.0, 0.3, 0.0] };
        for side in SIDES {
            let m = fit_held_cylinder(&pts, side, &hold, 0.5).unwrap();
            assert!(m.gap <= 1.1e-9 * 0.01 * scale + 1e-14 * scale && m.finished, "{scale} {:e}", m.gap);
        }
    }
}
