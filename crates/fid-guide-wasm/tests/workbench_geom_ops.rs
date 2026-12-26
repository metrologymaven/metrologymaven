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
fn primitive_fit_runs_all_8_exact_primitives_with_d0_determinism() {
    for prim in ["line3", "plane", "circle2", "circle3", "sphere", "cylinder", "cone", "ellipse"] {
        let req = format!(
            r#"{{"op":"workbench.primitive_fit","params":{{"primitive":"{prim}","form_error_um":15.0,"noise_um":2.0}}}}"#
        );
        let (r1, d1) = run_ok(&req);
        let (_, d2) = run_ok(&req);
        assert_eq!(d1, d2, "primitive_fit({prim}) must be D0 deterministic");
        assert_eq!(get_str(&r1, "primitive"), prim);
        assert!(get_f64(&r1, "point_count") >= 32.0);
        assert!(get_str(&r1, "csv").starts_with("index,x_mm,y_mm,z_mm,residual_um\n"));
        if let Some(CValue::Obj(cs)) = r1.get("companion_solver") {
            assert!(!get_str(cs, "unit").is_empty(), "companion_solver({prim}) must declare explicit unit");
        }
    }
}

#[test]
fn filter_points_robust_mad_and_qn_catch_spikes_and_produce_exclusion_records() {
    let (res, d1) = run_ok(
        r#"{"op":"workbench.filter_points","params":{"feature":"circle2","spike_count":4,"spike_um":160.0,"k":2.5}}"#,
    );
    let (_, d2) = run_ok(
        r#"{"op":"workbench.filter_points","params":{"feature":"circle2","spike_count":4,"spike_um":160.0,"k":2.5}}"#,
    );
    assert_eq!(d1, d2);
    let rms_before = get_f64(&res, "rms_before_um");
    assert!(rms_before > 30.0);
    let CValue::Arr(policies) = res.get("policies").expect("policies") else { panic!("policies") };
    assert_eq!(policies.len(), 3);
    let CValue::Obj(mad) = &policies[1] else { panic!("mad") };
    let CValue::Obj(qn) = &policies[2] else { panic!("qn") };
    assert_eq!(get_f64(mad, "caught_planted") as usize, 4, "MAD must catch all 4 planted spikes");
    assert_eq!(get_f64(qn, "caught_planted") as usize, 4, "Qn must catch all 4 planted spikes");
    assert!(get_f64(mad, "rms_after_um") < 5.0, "clean refit RMS must drop below 5 um");
    assert!(get_str(mad, "mask_digest").starts_with("sha256:"));
}

#[test]
fn construct_geom_evaluates_all_5_constructions_and_refuses_parallel_singularity() {
    for kind in ["plane_plane_int", "line_plane_pierce", "three_planes_corner", "mid_plane", "project_point_plane"] {
        let req = format!(
            r#"{{"op":"workbench.construct_geom","params":{{"kind":"{kind}","angle_deg":55.0,"offset_mm":16.0}}}}"#
        );
        let (r, _) = run_ok(&req);
        assert_eq!(get_str(&r, "status"), "defined", "expected defined status for {kind}");
        assert!(get_str(&r, "output_digest").starts_with("sha256:"));
        assert!(!get_str(&r, "companion_metric").is_empty(), "expected non-empty companion_metric for {kind}");
    }
    // Parallel planes (angle_deg = 0.0) must be refused cleanly as singular rather than returning junk!
    let (sing, _) = run_ok(
        r#"{"op":"workbench.construct_geom","params":{"kind":"plane_plane_int","angle_deg":0.0,"offset_mm":10.0}}"#,
    );
    assert_eq!(get_str(&sing, "status"), "refused_singular");
}

#[test]
fn align_methods_compares_321_pairs_and_rps_vector_and_eliminates_rigid_offset() {
    let (res, d1) =
        run_ok(r#"{"op":"workbench.align_methods","params":{"shift_mm":18.0,"rot_deg":10.0,"pad_wear_um":30.0}}"#);
    let (_, d2) =
        run_ok(r#"{"op":"workbench.align_methods","params":{"shift_mm":18.0,"rot_deg":10.0,"pad_wear_um":30.0}}"#);
    assert_eq!(d1, d2);
    assert!(get_f64(&res, "rms_before_um") > 10_000.0);
    let CValue::Arr(methods) = res.get("methods").expect("methods") else { panic!("methods") };
    assert_eq!(methods.len(), 3);
    for m in methods {
        let CValue::Obj(mo) = m else { panic!("method obj") };
        assert!(get_f64(mo, "rms_3d_um") < 60.0, "aligned RMS should be under 60 um, got {:?}", mo.get("rms_3d_um"));
        assert!(get_str(mo, "report_digest").starts_with("sha256:"));
    }
    let CValue::Obj(rps) = &methods[2] else { panic!("rps") };
    assert!(
        get_f64(rps, "locked_dir_rms_um") < 1.0,
        "exact 6-lock RPS vector fit should zero locked-direction deviations"
    );
}

#[test]
fn nurbs_eval_projects_hits_via_invert_curve_and_checks_profile_tolerance() {
    for preset in ["airfoil_suction", "cam_lobe", "s_duct_flange"] {
        let req = format!(
            r#"{{"op":"workbench.nurbs_eval","params":{{"preset":"{preset}","profile_tol_mm":0.12,"bump_um":35.0,"noise_um":4.0}}}}"#
        );
        let (r, _) = run_ok(&req);
        assert!(
            get_bool(&r, "conforms"),
            "{preset} with 35 um bump should pass 0.12 mm bilateral (+/-60 um) tolerance"
        );
        assert!(get_f64(&r, "bilateral_profile_mm") > 0.05 && get_f64(&r, "bilateral_profile_mm") < 0.11);
        assert!(get_f64(&r, "max_kappa_per_m") > 1.0);
    }
    // Large bump fails tolerance
    let (fail, _) = run_ok(
        r#"{"op":"workbench.nurbs_eval","params":{"preset":"airfoil_suction","profile_tol_mm":0.06,"bump_um":75.0,"noise_um":4.0}}"#,
    );
    assert!(!get_bool(&fail, "conforms"));
    assert!(get_f64(&fail, "out_of_tol_count") >= 1.0);
}

#[test]
fn hostile_wave4_inputs_fail_closed() {
    assert_eq!(dispatch(br#"{"op":"workbench.primitive_fit","params":{"primitive":"hyperboloid"}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.primitive_fit","params":{"primitive":"circle2","points":[[0,0,0],[1,0,0],[0,1,0],[1,1,0]]}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.filter_points","params":{"feature":"cone"}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.filter_points","params":{"spike_count":99}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.filter_points","params":{"spike_count":4294967296}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.construct_geom","params":{"kind":"bogus"}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.align_methods","params":{"shift_mm":999}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.nurbs_eval","params":{"preset":"unknown"}}"#).0, EXIT_OP_ERROR);
}
