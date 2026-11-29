//! Acceptance tests for `UNC.RDL.GEN.GEOM` (`fid_rdl_gen::geom`).
//! Built and executed on native targets and `wasm32-wasip1` (via `ci/wasm32-crates.txt`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use fid_canon::CValue;
use fid_rdl::{CrossOutcome, RdlDataset, Tier, Visibility};
use fid_rdl_gen::geom::{
    axial_scatter_step, check_family, exceeds_condition_limit, frobenius_condition_sq, generate, generate_point,
    grid_tag, GeomCase, GeomFamily, GeomReport, PointOutcome, CONDITION_MARGIN_EXP, SOURCE, STREAMS_PER_FAMILY,
    STREAM_BASE,
};
use fid_rdl_gen::ls::{MAX_TOTAL_POINTS, PIVOT_FLOOR_EXP, PRECISION_DIGITS, TEST_UNCERTAINTY_FLOOR};
use fid_rdl_gen::{
    finalize_rdl_datasets, generate_case, CrossCheckStatus, Family, FamilyParams, Hp, HpError, LsError,
    OracleResultFile, FAMILY_VERSION, MAX_CASES, REFERENCE_DIGITS,
};
use fid_types::Digest;

const ORACLE: &[u8] = include_bytes!("../../../fixtures/rdl/gen/geom/oracle_seed2.json");

/// The seed-2 reports of the five families (2 cases per grid point, default parameters),
/// generated once per test binary.
fn seed2() -> &'static Vec<GeomReport> {
    static REPORTS: OnceLock<Vec<GeomReport>> = OnceLock::new();
    REPORTS.get_or_init(|| GeomFamily::ALL.iter().map(|f| generate(*f, &f.default_params(), 2, 2).unwrap()).collect())
}

fn all_cases() -> impl Iterator<Item = &'static GeomCase> {
    seed2().iter().flat_map(|r| r.cases().iter())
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

fn method_of(c: &GeomCase) -> &str {
    c.case().record().provenance().method.as_deref().unwrap()
}

/// AC-1: seed 2, `ls.circle.partial`: cases exist at coverages 5, 10, 30, 90 and 180 degrees,
/// each with the coverage in its metadata (record ID case segment and provenance method), and
/// every record passes `rdl-dataset/v1` validation (re-parsed from its canonical bytes).
#[test]
fn ac1_circle_partial_cases_at_every_coverage_with_metadata_and_valid() {
    let report = &seed2()[0];
    assert_eq!(report.family(), GeomFamily::CirclePartial);
    assert_eq!((report.seed(), report.cases_per_point()), (2, 2));
    assert_eq!(report.grid_points_checked(), 5);
    assert!(report.skipped_ill_posed().is_empty());
    let coverages: Vec<&str> = report.cases().iter().map(GeomCase::grid_value).collect();
    assert_eq!(coverages, ["5", "5", "10", "10", "30", "30", "90", "90", "180", "180"]);
    for c in report.cases() {
        let rec = c.case().record();
        let parsed = RdlDataset::from_json(&rec.canonical_bytes().unwrap()).unwrap();
        assert_eq!(&parsed, rec);
        assert_eq!(rec.aim(), "fit.circle3.ls");
        assert_eq!(rec.id(), format!("rdl:G/fit.circle3.ls/seed2-cov{}/{:04}", c.grid_value(), c.case().index() + 1));
        assert!(method_of(c).ends_with(&format!(" coverage_deg={}", c.grid_value())), "{}", method_of(c));
        assert_eq!(c.case().family(), Family::Circle);
    }
}

/// REQ-001 for every family: cases over the declared grid with the grid value in each record,
/// generator records naming the GEOM family, LSNULL certificates, references with 55 digits
/// and the refinement condition below 1e40; IDs are unique across all families.
#[test]
fn req001_every_family_generates_its_grid_with_metadata() {
    let grids: [(&str, &str, &[&str]); 5] = [
        ("coverage_deg", "cov", &["5", "10", "30", "90", "180"]),
        ("coverage_deg", "cov", &["5", "10", "30", "90", "180"]),
        ("coverage_deg", "cov", &["5", "10", "30", "90", "180"]),
        ("aspect_ld", "ld", &["0.05", "0.2", "1", "5", "50"]),
        ("half_angle_deg", "ha", &["1", "5", "20", "45", "80"]),
    ];
    let mut ids = BTreeSet::new();
    let tol = hp("1e-50");
    let floor = hp(TEST_UNCERTAINTY_FLOOR);
    for (report, (fam, (key, prefix, values))) in seed2().iter().zip(GeomFamily::ALL.iter().zip(grids)) {
        assert_eq!(report.family(), *fam);
        assert_eq!(GeomFamily::parse(fam.name()), Some(*fam));
        let grid = fam.grid();
        assert_eq!((grid.parameter, grid.tag_prefix, grid.values), (key, prefix, values));
        assert_eq!(report.grid_points_checked(), 5);
        assert!(report.skipped_ill_posed().is_empty(), "{fam}: {:?}", report.skipped_ill_posed());
        assert_eq!(report.cases().len(), 10);
        for (i, c) in report.cases().iter().enumerate() {
            assert_eq!(c.family(), *fam);
            assert_eq!(c.grid_index(), i / 2);
            assert_eq!(c.grid_value(), values[i / 2]);
            assert_eq!(c.case().index() as usize, i % 2);
            assert_eq!(c.case().family(), fam.base());
            let rec = c.case().record();
            RdlDataset::from_json(&rec.canonical_bytes().unwrap()).unwrap();
            assert!(ids.insert(rec.id().to_string()), "duplicate id {}", rec.id());
            let tag = grid_tag(*fam, c.grid_value());
            assert!(tag.starts_with(prefix) && !tag.contains('.'));
            assert_eq!(rec.id(), format!("rdl:G/{}/seed2-{tag}/{:04}", fam.base().aim(), c.case().index() + 1));
            assert_eq!(rec.aim(), fam.base().aim());
            assert_eq!(rec.tier(), Tier::G);
            assert_eq!(rec.visibility(), Visibility::Public);
            assert!(rec.cross_check().is_empty(), "generated records are pending cross-check");
            let method = method_of(c);
            assert!(method.starts_with(&format!("{} v{FAMILY_VERSION}: synthetic case;", fam.name())), "{method}");
            assert!(method.ends_with(&format!(" case={} {key}={}", c.case().index(), c.grid_value())), "{method}");
            assert_eq!(rec.provenance().source, SOURCE);
            let g = rec.generator().unwrap();
            assert_eq!((g.id.as_str(), g.seed.as_str()), ("fid-rdl-gen", "2"));
            assert_eq!(g.version, format!("{}+{}.v{FAMILY_VERSION}.p256.d55", env!("CARGO_PKG_VERSION"), fam.name()));
            assert_eq!(c.case().generator().family, fam.name());
            assert_eq!(rec.reference().precision_digits, PRECISION_DIGITS);
            for o in &rec.reference().outputs {
                assert_eq!(significant_digits(o.value_dec.as_deref().unwrap()), REFERENCE_DIGITS, "{}", o.name);
                assert!(Hp::from_f64(o.test_uncertainty_hex.value()).unwrap() >= floor);
            }
            assert_eq!(rec.inputs()[0].digest, Digest::from_bytes(fid_canon::digest_bytes(c.case().points_blob()).0));
            assert_eq!(c.case().points().len(), fam.default_params().n_points as usize);
            assert!(c.case().construction_grad_norm() < tol);
            assert!(c.case().refine_cert().grad_norm < tol);
            assert!(c.case().final_grad_norm() < tol);
            assert!(c.case().hessian_margin() > Hp::ONE.scale_pow2(PIVOT_FLOOR_EXP), "{}", rec.id());
            // kappa_F >= the number of parameters, and below the REQ-002 limit.
            let k = match fam.base() {
                Family::Sphere => 4,
                Family::Cylinder => 5,
                _ => 6,
            };
            assert!(c.condition() >= Hp::from_u64(k), "{}", rec.id());
            assert!(c.condition() < hp("1e40"));
        }
    }
    assert_eq!(ids.len(), 50);
}

/// The stress the families are for: the condition of the refinement grows as the coverage
/// shrinks (every case index, every coverage family), and the 5-degree cases are above 1e3.
#[test]
fn condition_grows_as_coverage_shrinks() {
    for report in &seed2()[..3] {
        for k in 0..2 {
            let conds: Vec<Hp> =
                report.cases().iter().filter(|c| c.case().index() == k).map(|c| c.condition()).collect();
            assert_eq!(conds.len(), 5);
            for w in conds.windows(2) {
                assert!(w[0] > w[1], "{}: condition does not fall with coverage", report.family());
            }
            assert!(conds[0] > hp("1e3"), "{}", report.family());
        }
    }
}

/// AC-2: every case agrees with the independent stdlib-decimal oracle
/// (`fixtures/rdl/gen/geom/oracle_seed2.json`): identical rounded coordinates and points-blob
/// digest, the same metadata, the same output names, and every output within 1e-40 relative.
#[test]
fn ac2_references_agree_with_independent_oracle_to_1e_40() {
    let doc = fid_canon::parse_with_limits(ORACLE, 1 << 22, 16).unwrap();
    let d = obj(&doc);
    assert_eq!(st(&d["schema"]), "geom-oracle/v1");
    assert_eq!(st(&d["seed"]), "2");
    let cases = arr(&d["cases"]);
    assert_eq!(cases.len(), 50);
    let generated: BTreeMap<&str, &GeomCase> = all_cases().map(|c| (c.case().record().id(), c)).collect();
    assert_eq!(generated.len(), 50);
    let rel = hp("1e-40");
    let mut compared = 0usize;
    let mut worst = Hp::ZERO;
    let mut worst_at = String::new();
    for case in cases {
        let o = obj(case);
        let id = st(&o["id"]);
        let g = generated.get(id).unwrap_or_else(|| panic!("no generated case {id}"));
        assert_eq!(st(&o["family"]), g.family().name());
        assert_eq!(st(&o["grid_value"]), g.grid_value());
        assert_eq!(st(&o["metadata"]), format!("{}={}", g.family().grid().parameter, g.grid_value()));
        let pts: Vec<Vec<&str>> = arr(&o["points"]).iter().map(|p| arr(p).iter().map(st).collect()).collect();
        let mine: Vec<Vec<&str>> = g.case().points().iter().map(|p| p.iter().map(String::as_str).collect()).collect();
        assert_eq!(pts, mine, "{id}: rounded coordinates differ from the oracle's");
        assert_eq!(st(&o["points_digest"]), g.case().record().inputs()[0].digest.as_str(), "{id}: points digest");
        let want = obj(&o["outputs"]);
        let outs = &g.case().record().reference().outputs;
        assert_eq!(want.len(), outs.len(), "{id}: output count");
        for out in outs {
            let oracle = hp(st(want.get(&out.name).unwrap_or_else(|| panic!("{id}: oracle lacks {}", out.name))));
            let mine = hp(out.value_dec.as_deref().unwrap());
            assert!(!oracle.is_zero(), "{id} {}: relative comparison of an exact zero", out.name);
            let dev = ((mine - oracle).abs() / oracle.abs()).unwrap();
            assert!(dev <= rel, "{id} {}: relative deviation {} > 1e-40", out.name, dev.to_decimal_sig(3).unwrap());
            if dev > worst {
                worst = dev;
                worst_at = format!("{id} {}", out.name);
            }
            compared += 1;
        }
    }
    // 17, 10, 17, 17 and 19 outputs per case; 10 cases per family.
    assert_eq!(compared, 10 * (17 + 10 + 17 + 17 + 19));
    // Observed worst: 2.30e-47, the radius_shift of rdl:G/fit.cylinder.ls/seed2-ld0p05/0002 (a
    // shift output, small next to the coordinates). Far inside the AC's 1e-40.
    assert!(worst < hp("1e-46"), "worst relative deviation {} at {worst_at}", worst.to_decimal_sig(3).unwrap());
}

/// The oracle measured each grid value on its own nominal points (`realised`, printed to 20
/// digits): the angle between the end points of an arc, the axial span over twice the mean
/// radial distance for the aspect, and atan of the least-squares slope of radial distance
/// against axial coordinate for the cone. Each equals its grid value to the 20 printed digits
/// (checked as below 1e-19 relative); the cap's points span between 98 % of the apex angle and
/// the apex angle (outermost ring at the centred area position).
#[test]
fn oracle_confirms_the_sampling_realises_each_grid_value() {
    let doc = fid_canon::parse_with_limits(ORACLE, 1 << 22, 16).unwrap();
    let mut n = 0;
    for case in arr(&obj(&doc)["cases"]) {
        let o = obj(case);
        let value = hp(st(&o["grid_value"]));
        let real = hp(st(&o["realised"]));
        let rel = ((real - value).abs() / value).unwrap();
        if st(&o["family"]) == "ls.sphere.cap" {
            assert!(real < value, "{}", st(&o["id"]));
            assert!(real > value * hp("0.98"), "{}", st(&o["id"]));
        } else {
            assert!(rel < hp("1e-19"), "{}: realised {}", st(&o["id"]), st(&o["realised"]));
        }
        n += 1;
    }
    assert_eq!(n, 50);
}

/// AC-2 through `UNC.RDL.GEN.XCHECK`: the oracle's values cross-check every record as agreeing.
#[test]
fn ac2_oracle_cross_check_records_agree() {
    let doc = fid_canon::parse_with_limits(ORACLE, 1 << 22, 16).unwrap();
    let d = obj(&doc);
    let by_id: BTreeMap<&str, &BTreeMap<String, CValue>> =
        arr(&d["cases"]).iter().map(|c| (st(&obj(c)["id"]), obj(&obj(c)["outputs"]))).collect();
    let mut datasets: Vec<RdlDataset> = all_cases().map(|c| c.case().record().clone()).collect();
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
    assert_eq!(results.len(), 50);
    assert!(results.iter().all(|r| r.status == CrossCheckStatus::Agreed));
    for ds in &datasets {
        assert_eq!(ds.cross_check().len(), 1);
        assert_eq!(ds.cross_check()[0].outcome, CrossOutcome::Agree);
        assert_eq!(ds.cross_check()[0].oracle, "fiducial-oracles.geom-decimal");
    }
}

/// AC-3: seed 2 twice gives byte-identical records and points blobs for every family.
#[test]
fn ac3_seed2_twice_is_byte_identical() {
    for (fam, first) in GeomFamily::ALL.iter().zip(seed2()) {
        let again = generate(*fam, &fam.default_params(), 2, 2).unwrap();
        assert_eq!(again.cases().len(), first.cases().len());
        for (a, b) in first.cases().iter().zip(again.cases()) {
            assert_eq!(a.case().record().canonical_bytes().unwrap(), b.case().record().canonical_bytes().unwrap());
            assert_eq!(a.case().points_blob(), b.case().points_blob());
            assert_eq!(a.condition(), b.condition());
        }
    }
}

/// A case depends only on (family, parameters, seed, grid point, case index): built alone, or in
/// a call with fewer cases per point, it equals the batch's; another seed or grid point changes
/// it, and no GEOM case reuses an LSNULL stream.
#[test]
fn cases_do_not_depend_on_how_the_batch_is_split() {
    for (fam, report) in GeomFamily::ALL.iter().zip(seed2()) {
        let batch = &report.cases()[7];
        let PointOutcome::Case(alone) = generate_point(*fam, &fam.default_params(), 2, 3, 1).unwrap() else {
            panic!("{fam}: expected a case");
        };
        assert_eq!(alone.case().record().canonical_bytes().unwrap(), batch.case().record().canonical_bytes().unwrap());
        let one = generate(*fam, &fam.default_params(), 2, 1).unwrap();
        assert_eq!(one.cases().len(), 5);
        assert_eq!(one.cases()[3].case().points_blob(), report.cases()[6].case().points_blob());
        let PointOutcome::Case(other) = generate_point(*fam, &fam.default_params(), 3, 3, 1).unwrap() else {
            panic!("{fam}: expected a case");
        };
        assert_ne!(other.case().points_blob(), alone.case().points_blob());
        assert!(other.case().record().id().contains("/seed3-"));
        assert_ne!(report.cases()[0].case().points_blob(), report.cases()[2].case().points_blob());
        let lsnull = generate_case(fam.base(), &fam.default_params(), 2, 0).unwrap();
        assert_ne!(lsnull.points_blob(), report.cases()[0].case().points_blob());
        for g in 0..5 {
            let s = fam.stream(g);
            assert_eq!(s, STREAM_BASE + STREAMS_PER_FAMILY * fam.ordinal() + g as u64);
            assert!((16..=95).contains(&s) && s > Family::Cone.ordinal());
        }
    }
}

/// The partial cylinder's axial scatter step: the smallest integer at least max(1, floor(0.382 n))
/// coprime to n.
#[test]
fn axial_scatter_step_is_the_smallest_coprime_step() {
    for (n, p) in [(2, 1), (3, 1), (6, 5), (7, 2), (10, 3), (16, 7), (24, 11), (30, 11), (1000, 383)] {
        assert_eq!(axial_scatter_step(n), p, "n = {n}");
    }
}

/// The Frobenius condition number of a column-scaled Jacobian, and the REQ-002 limit at its
/// exact boundary: `kappa_F^2 > 1e80 (1 - 2^-64)`.
#[test]
fn req002_condition_number_and_limit_boundary() {
    let rows = |a: &str, b: &str| vec![vec![hp(a), Hp::ZERO], vec![Hp::ZERO, hp(b)], vec![Hp::ZERO, Hp::ZERO]];
    let ones = [Hp::ONE, Hp::ONE];
    // Identity: kappa_F^2 = |I|_F^2 |I|_F^2 = 4.
    assert_eq!(frobenius_condition_sq(&rows("1", "1"), &ones).unwrap(), Some(Hp::from_u64(4)));
    // Column scaling is applied: diag(1e20, 1e-20) scaled by (1e-20, 1e20) is the identity.
    let c = frobenius_condition_sq(&rows("1e20", "1e-20"), &[hp("1e-20"), hp("1e20")]).unwrap().unwrap();
    assert!((c - Hp::from_u64(4)).abs() < hp("1e-70"));
    // diag(1, e): kappa_F^2 = (1 + e^2)(1 + e^-2).
    let c40 = frobenius_condition_sq(&rows("1", "1e-40"), &ones).unwrap().unwrap();
    assert!((c40 - hp("1e80")).abs() < hp("1e10"));
    assert!(exceeds_condition_limit(c40).unwrap(), "condition 1e40 is skipped (within the margin)");
    let c_below = frobenius_condition_sq(&rows("1", "1.0000001e-40"), &ones).unwrap().unwrap();
    assert!(!exceeds_condition_limit(c_below).unwrap(), "condition 0.9999999e40 is kept");
    let c41 = frobenius_condition_sq(&rows("1", "1e-41"), &ones).unwrap().unwrap();
    assert!(exceeds_condition_limit(c41).unwrap());
    // The rule itself, at the threshold T = 1e80 (1 - 2^-64).
    let t = hp("1e80") * (Hp::ONE - Hp::ONE.scale_pow2(CONDITION_MARGIN_EXP));
    assert!(!exceeds_condition_limit(t).unwrap());
    assert!(exceeds_condition_limit(t * (Hp::ONE + Hp::ONE.scale_pow2(-200))).unwrap());
    assert!(exceeds_condition_limit(hp("1e80")).unwrap());
    assert!(!exceeds_condition_limit(hp("1e80") * (Hp::ONE - Hp::ONE.scale_pow2(-63))).unwrap());
    assert!(!exceeds_condition_limit(Hp::ZERO).unwrap());
    // Rank deficient at the QR floor: no condition number (skipped as rank deficient).
    let dup = [vec![Hp::ONE, Hp::ONE], vec![Hp::ONE, Hp::ONE], vec![Hp::ONE, Hp::ONE]];
    assert_eq!(frobenius_condition_sq(&dup, &ones).unwrap(), None);
    assert_eq!(frobenius_condition_sq(&rows("1", "1e-61"), &ones).unwrap(), None);
    // Shape mismatch and non-finite entries are refused.
    assert_eq!(
        frobenius_condition_sq(&rows("1", "1"), &[Hp::ONE]),
        Err(HpError::Domain("Jacobian row and scales differ in length"))
    );
    assert!(frobenius_condition_sq(&rows("1", "1"), &[Hp::ONE, Hp::OVERFLOW]).is_err());
}

fn degenerate<T>(r: Result<T, LsError>) -> (Option<u32>, &'static str, String) {
    match r {
        Err(LsError::DegenerateFamilyParams { case, field, reason }) => (case, field, reason),
        Err(other) => panic!("expected degenerate_family_params, got {other:?}"),
        Ok(_) => panic!("expected degenerate_family_params, got a result"),
    }
}

/// Every refusal of parameters, case counts, grid and case indices, with its field and reason.
#[test]
fn degenerate_params_are_refused_with_reasons() {
    let fam = GeomFamily::SphereCap;
    let p = fam.default_params();
    assert_eq!(p, Family::Sphere.default_params());
    // Parameters: the base family's checks.
    let few = FamilyParams { n_points: 4, ..p };
    assert_eq!(degenerate(generate(fam, &few, 2, 1)).1, "n_points");
    assert_eq!(degenerate(generate_point(fam, &few, 2, 0, 0)).1, "n_points");
    assert_eq!(degenerate(generate(fam, &FamilyParams { rms: 0.0, ..p }, 2, 1)).1, "rms");
    assert_eq!(degenerate(generate(fam, &FamilyParams { extent: f64::NAN, ..p }, 2, 1)).1, "extent");
    // Cases per grid point: 1..=MAX_CASES.
    let (case, field, reason) = degenerate(generate(fam, &p, 2, 0));
    assert_eq!((case, field), (None, "n_cases"));
    assert_eq!(reason, format!("n_cases must be in 1..={MAX_CASES}, got 0"));
    assert_eq!(degenerate(check_family(fam, &p, MAX_CASES + 1)).1, "n_cases");
    // At most MAX_TOTAL_POINTS over the grid: 5 * 10_000 * 20 = 1_000_000 is accepted, one more case is not.
    assert!(check_family(fam, &p, 10_000).is_err(), "10_000 cases exceed MAX_CASES");
    let big = FamilyParams { n_points: 1000, ..p };
    assert!(check_family(fam, &big, 200).is_ok());
    assert_eq!(5 * 200 * u64::from(big.n_points), MAX_TOTAL_POINTS);
    let (case, field, reason) = degenerate(check_family(fam, &big, 201));
    assert_eq!((case, field), (None, "n_cases"));
    assert_eq!(
        reason,
        format!("grid points * cases_per_point * n_points must be at most {MAX_TOTAL_POINTS}, got 1005000")
    );
    // Grid index and case index.
    let (case, field, reason) = degenerate(generate_point(fam, &p, 2, 5, 0));
    assert_eq!((case, field), (None, "grid_index"));
    assert_eq!(reason, "ls.sphere.cap has 5 grid points, got index 5");
    assert!(matches!(generate_point(fam, &p, 2, 4, MAX_CASES - 1), Ok(PointOutcome::Case(_))));
    let (case, field, _) = degenerate(generate_point(fam, &p, 2, 4, MAX_CASES));
    assert_eq!((case, field), (Some(MAX_CASES), "index"));
}

/// Family names, bases, ordinals, default parameters and grid tags.
#[test]
fn family_names_bases_and_tags() {
    let names: Vec<&str> = GeomFamily::ALL.iter().map(|f| f.name()).collect();
    assert_eq!(
        names,
        ["ls.circle.partial", "ls.sphere.cap", "ls.cylinder.partial", "ls.cylinder.aspect", "ls.cone.angle"]
    );
    let bases: Vec<Family> = GeomFamily::ALL.iter().map(|f| f.base()).collect();
    assert_eq!(bases, [Family::Circle, Family::Sphere, Family::Cylinder, Family::Cylinder, Family::Cone]);
    let ords: Vec<u64> = GeomFamily::ALL.iter().map(|f| f.ordinal()).collect();
    assert_eq!(ords, [0, 1, 2, 3, 4]);
    assert_eq!(GeomFamily::parse("ls.circle"), None);
    assert_eq!(GeomFamily::parse("ls.cone.angle"), Some(GeomFamily::ConeAngle));
    assert_eq!(GeomFamily::CylinderAspect.to_string(), "ls.cylinder.aspect");
    assert_eq!(grid_tag(GeomFamily::CylinderAspect, "0.05"), "ld0p05");
    assert_eq!(grid_tag(GeomFamily::SphereCap, "180"), "cov180");
    assert_eq!(grid_tag(GeomFamily::ConeAngle, "80"), "ha80");
    assert_eq!(fid_rdl_gen::geom::SkippedIllPosed::CODE, "skipped_ill_posed");
}
