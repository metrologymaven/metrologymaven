//! A bore as a datum feature (`fid_gps::drf::bore_sim`): the gate, the frame it gives beside a plane, and the
//! bounds on the axis. The bores are made here: planted contacts stand proud of a rougher wall, so that the
//! largest empty cylinder is known.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_fit::axis_span::AxisSpan;
use fid_fit::contract::{Fit, FittedFeature, PointsView};
use fid_fit::held_cyl::{HeldCylinder, Hold};
use fid_fit::mcc_cyl::{CrossOutcome, Optimality};
use fid_fit::mic_cirsph::MicParams;
use fid_fit::mic_cyl::{fit_mic_cylinder, MicCylinder, MicCylinderFit};
use fid_gps::dmt::{AlgId, DmtKey};
use fid_gps::drf::bore_sim::{
    accept_bore, accept_held, bore_params, mic_algorithm_id, simulate_bore, simulate_bore_axis, simulate_held,
    simulate_shaft_axis, BORE_BOUNDARY, BORE_REGION, MIC_SEED,
};
use fid_gps::drf::build::SimGeometry;
use fid_gps::drf::cyl_sim::{build_measured_drf, CylinderSide, MeasuredFeature, MeasuredKind, Simulators};
use fid_gps::drf::plane_sim::{AxisLean, Orientation, SimError};
use std::f64::consts::TAU;

const R: f64 = 0.01;
const X: f64 = 0.03;
const Y: f64 = -0.02;

/// A bore along z about (X, Y), 40 mm deep: the wall is 20 um farther out than two rings of three contacts.
fn bore() -> Vec<f64> {
    let mut q = Vec::new();
    for k in 0..9 {
        for i in 0..24 {
            let a = TAU * f64::from(i) / 24.0;
            let touch = (k == 1 && i % 8 == 0) || (k == 7 && i % 8 == 4);
            let r = if touch { R } else { R + 2e-5 + 3e-6 * (5.0 * a + f64::from(k)).sin() };
            q.extend([X + r * a.cos(), Y + r * a.sin(), 0.005 * f64::from(k)]);
        }
    }
    q
}

fn plane() -> Vec<f64> {
    (0..5).flat_map(|i| (0..5).flat_map(move |j| [0.015 * f64::from(i), 0.015 * f64::from(j) - 0.04, 0.0])).collect()
}

fn record(q: &[f64], fixed: Option<[f64; 3]>) -> MicCylinder {
    let pts = PointsView::new(q, None).unwrap();
    fit_mic_cylinder(&pts, &bore_params(fixed), &MicParams::new(BORE_REGION, BORE_BOUNDARY), Some(MIC_SEED)).unwrap()
}

#[test]
fn the_bore_is_the_planted_one_and_the_fit_traits() {
    let q = bore();
    for fixed in [None, Some([0.0, 0.0, 1.0])] {
        let (r, ev) = simulate_bore("B", &q, fixed).unwrap();
        let FittedFeature::Cylinder { p, d, r: rad } = r.feature else { panic!() };
        assert!((rad - R).abs() < 1e-12 && (p[0] - X).abs() < 1e-10 && (p[1] - Y).abs() < 1e-10, "{p:?} {rad}");
        assert!(d[0].abs() < 1e-9 && d[1].abs() < 1e-9 && d[2].abs() > 0.999);
        assert_eq!((ev.optimality, ev.cross_check, ev.proven), ("global_in_region", Some("passed"), true));
        assert_eq!(ev.orientation.as_str(), if fixed.is_some() { "fixed" } else { "free" });
        assert!(ev.objective == rad && ev.points == 216 && ev.contacts.len() >= 3);
        let mic = MicParams::new(BORE_REGION, BORE_BOUNDARY);
        let pts = PointsView::new(&q, None).unwrap();
        assert_eq!(MicCylinderFit { mic }.fit(&pts, &bore_params(fixed), Some(MIC_SEED)).unwrap(), r);
    }
}

/// A cross hole over the plane A, along x turned by 0.01 rad about z: the wall is 20 um farther out than two
/// rings of three contacts.
fn cross_hole(turn: f64) -> (Vec<f64>, [f64; 3]) {
    let d = [turn.cos(), turn.sin(), 0.0];
    let s = [-turn.sin(), turn.cos(), 0.0];
    let mut q = Vec::new();
    for k in 0..9 {
        for i in 0..24 {
            let a = TAU * f64::from(i) / 24.0;
            let touch = (k == 1 && i % 8 == 0) || (k == 7 && i % 8 == 4);
            let r = if touch { R } else { R + 2e-5 + 3e-6 * (5.0 * a + f64::from(k)).sin() };
            let z = 0.005 * f64::from(k) - 0.02;
            q.extend(
                [0, 1, 2]
                    .map(|j| [X, Y, 0.025][j] + z * d[j] + r * a.cos() * s[j] + if j == 2 { r * a.sin() } else { 0.0 }),
            );
        }
    }
    (q, d)
}

/// The second datum of a frame is square to the first and free about its normal: the frame turns with the hole.
#[test]
fn a_cross_hole_is_held_square_to_the_first_plane() {
    let (a, (b, d)) = (plane(), cross_hole(0.01));
    let chain = ["fit.plane.tan_minimax@1.0.0", "fit.cylinder.mi@1.0.0", "fit.cylinder.mc@1.0.0"];
    let feature = |label, xyz, nominal, kind| MeasuredFeature { label, xyz, nominal, kind };
    let row = DmtKey::parse("dmt:asme/datum_frame/rmb@1").unwrap();
    for side in [CylinderSide::Internal, CylinderSide::External] {
        let features = [
            feature("A", &a, [0.0, 0.0, -1.0], MeasuredKind::Plane),
            feature("B", &b, [1.0, 0.0, 0.0], MeasuredKind::Cylinder(side)),
        ];
        let m = build_measured_drf(&features, &sims(&chain).unwrap(), &row).unwrap();
        let SimGeometry::Axis { point, direction } = m.datums()[1].geometry else { panic!() };
        let ev = &m.evidence()[1];
        assert_eq!((ev.orientation.as_str(), ev.optimality, ev.seed), ("about_z", "global_in_region", None));
        assert!(direction[2].abs() < 1e-15 && direction[0] > 0.999, "{direction:?}");
        if side == CylinderSide::Internal {
            assert!((ev.objective - R).abs() < 1e-13 && ev.proven && ev.contacts.len() == 6, "{ev:?}");
            assert!((direction[1] - d[1]).abs() < 1e-10 && (point[2] - 0.025).abs() < 1e-11);
        }
    }
    let m = build_measured_drf(
        &[
            feature("A", &a, [0.0, 0.0, -1.0], MeasuredKind::Plane),
            feature("B", &b, [1.0, 0.0, 0.0], MeasuredKind::Cylinder(CylinderSide::Internal)),
        ],
        &sims(&chain).unwrap(),
        &row,
    )
    .unwrap();
    assert_eq!(m.datums()[1].alg.as_str(), "fit.cylinder.mi_held@1.0.0");
    // Points of a standing bore under the name of a cross hole.
    let b = bore();
    let kind = MeasuredKind::Cylinder(CylinderSide::External);
    let features = [feature("A", &a, [0.0, 0.0, -1.0], MeasuredKind::Plane), feature("B", &b, [1.0, 0.0, 0.0], kind)];
    let e = build_measured_drf(&features, &sims(&chain).unwrap(), &row).unwrap_err();
    // The refusal says why, with the numbers and what helps.
    let said = e.to_string();
    assert!(said.starts_with("flagged_fit{B}: ") && said.contains(" m, and ") && said.contains("check"), "{said}");
}

/// A cross hole of 20 mm that is probed at two depths with four or three points, form up to 4 um: the points alone lie on
/// other cylinders too, and the plane and the nominal direction say which one is the datum.
#[test]
fn a_probed_cross_hole_is_a_datum() {
    let a = plane();
    let mut x = 88_172_645_463_325_252_u64;
    let mut u = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 11) as f64 / (1_u64 << 53) as f64
    };
    let row = DmtKey::parse("dmt:asme/datum_frame/rmb@1").unwrap();
    let chain = ["fit.plane.tan_minimax@1.0.0", "fit.cylinder.mi@1.0.0", "fit.cylinder.mc@1.0.0"];
    for (n, apart) in [(4, 0.02), (4, 0.01), (3, 0.02), (4, 0.03)] {
        for side in [CylinderSide::Internal, CylinderSide::External] {
            for _ in 0..5 {
                let mut b = Vec::new();
                for i in 0..2 * n {
                    let t = TAU * (0.1 + f64::from(i % n) / f64::from(n));
                    let r = R + 4e-6 * (u() - 0.5);
                    b.extend([X + apart * f64::from(i / n), Y + r * t.cos(), 0.025 + r * t.sin()]);
                }
                let kind = MeasuredKind::Cylinder(side);
                let features = [
                    MeasuredFeature { label: "A", xyz: &a, nominal: [0.0, 0.0, -1.0], kind: MeasuredKind::Plane },
                    MeasuredFeature { label: "B", xyz: &b, nominal: [1.0, 0.0, 0.0], kind },
                ];
                let m = build_measured_drf(&features, &sims(&chain).unwrap(), &row);
                let m = m.unwrap_or_else(|e| panic!("2x{n} {apart} {side:?}: {e}"));
                let SimGeometry::Axis { point, direction } = m.datums()[1].geometry else { panic!() };
                assert!(direction[0] > 0.999_99 && (point[2] - 0.025).abs() < 5e-6, "{point:?} {direction:?}");
                assert!((m.evidence()[1].objective - R).abs() < 5e-6);
            }
        }
    }
}

/// Each refusal of a held cylinder has its own reason.
#[test]
fn a_refused_held_cylinder_says_why() {
    let (q, d) = cross_hole(0.0);
    let hold = Hold::Across { normal: [0.0, 0.0, 1.0], near: d, height: None };
    let (good, _, _) = simulate_held("B", CylinderSide::Internal, &q, &hold, None).unwrap();
    type Change = fn(&mut HeldCylinder);
    let cases: [(Change, &str); 4] = [
        (|m| m.radius *= 1.3, "The feature is not where"),
        (|m| m.residuals[0] = 0.5 * R, "stray points"),
        (|m| m.gap = 1e-4, "More points"),
        (|m| m.gap = f64::NAN, "More points"),
    ];
    for (change, says) in cases {
        let mut m = good.clone();
        change(&mut m);
        let said = accept_held("B", &m, Orientation::AboutZ).unwrap_err();
        assert!(said.code() == "flagged_fit" && said.to_string().contains(says), "{said}");
    }
}

/// The oracle of the lean, by its definition: axes square to z are turned by more than `most` and moved, each to where
/// a search finds the least form, and none has a form as small as that about the axis of `m`.
fn no_other_axis_beyond(q: &[f64], m: &HeldCylinder, most: f64, case: usize) {
    let form = |turn: f64, across: f64, up: f64| {
        let a = m.direction[1].atan2(m.direction[0]) + turn;
        let (mut lo, mut hi) = (f64::INFINITY, 0.0_f64);
        for p in q.chunks_exact(3) {
            let w = [p[0] - m.point[0], p[1] - m.point[1], p[2] - m.point[2] - up];
            let r = (a.cos() * w[1] - a.sin() * w[0] - across).hypot(w[2]);
            (lo, hi) = (lo.min(r), hi.max(r));
        }
        hi - lo
    };
    let own = form(0.0, 0.0, 0.0);
    for turn in [most * 1.02, -most * 1.02, most * 1.5, -most * 1.5] {
        let (mut best, mut at, mut step) = (form(turn, 0.0, 0.0), [0.0, 0.0], 0.004 * most);
        while step > 1e-10 {
            let mut better = false;
            for (x, y) in
                [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0), (1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)]
            {
                let next = [at[0] + x * step, at[1] + y * step];
                let f = form(turn, next[0], next[1]);
                if f < best {
                    (best, at, better) = (f, next, true);
                }
            }
            if !better {
                step /= 2.0;
            }
        }
        assert!(best > own, "{case}: turned by {turn}, form {best} against {own}");
    }
}

/// Lying shafts with few points on a short length: the smallest cylinder can turn far away from the shaft. Such a one is
/// refused with the reason, and every accepted axis is near the planted one (the second review of 526054693).
#[test]
fn a_short_shaft_with_few_points() {
    let mut x = 88_172_645_463_325_253u64;
    let mut u = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 11) as f64 / (1u64 << 53) as f64
    };
    let hold = Hold::Across { normal: [0.0, 0.0, 1.0], near: [1.0, 0.0, 0.0], height: None };
    let (mut loose, mut dense, mut said, mut widest) = (0, 0, 0, 0.0_f64);
    for k in 0..400 {
        // Mostly few points; now and then 100, all of which have to do.
        let n = if k % 40 == 0 { 100 } else { [8, 12][k % 2] };
        let (long, part) = ([0.004, 0.008, 0.016][(k / 2) % 3], if n < 100 && k % 4 > 1 { 0.6 } else { 1.0 });
        let mut q = Vec::new();
        for i in 0..n {
            let a = TAU * part * (f64::from(i) * 0.618_033_988_749).fract();
            let r = 0.004 + 5e-6 * (u() - 0.5);
            q.extend([long * u(), r * a.cos(), 0.03 + r * a.sin()]);
        }
        match simulate_held("L", CylinderSide::External, &q, &hold, None) {
            Ok((m, ev, _)) => {
                // Four times the form over the length, which the points do not fill, and the error of their own axis.
                let turn = m.direction[1].abs().asin();
                assert!(turn < 8.0 * 5e-6 / long, "{k}: {turn} rad");
                dense += usize::from(n == 100);
                // The planted shaft fits nearly as well, so the reported bound has to reach it.
                match ev.lean {
                    AxisLean::UpTo(most) => {
                        assert!(turn <= most, "{k}: {turn} rad, said {most}");
                        said += 1;
                        widest = widest.max(most);
                        if k % 8 < 2 {
                            no_other_axis_beyond(&q, &m, most, k);
                        }
                    }
                    AxisLean::Unknown => assert!(n < 100, "{k}"),
                    AxisLean::NotAsked => panic!("{k}"),
                }
            }
            Err(e) => {
                assert_eq!(e.code(), "flagged_fit", "{k}: {e}");
                loose += usize::from(e.to_string().contains("do not hold the direction"));
                assert!(n < 100, "{k}: {e}");
            }
        }
    }
    assert!(loose > 0 && dense == 10 && said > 200 && widest > 0.01, "{loose} {dense} {said} {widest}");
}

/// Holds with a place: the hole of the frame at its basic distance from a parallel axis, and at its basic place.
#[test]
fn a_hole_held_at_a_place() {
    let q = bore();
    let up = [0.0, 0.0, 1.0];
    // The axis of the bore is 50 mm from (X - 0.03, Y - 0.04).
    let centre = [X - 0.03, Y - 0.04, 0.0];
    let place = [centre[0] + 0.05 * 0.6, centre[1] + 0.05 * 0.8, 0.0];
    let hold = Hold::Around { direction: up, centre, place };
    let zone = Some([[X, Y, 0.04], [X, Y, 0.08]]);
    let (m, ev, s) = simulate_held("C", CylinderSide::Internal, &q, &hold, zone).unwrap();
    assert!((m.radius - R).abs() < 1e-13 && (m.point[0] - X).abs() < 1e-9 && (m.point[1] - Y).abs() < 1e-9);
    assert_eq!((ev.orientation.as_str(), ev.objective), ("fixed", m.radius));
    assert!(s.bound().is_some_and(|b| b.shift_m < 1e-9 && b.projected_shift_m.is_some()), "{s:?}");
    // Holds that are not about the bore, near and far (the review of a55cfa2d).
    for off in [0.005, 0.02, 0.04, 0.09, 0.11, 0.4] {
        let place = [X + off, Y, 0.0];
        let slide = [0.0, 1.0, 0.0];
        for hold in [
            Hold::At { direction: up, place },
            Hold::Along { direction: up, place, slide },
            Hold::Around { direction: up, centre: [X + 2.0 * off + 0.1, Y, 0.0], place },
        ] {
            for side in [CylinderSide::Internal, CylinderSide::External] {
                let e = simulate_held("C", side, &q, &hold, None);
                assert!(e.is_err(), "{off} {side:?} {hold:?}: {e:?}");
            }
        }
    }
    // 0.1 mm beside its place nothing is free, and the largest pin is smaller by that at most.
    let hold = Hold::At { direction: up, place: [X + 1e-4, Y, 0.0] };
    let (m, ev, s) = simulate_held("C", CylinderSide::Internal, &q, &hold, None).unwrap();
    assert!(m.radius < R - 5e-5 && m.radius > R - 1.01e-4, "{}", m.radius);
    assert_eq!((ev.optimality, ev.gap, s.bound().unwrap().shift_m), ("closed_form", 0.0, 0.0));
}

/// As the shaft's: a record with any flag, or without a passed search, is no datum.
#[test]
fn a_flagged_or_unchecked_bore_is_never_a_datum() {
    let q = bore();
    for fixed in [None, Some([0.0, 0.0, 1.0])] {
        let m = record(&q, fixed);
        let held = fixed.is_some();
        assert!(accept_bore("B", &m, held).unwrap().1.proven);
        let mut open = m.clone();
        open.gap = 1e-6;
        let ev = accept_bore("B", &open, held).unwrap().1;
        assert!(!ev.proven && ev.gap == 1e-6);
        let refused =
            |m: &MicCylinder| assert_eq!(accept_bore("B", m, held).unwrap_err().to_string(), "flagged_fit{B}");
        let mut f = m.clone();
        f.local_optimum_only = true;
        refused(&f);
        for o in [CrossOutcome::Better, CrossOutcome::Inconclusive] {
            let mut f = m.clone();
            f.cross_check.outcome = o;
            refused(&f);
        }
        let mut f = m.clone();
        f.optimality = Optimality::StrictLocal;
        refused(&f);
        if let Some(c) = &m.certificate {
            let mut c = c.clone();
            c.set_local_optimum_only().unwrap();
            let mut f = m.clone();
            f.certificate = Some(c);
            refused(&f);
        }
    }
    // Half of a bore holds no cylinder.
    let half: Vec<f64> = q.chunks_exact(3).filter(|p| p[0] > X + 1e-4).flatten().copied().collect();
    let e = simulate_bore("B", &half, None).unwrap_err();
    assert_eq!(e.to_string(), "simulation_failed{B:unbounded_envelope}");
}

fn ids(of: &[&str]) -> Vec<AlgId> {
    of.iter().map(|s| AlgId::parse(s).unwrap()).collect()
}

fn sims(of: &[&str]) -> Result<Simulators, SimError> {
    Simulators::from_association(&ids(of).iter().collect::<Vec<_>>())
}

#[test]
fn a_bore_in_a_frame() {
    const PLANE: &str = "fit.plane.tan_minimax@1.0.0";
    const MIC: &str = "fit.cylinder.mi@1.0.0";
    const MCC: &str = "fit.cylinder.mc@1.0.0";
    assert_eq!(mic_algorithm_id(), MIC);
    let (a, b) = (plane(), bore());
    let features = [
        MeasuredFeature { label: "A", xyz: &a, nominal: [0.0, 0.0, -1.0], kind: MeasuredKind::Plane },
        MeasuredFeature {
            label: "B",
            xyz: &b,
            nominal: [0.0, 0.0, 1.0],
            kind: MeasuredKind::Cylinder(CylinderSide::Internal),
        },
    ];
    let row = DmtKey::parse("dmt:asme/datum_frame/rmb@1").unwrap();
    let m = build_measured_drf(&features, &sims(&[PLANE, MCC, MIC]).unwrap(), &row).unwrap();
    let SimGeometry::Axis { point, direction } = m.datums()[1].geometry else { panic!() };
    assert!((point[0] - X).abs() < 1e-12 && (point[1] - Y).abs() < 1e-12, "{point:?}");
    assert_eq!((direction, m.evidence()[1].orientation.as_str()), ([0.0, 0.0, 1.0], "fixed"));
    assert_eq!(m.datums()[1].alg.as_str(), MIC);
    // A shaft's simulator does not stand in for a bore's.
    let e = build_measured_drf(&features, &sims(&[PLANE, MCC]).unwrap(), &row).unwrap_err();
    assert_eq!(e.to_string(), "unsupported_datum_type_p1a{B}");
    assert_eq!(sims(&[MIC, MIC]).unwrap_err().to_string(), "unsupported_simulator{fit.cylinder.mi@1.0.0}");
}

#[test]
fn the_axis_with_its_bounds() {
    let q = bore();
    let zone = Some([[X, Y, 0.04], [X, Y, 0.08]]);
    let (r, ev, s) = simulate_bore_axis("B", &q, None, zone).unwrap();
    assert_eq!((r, ev.clone()), simulate_bore("B", &q, None).unwrap());
    let AxisSpan::Proven(b) = s else { panic!("{s:?}") };
    assert_eq!(b.gap_m, ev.gap);
    assert!(b.resolved && !b.region_limited && b.shift_m < 1e-9 && b.shift_m > ev.gap, "{b:?}");
    assert!(b.projected_shift_m.unwrap() > b.shift_m);
    let (_, ev, s) = simulate_shaft_axis("B", &q, None, zone).unwrap();
    assert!(s.bound().is_some_and(|b| b.gap_m == ev.gap && b.shift_m >= 0.0), "{s:?}");
}
