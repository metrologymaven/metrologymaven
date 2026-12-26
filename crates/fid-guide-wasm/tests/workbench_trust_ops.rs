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
fn dsse_verify_validates_ed25519_p256_and_refuses_tamper_high_s_and_rsa() {
    let (ed, d1) = run_ok(r#"{"op":"workbench.dsse_verify","params":{"preset":"ed25519_valid"}}"#);
    let (_, d2) = run_ok(r#"{"op":"workbench.dsse_verify","params":{"preset":"ed25519_valid"}}"#);
    assert_eq!(d1, d2, "dsse_verify must be D0 deterministic");
    assert_eq!(get_str(&ed, "status"), "verified");
    assert_eq!(get_str(&ed, "key_algorithm"), "ed25519");
    assert_eq!(get_str(&ed, "key_fingerprint"), get_str(&ed, "verified_fingerprint"));

    let (p256, _) = run_ok(r#"{"op":"workbench.dsse_verify","params":{"preset":"p256_valid"}}"#);
    assert_eq!(get_str(&p256, "status"), "verified");

    let (dual, _) = run_ok(r#"{"op":"workbench.dsse_verify","params":{"preset":"dual_signed_ed25519"}}"#);
    assert_eq!(get_str(&dual, "status"), "verified");
    assert_eq!(get_f64(&dual, "signature_count") as usize, 2);

    // 1-bit payload tamper must fail closed with sig.invalid
    let (tp, _) = run_ok(r#"{"op":"workbench.dsse_verify","params":{"preset":"ed25519_valid","tamper_payload":true}}"#);
    assert_eq!(get_str(&tp, "status"), "refused");
    assert_eq!(get_str(&tp, "error_code"), "sig.invalid");

    // 1-bit signature tamper must fail closed with sig.invalid on both single and dual-signed envelopes
    let (ts, _) = run_ok(r#"{"op":"workbench.dsse_verify","params":{"preset":"p256_valid","tamper_sig":true}}"#);
    assert_eq!(get_str(&ts, "status"), "refused");
    assert_eq!(get_str(&ts, "error_code"), "sig.invalid");

    let (ts_dual, _) =
        run_ok(r#"{"op":"workbench.dsse_verify","params":{"preset":"dual_signed_ed25519","tamper_sig":true}}"#);
    assert_eq!(get_str(&ts_dual, "status"), "refused");
    assert_eq!(get_str(&ts_dual, "error_code"), "sig.invalid");

    // High-S ECDSA malleability & non-canonical DER & unsupported RSA
    for (preset, code) in [
        ("p256_high_s", "sig.invalid"),
        ("p256_noncanonical_der", "sig.invalid"),
        ("rsa_unsupported", "sig.unsupported_algorithm"),
    ] {
        let req = format!(r#"{{"op":"workbench.dsse_verify","params":{{"preset":"{preset}"}}}}"#);
        let (r, _) = run_ok(&req);
        assert_eq!(get_str(&r, "status"), "refused", "{preset} must be refused");
        assert_eq!(get_str(&r, "error_code"), code, "wrong code for {preset}");
    }
}

#[test]
fn chain_audit_verifies_clean_journal_and_catches_all_six_tamper_attacks() {
    let (clean, d1) = run_ok(r#"{"op":"workbench.chain_audit","params":{"attack":"clean"}}"#);
    let (_, d2) = run_ok(r#"{"op":"workbench.chain_audit","params":{"attack":"clean"}}"#);
    assert_eq!(d1, d2);
    assert_eq!(get_str(&clean, "verdict"), "VALID");
    assert!(get_bool(&clean, "is_valid"));
    assert_eq!(get_f64(&clean, "entries_total") as usize, 8);
    assert_eq!(get_f64(&clean, "entries_verified") as usize, 8);

    // Trailing blank line in custom segment_jsonl must show as BROKEN at index 8 (matching fid-chain)
    let clean_jsonl = get_str(&clean, "segment_jsonl");
    let with_blank = format!("{clean_jsonl}\n");
    let mut pmap = BTreeMap::new();
    pmap.insert("segment_jsonl".to_string(), CValue::Str(with_blank));
    let mut req_map = BTreeMap::new();
    req_map.insert("op".to_string(), CValue::Str("workbench.chain_audit".to_string()));
    req_map.insert("params".to_string(), CValue::Obj(pmap));
    let blank_req =
        String::from_utf8(fid_canon::to_canonical_bytes(&CValue::Obj(req_map)).expect("encode")).expect("utf8");
    let (blank_r, _) = run_ok(&blank_req);
    assert_eq!(get_str(&blank_r, "verdict"), "BROKEN");
    assert_eq!(get_f64(&blank_r, "entries_total") as usize, 9);
    assert_eq!(get_f64(&blank_r, "first_failing_index") as usize, 8);

    for (attack, expected_kind) in [
        ("modify_entry", "HASH_MISMATCH"),
        ("remove_entry", "LINK_MISMATCH"),
        ("insert_repeat_seq", "SEQUENCE_REPEAT"),
        ("reorder_entries", "LINK_MISMATCH"),
        ("truncate_json", "TRUNCATED"),
        ("unanchored_slice", "UNANCHORED"),
    ] {
        let req = format!(r#"{{"op":"workbench.chain_audit","params":{{"attack":"{attack}","target_index":4}}}}"#);
        let (r, _) = run_ok(&req);
        assert_eq!(get_str(&r, "verdict"), "BROKEN", "{attack} must break chain");
        assert!(!get_bool(&r, "is_valid"));
        let CValue::Arr(findings) = r.get("findings").expect("findings") else { panic!("findings") };
        assert!(!findings.is_empty(), "{attack} must emit findings");
        let has_kind = findings.iter().any(|f| match f {
            CValue::Obj(o) => {
                o.get("kind").and_then(|v| match v {
                    CValue::Str(s) => Some(s.as_str() == expected_kind),
                    _ => None,
                }) == Some(true)
            }
            _ => false,
        });
        assert!(has_kind, "{attack} expected finding {expected_kind}, got {findings:?}");
    }
}

#[test]
fn profile_inspect_instantiates_all_profiles_and_refuses_forbidden_overrides() {
    for prof in ["lean", "regulated", "assistive_only"] {
        let req = format!(r#"{{"op":"workbench.profile_inspect","params":{{"profile":"{prof}"}}}}"#);
        let (r, _) = run_ok(&req);
        assert_eq!(get_str(&r, "status"), "instantiated", "profile {prof} must instantiate");
        assert_eq!(get_str(&r, "selected_profile"), prof);
        assert!(get_str(&r, "canonical_digest").starts_with("sha256:"));
    }

    let (reg, d1) =
        run_ok(r#"{"op":"workbench.profile_inspect","params":{"profile":"regulated","tenant_preset":"two_stage_qa"}}"#);
    let (_, d2) =
        run_ok(r#"{"op":"workbench.profile_inspect","params":{"profile":"regulated","tenant_preset":"two_stage_qa"}}"#);
    assert_eq!(d1, d2);
    assert_eq!(get_str(&reg, "status"), "instantiated");
    assert!(get_str(&reg, "canonical_digest").starts_with("sha256:"));
    let CValue::Arr(all) = reg.get("all_profiles").expect("all_profiles") else { panic!("all_profiles") };
    assert_eq!(all.len(), 3);

    let (forb, _) = run_ok(
        r#"{"op":"workbench.profile_inspect","params":{"profile":"regulated","tenant_preset":"forbidden_override"}}"#,
    );
    assert_eq!(get_str(&forb, "status"), "refused");
    assert_eq!(get_str(&forb, "error_code"), "profile.param_forbidden");

    let (miss, _) = run_ok(
        r#"{"op":"workbench.profile_inspect","params":{"profile":"regulated","tenant_preset":"missing_approved"}}"#,
    );
    assert_eq!(get_str(&miss, "status"), "refused");
    assert_eq!(get_str(&miss, "error_code"), "profile.param_invalid");
}

#[test]
fn uuid_derive_produces_deterministic_rfc9562_v5_qpids_and_validates_uuids() {
    let (r1, d1) = run_ok(
        r#"{"op":"workbench.uuid_derive","params":{"namespace":"qif_project","part_number":"MM-AERO-401","revision":"Rev-C","inspect_uuid":"6ba7b810-9dad-11d1-80b4-00c04fd430c8"}}"#,
    );
    let (_, d2) = run_ok(
        r#"{"op":"workbench.uuid_derive","params":{"namespace":"qif_project","part_number":"MM-AERO-401","revision":"Rev-C","inspect_uuid":"6ba7b810-9dad-11d1-80b4-00c04fd430c8"}}"#,
    );
    assert_eq!(d1, d2);
    assert_eq!(get_f64(&r1, "document_version") as u8, 5);
    assert_eq!(get_f64(&r1, "document_variant_bits") as u8, 2);
    assert_eq!(get_f64(&r1, "feature_count") as usize, 6);
    let CValue::Obj(insp) = r1.get("inspected").expect("inspected") else { panic!("inspected") };
    assert!(get_bool(insp, "valid"));

    let (bad_u, _) = run_ok(r#"{"op":"workbench.uuid_derive","params":{"inspect_uuid":"not-a-uuid"}}"#);
    let CValue::Obj(insp_bad) = bad_u.get("inspected").expect("inspected") else { panic!("inspected") };
    assert!(!get_bool(insp_bad, "valid"));
    assert_eq!(get_str(insp_bad, "error_code"), "bad_id");
}

#[test]
fn vocab_lint_passes_qualified_copy_and_flags_unqualified_claims_and_terms() {
    let (clean, d1) = run_ok(r#"{"op":"workbench.vocab_lint","params":{"preset":"clean_fai_report"}}"#);
    let (_, d2) = run_ok(r#"{"op":"workbench.vocab_lint","params":{"preset":"clean_fai_report"}}"#);
    assert_eq!(d1, d2);
    assert_eq!(get_str(&clean, "verdict"), "PASS");
    assert_eq!(get_f64(&clean, "error_count") as usize, 0);
    assert_eq!(get_f64(&clean, "warning_count") as usize, 0);

    let (bad, _) = run_ok(r#"{"op":"workbench.vocab_lint","params":{"preset":"unqualified_claims"}}"#);
    assert_eq!(get_str(&bad, "verdict"), "FAIL");
    assert!(get_f64(&bad, "error_count") >= 3.0);

    let (warn, _) = run_ok(r#"{"op":"workbench.vocab_lint","params":{"preset":"terminology_drift"}}"#);
    assert_eq!(get_str(&warn, "verdict"), "WARN");
    assert_eq!(get_f64(&warn, "error_count") as usize, 0);
    assert!(get_f64(&warn, "warning_count") >= 3.0);
}

#[test]
fn hostile_wave7_inputs_fail_closed() {
    assert_eq!(dispatch(br#"{"op":"workbench.dsse_verify","params":{"preset":"nope"}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.dsse_verify","params":{"envelope_json":"   "}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.dsse_verify","params":{"public_key_pem":"   "}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.chain_audit","params":{"attack":"bogus"}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.chain_audit","params":{"target_index":99}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.chain_audit","params":{"segment_jsonl":"   "}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.profile_inspect","params":{"profile":"invalid"}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.profile_inspect","params":{"tenant_json":"  "}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.uuid_derive","params":{"custom_namespace":"bad"}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.uuid_derive","params":{"features_csv":"   "}}"#).0, EXIT_OP_ERROR);
    let huge_csv = "f,".repeat(5000);
    let huge_req = format!(r#"{{"op":"workbench.uuid_derive","params":{{"features_csv":"{huge_csv}"}}}}"#);
    assert_eq!(dispatch(huge_req.as_bytes()).0, EXIT_OP_ERROR);
    let long_id = "x".repeat(200);
    let long_req = format!(r#"{{"op":"workbench.uuid_derive","params":{{"inspect_uuid":"{long_id}"}}}}"#);
    assert_eq!(dispatch(long_req.as_bytes()).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.vocab_lint","params":{"preset":"nope"}}"#).0, EXIT_OP_ERROR);
    assert_eq!(dispatch(br#"{"op":"workbench.vocab_lint","params":{"text":"   "}}"#).0, EXIT_OP_ERROR);
}
