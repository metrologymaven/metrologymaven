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
fn kernel_eval_lists_all_16_algorithms_and_refuses_tampered_digest() {
    let (r1, d1) = run_ok(
        r#"{"op":"workbench.kernel_eval","params":{"algorithm":"fit.cylinder.ls@1.0.0","form_um":12.0,"seed":2026}}"#,
    );
    let (_, d2) = run_ok(
        r#"{"op":"workbench.kernel_eval","params":{"algorithm":"fit.cylinder.ls@1.0.0","form_um":12.0,"seed":2026}}"#,
    );
    assert_eq!(d1, d2, "kernel_eval must be D0 bit-identical");
    assert_eq!(get_f64(&r1, "algorithm_count") as usize, 16);
    assert_eq!(get_str(&r1, "call_status"), "evaluated");
    assert!(get_str(&r1, "output_digest").starts_with("sha256:"));
    assert!(get_f64(&r1, "output_bytes_len") > 16.0);

    // Every single one of the 16 registered algorithms must evaluate cleanly!
    let CValue::Arr(cat) = r1.get("catalogue").expect("catalogue") else { panic!("catalogue") };
    assert_eq!(cat.len(), 16);
    for entry in cat {
        let CValue::Obj(eo) = entry else { panic!("entry") };
        let alg_id = get_str(eo, "id");
        let req = format!(
            r#"{{"op":"workbench.kernel_eval","params":{{"algorithm":"{alg_id}","form_um":10.0,"seed":2026}}}}"#
        );
        let (re, _) = run_ok(&req);
        assert_eq!(get_str(&re, "call_status"), "evaluated", "expected evaluated for {alg_id}, got {re:?}");
        assert!(get_str(&re, "output_digest").starts_with("sha256:"));
    }

    // Claimed-digest tamper must be refused fail-closed by fid-kci::evaluate
    let (rt, _) =
        run_ok(r#"{"op":"workbench.kernel_eval","params":{"algorithm":"fit.plane.ls@1.0.0","tamper_digest":true}}"#);
    assert_eq!(get_str(&rt, "call_status"), "refused");
    assert_eq!(get_str(&rt, "error_code"), "digest_mismatch");
}

#[test]
fn qif_check_accepts_qif3_and_refuses_xxe_entity_bomb_xinclude_and_malformed() {
    let (ok_r, d1) = run_ok(r#"{"op":"workbench.qif_check","params":{"preset":"qif3_bearing_fai"}}"#);
    let (_, d2) = run_ok(r#"{"op":"workbench.qif_check","params":{"preset":"qif3_bearing_fai"}}"#);
    assert_eq!(d1, d2);
    assert_eq!(get_str(&ok_r, "status"), "accepted");
    assert_eq!(get_str(&ok_r, "root_element"), "QIFDocument");
    assert!(get_bool(&ok_r, "is_qif3_namespace"));
    assert_eq!(get_f64(&ok_r, "feature_count") as usize, 2);
    assert_eq!(get_f64(&ok_r, "characteristic_count") as usize, 2);
    assert_eq!(get_f64(&ok_r, "datum_count") as usize, 2);
    assert_eq!(get_f64(&ok_r, "measurement_count") as usize, 2);

    for (preset, expected_code) in [
        ("hostile_xxe_doctype", "xml_forbidden_construct"),
        ("hostile_entity_bomb", "xml_forbidden_construct"),
        ("hostile_xinclude", "xml_forbidden_construct"),
        ("malformed_unclosed", "truncated_file"),
    ] {
        let req = format!(r#"{{"op":"workbench.qif_check","params":{{"preset":"{preset}"}}}}"#);
        let (r, _) = run_ok(&req);
        assert_eq!(get_str(&r, "status"), "refused", "{preset} must be refused");
        assert_eq!(get_str(&r, "error_code"), expected_code, "unexpected error code for {preset}");
    }
}

#[test]
fn replay_compare_enforces_d0_bit_identity_rep1_bounds_and_decision_invariance() {
    // 1. Exact D0 bit-identical replay -> IDENTICAL
    let (id_r, d1) = run_ok(
        r#"{"op":"workbench.replay_compare","params":{"determinism":"D0","same_manifest":true,"same_platform_class":true,"delta_nm":0.0}}"#,
    );
    let (_, d2) = run_ok(
        r#"{"op":"workbench.replay_compare","params":{"determinism":"D0","same_manifest":true,"same_platform_class":true,"delta_nm":0.0}}"#,
    );
    assert_eq!(d1, d2);
    assert!(get_bool(&id_r, "rep1_production"));
    assert_eq!(get_str(&id_r, "package_outcome"), "IDENTICAL");

    // 2. D0 with tiny 0.4 nm drift -> DIVERGENT (BIT_EXACT)
    let (d0_drift, _) = run_ok(
        r#"{"op":"workbench.replay_compare","params":{"determinism":"D0","same_manifest":false,"same_platform_class":false,"delta_nm":0.4}}"#,
    );
    assert_eq!(get_str(&d0_drift, "package_outcome"), "DIVERGENT");

    // 3. D1 cross-platform with tiny 0.4 nm drift -> EQUIVALENT (within 1 nm length bound)
    let (d1_eq, _) = run_ok(
        r#"{"op":"workbench.replay_compare","params":{"determinism":"D1","same_manifest":false,"same_platform_class":false,"delta_nm":0.4}}"#,
    );
    assert_eq!(get_str(&d1_eq, "package_outcome"), "EQUIVALENT");

    // 4. D1 cross-platform with 25 nm drift -> DIVERGENT (OUTSIDE_TOLERANCE)
    let (d1_div, _) = run_ok(
        r#"{"op":"workbench.replay_compare","params":{"determinism":"D1","same_manifest":false,"same_platform_class":false,"delta_nm":25.0}}"#,
    );
    assert_eq!(get_str(&d1_div, "package_outcome"), "DIVERGENT");

    // 5. Decision flip -> always DIVERGENT even with 0 nm drift
    let (dec_flip, _) = run_ok(
        r#"{"op":"workbench.replay_compare","params":{"determinism":"D1","same_manifest":false,"same_platform_class":false,"delta_nm":0.0,"flip_decision":true}}"#,
    );
    assert_eq!(get_str(&dec_flip, "package_outcome"), "DIVERGENT");
}

#[test]
fn num_convert_activates_side_preserving_rounding_and_computes_iso286_fits() {
    // 25.00004 mm vs upper_limit 25.0000 mm at 3 decimals: naive prints 25.000, KNP-1 adds digits!
    let (r, d1) = run_ok(
        r#"{"op":"workbench.num_convert","params":{"mode":"length","value":25.00004,"decimals":3,"lower_limit":24.980,"upper_limit":25.000,"nominal_mm":25.0,"fit_code":"H7/g6"}}"#,
    );
    let (_, d2) = run_ok(
        r#"{"op":"workbench.num_convert","params":{"mode":"length","value":25.00004,"decimals":3,"lower_limit":24.980,"upper_limit":25.000,"nominal_mm":25.0,"fit_code":"H7/g6"}}"#,
    );
    assert_eq!(d1, d2);
    assert_eq!(get_str(&r, "naive_fixed_string"), "25.000");
    assert_eq!(get_str(&r, "knp1_side"), "above");
    assert!(get_f64(&r, "knp1_digits_added") >= 2.0);
    assert!(get_bool(&r, "naive_masks_violation"));
    assert!(get_str(&r, "si_hexbits").starts_with("0x"));

    let CValue::Obj(iso) = r.get("iso286").expect("iso286") else { panic!("iso286") };
    assert_eq!(get_str(iso, "fit_class"), "Clearance Fit");
    assert!(get_f64(iso, "min_clearance_um") > 0.0);

    // Angle mode + Interference fit (H7/s6)
    let (ra, _) = run_ok(
        r#"{"op":"workbench.num_convert","params":{"mode":"angle","value":45.125,"decimals":4,"nominal_mm":40.0,"fit_code":"H7/s6"}}"#,
    );
    assert_eq!(get_str(&ra, "formatter"), "fmt.angle@1");
    let CValue::Obj(iso_int) = ra.get("iso286").expect("iso286") else { panic!("iso286") };
    assert_eq!(get_str(iso_int, "fit_class"), "Interference Fit");
    assert!(get_f64(iso_int, "max_clearance_um") < 0.0);
}

#[test]
fn fai_export_generates_multipage_pdf_and_verifiable_pkg_zip_up_to_50_balloons() {
    let (r, d1) =
        run_ok(r#"{"op":"workbench.fai_export","params":{"preset":"ev_stator_housing_24","rule":"iso_guard_band"}}"#);
    let (_, d2) =
        run_ok(r#"{"op":"workbench.fai_export","params":{"preset":"ev_stator_housing_24","rule":"iso_guard_band"}}"#);
    assert_eq!(d1, d2, "fai_export must be D0 deterministic");
    assert_eq!(get_f64(&r, "balloon_count") as usize, 24);
    assert_eq!(get_str(&r, "overall_verdict"), "NONCONFORMS");
    assert!(get_f64(&r, "nonconforms_count") >= 1.0);
    assert!(get_f64(&r, "pdf_pages") >= 1.0);
    assert!(get_f64(&r, "pdf_bytes") > 1000.0);
    assert!(get_str(&r, "pdf_digest").starts_with("sha256:"));
    assert!(get_str(&r, "package_digest").starts_with("sha256:"));
    assert_eq!(get_f64(&r, "verified_members") as usize, 6);

    // Verify generated ZIP round-trips through workbench.verify_package!
    let b64 = get_str(&r, "package_base64");
    let verify_req = format!(r#"{{"op":"workbench.verify_package","params":{{"package_zip_base64":"{b64}"}}}}"#);
    let (vr, _) = run_ok(&verify_req);
    assert_eq!(get_str(&vr, "verdict"), "VERIFIED");

    // 50-balloon custom CSV stress test
    let mut csv = String::from("balloon,name,nominal_mm,lsl_mm,usl_mm,measured_mm,u_um\n");
    for i in 1..=50 {
        csv.push_str(&format!("{i},Feature {i},10.000,9.980,10.020,10.002,1.2\n"));
    }
    let req50 = format!(
        r#"{{"op":"workbench.fai_export","params":{{"rule":"guard_band_0_5","rows_csv":"{}"}}}}"#,
        csv.replace('\n', "\\n")
    );
    let (r50, _) = run_ok(&req50);
    assert_eq!(get_f64(&r50, "balloon_count") as usize, 50);
    assert_eq!(get_str(&r50, "overall_verdict"), "CONFORMS");
    assert!(get_f64(&r50, "pdf_pages") >= 2.0, "50-balloon PDF should paginate across >= 2 pages");
}

#[test]
fn fai_simple_acceptance_one_sided_gdt_and_not_decidable_separation() {
    // B1 regression: simple_acceptance with declared u_um > 0 must yield CONFORMS/NONCONFORMS (never NOT_DECIDABLE).
    let (sa, _) =
        run_ok(r#"{"op":"workbench.fai_export","params":{"preset":"medical_implant_12","rule":"simple_acceptance"}}"#);
    assert_eq!(get_str(&sa, "overall_verdict"), "CONFORMS");
    assert_eq!(get_f64(&sa, "conforms_count") as usize, 12);
    assert_eq!(get_f64(&sa, "not_decidable_count") as usize, 0);

    // One-sided zero-based geometric tolerance with tiny measured value (< 2*u) conforms under guard_band r=1U.
    let one_sided_csv =
        "balloon,name,nominal_mm,lsl_mm,usl_mm,measured_mm,u_um\\n1,Datum A Flatness,0.0,0.0,0.015,0.0012,1.5\\n";
    let req_os =
        format!(r#"{{"op":"workbench.fai_export","params":{{"rule":"iso_guard_band","rows_csv":"{one_sided_csv}"}}}}"#);
    let (ros, _) = run_ok(&req_os);
    assert_eq!(get_str(&ros, "overall_verdict"), "CONFORMS");
    assert_eq!(get_f64(&ros, "conforms_count") as usize, 1);

    // Explicit u_um == 0.0 triggers UEC-0 -> NOT_DECIDABLE tracked separately from indeterminate_count.
    let u0_csv = "balloon,name,nominal_mm,lsl_mm,usl_mm,measured_mm,u_um\\n1,Bore Dia,20.0,19.99,20.01,20.001,0.0\\n";
    let req_u0 =
        format!(r#"{{"op":"workbench.fai_export","params":{{"rule":"iso_guard_band","rows_csv":"{u0_csv}"}}}}"#);
    let (ru0, _) = run_ok(&req_u0);
    assert_eq!(get_str(&ru0, "overall_verdict"), "NOT_DECIDABLE");
    assert_eq!(get_f64(&ru0, "not_decidable_count") as usize, 1);
    assert_eq!(get_f64(&ru0, "indeterminate_count") as usize, 0);

    // M2 regression: comment before header + RFC 4180 quoted field with embedded comma.
    let quoted_csv = "# Leading comment\\nballoon,name,nominal_mm,lsl_mm,usl_mm,measured_mm,u_um\\n1,\\\"Bore A, Datum B\\\",25.0,24.98,25.02,25.002,1.0\\n";
    let req_q =
        format!(r#"{{"op":"workbench.fai_export","params":{{"rule":"iso_guard_band","rows_csv":"{quoted_csv}"}}}}"#);
    let (rq, _) = run_ok(&req_q);
    assert_eq!(get_f64(&rq, "balloon_count") as usize, 1);
    assert_eq!(get_str(&rq, "overall_verdict"), "CONFORMS");
}

#[test]
fn qif_xml_scanner_enforces_xml10_rules_and_linear_time() {
    // M1 regression: malformed XML 1.0 cases must all be refused.
    let bad_cases = [
        ("<QIFDocument a=\"x<y\"/>", "malformed"),
        ("<QIFDocument a=\"1\" a=\"2\"/>", "malformed"),
        ("<QIFDocument a=\"1\"b=\"2\"/>", "malformed"),
        ("<QIFDocument>&#0;</QIFDocument>", "malformed"),
        ("<QIFDocument><p:Child/></QIFDocument>", "malformed"),
        ("<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><QIFDocument/>", "xml_encoding_unsupported"),
        ("<QIFDocument><!-- bad -- comment --></QIFDocument>", "malformed"),
        ("<QIFDocument>bad ]]> text</QIFDocument>", "malformed"),
        ("<QIFDocument xmlns:a=\"urn:1\" xmlns:a=\"urn:2\"/>", "malformed"),
        ("<QIFDocument>&unknown;</QIFDocument>", "xml_forbidden_construct"),
    ];
    for (xml, expected_code) in bad_cases {
        let escaped = xml.replace('\\', "\\\\").replace('"', "\\\"");
        let req = format!(r#"{{"op":"workbench.qif_check","params":{{"xml_text":"{escaped}"}}}}"#);
        let (r, _) = run_ok(&req);
        assert_eq!(get_str(&r, "status"), "refused", "expected refusal for {xml}");
        assert_eq!(get_str(&r, "error_code"), expected_code, "wrong error_code for {xml}");
    }

    // B2 regression: 60 KiB document with many small elements parses in linear time cleanly.
    let mut big = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><QIFDocument xmlns=\"http://qifstandards.org/xsd/qif3\">",
    );
    for i in 0..1200 {
        big.push_str(&format!("<CylinderFeatureDefinition id=\"{i}\">F{i}</CylinderFeatureDefinition>"));
    }
    big.push_str("</QIFDocument>");
    assert!(big.len() > 50_000);
    let escaped_big = big.replace('"', "\\\"");
    let req_big = format!(r#"{{"op":"workbench.qif_check","params":{{"xml_text":"{escaped_big}"}}}}"#);
    let (rb, _) = run_ok(&req_big);
    assert_eq!(get_str(&rb, "status"), "accepted");
    assert_eq!(get_f64(&rb, "feature_count") as usize, 1200);
}

#[test]
fn hostile_wave5_inputs_fail_closed() {
    assert_eq!(dispatch(br#"{"op":"workbench.kernel_eval","params":{"algorithm":"not.valid"}}"#).0, EXIT_OP_ERROR);
    assert_eq!(
        dispatch(br#"{"op":"workbench.kernel_eval","params":{"algorithm":"fit.ghost.lsq@1.0.0"}}"#).0,
        EXIT_OP_ERROR
    );
    assert_eq!(dispatch(br#"{"op":"workbench.qif_check","params":{"preset":"missing"}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.qif_check","params":{"xml_text":"   "}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.replay_compare","params":{"determinism":"D9"}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.replay_compare","params":{"delta_nm":99999}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.num_convert","params":{"decimals":4294967296}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.num_convert","params":{"fit_code":"H7/zz9"}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.num_convert","params":{"upper_limit":1e9}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.fai_export","params":{"rule":"bogus"}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.fai_export","params":{"rows_csv":"   "}}"#).0, EXIT_OP_ERROR);
    assert_eq!(
        dispatch(br#"{"op":"workbench.fai_export","params":{"rows_csv":"1,bad,10,20,15,12,1"}}"#).0,
        EXIT_OP_ERROR
    );
    // M2 regressions: balloon == 0, duplicate balloon, extra 8th column
    assert_eq!(
        dispatch(br#"{"op":"workbench.fai_export","params":{"rows_csv":"0,Zero,10,9,11,10,1"}}"#).0,
        EXIT_OP_ERROR
    );
    assert_eq!(
        dispatch(br#"{"op":"workbench.fai_export","params":{"rows_csv":"1,A,10,9,11,10,1\n1,B,10,9,11,10,1"}}"#).0,
        EXIT_OP_ERROR
    );
    assert_eq!(
        dispatch(br#"{"op":"workbench.fai_export","params":{"rows_csv":"1,A,10,9,11,10,1,extra"}}"#).0,
        EXIT_OP_ERROR
    );
}
