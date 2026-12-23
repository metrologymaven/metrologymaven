//! `KRN.ENV.MCC.CYL`, rule 14, and the inscribed fits: ordinary parts, short ones among them, get an answer with its
//! words. Many were refused before, most because a smaller cylinder lies across a short part.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_fit::contract::{Constraint, Fit, FitError, FitParams, FittedFeature, Method, PointsView, V3};
use fid_fit::ls_cyl::{cylinders_through, CylinderLs};
use fid_fit::mcc_cyl::MccCylinderFit;
use fid_fit::mic_cirsph::MicParams;
use fid_fit::mic_cyl::MicCylinderFit;
use fid_fit::mz_cyl::CylinderMz;
use fid_fit::proof::{NOT_PROVEN, PROVEN_NEAR};

struct Rng(u64);

impl Rng {
    /// 0 to 1.
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1_u64 << 53) as f64
    }
}

fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn unit(v: V3) -> V3 {
    let l = dot(v, v).sqrt();
    v.map(|x| x / l)
}

/// Two directions square to `d` and to each other.
fn across(d: V3) -> (V3, V3) {
    let t = if d[0].abs() < 0.6 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let k = dot(t, d);
    let e = unit([t[0] - k * d[0], t[1] - k * d[1], t[2] - k * d[2]]);
    (e, [d[1] * e[2] - d[2] * e[1], d[2] * e[0] - d[0] * e[2], d[0] * e[1] - d[1] * e[0]])
}

struct Part {
    points: Vec<V3>,
    axis: V3,
    r: f64,
    n: usize,
}

impl Part {
    /// From the first to the last point along the axis.
    fn length(&self) -> f64 {
        let at = |p: &V3| dot(*p, self.axis);
        let hi = self.points.iter().map(at).fold(f64::NEG_INFINITY, f64::max);
        hi - self.points.iter().map(at).fold(f64::INFINITY, f64::min)
    }
}

/// Shafts and holes of 0.1 to 100 mm with 2 to 5 lobes and noise, a form of 1e-6 to 1e-3 of the radius, a length of 0.6
/// to 6 radii and 8 to 400 points, somewhere in space.
fn parts(count: usize) -> Vec<Part> {
    let mut u = Rng(88_172_645_463_325_252);
    (0..count)
        .map(|k| {
            let n = [8, 12, 20, 40, 100, 400][k % 6];
            let form = [1e-6, 1e-5, 1e-4, 1e-3][(k / 6) % 4];
            let aspect = [0.6, 2.0, 6.0][(k / 24) % 3];
            let r = 10_f64.powf(-4.0 + 3.0 * u.next());
            let axis = unit([u.next() - 0.5, u.next() - 0.5, u.next() - 0.5]);
            let (e1, e2) = across(axis);
            let (lobes, phase) = (2.0 + (4.0 * u.next()).floor(), core::f64::consts::TAU * u.next());
            let at = [u.next() - 0.5, u.next() - 0.5, u.next() - 0.5];
            let points = (0..n).map(|i| {
                let t = if k % 2 == 0 { i as f64 * 2.399_963 } else { u.next() * core::f64::consts::TAU };
                let z = aspect * r * u.next();
                let off = 0.5 * (lobes * t + phase).cos() + 0.5 * (u.next() - 0.5);
                let rho = r * (1.0 + form * off);
                [0, 1, 2].map(|j| at[j] + z * axis[j] + rho * (t.cos() * e1[j] + t.sin() * e2[j]))
            });
            Part { points: points.collect(), axis, r, n }
        })
        .collect()
}

/// The radius of the smallest circle about `p`: the textbook way, point by point.
fn circle(p: &[[f64; 2]]) -> f64 {
    let far = |c: [f64; 2], q: [f64; 2]| (q[0] - c[0]).hypot(q[1] - c[1]);
    let two = |a: [f64; 2], b: [f64; 2]| ([0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])], 0.5 * far(a, b));
    let three = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| {
        let (u, v) = ([b[0] - a[0], b[1] - a[1]], [c[0] - a[0], c[1] - a[1]]);
        let (det, uu, vv) = (2.0 * (u[0] * v[1] - u[1] * v[0]), u[0] * u[0] + u[1] * u[1], v[0] * v[0] + v[1] * v[1]);
        let w = [(v[1] * uu - u[1] * vv) / det, (u[0] * vv - v[0] * uu) / det];
        ([a[0] + w[0], a[1] + w[1]], w[0].hypot(w[1]))
    };
    let out = |(c, r): ([f64; 2], f64), q: [f64; 2]| far(c, q) > r * (1.0 + 1e-13);
    let mut best = (p[0], 0.0);
    for i in 1..p.len() {
        if out(best, p[i]) {
            best = (p[i], 0.0);
            for j in 0..i {
                if out(best, p[j]) {
                    best = two(p[i], p[j]);
                    for k in 0..j {
                        if out(best, p[k]) {
                            best = three(p[i], p[j], p[k]);
                        }
                    }
                }
            }
        }
    }
    best.1
}

/// The radius of the smallest cylinder about the points with the direction `d`.
fn around(points: &[V3], d: V3) -> f64 {
    let (e1, e2) = across(d);
    let o = points[0];
    let flat: Vec<[f64; 2]> =
        points.iter().map(|p| [p[0] - o[0], p[1] - o[1], p[2] - o[2]]).map(|w| [dot(w, e1), dot(w, e2)]).collect();
    circle(&flat)
}

/// The smallest radius that a scan of the directions near `d` and descents from the best of them find. It knows nothing
/// of how the fit searches.
fn scan(part: &Part, reach: f64) -> f64 {
    let (e1, e2) = across(part.axis);
    let lean = |a: f64, b: f64| unit([0, 1, 2].map(|j| part.axis[j] + a * e1[j] + b * e2[j]));
    let mut seen = Vec::new();
    for i in 0..=24 {
        for j in 0..=24 {
            let (a, b) = (reach * (f64::from(i) / 12.0 - 1.0), reach * (f64::from(j) / 12.0 - 1.0));
            if a.hypot(b) <= reach {
                seen.push((around(&part.points, lean(a, b)), a, b));
            }
        }
    }
    seen.push((around(&part.points, part.axis), 0.0, 0.0));
    seen.sort_by(|x, y| x.0.total_cmp(&y.0));
    let mut best = f64::INFINITY;
    for &(mut f, mut a, mut b) in seen.iter().take(4) {
        let mut step = reach / 12.0;
        while step > 1e-9 {
            let near = [(step, 0.0), (-step, 0.0), (0.0, step), (0.0, -step)];
            let next = near.map(|(x, y)| (a + x, b + y)).into_iter().filter(|(x, y)| x.hypot(*y) <= reach);
            let next = next.map(|(x, y)| (around(&part.points, lean(x, y)), x, y)).min_by(|x, y| x.0.total_cmp(&y.0));
            match next {
                Some(n) if n.0 < f => (f, a, b) = n,
                _ => step /= 2.0,
            }
        }
        best = best.min(f);
    }
    best
}

/// Most parts with enough points get a proven answer, every other one an answer or the reason why its axis is not that of
/// the part, and none that is called proven is beaten by the scan.
#[test]
fn shafts_get_an_answer_with_its_words() {
    let (mut proven, mut open, mut refused, mut checked) = (0, 0, 0, 0);
    for (k, part) in parts(216).iter().enumerate() {
        let xyz = part.points.concat();
        let pts = PointsView::new(&xyz, None).unwrap();
        let params = FitParams::new(Method::MinimumCircumscribed);
        let (r, words) = match MccCylinderFit.fit_judged(&pts, &params, Some(1)) {
            Ok(x) => x,
            Err(e) => {
                assert!(["flagged_fit", "axis_ambiguous"].contains(&e.code()) && part.n < 40, "{k}: {e}");
                refused += 1;
                continue;
            }
        };
        let FittedFeature::Cylinder { d, r: radius, .. } = r.feature else { panic!() };
        let gap = r.certificate.unwrap().gap;
        if words == NOT_PROVEN {
            open += 1;
            continue;
        }
        assert_eq!(words, PROVEN_NEAR);
        proven += 1;
        // Fewer than 20 points can lie as well on another cylinder than the planted one.
        // It goes round the part: less than half way to where a shaft of this length would lie across.
        if part.n >= 20 {
            assert!((radius / part.r - 1.0).abs() < 0.05, "{k}: {radius} for {}", part.r);
            assert!(dot(d, part.axis).abs() > (0.5 * part.length() / (2.0 * part.r)).atan().cos(), "{k}: {d:?}");
        }
        if part.n <= 40 {
            // Well inside of the region, whose axis is the least-squares one.
            let least = scan(part, 0.9 * part.length() / (2.0 * part.r));
            assert!(least >= radius - gap - 1e-15, "{k}: {least} below {radius} by more than {gap}");
            assert!(gap <= 1.1e-4 * (r.stats.max - r.stats.min) + 1e-10);
            checked += 1;
        }
    }
    println!("{proven} {open} {refused} {checked}");
    assert!(proven > 150 && refused < 30 && checked > 80, "{proven} {open} {refused} {checked}");
}

#[test]
fn holes_get_an_answer_with_its_words() {
    let (mut proven, mut open, mut refused) = (0, 0, std::collections::BTreeMap::new());
    let mut doubted = 0;
    for (k, part) in parts(216).iter().enumerate() {
        let xyz = part.points.concat();
        let pts = PointsView::new(&xyz, None).unwrap();
        let fit = MicCylinderFit { mic: MicParams::new(0.2, 1e-9) };
        match fit.fit_judged(&pts, &FitParams::new(Method::MaximumInscribed), Some(1)) {
            Ok((r, words)) => {
                let FittedFeature::Cylinder { r: radius, .. } = r.feature else { panic!() };
                let inside = r.residuals.iter().all(|x| *x >= -1e-12);
                assert!(inside && radius > 0.0, "{k}");
                // The largest cylinder is found, but the points allow the feature another diameter.
                let ls = CylinderLs.fit_flagged(&pts, &FitParams::new(Method::LeastSquares), Some(1));
                if words == NOT_PROVEN && matches!(ls, Ok((_, true))) {
                    assert!(part.n < 40, "{k}");
                    doubted += 1;
                } else if words == NOT_PROVEN {
                    open += 1;
                } else {
                    assert_eq!(words, PROVEN_NEAR);
                    proven += 1;
                }
            }
            Err(e) => {
                // Eight or twelve points at random places.
                assert!(e.code() != "axis_ambiguous" || part.n < 20, "{k}: {e}");
                *refused.entry(e.code()).or_insert(0) += 1;
            }
        }
    }
    // The unbounded ones have their axis at the end of the region: with few points the largest cylinder has no place.
    let known = |c: &str| ["unbounded_envelope", "axis_ambiguous"].contains(&c);
    assert!(proven + doubted > 190 && doubted < 30, "{proven} {doubted} {open} {refused:?}");
    assert!(refused.keys().all(|c| known(c)), "{refused:?}");
}

/// Few points can lie on two cylinders. The refusal names both, a direction from the user or the normals of the points
/// decides, and of parts that lie on one no more than the review allowed are refused.
#[test]
fn points_on_two_cylinders() {
    let mut u = Rng(88_172_645_463_325_252);
    let (mut refused, mut across, mut own_was_right, mut made, mut doubted) = (0, 0, 0, 0, 0);
    let mut unmade = Vec::new();
    for k in 0..3000 {
        let r = 10_f64.powf(-3.0 + 1.7 * u.next());
        let len = r * 10_f64.powf(-1.0 + 2.3 * u.next());
        let (levels, n) = ([2, 2, 3, 3, 4][k % 5], [3, 4, 5, 6, 8, 12][k / 5 % 6]);
        let (form, phase) = (r * 10_f64.powf(-5.5 + 1.5 * u.next()), u.next());
        let (mut xyz, mut normals) = (Vec::new(), Vec::new());
        for i in 0..levels * n {
            let t = phase + core::f64::consts::TAU * (i % n) as f64 / n as f64;
            let rho = r + form * (u.next() - 0.5);
            xyz.extend([rho * t.cos(), rho * t.sin(), len * (i / n) as f64 / (levels - 1) as f64]);
            normals.extend([t.cos(), t.sin(), 0.0]);
        }
        let pts = PointsView::new(&xyz, None).unwrap();
        let mut params = FitParams::new(Method::LeastSquares);
        let axis = |r: &fid_fit::contract::FitResult| {
            let FittedFeature::Cylinder { d, r, .. } = r.feature else { panic!() };
            (d, r)
        };
        let e = match CylinderLs.fit(&pts, &params, Some(0)) {
            Ok(fit) => {
                assert!(axis(&fit).0[2] > 0.9, "{k}: {:?} was not refused", fit.feature);
                continue;
            }
            Err(e @ FitError::AxisAmbiguous { .. }) => e,
            Err(_) => continue,
        };
        refused += 1;
        let FitError::AxisAmbiguous { own, others, .. } = e else { panic!() };
        let near_z = |s: &fid_fit::contract::Seen| s.direction[2] > 0.9 && (s.radius / r - 1.0).abs() < 0.05;
        across += usize::from(!near_z(&own));
        own_was_right += usize::from(near_z(&own));
        assert!([own].iter().chain(others.iter().flatten()).any(near_z), "{k}: the right one is not named: {e}");
        let says = e.to_string();
        for seen in [own].iter().chain(others.iter().flatten()) {
            assert!(says.contains(&format!("diameter {:.3} mm along [", seen.radius * 2e3)), "{says}");
        }
        assert!(says.contains("one more height") && says.contains("near = ["), "{says}");

        params.constraints.push(Constraint::NearAxisDirection([0.05, -0.05, -1.0]));
        let given = CylinderLs.fit_flagged(&pts, &params, Some(0));
        let seen = PointsView::new(&xyz, Some(&normals)).unwrap();
        let normal = CylinderLs.fit_flagged(&seen, &FitParams::new(Method::LeastSquares), Some(0));
        for fit in [given, normal] {
            match fit {
                Ok((fit, doubt)) => {
                    doubted += usize::from(doubt);
                    let (d, radius) = axis(&fit);
                    assert!(d[2].abs() > 0.9 && (radius / r - 1.0).abs() < 0.05, "{k}: {d:?} {radius} for {r}");
                    made += 1;
                }
                Err(e) => unmade.push((k, levels, n, e.to_string())),
            }
        }
    }
    println!(
        "{refused} refused, {across} across, {own_was_right} right; {made} made, {doubted} with a doubt, {unmade:#?}"
    );
    assert!(50 * doubted < made, "{doubted} of {made}");
    assert!(across > 50 && own_was_right > 10, "{across} {own_was_right}");
    assert!(unmade.is_empty(), "{unmade:?}");
}

/// The envelopes take the direction too, and one that no cylinder has is said to be so.
#[test]
fn envelopes_near_a_direction() {
    let form = [[0.0, 4e-6, 1e-6, 5e-6], [2e-6, 3e-6, 6e-6, 0.0]];
    let round = [[1.0, 0.0], [0.0, 1.0], [-1.0, 0.0], [0.0, -1.0]];
    let mut xyz = Vec::new();
    for (off, z) in form.into_iter().zip([0.0, 0.01]) {
        for (off, [x, y]) in off.into_iter().zip(round) {
            let r = 0.05 + off;
            xyz.extend([r * x, r * y, z]);
        }
    }
    let pts = PointsView::new(&xyz, None).unwrap();
    let inscribed = MicCylinderFit { mic: MicParams::new(0.2, 1e-9) };
    let fits: [(&dyn Fit, Method); 2] =
        [(&MccCylinderFit, Method::MinimumCircumscribed), (&inscribed, Method::MaximumInscribed)];
    for (fit, method) in fits {
        let mut params = FitParams::new(method);
        let e = fit.fit_judged(&pts, &params, Some(1)).unwrap_err();
        assert_eq!(e.code(), "axis_ambiguous", "{e}");
        params.constraints = vec![Constraint::NearAxisDirection([0.0, 0.1, 1.0])];
        let (made, _) = fit.fit_judged(&pts, &params, Some(1)).unwrap();
        let FittedFeature::Cylinder { d, r, .. } = made.feature else { panic!() };
        assert!(d[2] > 0.99 && (r - 0.05).abs() < 1e-5, "{d:?} {r}");
        params.constraints.push(Constraint::FixedAxisDirection([0.0, 0.0, 1.0]));
        assert_eq!(fit.fit(&pts, &params, Some(1)).unwrap_err().code(), "invalid_params");
    }
}

/// Holes and shafts of six sizes, probed at two heights with three or four points, form in whole micrometres up to six.
/// With a direction that is up to 5 degrees off, every fit gives the right diameter and axis or says what is missing.
/// Without one the least-squares and the minimum-zone fit never give another diameter.
#[test]
fn two_rings_of_a_few_points() {
    let sizes = [(100.0, 2.5), (100.0, 10.0), (40.0, 5.0), (20.0, 10.0), (20.0, 20.0), (20.0, 60.0)];
    let inscribed = MicCylinderFit { mic: MicParams::new(0.2, 1e-9) };
    let fits: [(&str, &dyn Fit, Method, usize); 4] = [
        ("ls", &CylinderLs, Method::LeastSquares, 300),
        ("mz", &CylinderMz, Method::MinimumZone, 2),
        ("mc", &MccCylinderFit, Method::MinimumCircumscribed, 2),
        ("mi", &inscribed, Method::MaximumInscribed, 2),
    ];
    let mut u = Rng(88_172_645_463_325_252);
    let mut free = [0, 0, 0];
    for (name, fit, method, count) in fits {
        for (d, length) in sizes {
            for n in [3, 4] {
                let (mut made, mut refused) = ([0; 3], std::collections::BTreeMap::new());
                for _ in 0..count {
                    let mut xyz = Vec::new();
                    for i in 0..2 * n {
                        let t = core::f64::consts::TAU * (i % n) as f64 / n as f64;
                        let rho = 0.5e-3 * d + 1e-6 * (7.0 * u.next()).floor();
                        xyz.extend([rho * t.cos(), rho * t.sin(), 1e-3 * length * (i / n) as f64]);
                    }
                    let pts = PointsView::new(&xyz, None).unwrap();
                    let right = |r: &fid_fit::contract::FitResult| {
                        let FittedFeature::Cylinder { d: axis, r, .. } = r.feature else { panic!() };
                        let lean = axis[0].hypot(axis[1]) / axis[2].abs();
                        assert!((r - 0.5e-3 * d).abs() < 1.5e-5, "{name} D{d}x{length} 2x{n}: {r}");
                        assert!(lean < 5.0 * 6e-3 / length, "{name} D{d}x{length} 2x{n}: {lean}");
                    };
                    for (k, off) in [0.0_f64, 2.0, 5.0].into_iter().enumerate() {
                        let mut params = FitParams::new(method);
                        let off = off.to_radians();
                        params.constraints.push(Constraint::NearAxisDirection([
                            off.sin() * 0.6,
                            off.sin() * 0.8,
                            off.cos(),
                        ]));
                        match fit.fit_judged(&pts, &params, Some(0)) {
                            Ok((r, _)) => {
                                right(&r);
                                made[k] += 1;
                            }
                            Err(e) => *refused.entry(e.code()).or_insert(0) += 1,
                        }
                    }
                    if name == "ls" || name == "mz" {
                        match fit.fit(&pts, &FitParams::new(method), Some(0)) {
                            Ok(r) => {
                                right(&r);
                                free[0] += 1;
                            }
                            Err(FitError::AxisAmbiguous { .. }) => free[1] += 1,
                            Err(_) => free[2] += 1,
                        }
                    }
                }
                println!("{name} D{d}x{length} 2x{n}: {made:?} of {count}, {refused:?}");
                if name == "ls" {
                    assert_eq!(made, [count; 3], "{refused:?}");
                }
            }
        }
    }
    println!("without a direction: {free:?}");
}

/// The question whether another cylinder fits as well, for a feature that was fitted before such points were refused.
#[test]
fn the_cylinders_through_points() {
    let rings = |n: usize, heights: &[f64]| -> Vec<f64> {
        let at = |z: f64| {
            (0..n).flat_map(move |i| {
                let t = core::f64::consts::TAU * i as f64 / n as f64;
                let r = 0.01 + 1e-6 * ((7 * i + (z * 1e3) as usize) % 5) as f64;
                [r * t.cos(), r * t.sin(), z]
            })
        };
        heights.iter().flat_map(|z| at(*z)).collect()
    };
    let xyz = rings(4, &[0.0, 0.01]);
    let found = cylinders_through(&PointsView::new(&xyz, None).unwrap()).unwrap();
    assert_eq!(found.len(), 3, "{found:?}");
    let good: Vec<_> = found.iter().filter(|c| (c.radius - 0.01).abs() < 1e-5).collect();
    assert!(good.len() == 1 && good[0].direction[2] > 0.99 && good[0].form < 1e-5, "{found:?}");
    assert!(good[0].point[0].hypot(good[0].point[1]) < 1e-5, "{found:?}");
    // The one that was shown as a diameter of 17.32 mm.
    assert_eq!(found.iter().filter(|c| (2e3 * c.radius - 17.32).abs() < 0.02 && c.form < 1e-5).count(), 2, "{found:?}");
    for xyz in [rings(4, &[0.0, 0.004, 0.01]), rings(8, &[0.0, 0.01]), rings(40, &[0.0, 0.005, 0.01])] {
        let found = cylinders_through(&PointsView::new(&xyz, None).unwrap()).unwrap();
        assert!(found.len() == 1 && (found[0].radius - 0.01).abs() < 1e-5, "{found:?}");
    }
}
