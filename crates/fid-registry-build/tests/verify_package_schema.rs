//! `verify.package@1` (TRUST.VERIFY.CLI): its schemas compile for the bus and accept the
//! parameters the MCP tool takes and the reports it gives on real packages; values outside the
//! schema are refused. Here for the reason given in `check_signature_schema.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::error::{BusError, Detail, ValidationReason};
use fid_bus::unit::Normalised;
use fid_bus::validate::{Compiled, Hooks, RefLookup};
use fid_canon::CValue;
use fid_pkg::reader::HandleTable;
use fid_verify::command::{declarations, invoke_mcp, MCP_TOOL};
use std::path::PathBuf;

struct NoHooks;

impl Hooks for NoHooks {
    fn literal(&self, _: &str, _: &CValue) -> Result<Normalised, BusError> {
        Err(BusError::Validation(ValidationReason::UnitMismatch, Detail::new("no quantities here")))
    }
    fn entity(&self, _: &str) -> RefLookup {
        RefLookup::Missing
    }
}

#[test]
fn schemas_compile_and_accept_real_values() {
    let decls = declarations();
    assert_eq!(decls.len(), 1);
    let params = Compiled::compile(&decls[0].def.params_schema).unwrap();
    let result = Compiled::compile(&decls[0].def.result_schema).unwrap();
    let parse = |b: &[u8]| fid_canon::parse(b).unwrap();

    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
    let mut handles = HandleTable::new();
    handles.insert("trust", dir.join("troot/roots/both.json"));
    for (name, package) in [
        ("signed", "pkg/golden/two-signatures.zip"),
        ("unsigned", "pkg/golden/points.zip"),
        ("features", "pkg/golden/features.zip"),
        ("damaged", "pkg/malformed/digest_mismatch/package.zip"),
    ] {
        handles.insert(name, dir.join(package));
        for rest in ["", r#","trust_root":"trust""#, r#","trust_root":"trust","replay":true,"fail_fast":false"#] {
            let p = format!(r#"{{"package":"{name}"{rest}}}"#);
            assert!(params.evaluate(&parse(p.as_bytes()), &NoHooks).is_ok(), "{p}");
            let report = parse(&invoke_mcp(&handles, MCP_TOOL, p.as_bytes()).unwrap());
            if let Err(f) = result.evaluate(&report, &NoHooks) {
                panic!("{p}: {} at {} ({})", f.keyword, f.pointer, f.message);
            }
        }
    }
    for p in [
        "{}",
        r#"{"package":""}"#,
        r#"{"package":"p","rep1":"t"}"#,
        r#"{"package":"p","replay":"yes"}"#,
        r#"{"package":"p","as_of":"now"}"#,
    ] {
        assert!(params.evaluate(&parse(p.as_bytes()), &NoHooks).is_err(), "{p}");
    }
}

/// The same for `verify.list_files@1` (TRUST.VERIFY.MCP).
#[test]
fn the_list_of_files_fits_its_schema() {
    use fid_verify::mcp::{list, roots::Roots};
    let def = list::declarations().remove(0).def;
    let params = Compiled::compile(&def.params_schema).unwrap();
    let result = Compiled::compile(&def.result_schema).unwrap();
    let golden = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/pkg/golden");
    let after = r#"{"after":"root:0/points.zip"}"#;
    params.evaluate(&fid_canon::parse(after.as_bytes()).unwrap(), &NoHooks).map_err(|f| f.message).unwrap();
    assert!(params.evaluate(&fid_canon::parse(br#"{"root":"/"}"#).unwrap(), &NoHooks).is_err());
    let files = list::list_files(&Roots::open(&[golden]).unwrap(), list::ListParams::default()).unwrap();
    result.evaluate(&fid_canon::parse(&files.to_canonical_bytes()).unwrap(), &NoHooks).map_err(|f| f.message).unwrap();
}

/// The same for `verify.replay@1` (TRUST.REPLAY.RUN).
#[test]
fn the_replay_fits_its_schema() {
    use fid_verify::replay;
    let def = replay::declarations().remove(0).def;
    let params = Compiled::compile(&def.params_schema).unwrap();
    let result = Compiled::compile(&def.result_schema).unwrap();
    let parse = |b: &[u8]| fid_canon::parse(b).unwrap();
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/replay/run");
    let mut handles = HandleTable::new();
    for name in ["points", "no-kernel", "claims", "limits", "trap"] {
        handles.insert(name, dir.join(format!("{name}.zip")));
        let p = format!(r#"{{"memory_limit":"512MiB","package":"{name}","time_budget":"90s"}}"#);
        params.evaluate(&parse(p.as_bytes()), &NoHooks).map_err(|f| f.message).unwrap();
        let report = parse(&replay::invoke_mcp(&handles, replay::MCP_TOOL, p.as_bytes()).unwrap());
        result.evaluate(&report, &NoHooks).map_err(|f| format!("{name}: {} {}", f.pointer, f.message)).unwrap();
    }
    for p in ["{}", r#"{"package":"p","time_budget":"90"}"#, r#"{"package":"p","memory_limit":"0KiB"}"#] {
        assert!(params.evaluate(&parse(p.as_bytes()), &NoHooks).is_err(), "{p}");
    }
}
