//! Acceptance tests for `UNC.RDL.GEN.LSNULL` (`fid_rdl_gen::ls`).
//! Built and executed on native targets and `wasm32-wasip1` (via `ci/wasm32-crates.txt`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use fid_canon::CValue;
use fid_rdl::{CrossOutcome, RdlDataset, Tier, Visibility};
use fid_rdl_gen::ls::{
    LICENCE, MAX_EXTENT_M, MAX_POLISH_STEPS, MAX_TOTAL_POINTS, MIN_EXTENT_M, PIVOT_FLOOR_EXP, PRECISION_DIGITS,
    TEST_UNCERTAINTY_FLOOR,
};
use fid_rdl_gen::{
    check_batch, finalize_rdl_datasets, generate, generate_case, positive_definite_margin, CrossCheckStatus, Family,
    FamilyParams, GeneratedCase, Hp, LsError, OracleResultFile, PdRefusal, FAMILY_VERSION, MAX_CASES, MAX_POINTS,
    REFERENCE_DIGITS,
};
use fid_types::Digest;

const ORACLE: &[u8] = include_bytes!("../../../fixtures/rdl/gen/lsnull/oracle_seed1.json");

/// The 60 seed-1 cases (10 per family, default parameters), generated once per test binary.
fn seed1() -> &'static Vec<GeneratedCase> {
    static CASES: OnceLock<Vec<GeneratedCase>> = OnceLock::new();
    CASES.get_or_init(|| {
        let mut all = Vec::new();
        for fam in Family::ALL {
            all.extend(generate(fam, &fam.default_params(), 1, 10).unwrap());
        }
        all
    })
}

fn obj(v: &CValue) -> &BTreeMap<String, CValue> {
    match v {
        CValue::Obj(o) => o,
        other => panic!("expected an object, got {other:?}"),
    }
}

fn arr(v: &CValue) -> &[CValue] {
    match v {
        CValue::Arr(a) => a,
        other => panic!("expected an array, got {other:?}"),
    }
}

fn st(v: &CValue) -> &str {
    match v {
        CValue::Str(s) => s,
        other => panic!("expected a string, got {other:?}"),
    }
}

fn hp(s: &str) -> Hp {
    Hp::parse_decimal(s).unwrap()
}

fn significant_digits(dec: &str) -> usize {
    let mant = dec.trim_start_matches('-').split(['e', 'E']).next().unwrap();
    mant.bytes().filter(u8::is_ascii_digit).count()
}

/// AC-1: seed 1, 10 cases per family, generated twice: byte-identical records and points blobs,
/// and every record passes `rdl-dataset/v1` validation (re-parsed from its canonical bytes).
#[test]
fn ac1_seed1_records_are_byte_identical_and_valid() {
    let first = seed1();
    assert_eq!(first.len(), 60);
    let mut ids = BTreeSet::new();
    for fam in Family::ALL {
        let again = generate(fam, &fam.default_params(), 1, 10).unwrap();
        let before: Vec<&GeneratedCase> = first.iter().filter(|c| c.family() == fam).collect();
        assert_eq!(again.len(), 10);
        for (a, b) in before.iter().zip(again.iter()) {
            assert_eq!(a.record().canonical_bytes().unwrap(), b.record().canonical_bytes().unwrap());
            assert_eq!(a.points_blob(), b.points_blob());
        }
    }
    for c in first {
        let rec = c.record();
        let bytes = rec.canonical_bytes().unwrap();
        let parsed = RdlDataset::from_json(&bytes).unwrap();
        assert_eq!(&parsed, rec);
        assert!(ids.insert(rec.id().to_string()), "duplicate id {}", rec.id());
        let fam = c.family();
        assert_eq!(rec.id(), format!("rdl:G/{}/seed1/{:04}", fam.aim(), c.index() + 1));
        assert_eq!(rec.tier(), Tier::G);
        assert_eq!(rec.aim(), fam.aim());
        assert!(rec.aim().starts_with("fit.") && rec.aim().ends_with(".ls"));
        assert_eq!(rec.visibility(), Visibility::Public);
        assert_eq!(rec.licence(), LICENCE);
        assert!(rec.cross_check().is_empty(), "generated records are pending cross-check");
        let g = rec.generator().unwrap();
        assert_eq!(g.id, "fid-rdl-gen");
        assert_eq!(g.seed, "1");
        assert_eq!(g.version, format!("{}+{}.v{FAMILY_VERSION}.p256.d55", env!("CARGO_PKG_VERSION"), fam.name()));
        assert_eq!(c.generator().family, fam.name());
        assert_eq!(c.generator().seed, 1);
        assert_eq!(c.generator().precision_bits, 256);
        assert_eq!(c.generator().digits as usize, REFERENCE_DIGITS);
        c.generator().validate().unwrap();
        // Input: the points blob, by digest.
        assert_eq!(rec.inputs().len(), 1);
        let input = &rec.inputs()[0];
        assert_eq!(input.role, "points");
        assert_eq!(input.unit.as_str(), "m");
        assert_eq!(input.digest, Digest::from_bytes(fid_canon::digest_bytes(c.points_blob()).0));
        let blob = fid_canon::parse(c.points_blob()).unwrap();
        assert_eq!(fid_canon::to_canonical_bytes(&blob).unwrap(), c.points_blob(), "blob is canonical");
        let b = obj(&blob);
        assert_eq!(st(&b["format"]), "rdl-points/v1");
        assert_eq!(st(&b["unit"]), "m");
        let pts = arr(&b["points"]);
        assert_eq!(pts.len(), fam.default_params().n_points as usize);
        for (p, q) in pts.iter().zip(c.points()) {
            let xyz: Vec<&str> = arr(p).iter().map(st).collect();
            assert_eq!(xyz, q.iter().map(String::as_str).collect::<Vec<_>>());
            for s in xyz {
                assert_eq!(significant_digits(s), 16, "{s}");
            }
        }
        // REQ-003: references with at least 50 digits, test uncertainties at least the floor.
        assert_eq!(rec.reference().precision_digits, PRECISION_DIGITS);
        let floor = hp(TEST_UNCERTAINTY_FLOOR);
        for o in &rec.reference().outputs {
            let dec = o.value_dec.as_deref().unwrap();
            assert_eq!(significant_digits(dec), REFERENCE_DIGITS, "{}", o.name);
            assert_eq!(o.value_hex.value(), hp(dec).to_f64(), "{} hex is the nearest binary64", o.name);
            let tu = Hp::from_f64(o.test_uncertainty_hex.value()).unwrap();
            assert!(tu >= floor, "{} test uncertainty below 1e-30", o.name);
        }
        // REQ-001 and REQ-002 certificates.
        let tol = hp("1e-50");
        assert!(c.construction_grad_norm() < tol);
        assert!(c.refine_cert().grad_norm < tol);
        assert!(c.final_grad_norm() < tol);
        // Second-order certificate: the scaled Hessian passed the Cholesky check.
        assert!(c.hessian_margin() > Hp::ONE.scale_pow2(PIVOT_FLOOR_EXP), "{}", rec.id());
        assert!(c.hessian_margin() <= Hp::ONE);
        assert!((1..=MAX_POLISH_STEPS).contains(&c.polish_steps()));
    }
    assert_eq!(ids.len(), 60);
}

/// Per primary output the test uncertainty is `max(|shift|, 1e-30)` rounded up to binary64,
/// the shift outputs equal reference minus chosen value, and every shift and angle output
/// carries the 1e-30 floor (REQ-002, REQ-003).
#[test]
fn req002_shift_outputs_and_test_uncertainties() {
    let floor = hp(TEST_UNCERTAINTY_FLOOR);
    for c in seed1() {
        let outs = &c.record().reference().outputs;
        let by_name: BTreeMap<&str, _> = outs.iter().map(|o| (o.name.as_str(), o)).collect();
        assert_eq!(by_name.len(), outs.len());
        let primaries: Vec<_> =
            outs.iter().filter(|o| !o.name.ends_with("_shift") && !o.name.ends_with("_shift_angle")).collect();
        let n_shift = outs.iter().filter(|o| o.name.ends_with("_shift")).count();
        assert_eq!(n_shift, primaries.len());
        for p in &primaries {
            let shift = by_name[format!("{}_shift", p.name).as_str()];
            let shift_v = hp(shift.value_dec.as_deref().unwrap());
            let want = if shift_v.abs() > floor { shift_v.abs() } else { floor };
            let tu = Hp::from_f64(p.test_uncertainty_hex.value()).unwrap();
            assert!(tu >= want, "{}: test uncertainty below |shift|", p.name);
            let below = f64::from_bits(p.test_uncertainty_hex.value().to_bits() - 1);
            assert!(Hp::from_f64(below).unwrap() < want, "{}: test uncertainty is not the smallest bound", p.name);
            assert_eq!(shift.kind, p.kind);
            assert!(Hp::from_f64(shift.test_uncertainty_hex.value()).unwrap() >= floor);
        }
        let names: Vec<&str> = outs.iter().map(|o| o.name.as_str()).collect();
        let expected: &[&str] = match c.family() {
            Family::Line => &["point_x", "point_y", "point_z", "dir_x", "dir_y", "dir_z", "rms"],
            Family::Plane => &["point_x", "point_y", "point_z", "normal_x", "normal_y", "normal_z", "rms"],
            Family::Circle => {
                &["centre_x", "centre_y", "centre_z", "normal_x", "normal_y", "normal_z", "radius", "rms"]
            }
            Family::Sphere => &["centre_x", "centre_y", "centre_z", "radius", "rms"],
            Family::Cylinder => &["point_x", "point_y", "point_z", "dir_x", "dir_y", "dir_z", "radius", "rms"],
            Family::Cone => {
                &["point_x", "point_y", "point_z", "dir_x", "dir_y", "dir_z", "radius", "half_angle", "rms"]
            }
        };
        let mut want: Vec<String> = expected.iter().map(|s| s.to_string()).collect();
        want.extend(expected.iter().map(|s| format!("{s}_shift")));
        match c.family() {
            Family::Line | Family::Cylinder | Family::Cone => want.push("dir_shift_angle".into()),
            Family::Plane | Family::Circle => want.push("normal_shift_angle".into()),
            Family::Sphere => {}
        }
        assert_eq!(names, want);
        // The rms reference is the recomputed RMS; its chosen value is the requested 1e-6 m.
        let rms_shift = hp(by_name["rms_shift"].value_dec.as_deref().unwrap());
        let rms = hp(by_name["rms"].value_dec.as_deref().unwrap());
        assert!(((rms - rms_shift) - Hp::from_f64(1e-6).unwrap()).abs() < hp("1e-60"));
    }
}

/// AC-2: every case agrees with the independent stdlib-decimal oracle
/// (`fixtures/rdl/gen/lsnull/oracle_seed1.json`): identical rounded coordinates and points-blob
/// digest, the same output names, and every reference output within 1e-40 relative.
#[test]
fn ac2_references_agree_with_independent_oracle_to_1e_40() {
    let doc = fid_canon::parse_with_limits(ORACLE, 1 << 22, 16).unwrap();
    let d = obj(&doc);
    assert_eq!(st(&d["schema"]), "lsnull-oracle/v1");
    assert_eq!(st(&d["seed"]), "1");
    let cases = arr(&d["cases"]);
    assert_eq!(cases.len(), 60);
    let generated: BTreeMap<&str, &GeneratedCase> = seed1().iter().map(|c| (c.record().id(), c)).collect();
    let rel = hp("1e-40");
    let mut compared = 0usize;
    let mut worst = Hp::ZERO;
    for case in cases {
        let o = obj(case);
        let id = st(&o["id"]);
        let g = generated.get(id).unwrap_or_else(|| panic!("no generated case {id}"));
        assert_eq!(st(&o["family"]), g.family().name());
        let pts: Vec<Vec<&str>> = arr(&o["points"]).iter().map(|p| arr(p).iter().map(st).collect()).collect();
        let mine: Vec<Vec<&str>> = g.points().iter().map(|p| p.iter().map(String::as_str).collect()).collect();
        assert_eq!(pts, mine, "{id}: rounded coordinates differ from the oracle's");
        assert_eq!(st(&o["points_digest"]), g.record().inputs()[0].digest.as_str(), "{id}: points digest");
        let want = obj(&o["outputs"]);
        let outs = &g.record().reference().outputs;
        assert_eq!(want.len(), outs.len(), "{id}: output count");
        for out in outs {
            let oracle = hp(st(want.get(&out.name).unwrap_or_else(|| panic!("{id}: oracle lacks {}", out.name))));
            let mine = hp(out.value_dec.as_deref().unwrap());
            assert!(!oracle.is_zero(), "{id} {}: relative comparison of an exact zero", out.name);
            let dev = ((mine - oracle).abs() / oracle.abs()).unwrap();
            assert!(dev <= rel, "{id} {}: relative deviation {} > 1e-40", out.name, dev.to_decimal_sig(3).unwrap());
            if dev > worst {
                worst = dev;
            }
            compared += 1;
        }
    }
    // 15, 15, 17, 10, 17 and 19 outputs per case for line, plane, circle, sphere, cylinder, cone.
    assert_eq!(compared, 10 * (15 + 15 + 17 + 10 + 17 + 19));
    // The 55-digit references carry about 1e-54 of decimal rounding; the comparison is far inside 1e-40.
    assert!(worst < hp("1e-50"), "worst relative deviation {}", worst.to_decimal_sig(3).unwrap());
}

/// AC-2 through `UNC.RDL.GEN.XCHECK`: the oracle's values, keyed by record digest, cross-check
/// every record as agreeing (all records required), and the records gain an `agree` entry.
#[test]
fn ac2_oracle_cross_check_records_agree() {
    let doc = fid_canon::parse_with_limits(ORACLE, 1 << 22, 16).unwrap();
    let d = obj(&doc);
    let by_id: BTreeMap<&str, &BTreeMap<String, CValue>> =
        arr(&d["cases"]).iter().map(|c| (st(&obj(c)["id"]), obj(&obj(c)["outputs"]))).collect();
    let mut datasets: Vec<RdlDataset> = seed1().iter().map(|c| c.record().clone()).collect();
    let mut entries = BTreeMap::new();
    for ds in &datasets {
        let outs = by_id[ds.id()];
        entries.insert(ds.digest(), outs.iter().map(|(k, v)| (k.clone(), st(v).to_string())).collect());
    }
    let oracle = OracleResultFile {
        oracle_id: st(&d["oracle_id"]).to_string(),
        oracle_version: st(&d["oracle_version"]).to_string(),
        entries,
    };
    let results = finalize_rdl_datasets(&mut datasets, &oracle, true).unwrap();
    assert_eq!(results.len(), 60);
    assert!(results.iter().all(|r| r.status == CrossCheckStatus::Agreed));
    for ds in &datasets {
        assert_eq!(ds.cross_check().len(), 1);
        assert_eq!(ds.cross_check()[0].outcome, CrossOutcome::Agree);
        assert_eq!(ds.cross_check()[0].oracle, "fiducial-oracles.lsnull-decimal");
    }
}

/// AC-3: for every seed-1 cylinder case (RMS residual 1 um), the recomputed axis direction
/// differs from the chosen one by less than 1e-14 rad, and the shift is recorded.
#[test]
fn ac3_cylinder_axis_shift_below_1e_14_rad_and_recorded() {
    assert_eq!(Family::Cylinder.default_params().rms, 1e-6);
    let mut n = 0;
    for c in seed1().iter().filter(|c| c.family() == Family::Cylinder) {
        let outs = &c.record().reference().outputs;
        let angle = outs.iter().find(|o| o.name == "dir_shift_angle").unwrap();
        let a = hp(angle.value_dec.as_deref().unwrap());
        assert!(
            !a.is_negative() && a < hp("1e-14"),
            "{}: axis shift {}",
            c.record().id(),
            a.to_decimal_sig(3).unwrap()
        );
        assert_eq!(angle.kind.as_str(), "angle");
        for name in ["dir_x_shift", "dir_y_shift", "dir_z_shift"] {
            assert!(outs.iter().any(|o| o.name == name), "{name} recorded");
        }
        n += 1;
    }
    assert_eq!(n, 10);
}

/// A case depends only on (family, parameters, seed, index): generating it alone equals the
/// same case of a batch, and another seed changes it.
#[test]
fn cases_do_not_depend_on_how_the_batch_is_split() {
    for fam in [Family::Line, Family::Cone] {
        let batch: Vec<&GeneratedCase> = seed1().iter().filter(|c| c.family() == fam).collect();
        let alone = generate_case(fam, &fam.default_params(), 1, 7).unwrap();
        assert_eq!(alone.record().canonical_bytes().unwrap(), batch[7].record().canonical_bytes().unwrap());
        let other = generate_case(fam, &fam.default_params(), 2, 7).unwrap();
        assert_ne!(other.points_blob(), alone.points_blob());
        assert!(other.record().id().ends_with("/seed2/0008"));
    }
}

/// Extreme accepted magnitudes (extent 1e-6 m with rms 1e-12 m, extent 1e6 m with rms 1 m)
/// still certify the construction and the reference for every family.
#[test]
fn extreme_extents_still_certify() {
    let tol = hp("1e-50");
    for fam in Family::ALL {
        for (extent, rms) in [(MIN_EXTENT_M, 1e-12), (MAX_EXTENT_M, 1.0)] {
            let p = FamilyParams { n_points: fam.min_points() + 2, rms, extent };
            let c = generate_case(fam, &p, 3, 0).unwrap_or_else(|e| panic!("{fam} extent {extent}: {e}"));
            assert!(c.construction_grad_norm() < tol && c.final_grad_norm() < tol, "{fam} extent {extent}");
            RdlDataset::from_json(&c.record().canonical_bytes().unwrap()).unwrap();
        }
    }
}

fn degenerate(r: Result<impl Sized, LsError>) -> (Option<u32>, &'static str, String) {
    match r {
        Err(LsError::DegenerateFamilyParams { case, field, reason }) => (case, field, reason),
        Err(other) => panic!("expected degenerate_family_params, got {other:?}"),
        Ok(_) => panic!("expected degenerate_family_params, got a case"),
    }
}

/// Every refusal of parameters, case counts and indices, with its field and reason.
#[test]
fn degenerate_family_params_are_refused_with_reasons() {
    let base = Family::Sphere.default_params();
    let with = |f: fn(&mut FamilyParams)| {
        let mut p = base;
        f(&mut p);
        p
    };
    let cases: [(FamilyParams, &str, &str); 10] = [
        (with(|p| p.n_points = 4), "n_points", "ls.sphere needs 5 to 1000 points, got 4"),
        (with(|p| p.n_points = MAX_POINTS + 1), "n_points", "ls.sphere needs 5 to 1000 points, got 1001"),
        (with(|p| p.extent = f64::NAN), "extent", "extent must be finite and in [0.000001, 1000000] m"),
        (with(|p| p.extent = f64::INFINITY), "extent", "extent must be finite and in [0.000001, 1000000] m"),
        (with(|p| p.extent = 9e-7), "extent", "extent must be finite and in [0.000001, 1000000] m"),
        (with(|p| p.extent = 1.0000001e6), "extent", "extent must be finite and in [0.000001, 1000000] m"),
        (with(|p| p.rms = 0.0), "rms", "rms must be finite, positive and at most extent"),
        (with(|p| p.rms = -1e-6), "rms", "rms must be finite, positive and at most extent"),
        (with(|p| p.rms = f64::NAN), "rms", "rms must be finite, positive and at most extent"),
        (with(|p| p.rms = 0.2), "rms", "rms must be finite, positive and at most extent"),
    ];
    let mut checked = 0;
    for (p, field, reason) in cases {
        assert_eq!(degenerate(generate(Family::Sphere, &p, 1, 1)), (None, field, reason.to_string()));
        assert_eq!(degenerate(generate_case(Family::Sphere, &p, 1, 0)), (None, field, reason.to_string()));
        assert_eq!(p.validate(Family::Sphere).unwrap_err().code(), "degenerate_family_params");
        checked += 1;
    }
    assert_eq!(checked, 10);
    for fam in Family::ALL {
        let mut p = fam.default_params();
        p.n_points = fam.min_points() - 1;
        assert_eq!(degenerate(generate(fam, &p, 1, 1)).1, "n_points");
        p.n_points = fam.min_points();
        generate_case(fam, &p, 1, 0).unwrap_or_else(|e| panic!("{fam} at its minimum: {e}"));
    }
    assert_eq!(
        degenerate(generate(Family::Line, &Family::Line.default_params(), 1, 0)),
        (None, "n_cases", "n_cases must be in 1..=9999, got 0".to_string())
    );
    assert_eq!(
        degenerate(generate(Family::Line, &Family::Line.default_params(), 1, MAX_CASES + 1)),
        (None, "n_cases", "n_cases must be in 1..=9999, got 10000".to_string())
    );
    assert_eq!(
        degenerate(generate_case(Family::Line, &Family::Line.default_params(), 1, MAX_CASES)),
        (Some(MAX_CASES), "index", "case index must be below 9999".to_string())
    );
    // The last accepted index builds (record number 9999).
    let last = generate_case(Family::Line, &Family::Line.default_params(), 1, MAX_CASES - 1).unwrap();
    assert!(last.record().id().ends_with("/seed1/9999"));
}

/// A residual beyond a quarter of the local radius is refused rather than written (the foot
/// point would move and the construction would no longer be exact).
#[test]
fn residual_beyond_reach_is_refused() {
    for fam in [Family::Circle, Family::Sphere, Family::Cylinder, Family::Cone] {
        let p = FamilyParams { rms: 0.1, ..fam.default_params() };
        let (case, field, reason) = degenerate(generate_case(fam, &p, 1, 0));
        assert_eq!((case, field), (Some(0), "rms"), "{fam}");
        assert!(
            reason.starts_with("the residual at point ") && reason.ends_with(" exceeds a quarter of the local radius")
        );
    }
    // Lines and planes have no reach limit, but with rms = extent the residuals are as large as
    // the feature, Gauss-Newton contracts too slowly, and the recomputation fails closed after
    // 50 iterations instead of writing a reference.
    for fam in [Family::Line, Family::Plane] {
        let p = FamilyParams { rms: 0.1, ..fam.default_params() };
        match generate_case(fam, &p, 1, 0) {
            Err(e @ LsError::NotConverged { case: 0, iterations: 50, .. }) => assert_eq!(e.code(), "hp_not_converged"),
            other => panic!("{fam}: expected hp_not_converged, got {other:?}"),
        }
    }
}

#[test]
fn family_names_aims_and_error_codes() {
    let names: Vec<&str> = Family::ALL.iter().map(|f| f.name()).collect();
    assert_eq!(names, ["ls.line", "ls.plane", "ls.circle", "ls.sphere", "ls.cylinder", "ls.cone"]);
    let aims: Vec<&str> = Family::ALL.iter().map(|f| f.aim()).collect();
    assert_eq!(
        aims,
        ["fit.line3.ls", "fit.plane.ls", "fit.circle3.ls", "fit.sphere.ls", "fit.cylinder.ls", "fit.cone.ls"]
    );
    for (i, f) in Family::ALL.iter().enumerate() {
        assert_eq!(Family::parse(f.name()), Some(*f));
        assert_eq!(f.ordinal(), i as u64);
        assert_eq!(f.to_string(), f.name());
        assert!(fid_rdl::aim_ok(f.aim()));
    }
    assert_eq!(Family::parse("ls.torus"), None);
    assert_eq!(Family::parse("LS.LINE"), None);

    let e = LsError::DegenerateFamilyParams { case: Some(3), field: "rms", reason: "r".into() };
    assert_eq!(
        (e.code(), e.to_string().as_str()),
        ("degenerate_family_params", "degenerate_family_params: case 3, rms: r")
    );
    let e = LsError::DegenerateFamilyParams { case: None, field: "extent", reason: "r".into() };
    assert_eq!(e.to_string(), "degenerate_family_params: extent: r");
    let e = LsError::NotConverged { case: 2, iterations: 50, grad_norm: Hp::ONE };
    assert_eq!(
        (e.code(), e.to_string().as_str()),
        ("hp_not_converged", "hp_not_converged: case 2 after 50 iterations")
    );
    let e = LsError::ConstructionNotOptimal { case: 1, reason: "x".into() };
    assert_eq!((e.code(), e.to_string().as_str()), ("construction_not_optimal", "construction_not_optimal: case 1: x"));
    let e = LsError::HessianNotPositiveDefinite {
        case: 6,
        refusal: PdRefusal::Pivot { index: 2, ratio: Hp::parse_decimal("-0.25").unwrap() },
    };
    assert_eq!(e.code(), "hessian_not_positive_definite");
    assert_eq!(
        e.to_string(),
        "hessian_not_positive_definite: case 6: Cholesky pivot 2 is -2.50e-01 of the largest diagonal entry"
    );
    let e = LsError::HessianNotPositiveDefinite { case: 6, refusal: PdRefusal::NotSquare };
    assert_eq!(e.to_string(), "hessian_not_positive_definite: case 6: Hessian is not square");
    let e = LsError::HessianNotPositiveDefinite { case: 6, refusal: PdRefusal::NonFinite };
    assert_eq!(e.to_string(), "hessian_not_positive_definite: case 6: Hessian has a non-finite entry");
    let e = LsError::Hp { case: 4, error: fid_rdl_gen::HpError::Singular };
    assert_eq!((e.code(), e.to_string().as_str()), ("hp_singular", "case 4: hp_singular: rank-deficient Jacobian"));
    let e = LsError::Record { case: 5, error: fid_rdl::RdlError::MissingLicence };
    assert_eq!(
        (e.code(), e.to_string().as_str()),
        ("record_invalid", "record_invalid: case 5: missing_licence (licence)")
    );
}

fn m(rows: &[&[&str]]) -> Vec<Vec<Hp>> {
    rows.iter().map(|r| r.iter().map(|v| hp(v)).collect()).collect()
}

/// The Cholesky check behind the second-order certificate: positive definite matrices pass
/// with their smallest pivot ratio; indefinite, singular, near-floor, malformed and non-finite
/// ones are refused with the failing pivot.
#[test]
fn second_order_certificate_passes_and_refuses() {
    assert_eq!(positive_definite_margin(&m(&[&["4", "2"], &["2", "3"]])), Ok(hp("0.5")));
    assert_eq!(positive_definite_margin(&m(&[&["1"]])), Ok(Hp::ONE));
    assert_eq!(
        positive_definite_margin(&m(&[&["1", "0"], &["0", "-1"]])),
        Err(PdRefusal::Pivot { index: 1, ratio: -Hp::ONE })
    );
    assert_eq!(
        positive_definite_margin(&m(&[&["1", "1"], &["1", "1"]])),
        Err(PdRefusal::Pivot { index: 1, ratio: Hp::ZERO })
    );
    // A saddle with a positive diagonal: the second pivot is 1 - 4 = -3.
    assert_eq!(
        positive_definite_margin(&m(&[&["1", "2"], &["2", "1"]])),
        Err(PdRefusal::Pivot { index: 1, ratio: hp("-3") })
    );
    let floor = Hp::ONE.scale_pow2(PIVOT_FLOOR_EXP);
    let at_floor = vec![vec![Hp::ONE, Hp::ZERO], vec![Hp::ZERO, floor]];
    assert_eq!(positive_definite_margin(&at_floor), Err(PdRefusal::Pivot { index: 1, ratio: floor }));
    let above = vec![vec![Hp::ONE, Hp::ZERO], vec![Hp::ZERO, floor.scale_pow2(1)]];
    assert_eq!(positive_definite_margin(&above), Ok(floor.scale_pow2(1)));
    assert_eq!(positive_definite_margin(&m(&[&["0"]])), Err(PdRefusal::Pivot { index: 0, ratio: Hp::ZERO }));
    assert_eq!(positive_definite_margin(&m(&[&["-1"]])), Err(PdRefusal::Pivot { index: 0, ratio: Hp::ZERO }));
    assert_eq!(positive_definite_margin(&[]), Err(PdRefusal::NotSquare));
    assert_eq!(positive_definite_margin(&m(&[&["1", "2"]])), Err(PdRefusal::NotSquare));
    assert_eq!(positive_definite_margin(&[vec![Hp::OVERFLOW]]), Err(PdRefusal::NonFinite));
}

/// rms below 1e-10 times extent is refused (exact comparison); 1e-10 itself is accepted.
#[test]
fn rms_below_1e_10_of_extent_is_refused() {
    let at = FamilyParams { n_points: 20, rms: 1e-10, extent: 1.0 };
    // The binary64 nearest 1e-10 is just above 1e-10, so it is accepted and builds.
    generate_case(Family::Sphere, &at, 1, 0).unwrap();
    let below = FamilyParams { rms: f64::from_bits(1e-10f64.to_bits() - 1), ..at };
    assert_eq!(
        degenerate(generate_case(Family::Sphere, &below, 1, 0)),
        (None, "rms", "rms must be at least 1e-10 times extent".to_string())
    );
    let tiny = FamilyParams { rms: 1e-12, ..Family::Line.default_params() };
    assert_eq!(degenerate(generate(Family::Line, &tiny, 1, 1)).1, "rms");
}

/// At most 1 000 000 points per generate call; the refusal comes before anything is built.
#[test]
fn total_points_per_call_are_capped() {
    assert_eq!(MAX_TOTAL_POINTS, 1_000_000);
    let p = FamilyParams { n_points: MAX_POINTS, ..Family::Plane.default_params() };
    check_batch(Family::Plane, &p, 1000).unwrap();
    let want = (None, "n_cases", "n_cases * n_points must be at most 1000000, got 1001000".to_string());
    assert_eq!(degenerate(check_batch(Family::Plane, &p, 1001)), want);
    assert_eq!(degenerate(generate(Family::Plane, &p, 1, 1001)), want);
    let q = FamilyParams { n_points: 100, ..p };
    check_batch(Family::Plane, &q, MAX_CASES).unwrap();
}
