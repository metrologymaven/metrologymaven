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
fn cloud_register_aligns_connected_scans_and_catches_disconnected_graph() {
    let (reg, d1) = run_ok(r#"{"op":"workbench.cloud_register","params":{"preset":"three_view_connected"}}"#);
    let (_, d2) = run_ok(r#"{"op":"workbench.cloud_register","params":{"preset":"three_view_connected"}}"#);
    assert_eq!(d1, d2, "cloud_register must be D0 deterministic");
    assert!(get_bool(&reg, "connected"));
    assert!(get_str(&reg, "report_digest").starts_with("sha256:"));
    assert!(get_f64(&reg, "global_rms_um") < 50.0, "expected tight RMS after global reg");

    let (disc, _) = run_ok(r#"{"op":"workbench.cloud_register","params":{"preset":"disconnected_scan"}}"#);
    assert!(!get_bool(&disc, "connected"));
    assert_eq!(get_str(&disc, "status"), "DISCONNECTED");
    assert_eq!(get_str(&disc, "error_code"), "scan.cloud.reg_disconnected");

    let (four, _) = run_ok(r#"{"op":"workbench.cloud_register","params":{"preset":"four_view_loop"}}"#);
    assert!(get_bool(&four, "connected"));
    assert_eq!(get_f64(&four, "scan_count") as usize, 4);

    let (four_disc, _) =
        run_ok(r#"{"op":"workbench.cloud_register","params":{"preset":"four_view_loop","disconnect_scan":true}}"#);
    assert!(!get_bool(&four_disc, "connected"));
    assert_eq!(get_str(&four_disc, "error_code"), "scan.cloud.reg_disconnected");
}

#[test]
fn cloud_select_evaluates_boolean_algebra_and_radius_growth() {
    let (inter, d1) = run_ok(
        r#"{"op":"workbench.cloud_select","params":{"operation":"intersection","box_half_mm":28,"normal_cone_deg":35}}"#,
    );
    let (_, d2) = run_ok(
        r#"{"op":"workbench.cloud_select","params":{"operation":"intersection","box_half_mm":28,"normal_cone_deg":35}}"#,
    );
    assert_eq!(d1, d2);
    assert!(get_bool(&inter, "stale_check_passed"));
    assert!(get_str(&inter, "selection_digest").starts_with("sha256:"));
    let n_inter = get_f64(&inter, "selected_count");
    let n_a = get_f64(&inter, "set_a_count");
    let n_b = get_f64(&inter, "set_b_count");
    assert!(n_inter > 0.0 && n_inter <= n_a && n_inter <= n_b);

    let (uni, _) = run_ok(
        r#"{"op":"workbench.cloud_select","params":{"operation":"union","box_half_mm":28,"normal_cone_deg":35}}"#,
    );
    assert!((get_f64(&uni, "selected_count") - (n_a + n_b - n_inter)).abs() < 1e-9, "|A U B| == |A| + |B| - |A n B|");

    let (grown, _) = run_ok(
        r#"{"op":"workbench.cloud_select","params":{"operation":"intersection","box_half_mm":20,"normal_cone_deg":35,"grow_radius_mm":8.0}}"#,
    );
    assert!(get_f64(&grown, "selected_count") > get_f64(&grown, "base_result_count"));
}

#[test]
fn cad_export_plan_transforms_bounds_and_refuses_apex_bidi_and_unbounded() {
    let (ok_p, d1) = run_ok(
        r#"{"op":"workbench.cad_export_plan","params":{"preset":"datum_frame_assembly","margin_mm":2.5,"frame_rot_deg":30}}"#,
    );
    let (_, d2) = run_ok(
        r#"{"op":"workbench.cad_export_plan","params":{"preset":"datum_frame_assembly","margin_mm":2.5,"frame_rot_deg":30}}"#,
    );
    assert_eq!(d1, d2);
    assert_eq!(get_str(&ok_p, "status"), "PLANNED");
    assert_eq!(get_f64(&ok_p, "planned_count") as usize, 5);
    let dxf_30 = get_str(&ok_p, "dxf_r12");
    assert!(dxf_30.contains("ENTITIES"));
    assert!(dxf_30.contains("Tooling_Ball_Sph"), "Sphere must be emitted in R12 DXF");

    let (ok_90, _) = run_ok(
        r#"{"op":"workbench.cad_export_plan","params":{"preset":"datum_frame_assembly","margin_mm":2.5,"frame_rot_deg":90}}"#,
    );
    assert_ne!(dxf_30, get_str(&ok_90, "dxf_r12"), "frame_rot_deg must transform World sphere into Datum_ABC DXF");

    let (exp_p, _) = run_ok(r#"{"op":"workbench.cad_export_plan","params":{"preset":"caller_extents_explicit"}}"#);
    assert_eq!(get_str(&exp_p, "status"), "PLANNED");
    assert_eq!(get_f64(&exp_p, "planned_count") as usize, 3);
    assert!(get_str(&exp_p, "dxf_r12").contains("Chamfer_Cone_Safe"), "Cone frustum must be emitted in R12 DXF");

    for (preset, expected_sub) in
        [("refusal_cone_apex", "apex"), ("refusal_bidi_name", "name"), ("refusal_missing_extent", "extent")]
    {
        let req = format!(r#"{{"op":"workbench.cad_export_plan","params":{{"preset":"{preset}"}}}}"#);
        let (r, _) = run_ok(&req);
        assert_eq!(get_str(&r, "status"), "REFUSED", "{preset} must be refused");
        let code = get_str(&r, "error_code");
        assert!(code.contains(expected_sub), "expected `{expected_sub}` in `{code}` for {preset}");
    }
}

#[test]
fn solver_bench_runs_lm_mstart_and_detects_double_well_local_minima() {
    let (circ, d1) = run_ok(
        r#"{"op":"workbench.solver_bench","params":{"benchmark":"circle_ls_eccentric","method":"lm","starts":6,"seed":2026}}"#,
    );
    let (_, d2) = run_ok(
        r#"{"op":"workbench.solver_bench","params":{"benchmark":"circle_ls_eccentric","method":"lm","starts":6,"seed":2026}}"#,
    );
    assert_eq!(d1, d2);
    assert_eq!(get_str(&circ, "status"), "GLOBAL_AGREEMENT");
    assert!(get_bool(&circ, "agreement"));
    assert!(!get_bool(&circ, "local_optimum_only"));

    let (rosen, _) = run_ok(
        r#"{"op":"workbench.solver_bench","params":{"benchmark":"rosenbrock_valley","method":"lm","starts":6,"seed":2026}}"#,
    );
    assert_eq!(get_str(&rosen, "status"), "GLOBAL_AGREEMENT");
    assert!(get_f64(&rosen, "best_objective") < 1e-12);

    let (dw, _) = run_ok(
        r#"{"op":"workbench.solver_bench","params":{"benchmark":"double_well_local_min","method":"lm","starts":10,"seed":2026}}"#,
    );
    assert_eq!(get_str(&dw, "status"), "LOCAL_OPTIMUM_ONLY");
    assert!(get_bool(&dw, "local_optimum_only"));
}

#[test]
fn hal_encode_decodes_si_negotiates_capabilities_and_validates_frame_graph() {
    let (ok_h, d1) = run_ok(
        r#"{"op":"workbench.hal_encode","params":{"scenario":"cmm_full_session","raw_counts":250018,"scale":1e-7,"unit":"m"}}"#,
    );
    let (_, d2) = run_ok(
        r#"{"op":"workbench.hal_encode","params":{"scenario":"cmm_full_session","raw_counts":250018,"scale":1e-7,"unit":"m"}}"#,
    );
    assert_eq!(d1, d2);
    assert_eq!(get_str(&ok_h, "verdict"), "SESSION_READY");

    // All 6 canonical fid-hal-idl SI units must decode cleanly
    for unit in ["m", "rad", "s", "K", "Pa", "1"] {
        let req = format!(
            r#"{{"op":"workbench.hal_encode","params":{{"scenario":"cmm_full_session","raw_counts":100,"scale":1e-3,"unit":"{unit}"}}}}"#
        );
        let (r, _) = run_ok(&req);
        assert_eq!(get_str(&r, "verdict"), "SESSION_READY", "unit `{unit}` must decode");
    }

    // Out-of-range raw integer counts must fail closed (never silently clamp)
    let (ovf_i16, _) = run_ok(
        r#"{"op":"workbench.hal_encode","params":{"scenario":"cmm_full_session","raw_counts":250018,"numeric":"i16","scale":1e-7,"unit":"m"}}"#,
    );
    assert_eq!(get_str(&ovf_i16, "verdict"), "REFUSED");
    let (neg_u16, _) = run_ok(
        r#"{"op":"workbench.hal_encode","params":{"scenario":"cmm_full_session","raw_counts":-5,"numeric":"u16","scale":1e-7,"unit":"m"}}"#,
    );
    assert_eq!(get_str(&neg_u16, "verdict"), "REFUSED");

    // Deprecated compat scenario with valid Device READY -> BUSY transition
    let (compat, _) = run_ok(
        r#"{"op":"workbench.hal_encode","params":{"scenario":"deprecated_major_compat","health_from":"READY","health_to":"BUSY","health_actor":"Device"}}"#,
    );
    assert_eq!(get_str(&compat, "verdict"), "SESSION_READY");
    let Some(CValue::Obj(hf)) = compat.get("health_fsm") else { panic!("health_fsm obj") };
    assert!(get_bool(hf, "transition_allowed"));

    let (ref_dev, _) = run_ok(r#"{"op":"workbench.hal_encode","params":{"scenario":"refusal_no_device_base"}}"#);
    assert_eq!(get_str(&ref_dev, "verdict"), "REFUSED");

    let (ref_cyc, _) = run_ok(r#"{"op":"workbench.hal_encode","params":{"scenario":"refusal_frame_cycle"}}"#);
    assert_eq!(get_str(&ref_cyc, "verdict"), "REFUSED");

    // Zero scale must be refused by EncodingDescriptor::new with encoding_invalid
    let (zero_s, _) = run_ok(r#"{"op":"workbench.hal_encode","params":{"scenario":"cmm_full_session","scale":0.0}}"#);
    assert_eq!(get_str(&zero_s, "verdict"), "REFUSED");
}

#[test]
fn hostile_wave9_inputs_fail_closed() {
    assert_eq!(dispatch(br#"{"op":"workbench.cloud_register","params":{"preset":"nope"}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.cloud_register","params":{"min_overlap":0.99}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.cloud_select","params":{"operation":"xor_invalid"}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.cad_export_plan","params":{"preset":"nope"}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.cad_export_plan","params":{"margin_mm":-1}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.solver_bench","params":{"benchmark":"nope"}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.solver_bench","params":{"starts":999}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.hal_encode","params":{"scenario":"nope"}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.hal_encode","params":{"health_from":"bogus"}}"#).0, EXIT_OP_ERROR);
}
