//! `KRN.LSQ.AXIS.CYL`: points at a few places never give the diameter of another cylinder without a word, also where one
//! of them is a stray one, where places are touched again and again, and where the direction is known.
#![allow(clippy::unwrap_used, clippy::panic, clippy::result_large_err)]

use fid_fit::contract::{Constraint, Fit, FitError, FitParams, FittedFeature, Method, PointsView, V3};
use fid_fit::ls_cyl::CylinderLs;
use fid_fit::mcc_cyl::MccCylinderFit;
use fid_fit::mic_cirsph::MicParams;
use fid_fit::mic_cyl::MicCylinderFit;
use fid_fit::mz_cyl::CylinderMz;

const Z: V3 = [0.0, 0.0, 1.0];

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

/// Axis, diameter, and whether the answer carries a doubt.
fn fit(by: &dyn Fit, method: Method, mm: &[V3], near: Option<V3>) -> Result<(V3, f64, bool), FitError> {
    let xyz: Vec<f64> = mm.iter().flatten().map(|x| x * 1e-3).collect();
    let mut params = FitParams::new(method);
    params.constraints.extend(near.map(Constraint::NearAxisDirection));
    let (made, doubt) = by.fit_flagged(&PointsView::new(&xyz, None).unwrap(), &params, Some(0))?;
    let FittedFeature::Cylinder { d, r, .. } = made.feature else { panic!() };
    Ok((d, 2e3 * r, doubt))
}

fn ls(mm: &[V3], near: Option<V3>) -> Result<(V3, f64, bool), FitError> {
    fit(&CylinderLs, Method::LeastSquares, mm, near)
}

/// The range of the diameters that a refusal names, mm.
fn range(e: &FitError) -> [f64; 2] {
    let FitError::AxisAmbiguous { radii, .. } = e else { panic!("{e}") };
    radii.map(|r| 2e3 * r)
}

/// Eight points of half a bore, D50, one of them 0.1 mm off. All of them lie exactly on a cylinder of 29.47 mm that
/// goes across.
const HALF_BORE: [V3; 8] = [
    [25.1, 0.0, 0.0],
    [12.5, 21.6506, 0.0],
    [-12.5, 21.6506, 0.0],
    [-25.0, 0.0, 0.0],
    [25.0, 0.0, 20.0],
    [12.5, 21.6506, 20.0],
    [-12.5, 21.6506, 20.0],
    [-25.0, 0.0, 20.0],
];

/// The same kind with a small form and a small lean; the wrong one has 26.07 mm.
const LEANING: [V3; 8] = [
    [14.633_376, -20.205_194, -0.976_238],
    [24.820_512, 2.532_368, -0.926_268],
    [10.289_193, 22.748_087, 0.046_164],
    [-14.489_481, 20.309_044, 0.972_636],
    [15.267_767, -20.575_698, 13.671_538],
    [25.396_850, 2.241_909, 13.725_379],
    [10.865_663, 22.457_762, 14.697_808],
    [-13.913_294, 20.018_911, 15.624_295],
];

#[test]
fn a_stray_point_hides_nothing() {
    let inscribed = MicCylinderFit { mic: MicParams::new(0.2, 1e-9) };
    let fits: [(&dyn Fit, Method); 4] = [
        (&CylinderLs, Method::LeastSquares),
        (&CylinderMz, Method::MinimumZone),
        (&MccCylinderFit, Method::MinimumCircumscribed),
        (&inscribed, Method::MaximumInscribed),
    ];
    for (points, wrong) in [(HALF_BORE, 29.4745), (LEANING, 26.0652)] {
        for (by, method) in fits {
            let e = fit(by, method, &points, None).unwrap_err();
            let [least, most] = range(&e);
            assert!(least < wrong + 0.1 && most > 49.8, "{method:?}: {e}");
            let says = e.to_string();
            assert!(says.contains("not proven") && says.contains("near = [0, 0, 1] if that is along z"), "{says}");
            let (d, diameter, _) = match fit(by, method, &points, Some(Z)) {
                Ok(made) => made,
                // Half a bore does not hold the largest cylinder inside of it.
                Err(FitError::UnboundedEnvelope { .. }) if method == Method::MaximumInscribed => continue,
                Err(e) => panic!("{method:?}: {e}"),
            };
            assert!(d[2] > 0.99 && (diameter - 50.0).abs() < 0.2, "{method:?}: {diameter} {d:?}");
        }
    }
}

/// Two rings of three points, turned by 60 degrees: four cylinders go exactly through them, and three of those have
/// their axis within 30 degrees of the hole's.
#[test]
fn a_direction_hides_nothing() {
    let (a, b) = (12.5, 21.6506);
    let points = [[25.0, 0.0, 0.0], [-a, b, 0.0], [-a, -b, 0.0], [a, b, 5.0], [-25.0, 0.0, 5.0], [a, -b, 5.0]];
    for near in [None, Some(Z), Some([0.05, 0.05, 1.0])] {
        // Near the direction they are so alike that the answer is given with its doubt.
        match ls(&points, near) {
            Ok((_, diameter, doubt)) => assert!(near.is_some() && doubt && diameter > 48.3 && diameter < 50.01),
            Err(_) => assert!(near.is_none()),
        }
        let xyz: Vec<f64> = points.iter().flatten().map(|x| x * 1e-3).collect();
        let mut params = FitParams::new(Method::LeastSquares);
        params.constraints.extend(near.map(Constraint::NearAxisDirection));
        let e = CylinderLs.fit(&PointsView::new(&xyz, None).unwrap(), &params, Some(0)).unwrap_err();
        let [least, most] = range(&e);
        assert!(least < 48.4 && most > 49.99, "{e}");
        assert_eq!(e.to_string().contains("exact direction of the axis"), near.is_some(), "{e}");
    }
}

/// Seven places on a hole of 4.6 mm, one of them 0.4 mm off: nothing is left over to find it, and the lowest cylinder has
/// 2.6 mm. No diameter is given.
#[test]
fn seven_places_and_a_stray_one() {
    let mut u = Rng(88_172_645_463_325_252);
    let mut refused = 0;
    for _ in 0..200 {
        let (phase, arc, length) = (u.next(), 0.5 + 0.5 * u.next(), 1.0 + 3.0 * u.next());
        let points: Vec<V3> = (0..7)
            .map(|i| {
                let t = core::f64::consts::TAU * (phase + arc * f64::from(i % 3) / 3.0);
                let r = 2.3 + 0.01 * (u.next() - 0.5) + if i == 3 { 0.4 } else { 0.0 };
                [r * t.cos(), r * t.sin(), length * f64::from(i / 3) / 2.0]
            })
            .collect();
        match ls(&points, None) {
            Ok((d, diameter, _)) => assert!(d[2].abs() > 0.8 && (diameter - 4.6).abs() < 2.0, "{diameter} {d:?}"),
            Err(_) => refused += 1,
        }
    }
    assert!(refused > 190, "{refused}");
}

/// Eight places, each touched eight times, are eight places.
#[test]
fn touches_are_not_places() {
    let mut u = Rng(88_172_645_463_325_252);
    for _ in 0..5 {
        let mut points = Vec::new();
        for i in 0..64 {
            let t = core::f64::consts::FRAC_PI_2 * f64::from(i % 4);
            let r = 10.0 + 1e-3 * (u.next() - 0.5);
            points.push([r * t.cos(), r * t.sin(), if i % 8 < 4 { 0.0 } else { 10.0 }]);
        }
        let e = ls(&points, None).unwrap_err();
        assert!(range(&e)[0] < 17.4 && range(&e)[1] > 19.99, "{e}");
        let (d, diameter, _) = ls(&points, Some(Z)).unwrap();
        assert!(d[2] > 0.999 && (diameter - 20.0).abs() < 0.002, "{diameter}");
    }
}

/// `count` random holes of each kind, half of them with a stray point of 0.02 to 0.5 mm, a third touched up to nine
/// times at each place. No answer without a refusal is that of another cylinder.
fn holes(count: usize) {
    let kinds = [(2, 3), (2, 4), (2, 5), (2, 6), (2, 8), (3, 3), (3, 4), (3, 5), (4, 4), (3, 8), (4, 8)];
    let next = std::sync::atomic::AtomicUsize::new(0);
    let one = |(levels, n): (usize, usize)| {
        let mut u = Rng(88_172_645_463_325_252 + 7919 * (100 * levels + n) as u64);
        // Refused, and wrong, without a direction and with one; each without a stray point and with one.
        let (mut refused, mut wrong) = ([[0; 2]; 2], [[0; 2]; 2]);
        let (mut why, mut reasons, mut other, mut doubted) = (Vec::new(), Vec::new(), 0, 0);
        for k in 0..count {
            let r = 10_f64.powf(0.3 + 1.4 * u.next());
            let length = 2.0 * r * 10_f64.powf(-1.0 + 1.5 * u.next());
            let form = if u.next() < 0.7 { 0.02 * u.next() } else { 2e-3 * r * u.next() };
            let (phase, turn) = (u.next(), if u.next() < 0.5 { 0.0 } else { u.next() });
            let (stray, at) = (k % 2, (u.next() * (levels * n) as f64) as usize);
            let off = (0.02 + 0.48 * u.next()) * if u.next() < 0.5 { -1.0 } else { 1.0 };
            let touches = if k % 3 == 0 { 1 + (u.next() * 9.0) as usize } else { 1 };
            let lean = [0.1 * (u.next() - 0.5), 0.1 * (u.next() - 0.5), 1.0];
            let mut points = Vec::new();
            for i in 0..levels * n {
                let (level, place) = ((i / n) as f64, (i % n) as f64);
                let t = core::f64::consts::TAU * (phase + (place + turn * level) / n as f64);
                let rho = r + form * (u.next() - 0.5) + if stray == 1 && i == at { off } else { 0.0 };
                for _ in 0..touches {
                    let rho = rho + 1e-3 * (u.next() - 0.5);
                    points.push([rho * t.cos(), rho * t.sin(), length * level / (levels - 1) as f64]);
                }
            }
            for (known, near) in [None, Some(lean)].into_iter().enumerate() {
                match ls(&points, near) {
                    Err(e) => {
                        if !matches!(e, FitError::AxisAmbiguous { .. }) {
                            // For another reason, such as a stray point as far off as the hole is deep.
                            other += 1;
                            continue;
                        }
                        refused[known][stray] += 1;
                        reasons.push(format!("D{:.3} x {length:.3}, {off:.3}: {e}", 2.0 * r));
                    }
                    Ok((.., true)) => doubted += 1,
                    Ok((d, diameter, false)) => {
                        let most = 0.04 * r + 6.0 * (form + if stray == 1 { off.abs() } else { 0.0 });
                        // An axis within the 30 degrees of `lean`, whose cylinder has the size of the hole, is what was
                        // asked for.
                        if d[2].abs() < 0.83 || (diameter - 2.0 * r).abs() > most {
                            wrong[known][stray] += 1;
                            why.push(format!("D{:.3} x {length:.3}: {diameter:.3} along {d:?}", 2.0 * r));
                        }
                    }
                }
            }
        }
        let part = |x: [i32; 2]| x.map(|x| 200.0 * f64::from(x) / count as f64);
        println!(
            "{levels}x{n}: refused {:.1?} % without a direction, {:.1?} % with, {other} for another reason; {doubted} in doubt; wrong {wrong:?}",
            part(refused[0]),
            part(refused[1])
        );
        assert_eq!(wrong, [[0; 2]; 2], "{levels}x{n}: {why:?}");
        if levels * n >= 10 && n >= 5 {
            assert!(
                refused.iter().flatten().all(|x| 200 * x <= count as i32),
                "{levels}x{n}: {refused:?} {reasons:#?}"
            );
        }
    };
    let work = || {
        while let Some(kind) = kinds.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
            one(*kind);
        }
    };
    if cfg!(target_family = "wasm") {
        // It has no threads.
        return work();
    }
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(work);
        }
    });
}

#[test]
fn no_hole_gets_another_diameter() {
    holes(60);
}

/// As the test before, 5 000 of each kind.
#[test]
#[ignore = "takes minutes; run by hand after a change of the limits"]
fn no_hole_gets_another_diameter_of_many() {
    holes(5000);
}
