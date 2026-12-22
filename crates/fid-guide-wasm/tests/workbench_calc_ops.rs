#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;

use fid_canon::{parse_with_limits, CValue};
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
fn thread_3wire_computes_exact_iso_pitch_diameter_and_helix_correction() {
    let (m10, d1) = run_ok(r#"{"op":"workbench.thread_3wire","params":{"preset":"m10x1_5_6g"}}"#);
    let (_, d2) = run_ok(r#"{"op":"workbench.thread_3wire","params":{"preset":"m10x1_5_6g"}}"#);
    assert_eq!(d1, d2);
    assert_eq!(get_str(&m10, "verdict"), "CONFORMS");
    // Best wire for 60 deg P = 1.5 mm is P / (2 cos 30) = 1.5 / sqrt(3) = 0.8660254 mm
    assert!((get_f64(&m10, "best_wire_mm") - 0.8660254).abs() < 1e-5);
    // E0 = 10.340 - 3*0.895 + 0.8660254*1.5 = 8.954038 mm; Vogel helix subtracts from E0
    let e0 = get_f64(&m10, "pitch_dia_zero_lead_mm");
    let e = get_f64(&m10, "pitch_dia_mm");
    let corr_mm = get_f64(&m10, "helix_correction_um") * 1e-3;
    assert!((e0 - 8.954038).abs() < 1e-4);
    assert!(corr_mm > 0.0);
    assert!(((e0 - corr_mm) - e).abs() < 1e-12, "E must equal E0 - c_helix");

    // M6x1.0-6g conforms once Vogel helix correction is subtracted (E = 5.3215 mm <= 5.324 mm)
    let (m6, _) = run_ok(r#"{"op":"workbench.thread_3wire","params":{"preset":"m6x1_0_6g"}}"#);
    assert_eq!(get_str(&m6, "verdict"), "CONFORMS");
    assert!(get_f64(&m6, "pitch_dia_mm") < get_f64(&m6, "pitch_dia_zero_lead_mm"));

    // 2-start ACME leadscrew conforms with stricter 29-deg wire bounds and larger helix correction than 1-start
    let (acme2, _) = run_ok(r#"{"op":"workbench.thread_3wire","params":{"preset":"acme_29deg_trapezoid","starts":2}}"#);
    let (acme1, _) = run_ok(r#"{"op":"workbench.thread_3wire","params":{"preset":"acme_29deg_trapezoid","starts":1}}"#);
    assert_eq!(get_str(&acme2, "verdict"), "CONFORMS");
    assert!(get_f64(&acme2, "helix_correction_um") > 3.0 * get_f64(&acme1, "helix_correction_um"));
    let acme_best = get_f64(&acme2, "best_wire_mm");
    assert!((get_f64(&acme2, "max_wire_mm") / acme_best - 1.259).abs() < 1e-6);

    // Undersized wire must flag WIRE_OUT_OF_RANGE
    let (bad_w, _) = run_ok(r#"{"op":"workbench.thread_3wire","params":{"preset":"m10x1_5_6g","wire_dia_mm":0.50}}"#);
    assert_eq!(get_str(&bad_w, "verdict"), "WIRE_OUT_OF_RANGE");
    assert!(!get_bool(&bad_w, "wire_in_range"));
}

#[test]
fn surface_roughness_separates_waviness_and_detects_plateau_negative_skewness() {
    let (honed, d1) = run_ok(r#"{"op":"workbench.surface_roughness","params":{"preset":"honed_plateau_bore"}}"#);
    let (_, d2) = run_ok(r#"{"op":"workbench.surface_roughness","params":{"preset":"honed_plateau_bore"}}"#);
    assert_eq!(d1, d2);
    assert_eq!(get_str(&honed, "verdict"), "CONFORMS");
    assert!(get_f64(&honed, "rsk") < -0.5, "plateau honed bore must have negative skewness Rsk");
    assert!(get_f64(&honed, "rq_um") >= get_f64(&honed, "ra_um"));
    assert!(get_f64(&honed, "rt_um") >= get_f64(&honed, "rz_um"));
    // ISO 21920-2 5-segment identity: Rp + Rv == Rz
    assert!(
        ((get_f64(&honed, "rp_um") + get_f64(&honed, "rv_um")) - get_f64(&honed, "rz_um")).abs() < 1e-9,
        "5-segment Rp + Rv must equal Rz"
    );
    // Exact additive decomposition raw == waviness + roughness and downsampled length <= 120
    let (Some(CValue::Arr(raw)), Some(CValue::Arr(wav)), Some(CValue::Arr(rough))) =
        (honed.get("raw_um"), honed.get("waviness_um"), honed.get("roughness_um"))
    else {
        panic!("expected profile arrays")
    };
    assert!(raw.len() <= 120, "downsampled profile must be <= 120 points, got {}", raw.len());
    for i in 0..raw.len() {
        let (CValue::Num(z), CValue::Num(w), CValue::Num(r)) = (&raw[i], &wav[i], &rough[i]) else {
            panic!("numeric elements expected")
        };
        assert!(((w + r) - z).abs() < 1e-9, "raw == waviness + roughness must hold at sample {i}");
    }

    let (chatter, _) = run_ok(r#"{"op":"workbench.surface_roughness","params":{"preset":"chatter_milled_face"}}"#);
    assert_eq!(get_str(&chatter, "verdict"), "NONCONFORMS");

    // Constant flat custom profile yields ~0 roughness
    let flat_csv = vec!["5.0"; 40].join(",");
    let req = format!(
        r#"{{"op":"workbench.surface_roughness","params":{{"preset":"ground_bearing_journal","profile_csv":"{flat_csv}"}}}}"#
    );
    let (flat, _) = run_ok(&req);
    assert!(get_f64(&flat, "ra_um") < 1e-9);
}

#[test]
fn taper_sine_evaluates_two_balls_and_propagates_steep_sine_uncertainty() {
    let (cat, d1) = run_ok(r#"{"op":"workbench.taper_sine","params":{"preset":"iso_7_24_cat40"}}"#);
    let (_, d2) = run_ok(r#"{"op":"workbench.taper_sine","params":{"preset":"iso_7_24_cat40"}}"#);
    assert_eq!(d1, d2);
    assert_eq!(get_str(&cat, "verdict"), "CONFORMS");
    assert!((get_f64(&cat, "nominal_included_deg") - 16.59429).abs() < 1e-3);
    assert!(get_f64(&cat, "sine_stack_height_mm") > 30.0);
    // Exact small-end-down contact formula: D_base = M1 - d * (1 + sec(theta) + tan(theta))
    let theta = get_f64(&cat, "measured_half_deg").to_radians();
    let expected_d_base = 40.200 - 10.0 * (1.0 + 1.0 / theta.cos() + theta.tan());
    assert!((get_f64(&cat, "inferred_base_dia_mm") - expected_d_base).abs() < 1e-9);

    let (jt, _) = run_ok(r#"{"op":"workbench.taper_sine","params":{"preset":"jacobs_jt33"}}"#);
    assert_eq!(get_str(&jt, "verdict"), "ANGLE_OUT_OF_TOL");

    // Steep 50-deg preset triggers CONFORMS_STEEP_SINE_WARN with much larger GUM sec(alpha) uncertainty
    let (mt3, _) = run_ok(r#"{"op":"workbench.taper_sine","params":{"preset":"morse_mt3"}}"#);
    let (steep, _) = run_ok(r#"{"op":"workbench.taper_sine","params":{"preset":"steep_sine_50deg"}}"#);
    assert_eq!(get_str(&steep, "verdict"), "CONFORMS_STEEP_SINE_WARN");
    assert!(get_bool(&steep, "steep_angle_warn"));
    assert!((get_f64(&steep, "sine_target_deg") - 50.0).abs() < 1e-3);
    assert!(get_f64(&steep, "sine_u_k2_arcsec") > get_f64(&mt3, "sine_u_k2_arcsec"));
}

#[test]
fn cap_nonnormal_fits_weibull_mle_and_exposes_normal_cpk_overstatement() {
    let (tp, d1) = run_ok(r#"{"op":"workbench.cap_nonnormal","params":{"preset":"unilateral_true_pos"}}"#);
    let (_, d2) = run_ok(r#"{"op":"workbench.cap_nonnormal","params":{"preset":"unilateral_true_pos"}}"#);
    assert_eq!(d1, d2);
    assert!(get_f64(&tp, "weibull_shape_k") > 1.4 && get_f64(&tp, "weibull_shape_k") < 2.4);
    assert!(
        get_f64(&tp, "cpk_normal") > get_f64(&tp, "ppk_weibull"),
        "normal Cpk overstates right-skewed GD&T capability"
    );
    assert!(get_bool(&tp, "normal_misleads"));

    let (cast, _) = run_ok(r#"{"op":"workbench.cap_nonnormal","params":{"preset":"flatness_skewed_cast"}}"#);
    assert!(get_f64(&cast, "ppm_weibull") > get_f64(&cast, "ppm_normal"));

    let (sym, _) = run_ok(r#"{"op":"workbench.cap_nonnormal","params":{"preset":"near_normal_symmetric"}}"#);
    assert!((get_f64(&sym, "weibull_shape_k") - 3.6).abs() < 0.6);

    // Extreme tight small-scale CSV with large USL (w_k clamped to 50) must never overflow d0_pow/d0_exp
    let tight_vals: Vec<String> = (0..20).map(|i| format!("{:.6}", 0.001 + (i as f64) * 0.000001)).collect();
    let tight_req = format!(
        r#"{{"op":"workbench.cap_nonnormal","params":{{"usl_mm":100.0,"values_csv":"{}"}}}}"#,
        tight_vals.join(",")
    );
    let (tight, _) = run_ok(&tight_req);
    assert_eq!(get_f64(&tight, "ppm_weibull"), 0.0);
    assert_eq!(get_str(&tight, "verdict"), "CAPABLE");
}

#[test]
fn cmm_sampling_catches_nyquist_aliasing_blind_spot_and_stylus_bridging() {
    let (alias, d1) = run_ok(r#"{"op":"workbench.cmm_sampling","params":{"preset":"trilobe_under_sampled"}}"#);
    let (_, d2) = run_ok(r#"{"op":"workbench.cmm_sampling","params":{"preset":"trilobe_under_sampled"}}"#);
    assert_eq!(d1, d2);
    assert_eq!(get_str(&alias, "verdict"), "ALIASED_SUB_NYQUIST");
    assert!(!get_bool(&alias, "nyquist_safe"));
    assert!(get_f64(&alias, "measured_mz_roundness_um") < 1.0, "6 points at phase 30 deg aliases 3-lobe to ~0 um");
    assert!(get_f64(&alias, "under_report_pct") > 95.0);

    let (safe, _) = run_ok(r#"{"op":"workbench.cmm_sampling","params":{"preset":"trilobe_nyquist_safe"}}"#);
    assert_eq!(get_str(&safe, "verdict"), "SAMPLING_ADEQUATE");
    assert!(get_bool(&safe, "nyquist_safe"));
    assert!(get_f64(&safe, "capture_pct") > 90.0);

    let (bridge, _) = run_ok(r#"{"op":"workbench.cmm_sampling","params":{"preset":"stylus_valley_bridging"}}"#);
    assert_eq!(get_str(&bridge, "verdict"), "STYLUS_BRIDGING_ATTENUATED");
    assert!(get_bool(&bridge, "stylus_bridges_valley"));
    assert!(get_f64(&bridge, "bridging_loss_pct") > 10.0);
    // Exact polar minimum valley curvature radius: (R + A)^2 / (R + (k^2 + 1)*A)
    let expected_rcurv = (8.16_f64 * 8.16_f64) / (8.0 + 145.0 * 0.16);
    assert!((get_f64(&bridge, "min_valley_curv_radius_mm") - expected_rcurv).abs() < 1e-9);

    // Large bore + tiny stylus at off-grid phase must have zero picket-fence discretization drop
    let (fine, _) = run_ok(
        r#"{"op":"workbench.cmm_sampling","params":{"bore_dia_mm":100.0,"stylus_dia_mm":0.5,"lobes_upr":3,"lobe_amp_um":25.0,"probe_count":36,"phase_deg":0.5}}"#,
    );
    assert_eq!(get_str(&fine, "verdict"), "SAMPLING_ADEQUATE");
    assert!(get_f64(&fine, "capture_pct") > 99.0, "local analytical contact avoids picket-fence gap");
}

#[test]
fn hostile_wave10_inputs_fail_closed() {
    assert_eq!(dispatch(br#"{"op":"workbench.thread_3wire","params":{"preset":"nope"}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.thread_3wire","params":{"pitch_mm":0}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.surface_roughness","params":{"preset":"nope"}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.surface_roughness","params":{"profile_csv":"1,2,3"}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.taper_sine","params":{"preset":"nope"}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.taper_sine","params":{"m1_mm":50,"m2_mm":40}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.cap_nonnormal","params":{"preset":"nope"}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.cap_nonnormal","params":{"values_csv":"-1,2,3"}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.cmm_sampling","params":{"preset":"nope"}}"#).0, EXIT_OP_ERROR);
    assert_eq!(
        dispatch(br#"{"op":"workbench.cmm_sampling","params":{"bore_dia_mm":10,"stylus_dia_mm":9.5}}"#).0,
        EXIT_OP_ERROR
    );
    // Reject bore amplitude >= 45% of radius and stylus that cannot fit minimum bore (R - A)
    assert_eq!(
        dispatch(
            br#"{"op":"workbench.cmm_sampling","params":{"bore_dia_mm":2.0,"lobe_amp_um":500.0,"stylus_dia_mm":0.5}}"#
        )
        .0,
        EXIT_OP_ERROR
    );
    assert_eq!(
        dispatch(
            br#"{"op":"workbench.cmm_sampling","params":{"bore_dia_mm":2.0,"lobe_amp_um":400.0,"stylus_dia_mm":1.1}}"#
        )
        .0,
        EXIT_OP_ERROR
    );
}
