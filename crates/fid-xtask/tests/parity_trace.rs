//! Trace the miniature spec tree through the real repository command.

use fid_canon::{digest_bytes, parse, CValue};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/parity").join(name)
}

fn trace(manifest: &str, report: &str) -> io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_fid-xtask"))
        .args(["parity", "trace", "--tree"])
        .arg(fixture("tree"))
        .arg("--manifest")
        .arg(fixture(manifest))
        .arg("--tests")
        .arg(fixture(report))
        .args(["--revision", "fixture-v1", "--json"])
        .output()
}

fn document(bytes: &[u8]) -> TestResult<std::collections::BTreeMap<String, CValue>> {
    let CValue::Obj(obj) = parse(bytes)? else { return Err("expected JSON object".into()) };
    Ok(obj)
}

fn check_row(row: &CValue, id: &str, state: &str, reason: Option<&str>) -> TestResult {
    let CValue::Obj(row) = row else { return Err("expected seed object".into()) };
    assert_eq!(row.get("id"), Some(&CValue::Str(id.into())));
    assert_eq!(row.get("state"), Some(&CValue::Str(state.into())));
    assert_eq!(row.get("reason"), reason.map(|s| CValue::Str(s.into())).as_ref());
    Ok(())
}

#[test]
fn ac1_and_ac4_all_states_exact_digests_and_repeatable_golden() -> TestResult {
    let run = trace("manifest.json", "report-pass.json")?;
    assert!(run.status.success(), "{run:?}");
    assert_eq!(run.stdout, trace("manifest.json", "report-pass.json")?.stdout);
    assert_eq!(run.stdout, fs::read(fixture("trace.json"))?);
    let root = document(&run.stdout)?;
    let Some(CValue::Obj(inputs)) = root.get("inputs") else { return Err("missing inputs".into()) };
    assert_eq!(inputs.get("revision"), Some(&CValue::Str("fixture-v1".into())));
    for (key, file) in [("manifest_sha256", "manifest.json"), ("tests_sha256", "report-pass.json")] {
        let sha = digest_bytes(&fs::read(fixture(file))?).to_string();
        assert_eq!(inputs.get(key), Some(&CValue::Str(sha)));
    }
    let Some(CValue::Arr(seeds)) = root.get("seeds") else { return Err("missing seeds".into()) };
    let [a1, a2, b1, b2] = seeds.as_slice() else { return Err("expected four seeds".into()) };
    check_row(a1, "X.A.01", "live", None)?;
    check_row(a2, "X.A.02", "not-live", Some("AC-FAIL"))?;
    check_row(b1, "X.B.01", "not-live", Some("NO-LEAF"))?;
    check_row(b2, "X.B.02", "out-of-scope", None)
}

#[test]
fn ac2_and_ac3_missing_command_and_unreported_criterion() -> TestResult {
    for (manifest, report, reason) in [
        ("manifest-missing.json", "report-pass.json", "NO-COMMAND"),
        ("manifest.json", "report-partial.json", "AC-MISSING"),
    ] {
        let run = trace(manifest, report)?;
        assert!(run.status.success(), "{run:?}");
        let root = document(&run.stdout)?;
        let Some(CValue::Arr(seeds)) = root.get("seeds") else { return Err("missing seeds".into()) };
        let first = seeds.first().ok_or("missing first seed")?;
        check_row(first, "X.A.01", "not-live", Some(reason))?;
        let CValue::Obj(row) = first else { return Err("expected seed object".into()) };
        assert_eq!(row.get("commands"), Some(&CValue::Arr(vec![CValue::Str("a.run_one@1".into())])));
    }
    Ok(())
}

#[test]
fn ac5_bad_json_exits_one_without_output() -> TestResult {
    let run = trace("tree/seeds/x.md", "report-pass.json")?;
    assert_eq!(run.status.code(), Some(1));
    assert!(run.stdout.is_empty());
    assert!(String::from_utf8_lossy(&run.stderr).contains("TRACE-INPUT"));
    Ok(())
}
