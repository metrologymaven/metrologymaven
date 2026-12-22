//! Acceptance criteria of spec node CORE.BUS.PIPE.ERR (AC-1 .. AC-3).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::error::{
    bus_error_schema, bus_errors_digest, bus_errors_json, catalog_value, check_compatible, current_catalog,
    parse_catalog, BusError, Code, ConflictReason, Detail, PreconditionReason, Removal, Untrusted, ValidationReason,
    MAX_DETAIL_CHARS, TRUNCATION_MARKER,
};
use fid_canon::{parse, to_canonical_bytes, CValue};
use std::path::{Path, PathBuf};

const FIXTURE_DIR: &str = "fixtures/core/bus/pipe/err";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(rel: &str) -> Vec<u8> {
    std::fs::read(root().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

fn check_generated(rel: &str, value: &CValue) {
    let mut want = to_canonical_bytes(value).unwrap();
    want.push(b'\n');
    let have = std::fs::read(root().join(rel)).unwrap_or_default();
    assert!(have == want, "{rel} is out of date. Replace its contents with:\n{}", String::from_utf8_lossy(&want));
}

/// The twelve codes of REQ-CORE.BUS.PIPE.ERR-001, written out by hand.
const REQ_001_CODES: [&str; 12] = [
    "validation",
    "policy",
    "precondition",
    "conflict",
    "not_found",
    "hidden_command",
    "undeclared_effect",
    "cancelled",
    "unauthenticated",
    "idempotency_mismatch",
    "upgrade_refused",
    "internal",
];

/// Digest of the frozen v1 baseline, pinned here so that regenerating or editing
/// `bus-errors.v1.json` / `.digest` fails AC-1. Never change this constant.
const V1_DIGEST: &str = "sha256:b741ab9fca53a6f299e7ea11345739c44df45284b2bc3c2fde0a68ec1edcb271";
/// Digest of the frozen v2 baseline (v1 plus `conflict/id_collision`), pinned the same way.
/// Never change this constant.
const V2_DIGEST: &str = "sha256:54d2543ddeca083e52dd316b2c85eddcb6ee7493feb06fe3c17c92b3e49601c5";
/// Digest of the frozen v3 baseline (v2 plus `precondition/invalid_transition`), pinned the
/// same way. Never change this constant.
const V3_DIGEST: &str = "sha256:c0f4953d20d43b8d5c88a585455d91d02c3e3da2b22677fef74fbf89a9e65fcd";
/// Digest of the frozen v4 baseline (v3 plus `precondition/no_project`), pinned the same way. Never
/// change this constant.
const V4_DIGEST: &str = "sha256:59508a30de4719ae2f51b86279e86ec4f15f62b489383fef4985efd77783e31b";

/// Checks that frozen baseline `vN` still has its pinned digest, file and digest file alike,
/// and returns its bytes without the trailing newline.
fn frozen(n: u32, pinned: &str) -> Vec<u8> {
    let want = String::from_utf8(read(&format!("{FIXTURE_DIR}/bus-errors.v{n}.digest"))).unwrap();
    assert_eq!(want.trim_end(), pinned, "the frozen v{n} baseline was regenerated or edited");
    let mut bytes = read(&format!("{FIXTURE_DIR}/bus-errors.v{n}.json"));
    assert_eq!(bytes.pop(), Some(b'\n'));
    assert_eq!(fid_canon::digest_bytes(&bytes).to_string(), pinned, "bus-errors.v{n}.json was changed");
    bytes
}

/// AC-1: the generated file lists exactly the twelve codes and equals the newest frozen
/// baseline, `bus-errors.v4.json`, with the committed digest (both fixtures come from
/// `make_bus_errors.py`). The older baselines stay frozen.
#[test]
fn ac1_generated_file_and_digest() {
    let bytes = bus_errors_json().unwrap();
    frozen(1, V1_DIGEST);
    frozen(2, V2_DIGEST);
    frozen(3, V3_DIGEST);
    let newest = frozen(4, V4_DIGEST);
    assert_eq!(String::from_utf8(bytes.clone()).unwrap(), String::from_utf8(newest).unwrap());
    assert_eq!(bus_errors_digest().unwrap().to_string(), V4_DIGEST);
    assert_eq!(fid_canon::digest_bytes(&bytes).to_string(), V4_DIGEST);

    let CValue::Obj(o) = parse(&bytes).unwrap() else { panic!("not an object") };
    let Some(CValue::Obj(codes)) = o.get("codes") else { panic!("no codes") };
    let mut listed: Vec<&str> = codes.keys().map(String::as_str).collect();
    let mut want_codes = REQ_001_CODES.to_vec();
    listed.sort_unstable();
    want_codes.sort_unstable();
    assert_eq!(listed, want_codes);
    assert_eq!(o.get("schema_version"), Some(&CValue::Num(1.0)));
    for code in codes.values() {
        let CValue::Arr(reasons) = code else { panic!("reasons not an array") };
        assert!(!reasons.is_empty(), "every code has at least one reason");
    }

    // The enum agrees with REQ-001 too, and every code round-trips.
    assert_eq!(Code::ALL.len(), 12);
    for c in Code::ALL {
        assert!(REQ_001_CODES.contains(&c.as_str()), "{c}");
        assert_eq!(Code::from_wire(c.as_str()), Some(*c));
    }
}

/// The published copy under `schema/` is generated from the Rust types.
#[test]
fn published_files_are_generated() {
    check_generated("schema/bus-errors.json", &catalog_value());
    check_generated("schema/bus-error.schema.json", &bus_error_schema());
}

/// REQ-003: the current build keeps every code and reason of every frozen baseline, and v2
/// is v1 plus `conflict/id_collision` only.
#[test]
fn current_is_compatible_with_v1_and_v2() {
    let v1 = parse_catalog(&read(&format!("{FIXTURE_DIR}/bus-errors.v1.json"))).unwrap();
    let v2 = parse_catalog(&read(&format!("{FIXTURE_DIR}/bus-errors.v2.json"))).unwrap();
    assert_eq!(check_compatible(&v1, &current_catalog()), Ok(()));
    assert_eq!(check_compatible(&v2, &current_catalog()), Ok(()));
    let mut grown = v1.clone();
    grown.get_mut("conflict").unwrap().insert("id_collision".to_string());
    assert_eq!(grown, v2);
    let e = BusError::Conflict(ConflictReason::IdCollision, Detail::empty());
    assert_eq!((e.code(), e.reason()), (Code::Conflict, "id_collision"));
    assert_eq!(ConflictReason::from_wire("id_collision"), Some(ConflictReason::IdCollision));
}

/// REQ-003: v3 is v2 plus `precondition/invalid_transition` only (CORE.PRJ.TREE.MODEL), and
/// the current build keeps all of v3.
#[test]
fn v3_is_v2_plus_invalid_transition() {
    let v2 = parse_catalog(&read(&format!("{FIXTURE_DIR}/bus-errors.v2.json"))).unwrap();
    let v3 = parse_catalog(&read(&format!("{FIXTURE_DIR}/bus-errors.v3.json"))).unwrap();
    assert_eq!(check_compatible(&v2, &v3), Ok(()));
    assert_eq!(check_compatible(&v3, &current_catalog()), Ok(()));
    let mut grown = v2.clone();
    grown.get_mut("precondition").unwrap().insert("invalid_transition".to_string());
    assert_eq!(grown, v3);
    let e = BusError::Precondition(PreconditionReason::InvalidTransition, Detail::empty());
    assert_eq!((e.code(), e.reason()), (Code::Precondition, "invalid_transition"));
    assert_eq!(PreconditionReason::from_wire("invalid_transition"), Some(PreconditionReason::InvalidTransition));
}

/// REQ-003: v4 is v3 plus `precondition/no_project` only (AUTO.SURF.COMPOSE), and the current build keeps
/// all of v4.
#[test]
fn v4_is_v3_plus_no_project() {
    let v3 = parse_catalog(&read(&format!("{FIXTURE_DIR}/bus-errors.v3.json"))).unwrap();
    let v4 = parse_catalog(&read(&format!("{FIXTURE_DIR}/bus-errors.v4.json"))).unwrap();
    assert_eq!(check_compatible(&v4, &current_catalog()), Ok(()));
    let mut grown = v3.clone();
    grown.get_mut("precondition").unwrap().insert("no_project".to_string());
    assert_eq!(grown, v4);
    let e = BusError::Precondition(PreconditionReason::NoProject, Detail::empty());
    assert_eq!((e.code(), e.reason()), (Code::Precondition, "no_project"));
    assert_eq!(PreconditionReason::from_wire("no_project"), Some(PreconditionReason::NoProject));
}

/// AC-2 (error path): renaming `conflict` to `head_conflict` fails, naming `conflict`.
#[test]
fn ac2_renamed_code_fails_naming_it() {
    let v1 = parse_catalog(&read(&format!("{FIXTURE_DIR}/bus-errors.v1.json"))).unwrap();
    let mut branch = current_catalog();
    let reasons = branch.remove("conflict").unwrap();
    branch.insert("head_conflict".to_string(), reasons);

    let removed = check_compatible(&v1, &branch).unwrap_err();
    assert_eq!(removed, vec![Removal::Code("conflict".to_string())]);
    assert!(removed[0].to_string().contains("`conflict`"), "{}", removed[0]);
}

/// REQ-003: renaming or dropping a reason fails too; additions pass.
#[test]
fn reason_removal_fails_and_additions_pass() {
    let v1 = parse_catalog(&read(&format!("{FIXTURE_DIR}/bus-errors.v1.json"))).unwrap();

    let mut branch = current_catalog();
    let policy = branch.get_mut("policy").unwrap();
    assert!(policy.remove("outside_root"));
    policy.insert("root_escape".to_string());
    branch.get_mut("validation").unwrap().remove("schema");
    let removed = check_compatible(&v1, &branch).unwrap_err();
    assert_eq!(
        removed,
        vec![
            Removal::Reason { code: "policy".into(), reason: "outside_root".into() },
            Removal::Reason { code: "validation".into(), reason: "schema".into() },
        ]
    );

    let mut grown = current_catalog();
    grown.insert("brand_new".to_string(), ["x".to_string()].into_iter().collect());
    grown.get_mut("conflict").unwrap().insert("another".to_string());
    assert_eq!(check_compatible(&v1, &grown), Ok(()));
}

#[test]
fn parse_catalog_rejects_bad_input() {
    let cases: [(&[u8], &str); 6] = [
        (br#"[]"#, "bad_shape"),
        (br#"{"codes":{},"schema_version":2}"#, "schema_version_unsupported"),
        (br#"{"codes":{"a":"b"},"schema_version":1}"#, "bad_shape"),
        (br#"{"codes":{"a":["b","b"]},"schema_version":1}"#, "bad_shape"),
        (br#"{"codes":{},"extra":1,"schema_version":1}"#, "bad_shape"),
        (br#"{"codes":{},"codes":{},"schema_version":1}"#, "duplicate_key"),
    ];
    for (bytes, code) in cases {
        assert_eq!(parse_catalog(bytes).unwrap_err().code(), code, "{}", String::from_utf8_lossy(bytes));
    }
}

// ------------------------------------------------------------------ AC-3

/// A JSON Schema checker for exactly the keywords `bus-error.schema.json` uses:
/// `type`, `required`, `additionalProperties: false`, `properties`, `enum`, `const`,
/// `maxLength` and `oneOf`. Any other keyword fails the test so the checker never
/// silently ignores part of the schema.
fn validates(schema: &CValue, v: &CValue) -> bool {
    let CValue::Obj(s) = schema else { panic!("schema is not an object") };
    for (k, kw) in s {
        let ok = match k.as_str() {
            "$schema" | "$id" | "title" => true,
            "type" => match (kw, v) {
                (CValue::Str(t), CValue::Obj(_)) => t == "object",
                (CValue::Str(t), CValue::Str(_)) => t == "string",
                _ => false,
            },
            "required" => {
                let CValue::Arr(req) = kw else { panic!("required") };
                match v {
                    CValue::Obj(o) => req.iter().all(|r| matches!(r, CValue::Str(r) if o.contains_key(r))),
                    _ => true,
                }
            }
            "additionalProperties" => {
                assert_eq!(kw, &CValue::Bool(false));
                let Some(CValue::Obj(props)) = s.get("properties") else { panic!("properties") };
                match v {
                    CValue::Obj(o) => o.keys().all(|k| props.contains_key(k)),
                    _ => true,
                }
            }
            "properties" => {
                let CValue::Obj(props) = kw else { panic!("properties") };
                match v {
                    CValue::Obj(o) => props.iter().all(|(k, sub)| match o.get(k) {
                        None => true,
                        Some(x) => validates(sub, x),
                    }),
                    _ => true,
                }
            }
            "enum" => {
                let CValue::Arr(items) = kw else { panic!("enum") };
                items.contains(v)
            }
            "const" => kw == v,
            "maxLength" => {
                let CValue::Num(n) = kw else { panic!("maxLength") };
                match v {
                    CValue::Str(t) => (t.chars().count() as f64) <= *n,
                    _ => true,
                }
            }
            "oneOf" => {
                let CValue::Arr(subs) = kw else { panic!("oneOf") };
                subs.iter().filter(|sub| validates(sub, v)).count() == 1
            }
            other => panic!("schema keyword {other} not supported by this checker"),
        };
        if !ok {
            return false;
        }
    }
    true
}

/// AC-3: every code, with every reason, serialises to JSON that validates against the
/// committed `schema/bus-error.schema.json`.
#[test]
fn ac3_every_error_validates_against_schema() {
    let schema = parse(&read("schema/bus-error.schema.json")).unwrap();
    let long = "é".repeat(MAX_DETAIL_CHARS + 50);
    let mut n = 0;
    for code in Code::ALL {
        for reason in code.reasons() {
            for detail in ["", "plain text", long.as_str()] {
                let e = BusError::from_wire(code.as_str(), reason, detail).unwrap();
                assert_eq!(e.code(), *code);
                assert_eq!(e.reason(), reason);
                let json = e.to_json().unwrap();
                let v = parse(&json).unwrap();
                assert!(validates(&schema, &v), "{}", String::from_utf8_lossy(&json));
                let CValue::Obj(o) = &v else { panic!() };
                assert_eq!(o.len(), 3, "exactly code, reason, detail (REQ-004)");
                n += 1;
            }
        }
    }
    assert!(n >= 12 * 3);

    // The checker is not vacuous: these must fail.
    let bad = [
        r#"{"code":"conflict","detail":"","reason":"schema"}"#,
        r#"{"code":"head_conflict","detail":"","reason":"head_moved"}"#,
        r#"{"code":"conflict","reason":"head_moved"}"#,
        r#"{"code":"conflict","detail":"","extra":1,"reason":"head_moved"}"#,
    ];
    for b in bad {
        assert!(!validates(&schema, &parse(b.as_bytes()).unwrap()), "{b}");
    }
    let detail = "x".repeat(MAX_DETAIL_CHARS + 1);
    let too_long = format!(r#"{{"code":"conflict","detail":"{detail}","reason":"head_moved"}}"#);
    assert!(!validates(&schema, &parse(too_long.as_bytes()).unwrap()));
}

#[test]
fn detail_is_bounded_untrusted_text() {
    assert_eq!(TRUNCATION_MARKER, "\u{2026}[truncated]");
    let d = Detail::new(&"ab".repeat(MAX_DETAIL_CHARS));
    assert_eq!(d.as_untrusted_str().chars().count(), MAX_DETAIL_CHARS);
    assert!(d.as_untrusted_str().ends_with(TRUNCATION_MARKER));
    assert!(d.as_untrusted_str().starts_with("abab"));
    let d = Detail::new(&"€".repeat(MAX_DETAIL_CHARS + 1));
    assert_eq!(d.as_untrusted_str().chars().count(), MAX_DETAIL_CHARS);
    let keep = MAX_DETAIL_CHARS - TRUNCATION_MARKER.chars().count();
    assert_eq!(d.as_untrusted_str(), format!("{}{TRUNCATION_MARKER}", "€".repeat(keep)));
    // Exactly at the limit: kept whole, no marker.
    let exact = "é".repeat(MAX_DETAIL_CHARS);
    assert_eq!(Detail::new(&exact).as_untrusted_str(), exact);
    assert_eq!(Detail::new("short").as_untrusted_str(), "short");
    assert_eq!(Detail::new("short").as_untrusted(), &Untrusted::new("short".to_string()));
    assert_eq!(Untrusted::new(7_u32).into_untrusted(), 7);
    assert_eq!(Detail::empty().as_untrusted_str(), "");

    // Detail text that looks like JSON stays an opaque string.
    let e = BusError::Validation(ValidationReason::Schema, Detail::new(r#"{"code":"internal"}"#));
    assert_eq!(
        String::from_utf8(e.to_json().unwrap()).unwrap(),
        r#"{"code":"validation","detail":"{\"code\":\"internal\"}","reason":"schema"}"#
    );
    // Display leaves the untrusted detail out.
    assert_eq!(e.to_string(), "validation/schema");
}

#[test]
fn from_wire_rejects_unknown_and_mismatched() {
    assert!(BusError::from_wire("head_conflict", "head_moved", "").is_none());
    assert!(BusError::from_wire("conflict", "schema", "").is_none());
    assert_eq!(
        BusError::from_wire("conflict", "head_moved", "d"),
        Some(BusError::Conflict(ConflictReason::HeadMoved, Detail::new("d")))
    );
}

#[test]
fn reasons_are_unique_per_code() {
    for c in Code::ALL {
        let mut r = c.reasons();
        let n = r.len();
        r.sort_unstable();
        r.dedup();
        assert_eq!(r.len(), n, "duplicate reason in {c}");
    }
    // `fid_bus::err` is the same module.
    assert_eq!(fid_bus::err::Code::ALL.len(), 12);
}
