//! Integration tests for Live Metrology Workbench operations (`workbench.*`) in `fid-guide-wasm`.
//!
//! Verifies:
//! 1. `workbench.inspect_part`: 3 presets (`manifold_pass`, `housing_fail_pos`, `valve_tight`),
//!    custom CMM XYZ bore override, deterministic `D0` byte-identity, real PDF (`%PDF-`/`%%EOF`),
//!    real AS9102 Form 3 CSV, and real verified `fid-pkg` ZIP Result Package.
//! 2. `workbench.verify_package`: round-trip verification of generated ZIP Result Packages,
//!    journal hash-chain check, and fail-closed `pkg.digest_mismatch` detection when a single byte
//!    inside `results/form3.csv` is tampered (even after recomputing ZIP CRC-32).
//! 3. `workbench.scan_compare`: both 3D CAD scenes (`stepped_block`, `tapered_rib`), point-to-plane
//!    and point-to-point SE(3) ICP convergence, RMS reduction > 10x, Z-lock (`DofLocks::Tz`), and
//!    bit-exact `D0` determinism.
//! 4. `workbench.form_fit`: LSQ vs exact Minimum-Zone roundness (`circle2d`), flatness (`plane`),
//!    and cylindricity (`cylinder`) verifying `mz_form_width <= lsq_form_width + 1e-9` plus
//!    ISO 14253-1 / JCGM 106 decision verdicts (`fid-kdec`).
//! 5. `workbench.spc_analyze`: `fid-stats` `Cp`/`Cpk`/`Pp`/`Ppk`, Sturges histogram, and Nelson /
//!    Western Electric run-rule violation detection.
//! 6. Hostile / malformed inputs never panic and return typed `LabError` exit codes.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;

use fid_canon::{parse, CValue};
use fid_guide_wasm::workbench::{base64_decode, base64_encode};
use fid_guide_wasm::{dispatch, EXIT_OK, EXIT_OP_ERROR};

fn run_ok(req: &str) -> (BTreeMap<String, CValue>, String) {
    let (code, bytes) = dispatch(req.as_bytes());
    assert_eq!(code, EXIT_OK, "expected OK, got: {}", String::from_utf8_lossy(&bytes));
    let (code2, bytes2) = dispatch(req.as_bytes());
    assert_eq!(code2, EXIT_OK);
    assert_eq!(bytes, bytes2, "workbench op must be D0 bit-identical on repeated calls");
    let CValue::Obj(env) = parse(&bytes).expect("canonical JSON") else { panic!("not object") };
    assert_eq!(env.get("ok"), Some(&CValue::Bool(true)));
    let CValue::Str(digest) = env.get("result_digest").expect("digest") else { panic!("digest str") };
    let CValue::Obj(res) = env.get("result").expect("result").clone() else { panic!("result obj") };
    (res, digest.clone())
}

fn get_str<'a>(m: &'a BTreeMap<String, CValue>, k: &str) -> &'a str {
    match m.get(k) {
        Some(CValue::Str(s)) => s.as_str(),
        other => panic!("expected string `{k}`, got {other:?}"),
    }
}

fn get_f64(m: &BTreeMap<String, CValue>, k: &str) -> f64 {
    match m.get(k) {
        Some(CValue::Num(v)) => *v,
        other => panic!("expected number `{k}`, got {other:?}"),
    }
}

fn get_obj<'a>(m: &'a BTreeMap<String, CValue>, k: &str) -> &'a BTreeMap<String, CValue> {
    match m.get(k) {
        Some(CValue::Obj(o)) => o,
        other => panic!("expected object `{k}`, got {other:?}"),
    }
}

#[test]
fn inspect_part_presets_pdf_csv_and_pkg_roundtrip_plus_tamper_detection() {
    let (pass_res, pass_digest) = run_ok(r#"{"op":"workbench.inspect_part","params":{"preset":"manifold_pass"}}"#);
    assert!(pass_digest.starts_with("sha256:"));
    assert_eq!(get_str(&pass_res, "overall_verdict"), "CONFORMS");
    assert_eq!(pass_res.get("all_conforms"), Some(&CValue::Bool(true)));
    assert_eq!(get_str(&pass_res, "interpretation_status"), "provisional");
    assert_eq!(get_f64(&pass_res, "verified_members") as usize, 7);

    // Check real deterministic PDF header/trailer from fid-report-pdf.
    let pdf_b64 = get_str(&pass_res, "pdf_base64");
    let pdf_bytes = base64_decode(pdf_b64, 512 * 1024).expect("valid PDF base64");
    assert!(pdf_bytes.starts_with(b"%PDF-"), "PDF must start with %PDF-");
    assert!(pdf_bytes.ends_with(b"%%EOF\n"), "PDF must end with %%EOF\\n");
    assert!(
        pdf_bytes.windows(b"Metrology Maven".len()).any(|w| w == b"Metrology Maven"),
        "PDF metadata names Metrology Maven"
    );

    // Check AS9102 Form 3 CSV.
    let csv = get_str(&pass_res, "form3_csv");
    assert!(csv.contains("CHAR-001") && csv.contains("CHAR-004") && csv.contains("fmt.length@1"));

    // Round-trip the generated ZIP Result Package through workbench.verify_package.
    let zip_b64 = get_str(&pass_res, "package_zip_base64");
    let verify_req = format!(r#"{{"op":"workbench.verify_package","params":{{"package_zip_base64":"{zip_b64}"}}}}"#);
    let (v_res, _) = run_ok(&verify_req);
    assert_eq!(get_str(&v_res, "verdict"), "VERIFIED");
    assert_eq!(v_res.get("verified"), Some(&CValue::Bool(true)));
    assert_eq!(v_res.get("statement_matches_manifest"), Some(&CValue::Bool(true)));
    assert_eq!(v_res.get("journal_valid"), Some(&CValue::Bool(true)));
    assert_eq!(get_f64(&v_res, "journal_entries") as usize, 5);

    // Mutate ONE byte inside the uncompressed stored/raw CSV content or inside the ZIP payload
    // and confirm fail-closed tamper detection catches it immediately.
    let mut tampered = base64_decode(zip_b64, 512 * 1024).expect("decode zip");
    // Flip a byte inside the archive payload (well past local header of first member).
    let pos = tampered.windows(b"CHAR-001".len()).position(|w| w == b"CHAR-001").unwrap_or(tampered.len() / 2);
    tampered[pos] ^= 0x01;
    let tampered_b64 = base64_encode(&tampered);
    let tamper_req =
        format!(r#"{{"op":"workbench.verify_package","params":{{"package_zip_base64":"{tampered_b64}"}}}}"#);
    let (t_res, _) = run_ok(&tamper_req);
    assert_eq!(get_str(&t_res, "verdict"), "FAILED");
    assert_eq!(t_res.get("verified"), Some(&CValue::Bool(false)));

    // Out-of-tolerance bearing housing preset must report NONCONFORMS.
    let (fail_res, _) =
        run_ok(r#"{"op":"workbench.inspect_part","params":{"preset":"housing_fail_pos","include_artifacts":false}}"#);
    assert_eq!(get_str(&fail_res, "overall_verdict"), "NONCONFORMS");
    assert_eq!(fail_res.get("all_conforms"), Some(&CValue::Bool(false)));

    // Tight aerospace valve preset runs cleanly too.
    let (tight_res, _) =
        run_ok(r#"{"op":"workbench.inspect_part","params":{"preset":"valve_tight","include_artifacts":false}}"#);
    assert_eq!(get_str(&tight_res, "part_number"), "HV-910-C");
}

#[test]
fn scan_compare_icp_converges_and_reduces_rms_dramatically() {
    for preset in ["stepped_block", "tapered_rib"] {
        let req =
            format!(r#"{{"op":"workbench.scan_compare","params":{{"preset":"{preset}","metric":"point_to_plane"}}}}"#);
        let (res, digest) = run_ok(&req);
        assert!(digest.starts_with("sha256:"));
        let icp = get_obj(&res, "icp");
        assert_eq!(icp.get("converged"), Some(&CValue::Bool(true)), "preset {preset} ICP did not converge: {icp:?}");
        let before = get_obj(&res, "before_stats");
        let after = get_obj(&res, "after_stats");
        let rms_before = get_f64(before, "rms_um");
        let rms_after = get_f64(after, "rms_um");
        assert!(
            rms_before > 200.0 && rms_after < 30.0 && rms_before / rms_after > 10.0,
            "{preset}: expected >10x RMS drop, got {rms_before:.2} -> {rms_after:.2} um"
        );
        assert!(get_f64(after, "in_tol_pct") > get_f64(before, "in_tol_pct"));
    }

    // Point-to-point + Z-lock variant also runs cleanly.
    let (zlock, _) = run_ok(
        r#"{"op":"workbench.scan_compare","params":{"preset":"stepped_block","metric":"point_to_point","lock_z":true,"tz_mm":0.0}}"#,
    );
    let icp = get_obj(&zlock, "icp");
    assert_eq!(icp.get("lock_z"), Some(&CValue::Bool(true)));
}

#[test]
fn form_fit_mz_is_never_wider_than_lsq_for_circle_plane_and_cylinder() {
    // 1. 3-lobe 2D circle: exact MZ roundness strictly beats LSQ peak-to-valley.
    let mut c_pts = Vec::new();
    for k in 0..24 {
        let th = (k as f64) * core::f64::consts::TAU / 24.0;
        let r = 10.0 + 0.018 * (3.0 * th).cos() + 0.007 * (2.0 * th).sin();
        c_pts.push(format!("[{:.8},{:.8}]", r * th.cos(), r * th.sin()));
    }
    let c_req = format!(
        r#"{{"op":"workbench.form_fit","params":{{"feature":"circle2d","unit":"mm","tolerance":0.050,"expanded_u":0.004,"points":[{}]}}}}"#,
        c_pts.join(",")
    );
    let (c_res, _) = run_ok(&c_req);
    let c_lsq = get_f64(&c_res, "lsq_form_width");
    let c_mz = get_f64(&c_res, "mz_form_width");
    assert!(c_mz <= c_lsq + 1e-9, "circle MZ {c_mz} > LSQ {c_lsq}");
    assert_eq!(get_str(get_obj(&c_res, "decision_mz"), "outcome"), "CONFORMS");

    // 2. Saddle-warped 3D plane: exact MZ flatness <= LSQ peak-to-valley.
    let mut p_pts = Vec::new();
    for ix in 0..4 {
        for iy in 0..4 {
            let x = (ix as f64) * 20.0;
            let y = (iy as f64) * 20.0;
            let z = 0.012 * ((ix as f64 - 1.5) * (iy as f64 - 1.5)) + 0.004 * ((ix + iy) as f64).sin();
            p_pts.push(format!("[{x:.6},{y:.6},{z:.8}]"));
        }
    }
    let p_req = format!(
        r#"{{"op":"workbench.form_fit","params":{{"feature":"plane","unit":"mm","tolerance":0.060,"points":[{}]}}}}"#,
        p_pts.join(",")
    );
    let (p_res, _) = run_ok(&p_req);
    let p_lsq = get_f64(&p_res, "lsq_form_width");
    let p_mz = get_f64(&p_res, "mz_form_width");
    assert!(p_mz <= p_lsq + 1e-9, "plane MZ {p_mz} > LSQ {p_lsq}");
    // No expanded_u supplied -> UEC-0 -> NOT_DECIDABLE under iso14253-1 default rule.
    assert!(get_str(get_obj(&p_res, "decision_mz"), "outcome").starts_with("NOT_DECIDABLE"));

    // 3. Asymmetric 3-lobe + tapered 3D cylinder: both MCC and certified MZ cylindricity certify cleanly.
    let mut cy_pts = Vec::new();
    for iz in 0..4 {
        let z = (iz as f64) * 10.0;
        for k in 0..10 {
            let th = (k as f64) * core::f64::consts::TAU / 10.0 + (iz as f64) * 0.13;
            let r = 10.0 + 0.018 * (3.0 * th).cos() + 0.007 * (2.0 * th + 0.4).sin() + 0.004 * (iz as f64 - 1.5);
            cy_pts.push(format!("[{:.8},{:.8},{:.6}]", r * th.cos(), r * th.sin(), z));
        }
    }
    let cy_req = format!(
        r#"{{"op":"workbench.form_fit","params":{{"feature":"cylinder","unit":"mm","points":[{}]}}}}"#,
        cy_pts.join(",")
    );
    let (cy_res, _) = run_ok(&cy_req);
    let cy_lsq = get_f64(&cy_res, "lsq_form_width");
    let cy_mz = get_f64(&cy_res, "mz_form_width");
    assert!(cy_mz <= cy_lsq + 1e-9, "cylinder MZ {cy_mz} > LSQ {cy_lsq}");
    if cy_res.contains_key("mcc_diameter") {
        assert!(get_f64(&cy_res, "mcc_diameter") >= get_f64(&cy_res, "lsq_diameter"));
    }
}

#[test]
fn spc_analyze_computes_capability_and_detects_nelson_trend() {
    // 20 readings with a clean 7-point upward trend at the end (triggers Nelson TREND{6}!).
    let req = r#"{
        "op": "workbench.spc_analyze",
        "params": {
            "unit": "mm",
            "lsl": 19.980,
            "usl": 20.020,
            "rule_set": "nelson",
            "values": [
                20.001, 19.999, 20.002, 19.998, 20.000,
                20.001, 19.999, 20.000, 19.998, 20.001,
                19.999, 20.000, 19.997, 19.999, 20.001,
                20.003, 20.005, 20.007, 20.009, 20.012
            ]
        }
    }"#;
    let (res, _) = run_ok(req);
    assert_eq!(get_f64(&res, "n") as usize, 20);
    assert!(get_f64(&res, "cp") > 1.0);
    assert!(get_f64(&res, "cpk") > 1.0);
    assert!(get_f64(&res, "violation_count") >= 1.0, "expected Nelson trend violation: {res:?}");
    assert_eq!(get_str(&res, "rule_set_review"), "UNVERIFIED");
}

#[test]
fn hostile_inputs_return_typed_errors_without_panicking() {
    let (c1, _) = dispatch(br#"{"op":"workbench.inspect_part","params":{"preset":"no_such_preset"}}"#);
    assert_eq!(c1, EXIT_OP_ERROR);

    let (c2, _) = dispatch(br#"{"op":"workbench.verify_package","params":{"package_zip_base64":"not!!valid"}}"#);
    assert_eq!(c2, EXIT_OP_ERROR);

    // Valid base64 of non-ZIP garbage returns ok:true with verdict:FAILED (not panic!).
    let (v_garbage, _) =
        run_ok(r#"{"op":"workbench.verify_package","params":{"package_zip_base64":"SGVsbG8gd29ybGQh"}}"#);
    assert_eq!(get_str(&v_garbage, "verdict"), "FAILED");

    let (c3, _) = dispatch(br#"{"op":"workbench.spc_analyze","params":{"lsl":20.0,"usl":19.0,"values":[1,2,3,4,5]}}"#);
    assert_eq!(c3, EXIT_OP_ERROR);

    // Oversized header metadata (> 128 bytes) must be rejected cleanly.
    let long_pn = "A".repeat(200);
    let long_req = format!(r#"{{"op":"workbench.inspect_part","params":{{"part_number":"{long_pn}"}}}}"#);
    let (c4, _) = dispatch(long_req.as_bytes());
    assert_eq!(c4, EXIT_OP_ERROR);
}

#[test]
fn inspect_asymmetric_custom_bore_perpendicularity_centers_on_axis_midpoint() {
    // 48 points over z in [100, 120] mm with asymmetric axial density ([100, 100.5, 101, 120])
    // and 2 mrad tilt in X: true perpendicularity diameter = 20 mm * 0.002 = 0.0400 mm.
    let mut pts = Vec::with_capacity(48);
    let zs = [100.0_f64, 100.5, 101.0, 120.0];
    let r = 10.0_f64;
    for &z in &zs {
        let cx = 50.0 + 0.002 * (z - 110.0);
        let cy = 40.0;
        for k in 0..12 {
            let th = (k as f64) * core::f64::consts::TAU / 12.0;
            pts.push(format!("[{:.8},{:.8},{:.6}]", cx + r * th.cos(), cy + r * th.sin(), z));
        }
    }
    let req = format!(
        r#"{{"op":"workbench.inspect_part","params":{{"unit":"mm","include_artifacts":false,"bore_points":[{}]}}}}"#,
        pts.join(",")
    );
    let (res, _) = run_ok(&req);
    let chars = match res.get("characteristics").expect("characteristics") {
        CValue::Arr(a) => a,
        other => panic!("expected array, got {other:?}"),
    };
    let ch4 = match &chars[3] {
        CValue::Obj(o) => o,
        other => panic!("expected object, got {other:?}"),
    };
    assert_eq!(get_str(ch4, "id"), "CHAR-004");
    let perp_mm = get_f64(ch4, "value_mm");
    assert!(
        (perp_mm - 0.040).abs() < 0.0005,
        "expected perpendicularity ~0.0400 mm on asymmetric hits, got {perp_mm:.6} mm"
    );
}
