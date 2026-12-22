#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;

use fid_canon::{parse_with_limits, to_canonical_bytes, CValue};
use fid_guide_wasm::{dispatch, EXIT_OK, EXIT_OP_ERROR};

fn run_ok(req: &str) -> (BTreeMap<String, CValue>, String) {
    let (code, bytes) = dispatch(req.as_bytes());
    let text = String::from_utf8(bytes).expect("utf8");
    assert_eq!(code, EXIT_OK, "expected EXIT_OK, got {code}: {text}");
    let CValue::Obj(env) = parse_with_limits(text.as_bytes(), 8 * 1024 * 1024, 64).expect("json") else {
        panic!("root obj")
    };
    assert_eq!(env.get("ok"), Some(&CValue::Bool(true)));
    let CValue::Str(digest) = env.get("result_digest").expect("digest") else { panic!("digest") };
    let CValue::Obj(res) = env.get("result").expect("result") else { panic!("result") };
    (res.clone(), digest.clone())
}

fn req_json(op: &str, params: BTreeMap<String, CValue>) -> String {
    let mut m = BTreeMap::new();
    m.insert("op".to_string(), CValue::Str(op.to_string()));
    m.insert("params".to_string(), CValue::Obj(params));
    String::from_utf8(to_canonical_bytes(&CValue::Obj(m)).expect("encode")).expect("utf8")
}

fn get_f64(m: &BTreeMap<String, CValue>, k: &str) -> f64 {
    match m.get(k) {
        Some(CValue::Num(v)) => *v,
        other => panic!("expected Num for {k}, got {other:?}"),
    }
}

fn get_str<'a>(m: &'a BTreeMap<String, CValue>, k: &str) -> &'a str {
    match m.get(k) {
        Some(CValue::Str(s)) => s,
        other => panic!("expected Str for {k}, got {other:?}"),
    }
}

fn get_bool(m: &BTreeMap<String, CValue>, k: &str) -> bool {
    match m.get(k) {
        Some(CValue::Bool(b)) => *b,
        other => panic!("expected Bool for {k}, got {other:?}"),
    }
}

#[test]
fn msa_grr_computes_anova_and_xbar_and_separates_capable_from_unacceptable() {
    let (cap, d1) = run_ok(r#"{"op":"workbench.msa_grr","params":{"preset":"capable_cmm_bore"}}"#);
    let (_, d2) = run_ok(r#"{"op":"workbench.msa_grr","params":{"preset":"capable_cmm_bore"}}"#);
    assert_eq!(d1, d2, "msa_grr must be D0 deterministic");
    assert_eq!(get_str(&cap, "verdict"), "ACCEPTABLE");
    assert!(get_f64(&cap, "pct_tol_grr") < 10.0);
    assert!(get_f64(&cap, "ndc") >= 5.0);
    assert_eq!(get_str(&cap, "constants_review_status"), "UNVERIFIED");

    let (marg, _) = run_ok(r#"{"op":"workbench.msa_grr","params":{"preset":"marginal_micrometer"}}"#);
    assert_eq!(get_str(&marg, "verdict"), "MARGINAL");
    let m_pct = get_f64(&marg, "pct_tol_grr");
    assert!((10.0..=30.0).contains(&m_pct), "expected marginal 10..30%, got {m_pct}");

    let (bad, _) = run_ok(r#"{"op":"workbench.msa_grr","params":{"preset":"operator_bias_caliper"}}"#);
    assert_eq!(get_str(&bad, "verdict"), "UNACCEPTABLE");
    assert!(get_f64(&bad, "pct_tol_grr") > 30.0);

    // Zero repeatability + pure interaction must NOT pool interaction into EV!
    let mut p = BTreeMap::new();
    p.insert(
        "data_csv".to_string(),
        CValue::Str(
            "# leading comment before header\npart,op,trial,val\nP1,A,1,10.0\nP1,A,2,10.0\nP1,B,1,10.1\nP1,B,2,10.1\nP2,A,1,10.1\nP2,A,2,10.1\nP2,B,1,10.0\nP2,B,2,10.0\n"
                .to_string(),
        ),
    );
    let (pure_int, _) = run_ok(&req_json("workbench.msa_grr", p));
    assert!(!get_bool(&pure_int, "interaction_pooled"), "zero-EV pure interaction must not be pooled");
    assert!(get_f64(&pure_int, "sigma_ev_mm") < 1e-12);
    assert!(get_f64(&pure_int, "sigma_int_mm") > 0.05);
    assert_eq!(get_str(&pure_int, "preset"), "custom");
}

#[test]
fn msa_linearity_detects_slope_drift_constant_bias_and_noiseless_edge_cases() {
    let (good, d1) = run_ok(r#"{"op":"workbench.msa_linearity","params":{"preset":"linear_grade0_cmm"}}"#);
    let (_, d2) = run_ok(r#"{"op":"workbench.msa_linearity","params":{"preset":"linear_grade0_cmm"}}"#);
    assert_eq!(d1, d2);
    assert_eq!(get_str(&good, "verdict"), "ACCEPTABLE");
    assert!(get_bool(&good, "zero_inside_ci95_all"));

    let (drift, _) = run_ok(r#"{"op":"workbench.msa_linearity","params":{"preset":"slope_drift_scale"}}"#);
    assert_eq!(get_str(&drift, "verdict"), "LINEARITY_DRIFT");
    assert!(get_bool(&drift, "slope_significant"));
    assert!(get_f64(&drift, "r_squared") > 0.7);

    let (bias, _) = run_ok(r#"{"op":"workbench.msa_linearity","params":{"preset":"offset_bias_micrometer"}}"#);
    assert_eq!(get_str(&bias, "verdict"), "BIAS_SIGNIFICANT");
    assert!(!get_bool(&bias, "zero_inside_ci95_all"));

    // Regression: noiseless pure 1% slope drift must classify LINEARITY_DRIFT (not BIAS_SIGNIFICANT)
    let mut p_slope = BTreeMap::new();
    p_slope.insert(
        "data_csv".to_string(),
        CValue::Str("ref_mm,measured_mm\n10,10.10\n10,10.10\n50,50.50\n50,50.50\n100,101.00\n100,101.00\n".to_string()),
    );
    let (ns_slope, _) = run_ok(&req_json("workbench.msa_linearity", p_slope));
    assert_eq!(get_str(&ns_slope, "verdict"), "LINEARITY_DRIFT");
    assert!(get_bool(&ns_slope, "slope_significant"));

    // Regression: noiseless pure constant +50 um bias must classify BIAS_SIGNIFICANT (not LINEARITY_DRIFT)
    let mut p_bias = BTreeMap::new();
    p_bias.insert(
        "data_csv".to_string(),
        CValue::Str(
            "# comment\nref_mm,measured_mm\n10,10.05\n10,10.05\n50,50.05\n50,50.05\n100,100.05\n100,100.05\n"
                .to_string(),
        ),
    );
    let (ns_bias, _) = run_ok(&req_json("workbench.msa_linearity", p_bias));
    assert_eq!(get_str(&ns_bias, "verdict"), "BIAS_SIGNIFICANT");
    assert!(!get_bool(&ns_bias, "slope_significant"));
    assert!(!get_bool(&ns_bias, "zero_inside_ci95_all"));
}

#[test]
fn thermal_comp_matches_iso1_differential_expansion_and_zero_at_20c() {
    let (at20, _) = run_ok(
        r#"{"op":"workbench.thermal_comp","params":{"part_material":"aluminum_6061","scale_material":"zerodur","length_mm":250,"t_part_c":20.0,"t_scale_c":20.0}}"#,
    );
    assert!(get_f64(&at20, "differential_error_um").abs() < 1e-9);
    assert_eq!(get_str(&at20, "verdict"), "LOW_THERMAL_RISK");

    let (hot, d1) = run_ok(
        r#"{"op":"workbench.thermal_comp","params":{"part_material":"aluminum_6061","scale_material":"zerodur","length_mm":250,"t_part_c":24.0,"t_scale_c":22.0,"tolerance_mm":0.050}}"#,
    );
    let (_, d2) = run_ok(
        r#"{"op":"workbench.thermal_comp","params":{"part_material":"aluminum_6061","scale_material":"zerodur","length_mm":250,"t_part_c":24.0,"t_scale_c":22.0,"tolerance_mm":0.050}}"#,
    );
    assert_eq!(d1, d2);
    let err_um = get_f64(&hot, "differential_error_um");
    assert!((err_um - 23.575).abs() < 0.05, "expected ~23.575 um, got {err_um}");
    assert!(get_f64(&hot, "u95_um") > 1.0);
    assert_eq!(get_str(&hot, "verdict"), "COMPENSATION_REQUIRED");
}

#[test]
fn cmm_mpe_verifies_35_points_guardband_and_empty_acceptance_zone() {
    let (pass, d1) = run_ok(r#"{"op":"workbench.cmm_mpe","params":{"preset":"bridge_cmm_pass"}}"#);
    let (_, d2) = run_ok(r#"{"op":"workbench.cmm_mpe","params":{"preset":"bridge_cmm_pass"}}"#);
    assert_eq!(d1, d2);
    assert_eq!(get_f64(&pass, "total_points") as usize, 35);
    assert_eq!(get_str(&pass, "verdict"), "CONFORMS");
    assert_eq!(get_f64(&pass, "conforms_count") as usize, 35);

    let (fail, _) = run_ok(r#"{"op":"workbench.cmm_mpe","params":{"preset":"bridge_cmm_diagonal_fail"}}"#);
    assert_eq!(get_str(&fail, "verdict"), "NONCONFORMS");
    assert!(get_f64(&fail, "nonconforms_count") >= 1.0);

    let (gb, _) =
        run_ok(r#"{"op":"workbench.cmm_mpe","params":{"preset":"shopfloor_cmm_guardband","rule":"iso_guard_band"}}"#);
    assert_eq!(get_str(&gb, "verdict"), "INDETERMINATE");
    assert!(get_f64(&gb, "indeterminate_count") >= 1.0);

    let (sa, _) = run_ok(
        r#"{"op":"workbench.cmm_mpe","params":{"preset":"shopfloor_cmm_guardband","rule":"simple_acceptance"}}"#,
    );
    assert_eq!(get_str(&sa, "verdict"), "CONFORMS");

    // Regression: when U_cal > E0,MPE, acceptance zone is empty -> guard_limit_um == 0.0 (never negative) and 0 CONFORMS
    let (empty, _) = run_ok(
        r#"{"op":"workbench.cmm_mpe","params":{"preset":"bridge_cmm_pass","mpe_a_um":1.8,"mpe_k":350,"u_cal_um":5.0,"rule":"iso_guard_band"}}"#,
    );
    assert_eq!(get_f64(&empty, "conforms_count") as usize, 0);
    assert_eq!(get_str(&empty, "verdict"), "INDETERMINATE");
    let CValue::Arr(ms) = empty.get("measurements").expect("measurements") else { panic!("measurements") };
    for m in ms {
        let CValue::Obj(o) = m else { panic!("row obj") };
        assert!(get_f64(o, "guard_limit_um") >= 0.0, "guard_limit_um must never be negative");
        assert!(get_bool(o, "acceptance_zone_empty"));
    }
}

#[test]
fn tol_stackup_compares_worst_case_rss_and_deterministic_philox_mcm() {
    let (r1, d1) = run_ok(r#"{"op":"workbench.tol_stackup","params":{"preset":"gearbox_shaft_endplay","seed":2026}}"#);
    let (_, d2) = run_ok(r#"{"op":"workbench.tol_stackup","params":{"preset":"gearbox_shaft_endplay","seed":2026}}"#);
    assert_eq!(d1, d2, "Philox MCM stack-up must be D0 bit-exact");
    assert!((get_f64(&r1, "nominal_gap_mm") - 0.250).abs() < 1e-9);
    assert!((get_f64(&r1, "wc_half_tol_mm") - 0.210).abs() < 1e-9);
    assert!(!get_bool(&r1, "wc_pass"));
    assert!(get_bool(&r1, "rss_pass"));
    assert_eq!(get_str(&r1, "verdict"), "STATISTICAL_PASS");
    let rss_s = get_f64(&r1, "rss_sigma_mm");
    let mcm_s = get_f64(&r1, "mcm_sigma_mm");
    assert!((rss_s - mcm_s).abs() / rss_s < 0.05, "rss_s={rss_s} vs mcm_s={mcm_s}");
}

#[test]
fn hostile_wave8_inputs_fail_closed() {
    assert_eq!(dispatch(br#"{"op":"workbench.msa_grr","params":{"preset":"nope"}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.msa_grr","params":{"tolerance_mm":0}}"#).0, EXIT_OP_ERROR);
    assert_eq!(
        dispatch(br#"{"op":"workbench.msa_grr","params":{"data_csv":"part,op,t,v\nP1,A,1,1.0\n"}}"#).0,
        EXIT_OP_ERROR
    );
    // Stuck gage (all readings identical) must fail closed with degenerate_input
    assert_eq!(
        dispatch(br#"{"op":"workbench.msa_grr","params":{"data_csv":"p,o,t,v\nP1,A,1,25\nP1,A,2,25\nP1,B,1,25\nP1,B,2,25\nP2,A,1,25\nP2,A,2,25\nP2,B,1,25\nP2,B,2,25"}}"#).0,
        EXIT_OP_ERROR
    );
    // Unbalanced MSA design (missing P2,B trial 2) must fail closed
    assert_eq!(
        dispatch(br#"{"op":"workbench.msa_grr","params":{"data_csv":"p,o,t,v\nP1,A,1,25.0\nP1,A,2,25.1\nP1,B,1,25.0\nP1,B,2,25.2\nP2,A,1,25.3\nP2,A,2,25.4\nP2,B,1,25.3"}}"#).0,
        EXIT_OP_ERROR
    );
    // Huge reference values (1e13) must fail closed before i64 saturation
    assert_eq!(
        dispatch(br#"{"op":"workbench.msa_linearity","params":{"data_csv":"r,m\n-1e13,-1e13\n0,0\n1e13,1e13\n2e13,2e13\n1e13,1e13\n2e13,2e13"}}"#).0,
        EXIT_OP_ERROR
    );
    assert_eq!(dispatch(br#"{"op":"workbench.msa_linearity","params":{"preset":"nope"}}"#).0, EXIT_OP_ERROR);
    assert_eq!(
        dispatch(br#"{"op":"workbench.msa_linearity","params":{"data_csv":"10,10.1\n10,10.2\n"}}"#).0,
        EXIT_OP_ERROR
    );
    assert_eq!(
        dispatch(br#"{"op":"workbench.thermal_comp","params":{"part_material":"unobtanium"}}"#).0,
        EXIT_OP_ERROR
    );
    assert_eq!(dispatch(br#"{"op":"workbench.thermal_comp","params":{"length_mm":0}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.cmm_mpe","params":{"rule":"bogus"}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.cmm_mpe","params":{"mpe_a_um":-1}}"#).0, EXIT_OP_ERROR);
    assert_eq!(
        dispatch(br#"{"op":"workbench.tol_stackup","params":{"gap_lsl_mm":1.0,"gap_usl_mm":0.5}}"#).0,
        EXIT_OP_ERROR
    );
    // Huge nominal_mm (1e16) must fail closed before precision collapse
    assert_eq!(
        dispatch(br#"{"op":"workbench.tol_stackup","params":{"components_csv":"A,+1,1e16,0.1,normal\nB,-1,1e16,0.1,normal"}}"#).0,
        EXIT_OP_ERROR
    );
    assert_eq!(
        dispatch(
            br#"{"op":"workbench.tol_stackup","params":{"components_csv":"A,+2,10,0.1,normal\nB,-1,10,0.1,normal"}}"#
        )
        .0,
        EXIT_OP_ERROR
    );
    // Oversized > 32 KiB CSV must fail closed
    let huge = "P1,A,1,10.0\n".repeat(4000);
    let mut hp = BTreeMap::new();
    hp.insert("data_csv".to_string(), CValue::Str(huge));
    assert_eq!(dispatch(req_json("workbench.msa_grr", hp).as_bytes()).0, EXIT_OP_ERROR);
}
