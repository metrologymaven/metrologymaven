//! Integration tests for `fid-shell-ci forms-check` (`VIZ.SHELL.PALETTE.FORMS`, `REQ-003`, `AC-1`).

#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_shell::QuantityCatalog;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap().to_path_buf()
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let n = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = base.join(format!("forms-check-{tag}-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn cli_bin() -> &'static str {
    env!("CARGO_BIN_EXE_fid-shell-ci")
}

#[test]
fn forms_check_passes_manifest_200_with_deterministic_canonical_json() {
    let manifest = repo_root().join("fixtures/viz/palette/manifest-200.json");
    let out1 = Command::new(cli_bin())
        .args(["forms-check", "--manifest"])
        .arg(&manifest)
        .arg("--json")
        .output()
        .expect("run forms-check #1");
    assert_eq!(out1.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&out1.stderr));

    let out2 = Command::new(cli_bin())
        .args(["forms-check", "--manifest"])
        .arg(&manifest)
        .arg("--json")
        .output()
        .expect("run forms-check #2");
    assert_eq!(out2.status.code(), Some(0));
    assert_eq!(out1.stdout, out2.stdout, "canonical JSON output must be byte-identical across runs");

    let CValue::Obj(map) = parse(&out1.stdout).expect("parse JSON output") else {
        panic!("expected JSON object");
    };
    assert_eq!(map.get("format"), Some(&CValue::Str("fid.forms.check".to_string())));
    assert_eq!(map.get("passed"), Some(&CValue::Bool(true)));
    assert_eq!(map.get("commands_checked"), Some(&CValue::Num(200.0)));
    assert_eq!(map.get("findings"), Some(&CValue::Arr(Vec::new())));
}

#[test]
fn forms_check_fails_exit_1_on_unsupported_construct_naming_command_pointer_and_construct() {
    let tmp = TempDirGuard::new("unsupported");
    let cat = QuantityCatalog::geo_frame();

    let mut bad_cmd = BTreeMap::new();
    bad_cmd.insert("id".to_string(), CValue::Str("align.bad_schema".to_string()));
    bad_cmd.insert("major".to_string(), CValue::Num(1.0));
    bad_cmd.insert(
        "params_schema".to_string(),
        parse(br##"{"type":"object","properties":{"probe":{"$dynamicRef":"#target"}}}"##).unwrap(),
    );

    let mut root = BTreeMap::new();
    root.insert("commands".to_string(), CValue::Arr(vec![CValue::Obj(bad_cmd)]));
    root.insert("format".to_string(), CValue::Num(1.0));
    root.insert("quantity_catalogue_digest".to_string(), CValue::Str(cat.digest().to_string()));

    let canonical = to_canonical_bytes(&CValue::Obj(root)).unwrap();
    let manifest_path = tmp.path().join("bad-manifest.json");
    fs::write(&manifest_path, &canonical).unwrap();

    let out = Command::new(cli_bin())
        .args(["forms-check", "--manifest"])
        .arg(&manifest_path)
        .arg("--json")
        .output()
        .expect("run forms-check on unsupported schema");
    assert_eq!(
        out.status.code(),
        Some(1),
        "unsupported construct must exit 1; stdout={}",
        String::from_utf8_lossy(&out.stdout)
    );

    let CValue::Obj(map) = parse(&out.stdout).expect("parse failure JSON") else {
        panic!("expected JSON object");
    };
    assert_eq!(map.get("passed"), Some(&CValue::Bool(false)));
    let CValue::Arr(findings) = map.get("findings").expect("findings") else {
        panic!("expected findings array");
    };
    assert_eq!(findings.len(), 1);
    let CValue::Obj(f0) = &findings[0] else {
        panic!("expected finding object");
    };
    assert_eq!(f0.get("command_id"), Some(&CValue::Str("align.bad_schema@1".to_string())));
    assert_eq!(f0.get("pointer"), Some(&CValue::Str("/properties/probe".to_string())));
    assert_eq!(f0.get("construct"), Some(&CValue::Str("$dynamicRef".to_string())));
}

#[test]
fn forms_check_exits_2_on_missing_file_corrupt_manifest_or_bad_args() {
    let tmp = TempDirGuard::new("errors");

    // 1. Missing --manifest argument -> exit 2.
    let no_arg = Command::new(cli_bin()).args(["forms-check"]).output().expect("no arg");
    assert_eq!(no_arg.status.code(), Some(2));

    // 2. Missing manifest file -> exit 2.
    let missing = Command::new(cli_bin())
        .args(["forms-check", "--manifest"])
        .arg(tmp.path().join("does-not-exist.json"))
        .output()
        .expect("missing file");
    assert_eq!(missing.status.code(), Some(2));

    // 3. Non-canonical / corrupt manifest JSON -> exit 2.
    let corrupt_path = tmp.path().join("corrupt.json");
    fs::write(&corrupt_path, b"{ \"format\": 1, \"commands\": [] }").unwrap();
    let corrupt = Command::new(cli_bin())
        .args(["forms-check", "--manifest"])
        .arg(&corrupt_path)
        .output()
        .expect("corrupt manifest");
    assert_eq!(corrupt.status.code(), Some(2));
}

#[test]
fn forms_check_catches_blind_spot_subschema_positions_exit_1() {
    let tmp = TempDirGuard::new("blind-spots");
    let cat = QuantityCatalog::geo_frame();

    let mut cmd_uneval = BTreeMap::new();
    cmd_uneval.insert("id".to_string(), CValue::Str("align.bad_uneval".to_string()));
    cmd_uneval.insert("major".to_string(), CValue::Num(1.0));
    cmd_uneval.insert(
        "params_schema".to_string(),
        parse(
            br##"{
                "type": "object",
                "$defs": { "unused": { "x-bogus": 1 } },
                "propertyNames": { "format": "email" },
                "unevaluatedProperties": { "$dynamicRef": "#x" },
                "properties": {
                    "ok": { "type": "string" }
                }
            }"##,
        )
        .unwrap(),
    );

    let mut root = BTreeMap::new();
    root.insert("commands".to_string(), CValue::Arr(vec![CValue::Obj(cmd_uneval)]));
    root.insert("format".to_string(), CValue::Num(1.0));
    root.insert("quantity_catalogue_digest".to_string(), CValue::Str(cat.digest().to_string()));

    let canonical = to_canonical_bytes(&CValue::Obj(root)).unwrap();
    let manifest_path = tmp.path().join("blind-spot-manifest.json");
    fs::write(&manifest_path, &canonical).unwrap();

    let out = Command::new(cli_bin())
        .args(["forms-check", "--manifest"])
        .arg(&manifest_path)
        .arg("--json")
        .output()
        .expect("run forms-check on blind-spot schema");
    assert_eq!(out.status.code(), Some(1), "stdout={}", String::from_utf8_lossy(&out.stdout));

    let CValue::Obj(map) = parse(&out.stdout).expect("parse JSON") else {
        panic!("expected JSON object");
    };
    assert_eq!(map.get("passed"), Some(&CValue::Bool(false)));
    let CValue::Arr(findings) = map.get("findings").expect("findings") else {
        panic!("expected findings array");
    };
    let pairs: Vec<(String, String)> = findings
        .iter()
        .filter_map(|f| {
            let CValue::Obj(fo) = f else { return None };
            let CValue::Str(p) = fo.get("pointer")? else { return None };
            let CValue::Str(c) = fo.get("construct")? else { return None };
            Some((p.clone(), c.clone()))
        })
        .collect();
    assert!(pairs.contains(&("/$defs/unused".to_string(), "x-bogus".to_string())), "pairs={pairs:?}");
    assert!(pairs.contains(&("/propertyNames".to_string(), "format".to_string())), "pairs={pairs:?}");
    assert!(pairs.contains(&("/unevaluatedProperties".to_string(), "$dynamicRef".to_string())), "pairs={pairs:?}");
}
