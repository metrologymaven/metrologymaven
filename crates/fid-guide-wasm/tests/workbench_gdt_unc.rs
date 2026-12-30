//! Integration tests for Wave 3 GD&T Standards, MMC/LMC Patterns, GUM+MCM Uncertainty & Risk ops.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;

use fid_canon::{parse_with_limits, CValue};
use fid_guide_wasm::{dispatch, EXIT_OK, EXIT_OP_ERROR};

fn run_ok(req: &str) -> (BTreeMap<String, CValue>, String) {
    let (code, bytes) = dispatch(req.as_bytes());
    let text = String::from_utf8(bytes.clone()).expect("utf8");
    assert_eq!(code, EXIT_OK, "expected EXIT_OK, got {code}: {text}");
    let root = parse_with_limits(&bytes, 16 * 1024 * 1024, 32).expect("parse");
    let CValue::Obj(map) = root else { panic!("root not object") };
    let CValue::Str(digest) = map.get("result_digest").expect("digest") else { panic!("digest") };
    let CValue::Obj(res) = map.get("result").expect("result") else { panic!("result") };
    (res.clone(), digest.clone())
}

fn get_str<'a>(m: &'a BTreeMap<String, CValue>, k: &str) -> &'a str {
    match m.get(k) {
        Some(CValue::Str(s)) => s.as_str(),
        other => panic!("expected str `{k}`, got {other:?}"),
    }
}

fn get_f64(m: &BTreeMap<String, CValue>, k: &str) -> f64 {
    match m.get(k) {
        Some(CValue::Num(x)) => *x,
        other => panic!("expected num `{k}`, got {other:?}"),
    }
}

fn get_bool(m: &BTreeMap<String, CValue>, k: &str) -> bool {
    match m.get(k) {
        Some(CValue::Bool(b)) => *b,
        other => panic!("expected bool `{k}`, got {other:?}"),
    }
}

#[test]
fn dmt_compare_loads_real_table_and_resolves_all_callouts() {
    let (res, d1) = run_ok(r#"{"op":"workbench.dmt_compare","params":{"callout":"size_envelope"}}"#);
    let (_, d2) = run_ok(r#"{"op":"workbench.dmt_compare","params":{"callout":"size_envelope"}}"#);
    assert_eq!(d1, d2);
    assert!(get_str(&res, "dmt_table_digest").starts_with("sha256:"));
    assert_eq!(get_f64(&res, "dmt_table_row_count") as usize, 20);
    let CValue::Arr(callouts) = res.get("callouts").expect("callouts") else { panic!("callouts") };
    assert_eq!(callouts.len(), 10);
}

#[test]
fn gdt_fcf_computes_exact_mmc_bonus_virtual_condition_and_rescue() {
    // 10.0 +/- 0.10 hole -> MMC = 9.90, actual = 10.06 -> bonus = 0.16 mm!
    // Base tol = 0.10 -> effective = 0.26 mm. Actual XY=(0.055,-0.042) -> pos dia ~ 0.1384 mm -> fails RFS, passes MMC!
    let (res, _) = run_ok(
        r#"{"op":"workbench.gdt_fcf","params":{"feature_kind":"hole","modifier":"MMC","nominal_dia_mm":10.0,"size_tol_plus_mm":0.10,"size_tol_minus_mm":0.10,"actual_dia_mm":10.06,"geo_tol_mm":0.10,"dx_mm":0.055,"dy_mm":-0.042,"datum_b_modifier":"MMB","datum_b_mmc_mm":20.0,"datum_b_actual_mm":20.05}}"#,
    );
    assert!((get_f64(&res, "mmc_mm") - 9.90).abs() < 1e-9);
    assert!((get_f64(&res, "virtual_condition_mm") - 9.80).abs() < 1e-9);
    assert!((get_f64(&res, "bonus_tol_mm") - 0.16).abs() < 1e-9);
    assert!((get_f64(&res, "effective_tol_mm") - 0.26).abs() < 1e-9);
    assert!((get_f64(&res, "datum_shift_mm") - 0.05).abs() < 1e-9);
    assert!(!get_bool(&res, "rfs_conforms"));
    assert!(get_bool(&res, "overall_conforms"));
    assert!(get_bool(&res, "rescued_by_bonus"));
}

#[test]
fn pattern_eval_reduces_floating_frtzf_error_vs_datum_locked_pltzf() {
    let (res, _) = run_ok(
        r#"{"op":"workbench.pattern_eval","params":{"preset":"bolt_circle_6","fixture_dx_mm":0.11,"fixture_dy_mm":-0.07,"fixture_rot_deg":0.18}}"#,
    );
    assert_eq!(get_f64(&res, "hole_count") as usize, 6);
    let max_pl = get_f64(&res, "max_pltzf_pos_mm");
    let max_fr = get_f64(&res, "max_frtzf_pos_mm");
    assert!(max_pl > 0.25, "expected large datum-locked PLTZF error: {max_pl}");
    assert!(max_fr < 0.05, "expected tight SE(2) best-fit FRTZF error: {max_fr}");
    assert!(get_bool(&res, "frtzf_conforms"));
    assert!(get_str(&res, "csv").starts_with("hole_id,nom_x_mm,"));
}

#[test]
fn unc_budget_runs_thermal_lpu_and_philox_mcm_with_d0_determinism() {
    let (res, d1) = run_ok(r#"{"op":"workbench.unc_budget","params":{"preset":"cmm_aluminum","temp_dist":"arcsine"}}"#);
    let (_, d2) = run_ok(r#"{"op":"workbench.unc_budget","params":{"preset":"cmm_aluminum","temp_dist":"arcsine"}}"#);
    assert_eq!(d1, d2, "unc_budget must be D0 bit-identical");
    assert_eq!(get_f64(&res, "trials") as u64, 4000);
    assert!(get_f64(&res, "lpu_u95_um") > 4.0);
    assert!(get_f64(&res, "mcm_half_width_um") > 4.0);
    // Variance shares must sum to ~100%.
    let CValue::Arr(contribs) = res.get("contributors").expect("contributors") else { panic!("contribs") };
    let sum_pct: f64 = contribs
        .iter()
        .map(|c| {
            let CValue::Obj(o) = c else { panic!("obj") };
            get_f64(o, "variance_share_pct")
        })
        .sum();
    assert!((sum_pct - 100.0).abs() < 0.01, "variance shares sum {sum_pct} != 100");
}

#[test]
fn decision_risk_computes_guard_bands_and_monotone_pfa_reduction() {
    let (res, _) = run_ok(
        r#"{"op":"workbench.decision_risk","params":{"lsl_mm":19.950,"usl_mm":20.050,"u_std_um":6.25,"guard_r":1.0}}"#,
    );
    assert!((get_f64(&res, "tur") - 4.0).abs() < 1e-6);
    let CValue::Arr(rules) = res.get("rules").expect("rules") else { panic!("rules") };
    assert_eq!(rules.len(), 4);
    let CValue::Obj(simple) = &rules[0] else { panic!("simple") };
    let CValue::Obj(gb1) = &rules[3] else { panic!("gb1") };
    assert!(
        get_f64(gb1, "global_pfa_pct") < get_f64(simple, "global_pfa_pct"),
        "guard-band r=1 must reduce consumer PFA vs simple acceptance"
    );
    assert!(
        get_f64(gb1, "global_pfr_pct") > get_f64(simple, "global_pfr_pct"),
        "guard-band r=1 increases producer PFR vs simple acceptance"
    );
}

#[test]
fn hostile_wave3_inputs_fail_closed() {
    assert_eq!(dispatch(br#"{"op":"workbench.dmt_compare","params":{"callout":"nope"}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.gdt_fcf","params":{"feature_kind":"cube"}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.pattern_eval","params":{"holes":[[0,0,0,0,8]]}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.pattern_eval","params":{"modifier":"LMC"}}"#).0, EXIT_OP_ERROR);
    assert_eq!(
        dispatch(
            br#"{"op":"workbench.pattern_eval","params":{"holes":[[0,0,0,0,8,9],[10,0,10,0,8,9],[0,10,0,10,8,9]]}}"#
        )
        .0,
        EXIT_OP_ERROR
    );
    assert_eq!(dispatch(br#"{"op":"workbench.unc_budget","params":{"length_mm":-5}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.unc_budget","params":{"seed":0}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.unc_budget","params":{"seed":1.5}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.decision_risk","params":{"lsl_mm":20,"usl_mm":19}}"#).0, EXIT_OP_ERROR);
}

#[test]
fn gdt_fcf_pin_lmc_out_of_size_and_datum_b_mmb_violation() {
    // Pin at LMC with Datum B violating MMB (19.98 < 20.00): bonus = 0.14, zero datum shift,
    // AND overall_conforms MUST be false because Datum B violates MMB!
    let (pin_viol, _) = run_ok(
        r#"{"op":"workbench.gdt_fcf","params":{"feature_kind":"pin","modifier":"LMC","nominal_dia_mm":10.0,"size_tol_plus_mm":0.1,"size_tol_minus_mm":0.1,"actual_dia_mm":10.04,"geo_tol_mm":0.08,"dx_mm":0.048,"dy_mm":0.036,"datum_b_modifier":"MMB","datum_b_mmc_mm":20.0,"datum_b_actual_mm":19.98}}"#,
    );
    assert!((get_f64(&pin_viol, "bonus_tol_mm") - 0.14).abs() < 1e-9);
    assert_eq!(get_f64(&pin_viol, "datum_shift_mm"), 0.0, "datum B below MMB must grant zero shift");
    assert!(get_bool(&pin_viol, "datum_b_violates_mmb"));
    assert!(!get_bool(&pin_viol, "overall_conforms"), "Datum B MMB violation must fail overall conformance");
    assert!(!get_bool(&pin_viol, "rfs_conforms"), "Datum B MMB violation must also fail rfs_conforms");
    assert!(!get_bool(&pin_viol, "rescued_by_bonus"), "Datum B MMB violation must not report rescued_by_bonus");

    // Zero positional deviation with Datum B violating MMB must still fail both rfs_conforms and overall_conforms.
    let (zero_viol, _) = run_ok(
        r#"{"op":"workbench.gdt_fcf","params":{"feature_kind":"hole","modifier":"MMC","actual_dia_mm":10.05,"dx_mm":0.0,"dy_mm":0.0,"datum_b_modifier":"MMB","datum_b_mmc_mm":20.0,"datum_b_actual_mm":19.98}}"#,
    );
    assert!(get_bool(&zero_viol, "datum_b_violates_mmb"));
    assert!(get_bool(&zero_viol, "position_conforms"));
    assert!(!get_bool(&zero_viol, "rfs_conforms"));
    assert!(!get_bool(&zero_viol, "overall_conforms"));

    // Inclusive RFS position boundary (dx=0.048, dy=0.036 => pos=0.1200 vs geo_tol=0.120) must expose
    // position_conforms=true even when raw f64 margin_mm is -1.39e-17 mm.
    let (incl_ok, _) = run_ok(
        r#"{"op":"workbench.gdt_fcf","params":{"feature_kind":"hole","modifier":"RFS","actual_dia_mm":10.0,"geo_tol_mm":0.120,"dx_mm":0.048,"dy_mm":0.036,"datum_b_modifier":"RMB","datum_b_mmc_mm":20.0,"datum_b_actual_mm":20.0}}"#,
    );
    assert!(get_bool(&incl_ok, "position_conforms"));
    assert!(get_bool(&incl_ok, "overall_conforms"));

    let (incl_db_fail, _) = run_ok(
        r#"{"op":"workbench.gdt_fcf","params":{"feature_kind":"hole","modifier":"RFS","actual_dia_mm":10.0,"geo_tol_mm":0.120,"dx_mm":0.048,"dy_mm":0.036,"datum_b_modifier":"MMB","datum_b_mmc_mm":20.0,"datum_b_actual_mm":19.98}}"#,
    );
    assert!(get_bool(&incl_db_fail, "position_conforms"));
    assert!(get_bool(&incl_db_fail, "datum_b_violates_mmb"));
    assert!(!get_bool(&incl_db_fail, "overall_conforms"));

    // Same pin with Datum B inside MMB (20.02 >= 20.00): datum shift = 0.02, overall_conforms = true.
    let (pin_ok, _) = run_ok(
        r#"{"op":"workbench.gdt_fcf","params":{"feature_kind":"pin","modifier":"LMC","nominal_dia_mm":10.0,"size_tol_plus_mm":0.1,"size_tol_minus_mm":0.1,"actual_dia_mm":10.04,"geo_tol_mm":0.08,"dx_mm":0.048,"dy_mm":0.036,"datum_b_modifier":"MMB","datum_b_mmc_mm":20.0,"datum_b_actual_mm":20.02}}"#,
    );
    assert!(!get_bool(&pin_ok, "datum_b_violates_mmb"));
    assert!((get_f64(&pin_ok, "datum_shift_mm") - 0.02).abs() < 1e-9);
    assert!(get_bool(&pin_ok, "overall_conforms"));
    assert!(get_bool(&pin_ok, "rescued_by_bonus"));

    // Out-of-size hole gets zero bonus and fails overall even if position is small.
    let (oos, _) = run_ok(
        r#"{"op":"workbench.gdt_fcf","params":{"feature_kind":"hole","modifier":"MMC","actual_dia_mm":10.15,"dx_mm":0.01,"dy_mm":0.01}}"#,
    );
    assert!(!get_bool(&oos, "size_conforms"));
    assert_eq!(get_f64(&oos, "bonus_tol_mm"), 0.0);
    assert!(!get_bool(&oos, "overall_conforms"));
}

#[test]
fn pattern_eval_custom_holes_and_unc_uec1_and_decision_risk_edges() {
    // Custom 3-hole pattern
    let (pat, _) = run_ok(
        r#"{"op":"workbench.pattern_eval","params":{"modifier":"RFS","holes":[[0,0,0.01,0.0,8.05],[20,0,20.01,0.0,8.05],[0,20,0.01,20.0,8.05]]}}"#,
    );
    assert_eq!(get_f64(&pat, "hole_count") as usize, 3);
    assert!(get_f64(&pat, "max_frtzf_pos_mm") < 1e-6, "pure translation should be eliminated by SE(2) fit");

    // Honest UEC-1 classification and scale=None preset
    let (unc, _) = run_ok(r#"{"op":"workbench.unc_budget","params":{"preset":"laser_tracker_steel","seed":42}}"#);
    assert!(get_str(&unc, "evidence_class").starts_with("UEC-1"));

    // Custom tolerance midpoint default prior + guard_r=0 + empty-zone collapse
    let (r0, _) = run_ok(
        r#"{"op":"workbench.decision_risk","params":{"lsl_mm":49.95,"usl_mm":50.05,"u_std_um":5.0,"guard_r":0.0}}"#,
    );
    assert!((get_f64(&r0, "prior_mu_mm") - 50.0).abs() < 1e-9);
    assert_eq!(get_f64(&r0, "guard_r"), 0.0);

    let (empty, _) = run_ok(
        r#"{"op":"workbench.decision_risk","params":{"lsl_mm":19.99,"usl_mm":20.01,"u_std_um":20.0,"guard_r":1.5}}"#,
    );
    let CValue::Arr(rules) = empty.get("rules").expect("rules") else { panic!("rules") };
    let CValue::Obj(active) = &rules[3] else { panic!("active") };
    assert!(get_bool(active, "empty_zone"));
    assert!((get_f64(active, "zone_shrink_pct") - 100.0).abs() < 1e-9);
}
