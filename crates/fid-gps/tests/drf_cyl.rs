//! The cylindrical path of spec node GDT.DRF.BUILD (`fid_gps::drf::cyl_sim`): DRFs from the
//! measured points of planar faces and external cylindrical bosses, each simulated in precedence
//! order (tangential planes; minimum circumscribed cylinders of `KRN.ENV.MCC.CYL` through the
//! `Fit` trait's gate). AC-2 (plane A, axis B perpendicular to it: B {tx, ty}, free {rz}), AC-4
//! (a single primary axis: free {tz, rz}), the other precedences of an axis datum, the seeded
//! precedence faults, and the typed refusals (internal cylinder, an
//! orientation the envelope cannot hold, flagged fits). Expected frames, DoF tables, radii and
//! contacts come from the independent exact reference `fixtures/gdt/drf/cyl/make_cases.py`
//! (`cases.json`); refusals are hand-labelled. Synthetic data only.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::CValue;
use fid_fit::contract::{Constraint, FitParams, Method, PointsView};
use fid_fit::contract::{Fit, FittedFeature};
use fid_fit::mcc_cyl::MccCylinderFit;
use fid_fit::mcc_cyl::{fit_mcc_cylinder, CrossOutcome, MccCylinder};
use fid_gps::dmt::{AlgId, DmtKey};
use fid_gps::drf::build::build_drf;
use fid_gps::drf::build::{DatumKind, Dof, DofSet, DrfError, SimGeometry};
use fid_gps::drf::cyl_sim::{
    accept_cylinder, build_measured_drf, build_until, cylinder_params, mcc_algorithm_id, simulate_cylinder,
    CylinderSide, MeasuredFeature, MeasuredKind, Simulators, MCC_SEED,
};
use fid_gps::drf::plane_sim::{MeasuredDrf, SimError};
use std::collections::BTreeMap;
use std::path::Path;

/// Origin, axes, axis points and directions within 1e-12 m and 1e-12 rad (AC-1's tolerance).
const TOL: f64 = 1e-12;

fn obj(v: &CValue) -> &BTreeMap<String, CValue> {
    match v {
        CValue::Obj(o) => o,
        _ => panic!("object"),
    }
}

fn arr(v: &CValue) -> &[CValue] {
    match v {
        CValue::Arr(a) => a,
        _ => panic!("array"),
    }
}

fn st(v: &CValue) -> &str {
    match v {
        CValue::Str(s) => s,
        _ => panic!("string"),
    }
}

fn num(v: &CValue) -> f64 {
    st(v).parse::<f64>().unwrap()
}

fn v3(v: &CValue) -> [f64; 3] {
    let a = arr(v);
    [num(&a[0]), num(&a[1]), num(&a[2])]
}

fn dofset(v: &CValue) -> DofSet {
    DofSet::of(&arr(v).iter().map(|n| Dof::parse(st(n)).unwrap()).collect::<Vec<_>>())
}

fn ints(v: &CValue) -> Vec<u32> {
    arr(v)
        .iter()
        .map(|x| match x {
            CValue::Num(n) => *n as u32,
            _ => panic!("integer"),
        })
        .collect()
}

#[derive(Clone)]
struct Datum {
    label: String,
    kind: MeasuredKind,
    xyz: Vec<f64>,
    nominal: [f64; 3],
}

#[derive(Clone)]
struct Case {
    name: String,
    algs: Vec<AlgId>,
    row: DmtKey,
    datums: Vec<Datum>,
    expect: CValue,
}

fn cases() -> Vec<Case> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/gdt/drf/cyl/cases.json");
    let doc = fid_canon::parse(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(st(&obj(&doc)["schema"]), "fid.test-drf-cyl/1");
    arr(&obj(&doc)["cases"])
        .iter()
        .map(|c| {
            let c = obj(c);
            Case {
                name: st(&c["name"]).to_owned(),
                algs: arr(&c["algs"]).iter().map(|a| AlgId::parse(st(a)).unwrap()).collect(),
                row: DmtKey::parse(st(&c["row"])).unwrap(),
                datums: arr(&c["datums"])
                    .iter()
                    .map(|d| {
                        let d = obj(d);
                        let kind = match st(&d["kind"]) {
                            "plane" => MeasuredKind::Plane,
                            "cylinder" => MeasuredKind::Cylinder(CylinderSide::parse(st(&d["side"])).unwrap()),
                            k => panic!("{k}"),
                        };
                        Datum {
                            label: st(&d["label"]).to_owned(),
                            kind,
                            xyz: arr(&d["xyz"]).iter().map(num).collect(),
                            nominal: v3(&d["nominal"]),
                        }
                    })
                    .collect(),
                expect: c["expect"].clone(),
            }
        })
        .collect()
}

fn case(name: &str) -> Case {
    cases().into_iter().find(|c| c.name == name).unwrap()
}

fn sims(c: &Case) -> Simulators {
    let algs: Vec<&AlgId> = c.algs.iter().collect();
    Simulators::from_association(&algs).unwrap()
}

fn run_with(c: &Case, s: &Simulators) -> Result<MeasuredDrf, SimError> {
    let features: Vec<MeasuredFeature<'_>> = c
        .datums
        .iter()
        .map(|d| MeasuredFeature { label: &d.label, xyz: &d.xyz, nominal: d.nominal, kind: d.kind })
        .collect();
    build_measured_drf(&features, s, &c.row)
}

fn run(c: &Case) -> Result<MeasuredDrf, SimError> {
    run_with(c, &sims(c))
}

fn close(a: [f64; 3], b: [f64; 3], tol: f64) -> bool {
    (0..3).all(|i| (a[i] - b[i]).abs() <= tol)
}

fn check_ok(c: &Case, m: &MeasuredDrf) {
    let e = obj(&c.expect);
    let drf = m.drf();
    // The free axis of an oval boss rests on two opposite pairs. Rounding the points to `f64` leaves the
    // pairs' diameters unequal by some 1e-17 m, so the axis can pass beside the middle of the shorter
    // one by sqrt(2 r delta), 5e-10 m, at no cost in radius: every axis that close is the envelope's. The
    // pairs are 10 mm apart, which makes that a tilt of 1e-7.
    let (place, tilt) = if c.name == "o_oval" { (1e-9, 2e-7) } else { (TOL, TOL) };
    assert!(close(drf.origin(), v3(&e["origin"]), place), "{}: origin {:?}", c.name, drf.origin());
    for (k, ax) in arr(&e["axes"]).iter().enumerate() {
        assert!(close(drf.axes()[k], v3(ax), tilt), "{}: axis {k} {:?}", c.name, drf.axes()[k]);
    }
    let dofs = arr(&e["dofs"]);
    assert_eq!(drf.datums().len(), dofs.len(), "{}", c.name);
    let rows = arr(&e["datums"]);
    for (k, (row, want)) in drf.datums().iter().zip(dofs).enumerate() {
        assert_eq!(row.constrained, dofset(want), "{}: {}", c.name, row.label);
        assert_eq!(row.dmt_row, c.row);
        let r = obj(&rows[k]);
        let ev = &m.evidence()[k];
        let sim = &m.datums()[k];
        assert!((ev.objective - num(&r["objective"])).abs() <= TOL, "{}: objective {k} {}", c.name, ev.objective);
        assert_eq!(ev.optimality, st(&r["optimality"]), "{}: {k}", c.name);
        assert_eq!(ev.orientation.as_str(), st(&r["orientation"]), "{}: {k}", c.name);
        assert_eq!(ev.points as usize, c.datums[k].xyz.len() / 3);
        assert!(!ev.local_optimum_only);
        match st(&r["kind"]) {
            "plane" => {
                assert_eq!(row.kind, DatumKind::Plane);
                assert_eq!(row.alg, c.algs[0]);
                assert!(ev.seed.is_none() && ev.cross_check.is_none());
            }
            "cylinder" => {
                assert_eq!(row.kind, DatumKind::Axis);
                assert_eq!(row.alg.as_str(), mcc_algorithm_id());
                if c.name == "a_o_oval" {
                    // The two opposite pairs coincide along A's normal: which one is named is rounding.
                    assert!([[0, 1], [2, 3]].iter().any(|p| ev.contacts == p), "{}: {:?}", c.name, ev.contacts);
                } else {
                    assert_eq!(ev.contacts, ints(&r["contacts"]), "{}: contacts {k}", c.name);
                }
                assert_eq!(ev.certificate.is_some(), c.datums[k].label != "O", "{}: certified", c.name);
                assert_eq!(ev.seed, Some(MCC_SEED));
                assert!(ev.max_violation <= fid_fit::mcc_cyl::INSIDE_TOL);
                let free = ev.orientation.as_str() == "free";
                assert_eq!(ev.cross_check, free.then_some("passed"), "{}", c.name);
                assert_eq!(ev.cross_check_work.is_some(), free, "{}", c.name);
                let SimGeometry::Axis { point, direction } = sim.geometry else { panic!("{}: axis", c.name) };
                assert!(close(direction, v3(&r["direction"]), tilt), "{}: direction {k} {direction:?}", c.name);
                assert!(close(point, v3(&r["point"]), place), "{}: point {k} {point:?}", c.name);
            }
            other => panic!("{other}"),
        }
    }
    assert_eq!(drf.free(), dofset(&e["free"]), "{}", c.name);
}

#[test]
fn every_case_matches_the_reference() {
    let all = cases();
    assert!(all.len() >= 15);
    for c in &all {
        let e = obj(&c.expect);
        let got = run(c);
        if let Some(code) = e.get("error") {
            let err = got.err().unwrap_or_else(|| panic!("{}: expected a refusal", c.name));
            assert_eq!(err.code(), st(code), "{}: {err}", c.name);
            match &err {
                SimError::Drf(DrfError::DegenerateDatumPair { first, second }) => {
                    assert_eq!(first, st(&e["first"]), "{}", c.name);
                    assert_eq!(second, st(&e["second"]), "{}", c.name);
                }
                SimError::Fit { label, code } => {
                    assert_eq!(label, st(&e["label"]), "{}", c.name);
                    assert_eq!(*code, st(&e["code"]), "{}", c.name);
                }
                SimError::UnsupportedDatumType { label }
                | SimError::FlaggedFit { label }
                | SimError::HeldFit { label, .. }
                | SimError::OrientationUnsupported { label }
                | SimError::ObliqueDatum { label } => assert_eq!(label, st(&e["label"]), "{}", c.name),
                other => panic!("{}: unexpected {other}", c.name),
            }
            continue;
        }
        let m = got.unwrap_or_else(|err| panic!("{}: {err}", c.name));
        check_ok(c, &m);
    }
}

/// AC-2: plane A, then boss B perpendicular to it: A {tz, rx, ry}, B {tx, ty}, free {rz}.
/// B is held perpendicular to A (direction fixed at the frame's z: the global envelope of the
/// convex problem), not fitted freely.
#[test]
fn ac2_plane_then_perpendicular_axis() {
    let c = case("ab");
    let m = run(&c).unwrap();
    let d = m.drf().datums();
    assert_eq!(d[0].constrained, DofSet::of(&[Dof::Tz, Dof::Rx, Dof::Ry]));
    assert_eq!(d[1].constrained, DofSet::of(&[Dof::Tx, Dof::Ty]));
    assert_eq!(m.drf().free(), DofSet::of(&[Dof::Rz]));
    assert_eq!(m.evidence()[1].optimality, "global");
    // Seeded fault: B's free envelope (tilted 3e-4 rad from A's normal) would put the origin
    // elsewhere; the build matches the held axis only.
    let wrong = v3(&obj(&c.expect)["free_axis_origin"]);
    assert!(!close(m.drf().origin(), wrong, 1e-9));
}

/// AC-4: a single primary axis constrains {tx, ty, rx, ry}; free {tz, rz}.
#[test]
fn ac4_single_primary_axis() {
    let m = run(&case("b_axis")).unwrap();
    assert_eq!(m.drf().datums()[0].constrained, DofSet::of(&[Dof::Tx, Dof::Ty, Dof::Rx, Dof::Ry]));
    assert_eq!(m.drf().free(), DofSet::of(&[Dof::Tz, Dof::Rz]));
    assert_eq!(m.evidence()[0].optimality, "strict_local_cross_checked");
    assert_eq!(m.evidence()[0].contacts.len(), 5);
}

/// Seeded faults, wrong precedence involving cylinders: A|B against B|A (plane primary or axis
/// primary) and A|B|C against A|C|B and B|A|C (which boss clocks, which locates). Each order
/// builds its own reference frame (`every_case_matches_the_reference`) and the frames differ
/// by far more than the tolerance, so code that sorted, reversed or ignored the order fails.
#[test]
fn seeded_faults_wrong_precedence_with_cylinders_are_visible() {
    for (good, faults) in [("ab", &["ba"][..]), ("abc", &["acb", "bac"][..])] {
        let built = run(&case(good)).unwrap();
        for f in faults {
            let fc = case(f);
            let e = obj(&fc.expect);
            let axes = arr(&e["axes"]);
            let differs = (0..3).any(|k| !close(built.drf().axes()[k], v3(&axes[k]), 1e-6))
                || !close(built.drf().origin(), v3(&e["origin"]), 1e-6);
            assert!(differs, "{f} is indistinguishable from {good}");
            let wrong = run(&fc).unwrap();
            assert_eq!(wrong.drf().datums()[0].label, fc.datums[0].label);
            assert_ne!(wrong.drf(), built.drf());
        }
    }
    // The DoF tables of the axis-primary orders.
    let ba = run(&case("ba")).unwrap();
    assert_eq!(ba.drf().datums()[1].constrained, DofSet::of(&[Dof::Tz]));
    assert_eq!(ba.drf().free(), DofSet::of(&[Dof::Rz]));
    let bs = run(&case("bs")).unwrap();
    assert_eq!(bs.drf().datums()[1].constrained, DofSet::of(&[Dof::Rz]));
    assert_eq!(bs.drf().free(), DofSet::of(&[Dof::Tz]));
}

/// D0: the same inputs give bit-identical frames and evidence.
#[test]
fn deterministic() {
    let c = case("bac");
    assert_eq!(run(&c).unwrap(), run(&c).unwrap());
}

/// A cylinder needs the chain's cylinder simulator, a plane its plane simulator
/// (`unsupported_simulator{none}`), and an internal cylinder is refused even before that.
#[test]
fn every_datum_needs_its_simulator() {
    let c = case("ab");
    let planes_only = Simulators::from_association(&[&c.algs[0]]).unwrap();
    assert_eq!(run_with(&c, &planes_only).unwrap_err().to_string(), "unsupported_simulator{none}");
    let cyl_only = Simulators::from_association(&[&c.algs[1]]).unwrap();
    assert_eq!(run_with(&c, &cyl_only).unwrap_err().to_string(), "unsupported_simulator{none}");
    assert!(run_with(&case("b_axis"), &cyl_only).is_ok());
    assert_eq!(run_with(&case("a_h_internal"), &planes_only).unwrap_err().to_string(), "unsupported_datum_type_p1a{H}");
    // A non-unit cylinder nominal is refused like a plane's.
    let mut c = case("b_axis");
    c.datums[0].nominal = [0.0, 0.0, 2.0];
    assert_eq!(run(&c).unwrap_err().to_string(), "nominal_invalid{B}");
}

/// Oval cross-sections (`KRN.ENV.MCC.CYL` rule 12): opposite points hold the envelope, which has no
/// certificate and stands on its cross-check, as primary, or on its duality gap, held perpendicular to
/// A. The fixture has the axis and the radius.
#[test]
fn an_oval_boss_is_a_datum() {
    for (name, orientation) in [("o_oval", "free"), ("a_o_oval", "fixed")] {
        let m = run(&case(name)).unwrap();
        let ev = m.evidence().last().unwrap();
        assert_eq!((ev.certificate, ev.orientation.as_str()), (None, orientation), "{name}");
    }
}

fn envelope(xyz: &[f64], fixed: Option<[f64; 3]>) -> MccCylinder {
    let pts = PointsView::new(xyz, None).unwrap();
    let mut fp = FitParams::new(Method::MinimumCircumscribed);
    if let Some(d) = fixed {
        fp.constraints.push(Constraint::FixedAxisDirection(d));
    }
    fit_mcc_cylinder(&pts, &fp, Some(MCC_SEED)).unwrap()
}

/// The gate: an envelope is a datum only through the `Fit` trait's refusal and the re-check.
/// On boss B's real record, any flag, an unchecked or failed cross-check, or an optimality that
/// does not match the orientation is `flagged_fit{label}`; the clean record passes.
#[test]
fn a_flagged_or_unchecked_envelope_is_never_a_datum() {
    let b = case("b_axis").datums[0].clone();
    let z = run(&case("ab")).unwrap().drf().axes()[2];
    for fixed in [None, Some(z)] {
        let m = envelope(&b.xyz, fixed);
        let is_fixed = fixed.is_some();
        let (_, ev) = accept_cylinder("B", &m, is_fixed).unwrap();
        // What the check left open goes with the datum.
        assert_eq!(ev.gap, m.gap);
        let mut open = m.clone();
        open.gap = 1e-6;
        assert!(!accept_cylinder("B", &open, is_fixed).unwrap().1.proven);
        assert_eq!(ev.optimality, if is_fixed { "global" } else { "strict_local_cross_checked" });
        let refused = |m: &MccCylinder, f: bool| accept_cylinder("B", m, f).unwrap_err().to_string();
        let mut f = m.clone();
        f.local_optimum_only = true;
        assert_eq!(refused(&f, is_fixed), "flagged_fit{B}");
        let mut f = m.clone();
        f.suspect_axis = true;
        assert_eq!(refused(&f, is_fixed), "flagged_fit{B}");
        let mut f = m.clone();
        f.certificate.as_mut().unwrap().set_local_optimum_only().unwrap();
        assert_eq!(refused(&f, is_fixed), "flagged_fit{B}");
        if !is_fixed {
            // A strict local minimum without a passed global cross-check (StrictLocal
            // unverified) is never accepted.
            let mut f = m.clone();
            f.cross_check_passed = false;
            assert_eq!(refused(&f, false), "flagged_fit{B}");
            let mut f = m.clone();
            f.cross_check = None;
            assert_eq!(refused(&f, false), "flagged_fit{B}");
            for o in [CrossOutcome::Better, CrossOutcome::Inconclusive] {
                let mut f = m.clone();
                if let Some(c) = f.cross_check.as_mut() {
                    c.outcome = o;
                }
                assert_eq!(refused(&f, false), "flagged_fit{B}", "{o:?}");
            }
        }
        assert_eq!(refused(&m, !is_fixed), "flagged_fit{B}");
    }
}

/// The copied sequence cannot drift from the trait: for every cylinder of every built case,
/// `MccCylinderFit.fit` on the same points, parameters (free, or the direction the frame held)
/// and seed equals the accepted contract result, and that result is the datum's axis.
#[test]
fn the_accepted_envelope_is_the_fit_traits_result() {
    let mut n = 0;
    for c in cases().iter().filter(|c| !obj(&c.expect).contains_key("error")) {
        let m = run(c).unwrap();
        for (k, d) in c.datums.iter().enumerate() {
            let MeasuredKind::Cylinder(_) = d.kind else { continue };
            let fixed = if k == 0 {
                None
            } else {
                // Every cylinder after the primary in these cases is held at the prefix's z,
                // signed by its nominal.
                let z = build_drf(&m.datums()[..k]).unwrap().axes()[2];
                let s = if (0..3).map(|i| z[i] * d.nominal[i]).sum::<f64>() < 0.0 { -1.0 } else { 1.0 };
                Some([s * z[0], s * z[1], s * z[2]])
            };
            assert_eq!(m.evidence()[k].orientation.as_str(), if fixed.is_some() { "fixed" } else { "free" });
            let pts = PointsView::new(&d.xyz, None).unwrap();
            let via_trait = MccCylinderFit.fit(&pts, &cylinder_params(fixed), Some(MCC_SEED)).unwrap();
            let (accepted, ev) = simulate_cylinder(&d.label, &d.xyz, fixed).unwrap();
            assert_eq!(accepted, via_trait, "{}: {}", c.name, d.label);
            assert_eq!(ev, m.evidence()[k], "{}: {}", c.name, d.label);
            let FittedFeature::Cylinder { p, d: dir, .. } = via_trait.feature else { panic!("cylinder") };
            let SimGeometry::Axis { point, direction } = m.datums()[k].geometry else { panic!("axis") };
            assert_eq!(point, p, "{}", c.name);
            assert!(direction == dir || direction == [-dir[0], -dir[1], -dir[2]], "{}", c.name);
            n += 1;
        }
    }
    assert!(n >= 10, "{n}");
}

/// A short pilot, 100 mm in diameter and 5 mm long with an oval form of 20 um: a smaller cylinder lies across it, and it
/// was refused for that. The datum is the one that goes round it, and the evidence says where that is proven.
#[test]
fn a_short_pilot_is_a_datum() {
    let mut q = Vec::new();
    for k in 0..3 {
        for i in 0..120 {
            let t = core::f64::consts::TAU * f64::from(i) / 120.0;
            let r = 0.05 + 1e-5 * (2.0 * t).cos() + 1e-7 * f64::from((7 * i + 3 * k) % 11);
            q.extend([0.2 + r * t.cos(), r * t.sin(), 0.0025 * f64::from(k)]);
        }
    }
    let whole = fit_mcc_cylinder(&PointsView::new(&q, None).unwrap(), &cylinder_params(None), Some(MCC_SEED));
    assert!(whole.map_or(true, |m| !m.cross_check_passed), "nothing smaller lies across it");
    let sims = Simulators::from_association(&[&AlgId::parse("fit.cylinder.mc@1.0.0").unwrap()]).unwrap();
    let kind = MeasuredKind::Cylinder(CylinderSide::External);
    let feature = MeasuredFeature { label: "B", xyz: &q, nominal: [0.0, 0.0, 1.0], kind };
    let m = build_measured_drf(&[feature], &sims, &case("ab").row).unwrap();
    let (d, ev) = (m.drf().axes()[2], &m.evidence()[0]);
    assert!((ev.objective - 0.050_010_9).abs() < 3e-7 && d[2] > 0.999_99, "{ev:?} {d:?}");
    assert_eq!((ev.optimality, ev.cross_check, ev.certificate), ("global_in_region", Some("passed"), None));
    assert!(ev.gap < 0.02 * 2.1e-5 && !ev.local_optimum_only, "{}", ev.gap);
}

/// With two rings of three or four points a cylinder across the part fits them better than the part itself (a review of
/// 2026-12-23): it was a datum, 90 degrees off. The one near the nominal axis is taken instead, or the datum is refused
/// in words that say what to do; no accepted axis leans.
#[test]
fn a_cylinder_across_the_feature_is_no_datum() {
    let mut state = 88_172_645_463_325_252_u64;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 11) as f64 / (1_u64 << 53) as f64 - 0.5
    };
    let row = case("ab").row;
    let (mut across, mut good, mut refused) = ([0; 2], [0; 2], std::collections::BTreeMap::new());
    for k in 0..90 {
        let (r, len) = [(0.05, 0.0025), (0.05, 0.01), (0.02, 0.005), (0.01, 0.01), (0.01, 0.06)][k / 2 % 5];
        let (levels, n) = [(2, 3), (2, 4), (3, 12)][k / 10 % 3];
        let mut xyz = Vec::new();
        for i in 0..levels * n {
            let t = core::f64::consts::TAU * f64::from(i % n) / f64::from(n);
            let rho = r + 1e-5 * next();
            // The axis is x, the nominal one points the other way.
            xyz.extend([len * f64::from(i / n) / f64::from(levels - 1), rho * t.cos(), rho * t.sin()]);
        }
        let (side, id) =
            [(CylinderSide::External, "fit.cylinder.mc@1.0.0"), (CylinderSide::Internal, "fit.cylinder.mi@1.0.0")]
                [k % 2];
        let sims = Simulators::from_association(&[&AlgId::parse(id).unwrap()]).unwrap();
        let nominal = [-1.0, 0.0, 0.0];
        let feature = MeasuredFeature { label: "A", xyz: &xyz, nominal, kind: MeasuredKind::Cylinder(side) };
        match build_measured_drf(&[feature], &sims, &row) {
            Ok(m) => {
                let z = m.drf().axes()[2];
                assert!(z[0] < -0.99, "{k}: {z:?}");
                good[k % 2] += 1;
            }
            Err(e @ SimError::AxisAcross { degrees, .. }) => {
                let says = e.to_string();
                assert!(says.starts_with("axis_across{A}: ") && says.contains("measure more points"), "{says}");
                assert!(degrees > 80 && e.code() == "axis_across", "{says}");
                across[k % 2] += 1;
            }
            Err(e) => {
                assert!(e.code() == "simulation_failed" || e.to_string().contains("measure more points"), "{k}: {e}");
                *refused.entry((levels * n, k % 2, e.to_string())).or_insert(0) += 1;
            }
        }
    }
    println!("{across:?} {good:?} {refused:#?}");
    assert!(good.iter().all(|n| *n >= 30), "{across:?} {good:?} {refused:?}");
}

/// The caller can stop the build, before a datum and inside of its search.
#[test]
fn a_build_can_be_stopped() {
    use std::sync::atomic::{AtomicU32, Ordering};
    // A short pilot, whose search takes a second or more.
    let mut xyz = Vec::new();
    for k in 0..3 {
        for i in 0..120 {
            let t = core::f64::consts::TAU * f64::from(i) / 120.0;
            let r = 0.05 + 1e-5 * (2.0 * t).cos();
            xyz.extend([r * t.cos(), r * t.sin(), 0.0025 * f64::from(k)]);
        }
    }
    let sims = Simulators::from_association(&[&AlgId::parse("fit.cylinder.mc@1.0.0").unwrap()]).unwrap();
    let (kind, nominal) = (MeasuredKind::Cylinder(CylinderSide::External), [0.0, 0.0, 1.0]);
    let feature = MeasuredFeature { label: "A", xyz: &xyz, nominal, kind };
    let asked = AtomicU32::new(0);
    for after in [0, 1, 5, 20, 60] {
        asked.store(0, Ordering::Relaxed);
        let stop = || asked.fetch_add(1, Ordering::Relaxed) >= after;
        let e = build_until(&[feature], &sims, &case("ab").row, &stop).unwrap_err();
        assert_eq!(e.to_string(), "simulation_failed{A:cancelled}", "{after}");
        // Each of the eight starts can ask once more.
        let more = asked.load(Ordering::Relaxed) - after;
        assert!(more <= 20, "it asked {more} times after the stop at {after}");
    }
}
