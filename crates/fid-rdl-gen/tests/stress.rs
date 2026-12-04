//! Acceptance tests for `UNC.RDL.GEN.STRESS` (`fid_rdl_gen::stress`).
//! Built and executed on native targets and `wasm32-wasip1` (via `ci/wasm32-crates.txt`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use fid_canon::CValue;
use fid_rdl::{CrossOutcome, RdlDataset, Tier, Visibility};
use fid_rdl_gen::ls::{MAX_TOTAL_POINTS, PIVOT_FLOOR_EXP, PRECISION_DIGITS, TEST_UNCERTAINTY_FLOOR};
use fid_rdl_gen::stress::{
    check_family, generate, generate_point, StressCase, StressFamily, StressParams, StressReport, StressSpec,
    KEEP_PERCENT, MAX_PROJECTION_ITERATIONS, METADATA_DIGITS, OUTLIER_FACTOR, OUTLIER_MIN_POINTS, OUTLIER_REL_RMS,
    POOL_DEN, POOL_NUM, SOURCE, STREAMS_PER_FAMILY, STREAM_BASE,
};
use fid_rdl_gen::{
    finalize_rdl_datasets, generate_case, CrossCheckStatus, Family, Hp, LsError, OracleResultFile, FAMILY_VERSION,
    MAX_CASES, REFERENCE_DIGITS,
};
use fid_types::Digest;

const ORACLE: &[u8] = include_bytes!("../../../fixtures/rdl/gen/stress/oracle_seed3.json");

/// Cases per grid point in the seed-3 set: 2 for noise families, 1 for the 800-point outlier
/// families.
fn per_point(f: StressFamily) -> u32 {
    if f.is_outlier() {
        1
    } else {
        2
    }
}

/// The seed-3 reports of the six families (default parameters), generated once per test binary.
fn seed3() -> &'static Vec<StressReport> {
    static REPORTS: OnceLock<Vec<StressReport>> = OnceLock::new();
    REPORTS.get_or_init(|| {
        StressFamily::ALL.iter().map(|f| generate(*f, &f.default_params(), 3, per_point(*f)).unwrap()).collect()
    })
}

fn all_cases() -> impl Iterator<Item = &'static StressCase> {
    seed3().iter().flat_map(|r| r.cases().iter())
}

fn oracle() -> &'static CValue {
    static DOC: OnceLock<CValue> = OnceLock::new();
    DOC.get_or_init(|| fid_canon::parse_with_limits(ORACLE, 1 << 22, 16).unwrap())
}

fn oracle_cases() -> BTreeMap<&'static str, &'static BTreeMap<String, CValue>> {
    arr(&obj(oracle())["cases"]).iter().map(|c| (st(&obj(c)["id"]), obj(c))).collect()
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

fn num(v: &CValue) -> f64 {
    match v {
        CValue::Num(n) => *n,
        other => panic!("expected a number, got {other:?}"),
    }
}

fn hp(s: &str) -> Hp {
    Hp::parse_decimal(s).unwrap()
}

fn rel_dev(a: Hp, b: Hp) -> Hp {
    ((a - b).abs() / b.abs()).unwrap()
}

fn significant_digits(dec: &str) -> usize {
    let mant = dec.trim_start_matches('-').split(['e', 'E']).next().unwrap();
    mant.bytes().filter(u8::is_ascii_digit).count()
}

fn method_of(c: &StressCase) -> &str {
    c.case().record().provenance().method.as_deref().unwrap()
}

/// The LSNULL optimality checks every STRESS case passes: the relative gradient norm of the
/// chosen solution at the unrounded displaced points (the residuals are orthogonal to the
/// Jacobian's column space), of the `hp_refine` result and of the written reference are below
/// 1e-50, and the Hessian at the reference passes the Cholesky check (a strict minimum).
fn assert_lsnull_optimal(c: &StressCase) {
    let tol = hp("1e-50");
    let g = c.case();
    let id = g.record().id();
    assert!(g.construction_grad_norm() < tol, "{id}: construction gradient");
    assert!(g.refine_cert().grad_norm < tol, "{id}: hp_refine gradient");
    assert!(g.final_grad_norm() < tol, "{id}: final gradient");
    assert!(g.hessian_margin() > Hp::ONE.scale_pow2(PIVOT_FLOOR_EXP), "{id}: Hessian");
}

/// AC-1: seed 3, `ls.circle.outlier`: every case passes the LSNULL optimality checks and
/// records its outlier indices (record ID case segment for the count, provenance method for the
/// indices and residuals), matching the independent oracle's draw; every record passes
/// `rdl-dataset/v1` validation (re-parsed from its canonical bytes).
fn ac1_circle_outlier_cases_are_optimal_with_outlier_indices_recorded() {
    let report = &seed3()[3];
    assert_eq!(report.family(), StressFamily::CircleOutlier);
    assert_eq!((report.seed(), report.cases_per_point(), report.grid_points_checked()), (3, 1, 5));
    let counts: Vec<u32> = report.cases().iter().map(|c| c.spec().outliers).collect();
    assert_eq!(counts, [1, 2, 3, 4, 5]);
    let oracle = oracle_cases();
    for c in report.cases() {
        assert_lsnull_optimal(c);
        let rec = c.case().record();
        let parsed = RdlDataset::from_json(&rec.canonical_bytes().unwrap()).unwrap();
        assert_eq!(&parsed, rec);
        assert_eq!(rec.aim(), "fit.circle3.ls");
        assert_eq!(
            rec.id(),
            format!("rdl:G/fit.circle3.ls/seed3-out{}/{:04}", c.spec().outliers, c.case().index() + 1)
        );
        let outliers = c.construction().outliers();
        assert_eq!(outliers.len() as u32, c.spec().outliers);
        let indices: Vec<u32> = outliers.iter().map(|o| o.index()).collect();
        let o = oracle[rec.id()];
        let want: Vec<u32> =
            arr(&obj(&o["measured"])["outliers"]).iter().map(|m| num(&obj(m)["index"]) as u32).collect();
        assert_eq!(indices, want, "{}: outlier indices differ from the oracle's draw", rec.id());
        let method = method_of(c);
        let listed: Vec<u32> = method
            .split(" constructed_outliers=")
            .nth(1)
            .unwrap()
            .split(',')
            .map(|p| p.split(':').next().unwrap().parse().unwrap())
            .collect();
        assert_eq!(listed, indices, "{method}");
    }
}

/// REQ-001 for every family: each case passes the LSNULL optimality checks, so its residuals
/// are in the orthogonal complement of the Jacobian's column space and the reference is the
/// constructed solution before rounding; the generator records name the STRESS family, the
/// references have 55 digits, and IDs are unique across all families.
fn req001_every_family_builds_its_grid_in_the_complement() {
    let mut ids = BTreeSet::new();
    let floor = hp(TEST_UNCERTAINTY_FLOOR);
    for (report, fam) in seed3().iter().zip(StressFamily::ALL) {
        assert_eq!(report.family(), fam);
        let grid = fam.grid();
        assert_eq!(report.grid_points_checked(), grid.len());
        let per = per_point(fam) as usize;
        assert_eq!(report.cases().len(), per * grid.len());
        for (i, c) in report.cases().iter().enumerate() {
            assert_lsnull_optimal(c);
            assert_eq!((c.family(), c.grid_index(), c.spec()), (fam, i / per, grid[i / per]));
            assert_eq!(c.case().index() as usize, i % per);
            assert_eq!(c.case().family(), fam.base());
            let rec = c.case().record();
            RdlDataset::from_json(&rec.canonical_bytes().unwrap()).unwrap();
            assert!(ids.insert(rec.id().to_string()), "duplicate id {}", rec.id());
            assert_eq!(
                rec.id(),
                format!("rdl:G/{}/seed3-{}/{:04}", fam.base().aim(), c.spec().tag(), c.case().index() + 1)
            );
            assert_eq!((rec.aim(), rec.tier(), rec.visibility()), (fam.base().aim(), Tier::G, Visibility::Public));
            assert!(rec.cross_check().is_empty(), "generated records are pending cross-check");
            let method = method_of(c);
            assert!(method.starts_with(&format!("{} v{FAMILY_VERSION}: synthetic case;", fam.name())), "{method}");
            assert!(
                method.contains(&format!(" n_points={} pre_projection_rms_m=", fam.default_params().n_points)),
                "{method}"
            );
            assert!(!method.contains(" rms_m="), "{method}: a STRESS record names no caller RMS");
            assert_eq!(rec.provenance().source, SOURCE);
            let g = rec.generator().unwrap();
            assert_eq!((g.id.as_str(), g.seed.as_str()), ("fid-rdl-gen", "3"));
            assert_eq!(g.version, format!("{}+{}.v{FAMILY_VERSION}.p256.d55", env!("CARGO_PKG_VERSION"), fam.name()));
            assert_eq!(rec.reference().precision_digits, PRECISION_DIGITS);
            for o in &rec.reference().outputs {
                assert_eq!(significant_digits(o.value_dec.as_deref().unwrap()), REFERENCE_DIGITS, "{}", o.name);
                assert!(Hp::from_f64(o.test_uncertainty_hex.value()).unwrap() >= floor);
            }
            assert_eq!(rec.inputs()[0].digest, Digest::from_bytes(fid_canon::digest_bytes(c.case().points_blob()).0));
            assert_eq!(c.case().points().len(), fam.default_params().n_points as usize);
            // The written chosen RMS is the constructed one.
            let rms = rec.reference().outputs.iter().find(|o| o.name == "rms").unwrap();
            let rms_ref = hp(rms.value_dec.as_deref().unwrap());
            // Rounding to 16 digits moves it by about 1e-17 m: 2e-9 of the smallest (5e-9 m) RMS.
            assert!(rel_dev(rms_ref, c.construction().rms()) < hp("1e-7"), "{}", rec.id());
        }
    }
    assert_eq!(ids.len(), 51);
}

/// REQ-002 and the Scope's factor: outlier cases record every outlier's index and residual
/// components in the case metadata, and every case its pre-projection RMS and realised inlier
/// RMS, here compared with the independent oracle's metadata text (measured on its own
/// displaced points, 7 digits). Every outlier is at least 100 times the realised inlier RMS
/// (generator and oracle agree) and keeps at least 90 % of the last target; the outliers are
/// the requested number of distinct sorted points from the low-leverage pool, and the iteration
/// count matches the oracle's.
fn req002_metadata_records_noise_level_outlier_indices_and_residuals() {
    let oracle = oracle_cases();
    let ninety = (Hp::from_u64(KEEP_PERCENT) / Hp::from_u64(100)).unwrap();
    let factor = Hp::from_u64(OUTLIER_FACTOR);
    let mut outliers_checked = 0;
    for c in all_cases() {
        let rec = c.case().record();
        let o = oracle[rec.id()];
        let k = c.construction();
        assert_eq!(st(&o["rel_rms"]), c.spec().rel_rms);
        assert_eq!(num(&o["outliers"]) as u32, c.spec().outliers);
        let meta = st(&o["metadata"]);
        assert!(method_of(c).ends_with(&format!(" case={} {meta}", c.case().index())), "{}", method_of(c));
        let pre = st(&o["pre_projection_rms_m"]);
        assert_eq!(k.pre_projection_rms().to_decimal_sig(METADATA_DIGITS).unwrap(), pre);
        assert!(method_of(c).contains(&format!(" pre_projection_rms_m={pre} ")), "{}", method_of(c));
        let inl = format!(" inlier_rel_rms={}", k.inlier_rel_rms().to_decimal_sig(METADATA_DIGITS).unwrap());
        assert!(method_of(c).contains(&inl), "{}", method_of(c));
        let theirs = hp(st(&obj(&o["measured"])["inlier_rms_rel"]));
        assert!(rel_dev(k.inlier_rel_rms(), theirs) < hp("1e-18"), "{}", rec.id());
        assert_eq!(k.rel_rms(), hp(c.spec().rel_rms));
        assert_eq!(k.projection_iterations(), num(&o["projection_iterations"]) as u32, "{}", rec.id());
        assert!(k.projection_iterations() <= MAX_PROJECTION_ITERATIONS);
        let measured = arr(&obj(&o["measured"])["outliers"]);
        assert_eq!(measured.len(), k.outliers().len());
        if c.spec().outliers == 0 {
            assert_eq!((k.target(), k.pool_size(), k.projection_iterations()), (None, 0, 0));
            assert!(!method_of(c).contains("outliers="));
            continue;
        }
        let target = k.target().unwrap();
        let n = c.case().points().len() as u32;
        assert_eq!(n, OUTLIER_MIN_POINTS);
        assert!(k.pool_size() >= c.spec().outliers && k.pool_size() <= n);
        assert!(k.outliers().windows(2).all(|w| w[0].index() < w[1].index()));
        // Mean point leverage: the parameter count over the point count.
        let params = match c.family().base() {
            Family::Circle => 6,
            Family::Sphere => 4,
            _ => 5,
        };
        let mean = (Hp::from_u64(params) / Hp::from_u64(u64::from(n))).unwrap();
        for (out, m) in k.outliers().iter().zip(measured) {
            assert!(out.index() < n);
            assert_eq!(out.components().len(), if c.family().base() == Family::Circle { 2 } else { 1 });
            // The Scope's factor, against the realised inlier RMS.
            assert!(
                out.inlier_ratio() >= factor,
                "{}: outlier {} is {} times",
                rec.id(),
                out.index(),
                out.inlier_ratio().to_f64()
            );
            assert!(out.distance() >= k.inlier_rms() * factor, "{}", rec.id());
            assert!(rel_dev(out.inlier_ratio(), (out.distance() / k.inlier_rms()).unwrap()) < hp("1e-70"));
            let theirs = hp(st(&obj(m)["inlier_ratio"]));
            assert!(theirs >= factor, "{}: oracle measured {}", rec.id(), st(&obj(m)["inlier_ratio"]));
            assert!(rel_dev(out.inlier_ratio(), theirs) < hp("1e-18"), "{}", rec.id());
            assert!(out.kept() >= ninety, "{}: outlier {} keeps {}", rec.id(), out.index(), out.kept().to_f64());
            assert!(rel_dev(out.kept(), (out.distance() / target).unwrap()) < hp("1e-70"));
            // From the low-leverage pool, at most 17/16 of the mean leverage (both computations).
            let lev = hp(st(&obj(m)["leverage"]));
            assert!(rel_dev(out.leverage(), lev) < hp("1e-18"), "{}", rec.id());
            assert!(out.leverage() * Hp::from_u64(POOL_DEN) <= mean * Hp::from_u64(POOL_NUM) * hp("1.000001"));
            outliers_checked += 1;
        }
    }
    // 1 + 2 + 3 + 4 + 5 outliers, 1 case per grid point, 3 primitives.
    assert_eq!(outliers_checked, 15 * 3);
}

/// The noise level is the one each case has: the oracle's RMS of the orthogonal distances of its
/// displaced points over the drawn radius equals the grid's `rel_rms` to the 20 printed digits
/// (below 1e-19 relative), and the generator's constructed RMS is `rel_rms * r` exactly up to
/// rounding in `Hp`.
fn noise_cases_realise_their_relative_noise_level() {
    let oracle = oracle_cases();
    let mut n = 0;
    for c in all_cases().filter(|c| c.spec().outliers == 0) {
        let o = oracle[c.case().record().id()];
        let want = hp(c.spec().rel_rms);
        let real = hp(st(&obj(&o["measured"])["rms_rel"]));
        assert!(
            rel_dev(real, want) < hp("1e-19"),
            "{}: {}",
            c.case().record().id(),
            st(&obj(&o["measured"])["rms_rel"])
        );
        let k = c.construction();
        assert!(rel_dev(k.rms(), k.pre_projection_rms()) < hp("1e-70"));
        assert!(rel_dev(k.inlier_rel_rms(), want) < hp("1e-70"));
        assert_eq!(k.inlier_rms(), k.rms());
        n += 1;
    }
    assert_eq!(n, 36);
}

/// AC-2: every case agrees with the independent stdlib-decimal oracle
/// (`fixtures/rdl/gen/stress/oracle_seed3.json`): identical rounded coordinates and points-blob
/// digest, the same output names, and every output within 1e-40 relative.
fn ac2_references_agree_with_independent_oracle_to_1e_40() {
    let d = obj(oracle());
    assert_eq!(st(&d["schema"]), "stress-oracle/v1");
    assert_eq!(st(&d["seed"]), "3");
    let cases = arr(&d["cases"]);
    assert_eq!(cases.len(), 51);
    let generated: BTreeMap<&str, &StressCase> = all_cases().map(|c| (c.case().record().id(), c)).collect();
    assert_eq!(generated.len(), 51);
    let rel = hp("1e-40");
    let mut compared = 0usize;
    let mut worst = Hp::ZERO;
    let mut worst_at = String::new();
    for case in cases {
        let o = obj(case);
        let id = st(&o["id"]);
        let g = generated.get(id).unwrap_or_else(|| panic!("no generated case {id}"));
        assert_eq!(st(&o["family"]), g.family().name());
        assert_eq!(num(&o["grid_index"]) as usize, g.grid_index());
        assert_eq!(num(&o["n_points"]) as usize, g.case().points().len());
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
            let dev = rel_dev(mine, oracle);
            assert!(dev <= rel, "{id} {}: relative deviation {} > 1e-40", out.name, dev.to_decimal_sig(3).unwrap());
            if dev > worst {
                worst = dev;
                worst_at = format!("{id} {}", out.name);
            }
            compared += 1;
        }
    }
    // 17, 10 and 17 outputs per circle, sphere and cylinder case; 12 noise and 5 outlier cases each.
    assert_eq!(compared, (12 + 5) * (17 + 10 + 17));
    // Observed worst: 4.29e-47, the dir_z_shift of rdl:G/fit.cylinder.ls/seed3-rel1em2/0001 (a
    // shift output at the highest noise level). Far inside the AC's 1e-40.
    assert!(worst < hp("1e-46"), "worst relative deviation {} at {worst_at}", worst.to_decimal_sig(3).unwrap());
}

/// AC-2 through `UNC.RDL.GEN.XCHECK`: the oracle's values cross-check every record as agreeing.
fn ac2_oracle_cross_check_records_agree() {
    let d = obj(oracle());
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
    assert_eq!(results.len(), 51);
    assert!(results.iter().all(|r| r.status == CrossCheckStatus::Agreed));
    for ds in &datasets {
        assert_eq!(ds.cross_check().len(), 1);
        assert_eq!(ds.cross_check()[0].outcome, CrossOutcome::Agree);
        assert_eq!(ds.cross_check()[0].oracle, "fiducial-oracles.stress-decimal");
    }
}

/// AC-3: seed 3 twice gives byte-identical records and points blobs for every family.
fn ac3_seed3_twice_is_byte_identical() {
    for (fam, first) in StressFamily::ALL.iter().zip(seed3()) {
        let again = generate(*fam, &fam.default_params(), 3, per_point(*fam)).unwrap();
        assert_eq!(again.cases().len(), first.cases().len());
        for (a, b) in first.cases().iter().zip(again.cases()) {
            assert_eq!(a.case().record().canonical_bytes().unwrap(), b.case().record().canonical_bytes().unwrap());
            assert_eq!(a.case().points_blob(), b.case().points_blob());
            assert_eq!(a.construction(), b.construction());
        }
    }
}

/// A case depends only on (family, parameters, seed, grid point, case index): built alone, or in
/// a call with fewer cases per point, it equals the batch's; another seed or grid point changes
/// it, and no STRESS case reuses an LSNULL or GEOM stream.
fn cases_do_not_depend_on_how_the_batch_is_split() {
    for (fam, report) in StressFamily::ALL.iter().zip(seed3()) {
        let per = per_point(*fam) as usize;
        let last = per as u32 - 1;
        let batch = &report.cases()[3 * per + per - 1];
        let alone = generate_point(*fam, &fam.default_params(), 3, 3, last).unwrap();
        assert_eq!(alone.case().record().canonical_bytes().unwrap(), batch.case().record().canonical_bytes().unwrap());
        if per > 1 {
            let one = generate(*fam, &fam.default_params(), 3, 1).unwrap();
            assert_eq!(one.cases().len(), fam.grid().len());
            assert_eq!(one.cases()[3].case().points_blob(), report.cases()[6].case().points_blob());
        }
        let other = generate_point(*fam, &fam.default_params(), 4, 3, last).unwrap();
        assert_ne!(other.case().points_blob(), alone.case().points_blob());
        assert!(other.case().record().id().contains("/seed4-"));
        assert_ne!(report.cases()[0].case().points_blob(), report.cases()[per].case().points_blob());
        let lsnull = generate_case(fam.base(), &fam.base().default_params(), 3, 0).unwrap();
        assert_ne!(lsnull.points_blob(), report.cases()[0].case().points_blob());
        for g in 0..fam.grid().len() {
            let s = fam.stream(g);
            assert_eq!(s, STREAM_BASE + STREAMS_PER_FAMILY * fam.ordinal() + g as u64);
            assert!((96..=143).contains(&s), "{fam}: stream {s} overlaps LSNULL (0..=5) or GEOM (16..=95)");
        }
    }
}

/// Every check on the seed-3 set, in one test: nextest runs each test in its own process, so
/// this generates the 800-point outlier cases once instead of once per check.
#[test]
fn seed3_acceptance() {
    ac1_circle_outlier_cases_are_optimal_with_outlier_indices_recorded();
    req001_every_family_builds_its_grid_in_the_complement();
    req002_metadata_records_noise_level_outlier_indices_and_residuals();
    noise_cases_realise_their_relative_noise_level();
    ac2_references_agree_with_independent_oracle_to_1e_40();
    ac2_oracle_cross_check_records_agree();
    ac3_seed3_twice_is_byte_identical();
    cases_do_not_depend_on_how_the_batch_is_split();
}

/// Extreme magnitudes: the smallest and largest extents with the smallest and largest noise
/// levels, and the outlier family at both extents, build optimal valid cases.
#[test]
fn extreme_extents_and_noise_levels_build() {
    for extent in [1e-6, 1e6] {
        for (fam, g) in
            [(StressFamily::CircleNoise, 0), (StressFamily::CylinderNoise, 5), (StressFamily::SphereOutlier, 4)]
        {
            let params = StressParams { extent, ..fam.default_params() };
            let c = generate_point(fam, &params, 3, g, 0).unwrap();
            assert_lsnull_optimal(&c);
            RdlDataset::from_json(&c.case().record().canonical_bytes().unwrap()).unwrap();
            assert!(method_of(&c).contains(&format!(" extent_m={extent} ")), "{}", method_of(&c));
        }
    }
}

fn degenerate<T>(r: Result<T, LsError>) -> (Option<u32>, &'static str, String) {
    match r {
        Err(LsError::DegenerateFamilyParams { case, field, reason }) => (case, field, reason),
        Err(other) => panic!("expected degenerate_family_params, got {other:?}"),
        Ok(_) => panic!("expected degenerate_family_params, got a result"),
    }
}

/// Every refusal of parameters, case counts, grid and case indices, with its field and reason,
/// at the exact range boundaries.
#[test]
fn degenerate_params_are_refused_with_reasons() {
    // Point counts: the base family's minimum for noise, 800 for outlier families.
    assert_eq!(StressFamily::SphereNoise.min_points(), 5);
    assert_eq!(StressFamily::SphereOutlier.min_points(), OUTLIER_MIN_POINTS);
    assert_eq!(OUTLIER_MIN_POINTS, 800);
    let p = StressFamily::SphereOutlier.default_params();
    let (case, field, reason) =
        degenerate(generate(StressFamily::SphereOutlier, &StressParams { n_points: 799, ..p }, 3, 1));
    assert_eq!((case, field), (None, "n_points"));
    assert_eq!(reason, "ls.sphere.outlier needs at least 800 points, got 799");
    assert!(check_family(StressFamily::SphereOutlier, &StressParams { n_points: 800, ..p }, 1).is_ok());
    assert_eq!(
        degenerate(check_family(StressFamily::SphereOutlier, &StressParams { n_points: 1001, ..p }, 1)).1,
        "n_points"
    );
    let few = StressParams { n_points: 4, ..StressFamily::SphereNoise.default_params() };
    let (_, field, reason) = degenerate(generate_point(StressFamily::SphereNoise, &few, 3, 0, 0));
    assert_eq!(field, "n_points");
    assert_eq!(reason, "ls.sphere needs 5 to 1000 points, got 4");
    assert!(check_family(StressFamily::SphereNoise, &StressParams { n_points: 5, ..few }, 1).is_ok());
    assert_eq!(
        degenerate(check_family(StressFamily::SphereNoise, &StressParams { n_points: 1001, ..few }, 1)).1,
        "n_points"
    );
    // Extent: finite and in [1e-6, 1e6] m.
    for extent in [f64::NAN, f64::INFINITY, 0.0, -0.1, 0.999_999e-6, 1.000_001e6] {
        assert_eq!(
            degenerate(generate(StressFamily::CircleNoise, &StressParams { extent, n_points: 16 }, 3, 1)).1,
            "extent"
        );
    }
    // Cases per grid point: 1..=MAX_CASES.
    let fam = StressFamily::CylinderNoise;
    let p = fam.default_params();
    let (case, field, reason) = degenerate(generate(fam, &p, 3, 0));
    assert_eq!((case, field), (None, "n_cases"));
    assert_eq!(reason, format!("n_cases must be in 1..={MAX_CASES}, got 0"));
    assert_eq!(degenerate(check_family(fam, &p, MAX_CASES + 1)).1, "n_cases");
    // At most MAX_TOTAL_POINTS over the grid: 6 grid points * 1000 points.
    let big = StressParams { n_points: 1000, ..p };
    assert!(check_family(fam, &big, 166).is_ok());
    let (case, field, reason) = degenerate(check_family(fam, &big, 167));
    assert_eq!((case, field), (None, "n_cases"));
    assert_eq!(
        reason,
        format!("grid points * cases_per_point * n_points must be at most {MAX_TOTAL_POINTS}, got 1002000")
    );
    let five = StressParams { n_points: 1000, ..StressFamily::CircleOutlier.default_params() };
    assert!(check_family(StressFamily::CircleOutlier, &five, 200).is_ok());
    assert_eq!(5 * 200 * u64::from(five.n_points), MAX_TOTAL_POINTS);
    assert_eq!(degenerate(check_family(StressFamily::CircleOutlier, &five, 201)).1, "n_cases");
    // Grid index and case index.
    let (case, field, reason) = degenerate(generate_point(fam, &p, 3, 6, 0));
    assert_eq!((case, field), (None, "grid_index"));
    assert_eq!(reason, "ls.cylinder.noise has 6 grid points, got index 6");
    let po = StressFamily::CircleOutlier.default_params();
    let (_, field, reason) = degenerate(generate_point(StressFamily::CircleOutlier, &po, 3, 5, 0));
    assert_eq!(field, "grid_index");
    assert_eq!(reason, "ls.circle.outlier has 5 grid points, got index 5");
    assert!(generate_point(fam, &p, 3, 5, MAX_CASES - 1).is_ok());
    let (case, field, _) = degenerate(generate_point(fam, &p, 3, 5, MAX_CASES));
    assert_eq!((case, field), (Some(MAX_CASES), "index"));
}

/// Family names, bases, ordinals, grids, default parameters and grid tags.
#[test]
fn family_names_grids_and_tags() {
    let names: Vec<&str> = StressFamily::ALL.iter().map(|f| f.name()).collect();
    assert_eq!(
        names,
        [
            "ls.circle.noise",
            "ls.sphere.noise",
            "ls.cylinder.noise",
            "ls.circle.outlier",
            "ls.sphere.outlier",
            "ls.cylinder.outlier"
        ]
    );
    let bases: Vec<Family> = StressFamily::ALL.iter().map(|f| f.base()).collect();
    assert_eq!(
        bases,
        [Family::Circle, Family::Sphere, Family::Cylinder, Family::Circle, Family::Sphere, Family::Cylinder]
    );
    let ords: Vec<u64> = StressFamily::ALL.iter().map(|f| f.ordinal()).collect();
    assert_eq!(ords, [0, 1, 2, 3, 4, 5]);
    for f in StressFamily::ALL {
        assert_eq!(StressFamily::parse(f.name()), Some(f));
        assert_eq!(f.to_string(), f.name());
        let d = f.default_params();
        let n = if f.is_outlier() { OUTLIER_MIN_POINTS } else { f.base().default_params().n_points };
        assert_eq!((d.n_points, d.extent), (n, 0.1));
    }
    assert_eq!(StressFamily::parse("ls.circle"), None);
    let noise: Vec<(&str, u32)> = StressFamily::CircleNoise.grid().iter().map(|s| (s.rel_rms, s.outliers)).collect();
    assert_eq!(noise, [("1e-7", 0), ("1e-6", 0), ("1e-5", 0), ("1e-4", 0), ("1e-3", 0), ("1e-2", 0)]);
    let out: Vec<(&str, u32)> = StressFamily::CylinderOutlier.grid().iter().map(|s| (s.rel_rms, s.outliers)).collect();
    assert_eq!(
        out,
        [(OUTLIER_REL_RMS, 1), (OUTLIER_REL_RMS, 2), (OUTLIER_REL_RMS, 3), (OUTLIER_REL_RMS, 4), (OUTLIER_REL_RMS, 5)]
    );
    assert_eq!(OUTLIER_REL_RMS, "1e-5");
    assert_eq!(StressSpec { rel_rms: "1e-7", outliers: 0 }.tag(), "rel1em7");
    assert_eq!(StressSpec { rel_rms: "2.5e-3", outliers: 0 }.tag(), "rel2p5em3");
    assert_eq!(StressSpec { rel_rms: "1e-5", outliers: 3 }.tag(), "out3");
    assert_eq!((OUTLIER_FACTOR, KEEP_PERCENT, MAX_PROJECTION_ITERATIONS), (100, 90, 20));
    assert!(!StressFamily::SphereNoise.is_outlier() && StressFamily::SphereOutlier.is_outlier());
    assert_eq!((POOL_NUM, POOL_DEN), (17, 16));
    let failed = |ratio| LsError::OutlierProjectionFailed { case: 2, iterations: 20, point: 4, kept: hp("0.5"), ratio };
    assert_eq!(
        failed(Some(hp("42"))).to_string(),
        "outlier_projection_failed: case 2: outlier point 4 keeps 5.00e-01 of its target magnitude and is 4.20e+01 \
         times the inlier RMS after 20 re-projections"
    );
    assert_eq!(
        failed(None).to_string(),
        "outlier_projection_failed: case 2: outlier point 4 keeps 5.00e-01 of its target magnitude and the inlier \
         residuals vanished after 20 re-projections"
    );
    assert_eq!(failed(None).code(), "outlier_projection_failed");
}
