//! A bore as a datum feature (`fid_gps::drf::bore_sim`): the gate, the frame it gives beside a plane, and the
//! bounds on the axis. The bores are made here: planted contacts stand proud of a rougher wall, so that the
//! largest empty cylinder is known.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_fit::axis_span::AxisSpan;
use fid_fit::contract::{Fit, FittedFeature, PointsView};
use fid_fit::mcc_cyl::{CrossOutcome, Optimality};
use fid_fit::mic_cirsph::MicParams;
use fid_fit::mic_cyl::{fit_mic_cylinder, MicCylinder, MicCylinderFit};
use fid_gps::dmt::{AlgId, DmtKey};
use fid_gps::drf::bore_sim::{
    accept_bore, bore_params, mic_algorithm_id, simulate_bore, simulate_bore_axis, simulate_shaft_axis, BORE_BOUNDARY,
    BORE_REGION, MIC_SEED,
};
use fid_gps::drf::build::SimGeometry;
use fid_gps::drf::cyl_sim::{build_measured_drf, CylinderSide, MeasuredFeature, MeasuredKind, Simulators};
use fid_gps::drf::plane_sim::SimError;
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
