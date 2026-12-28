//! ECO.PARITY.GEN and ECO.PARITY.DRIFT through the public repository CLI.

use fid_canon::{digest_bytes, parse, to_canonical_bytes, CValue};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn fixture(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures").join(path)
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> TestResult<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("fid-parity-reports-{}-{n}", std::process::id()));
        fs::create_dir(&dir)?;
        Ok(Self(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn parity(action: &str) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fid-xtask"));
    cmd.args(["parity", action]);
    cmd
}

fn generate(trace: &Path, out: &Path) -> Command {
    let mut cmd = parity("gen");
    cmd.arg("--trace").arg(trace).arg("--out").arg(out);
    cmd
}

fn drift(report: &Path, inputs: &Path) -> TestResult<Output> {
    Ok(parity("drift").arg("--report").arg(report).arg("--inputs").arg(inputs).output()?)
}

fn error(output: &Output, expected: &str) {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(
        message.lines().any(|line| {
            line.split_once(expected).is_some_and(|(_, rest)| !rest.starts_with(|c: char| c.is_ascii_digit()))
        }),
        "missing {expected} in {output:?}"
    );
}

#[test]
fn oversized_markdown_never_produces_a_trace() -> TestResult {
    let temp = Scratch::new()?;
    let out = temp.0.join("reports");
    fs::create_dir(temp.0.join("seeds"))?;
    fs::create_dir(temp.0.join("spec"))?;
    let file = temp.0.join("seeds/large.md");
    fs::write(&file, "| X.A.01 | feature |\n")?;
    fs::OpenOptions::new().write(true).open(file)?.set_len(1024 * 1024 + 1)?;
    let result = parity("trace")
        .arg("--tree")
        .arg(&temp.0)
        .arg("--manifest")
        .arg(fixture("parity/manifest.json"))
        .arg("--tests")
        .arg(fixture("parity/report-pass.json"))
        .args(["--revision", "test", "--json", "--out"])
        .arg(&out)
        .output()?;
    error(&result, "TRACE-TREE");
    assert!(result.stdout.is_empty() && !out.exists());
    Ok(())
}

#[test]
fn trace_binds_explicit_test_revision_before_publishing() -> TestResult {
    let temp = Scratch::new()?;
    let tests = temp.0.join("tests.json");
    let out = temp.0.join("reports");
    let mut command = parity("trace");
    command
        .arg("--tree")
        .arg(fixture("parity/tree"))
        .arg("--manifest")
        .arg(fixture("parity/manifest.json"))
        .arg("--tests")
        .arg(&tests)
        .args(["--revision", "fixture-v1", "--json", "--out"])
        .arg(&out);
    let report = fs::read_to_string(fixture("parity/report-pass.json"))?;
    for value in [r#""other-revision""#, "null", "1", r#""fixture-v1""#] {
        fs::write(&tests, report.replacen('{', &format!(r#"{{"revision":{value},"schema":1,"#), 1))?;
        let result = command.output()?;
        if value == r#""fixture-v1""# {
            assert!(result.status.success(), "{result:?}");
            assert_eq!(result.stdout, fs::read(out.join("trace.json"))?);
        } else {
            error(&result, "TRACE-INPUT");
            assert!(result.stdout.is_empty() && !out.exists());
        }
    }
    Ok(())
}

#[test]
fn empty_trace_with_valid_provenance_is_rejected_by_both_generators() -> TestResult {
    let temp = Scratch::new()?;
    let input = temp.0.join("empty.json");
    let out = temp.0.join("reports");
    let CValue::Obj(mut trace) = parse(&fs::read(fixture("parity/trace.json"))?)? else {
        return Err("expected a trace".into());
    };
    trace.insert("seeds".into(), CValue::Arr(Vec::new()));
    fs::write(&input, to_canonical_bytes(&CValue::Obj(trace))?)?;
    error(&generate(&input, &out).output()?, "PARITY-TRACE");
    let status = parity("status")
        .arg("--trace")
        .arg(&input)
        .arg("--apps-status")
        .arg(fixture("status/apps-status.json"))
        .arg("--scope-map")
        .arg(fixture("status/status-scope.toml"))
        .arg("--out")
        .arg(&out)
        .output()?;
    error(&status, "STATUS-INPUT");
    assert!(!out.exists());
    Ok(())
}

fn totals(row: &CValue, expected: [usize; 4]) -> TestResult {
    let CValue::Obj(fields) = row else { return Err("expected a report row".into()) };
    for (key, value) in ["live", "in_scope", "out_of_scope", "pct"].into_iter().zip(expected) {
        assert_eq!(to_canonical_bytes(fields.get(key).ok_or(key)?)?, value.to_string().as_bytes(), "{key}");
    }
    Ok(())
}

#[test]
fn gen_ac1_to_ac5_totals_provenance_and_release_bytes() -> TestResult {
    let temp = Scratch::new()?;
    let trace = fixture("parity/trace.json");
    let direct = generate(&trace, &temp.0).output()?;
    assert!(direct.status.success(), "{direct:?}");
    let release = generate(&trace, &temp.0).args(["--release", "v0.1.0"]).output()?;
    assert!(release.status.success(), "{release:?}");

    for ext in ["json", "md"] {
        let name = format!("parity.{ext}");
        let bytes = fs::read(temp.0.join(&name))?;
        assert_eq!(bytes, fs::read(fixture(&format!("parity/parity.golden.{ext}")))?);
        let tagged = fs::read_to_string(temp.0.join("v0.1.0").join(name))?;
        assert!(tagged.lines().next().is_some_and(|line| line.contains(r#""release":"v0.1.0""#)));
        if ext == "json" {
            let CValue::Obj(tagged) = parse(tagged.as_bytes())? else { return Err("expected release report".into()) };
            assert_eq!(tagged.get("release"), Some(&CValue::Str("v0.1.0".into())));
        }
        assert!(!bytes.contains(&b'\r'));
        let doc = std::str::from_utf8(&bytes)?;
        assert!(doc.contains("Generated by fid-xtask parity. Do not edit."));
        assert!(doc.contains("fixture-v1"));
        for input in ["manifest.json", "report-pass.json", "trace.json"] {
            let raw = fs::read(fixture("parity").join(input))?;
            assert!(doc.contains(&digest_bytes(&raw).to_string()), "missing digest of {input}");
        }
    }
    let verified = drift(&temp.0.join("v0.1.0"), &fixture("parity"))?;
    assert!(verified.status.success(), "{verified:?}");
    let CValue::Obj(report) = parse(&fs::read(temp.0.join("parity.json"))?)? else {
        return Err("expected a JSON report".into());
    };
    let Some(CValue::Arr(areas)) = report.get("areas") else { return Err("missing areas".into()) };
    let Some(CValue::Arr(files)) = report.get("files") else { return Err("missing files".into()) };
    let [a, b] = areas.as_slice() else { return Err("expected two areas".into()) };
    let [file] = files.as_slice() else { return Err("expected one seed file".into()) };
    totals(file, [1, 3, 1, 33])?;
    totals(a, [1, 2, 0, 50])?;
    totals(b, [0, 1, 1, 0])?;
    for (row, area, seed, reason) in [(a, "X.A", "X.A.02", "AC-FAIL"), (b, "X.B", "X.B.01", "NO-LEAF")] {
        let CValue::Obj(fields) = row else { return Err("expected an area".into()) };
        assert_eq!(fields.get("area"), Some(&CValue::Str(area.into())));
        let not_live = format!(r#"[{{"id":"{seed}","reason":"{reason}"}}]"#);
        assert_eq!(fields.get("not_live"), Some(&parse(not_live.as_bytes())?));
    }
    Ok(())
}

#[test]
fn gen_areas_with_no_in_scope_rows_have_zero_coverage() -> TestResult {
    let temp = Scratch::new()?;
    let CValue::Obj(mut trace) = parse(&fs::read(fixture("parity/trace.json"))?)? else {
        return Err("expected a trace".into());
    };
    let Some(CValue::Arr(rows)) = trace.get_mut("seeds") else { return Err("missing seeds".into()) };
    rows.retain(
        |row| matches!(row, CValue::Obj(m) if matches!(m.get("state"), Some(CValue::Str(s)) if s == "out-of-scope")),
    );
    assert_eq!(rows.len(), 1);
    let input = temp.0.join("excluded.json");
    fs::write(&input, to_canonical_bytes(&CValue::Obj(trace))?)?;
    let result = generate(&input, &temp.0).output()?;
    assert!(result.status.success(), "{result:?}");
    let CValue::Obj(report) = parse(&fs::read(temp.0.join("parity.json"))?)? else {
        return Err("expected a report".into());
    };
    for key in ["areas", "files"] {
        let Some(CValue::Arr(groups)) = report.get(key) else { return Err(key.into()) };
        let [row] = groups.as_slice() else { return Err("expected one group".into()) };
        totals(row, [0, 0, 1, 0])?;
    }
    Ok(())
}

#[test]
fn a_command_on_an_uncovered_row_cannot_hide_an_undeclared_gap() -> TestResult {
    let temp = Scratch::new()?;
    let input = temp.0.join("trace.json");
    let out = temp.0.join("out");
    let raw = fs::read_to_string(fixture("parity/trace.json"))?;
    let tampered = raw.replacen(r#""commands":[]"#, r#""commands":["other.run@1"]"#, 1);
    assert_ne!(raw, tampered);
    fs::write(&input, tampered)?;
    error(&generate(&input, &out).output()?, "PARITY-TRACE");
    let result = parity("status")
        .arg("--trace")
        .arg(&input)
        .arg("--apps-status")
        .arg(fixture("status/apps-status.json"))
        .arg("--scope-map")
        .arg(fixture("status/status-scope.toml"))
        .arg("--out")
        .arg(&out)
        .arg("--strict")
        .output()?;
    error(&result, "STATUS-INPUT");
    assert!(!out.exists());
    Ok(())
}

#[test]
fn gen_ac6_invalid_trace_and_path_like_release_tags_write_nothing() -> TestResult {
    let temp = Scratch::new()?;
    let input = temp.0.join("trace.json");
    let out = temp.0.join("reports");
    fs::create_dir(&out)?;
    for invalid in [r#"{"seeds":[]}"#, r#"{"inputs":{},"seeds":[]}"#, "{"] {
        fs::write(&input, invalid)?;
        error(&generate(&input, &out).output()?, "PARITY-TRACE");
        assert!(fs::read_dir(&out)?.next().is_none());
    }
    for tag in ["../escape", r"..\escape", ".", "..", "one/two"] {
        let result = generate(&fixture("parity/trace.json"), &out).args(["--release", tag]).output()?;
        assert!(!result.status.success(), "{tag}: {result:?}");
        assert!(fs::read_dir(&out)?.next().is_none());
        assert!(!temp.0.join("escape").exists() && !temp.0.join("parity.json").exists());
    }
    Ok(())
}

#[test]
fn drift_ac1_to_ac4_reference_edited_missing_and_headerless_reports() -> TestResult {
    let inputs = fixture("parity");
    let ok = fixture("drift/ok");
    let clean = drift(&ok, &inputs)?;
    assert!(clean.status.success(), "{clean:?}");
    let edited = fixture("drift/edited");
    let original = fs::read_to_string(ok.join("parity.md"))?;
    let changed = fs::read_to_string(edited.join("parity.md"))?;
    let line = original.lines().zip(changed.lines()).position(|(a, b)| a != b).ok_or("no edited line")? + 1;
    error(&drift(&edited, &inputs)?, &format!("DRIFT-DIFF parity.md:{line}"));
    error(&drift(&fixture("drift/missing-input"), &inputs)?, "DRIFT-INPUT");
    error(&drift(&fixture("drift/no-header"), &inputs)?, "DRIFT-HEADER");
    Ok(())
}

#[test]
fn drift_regenerates_both_reports_by_digest_and_flags_every_edited_file() -> TestResult {
    let temp = Scratch::new()?;
    let inputs = temp.0.join("inputs");
    let nested = inputs.join("renamed");
    let report = temp.0.join("reports");
    fs::create_dir_all(&nested)?;
    for (source, name) in [
        ("parity/manifest.json", "registry"),
        ("parity/report-pass.json", "tests"),
        ("parity/trace.json", "trace"),
        ("status/apps-status.json", "apps"),
        ("status/status-scope.toml", "map"),
    ] {
        fs::copy(fixture(source), nested.join(name))?;
    }
    let result = generate(&nested.join("trace"), &report).output()?;
    assert!(result.status.success(), "{result:?}");
    let status = parity("status")
        .arg("--trace")
        .arg(nested.join("trace"))
        .arg("--apps-status")
        .arg(nested.join("apps"))
        .arg("--scope-map")
        .arg(nested.join("map"))
        .arg("--out")
        .arg(&report)
        .output()?;
    assert!(status.status.success(), "{status:?}");
    let clean = drift(&report, &inputs)?;
    assert!(clean.status.success(), "{clean:?}");

    // Unrelated hashes, including STATUS-only keys in a parity header, do
    // not name inputs. The extra field is an edit on line one.
    for (name, field) in [("parity.md", "apps_status_sha256"), ("status.json", "unknown_sha256")] {
        let path = report.join(name);
        let original = fs::read_to_string(&path)?;
        let key = digest_bytes(b"unrelated blob");
        let edited = original.replacen(r#""generated":"#, &format!(r#""{field}":"{key}","generated":"#), 1);
        fs::write(&path, edited)?;
        error(&drift(&report, &inputs)?, &format!("DRIFT-DIFF {name}:1"));
        fs::write(&path, original)?;
    }

    // A parser can ignore trailing whitespace. Provenance must still identify the exact input bytes.
    for name in ["apps", "map", "trace", "registry", "tests"] {
        let path = nested.join(name);
        let bytes = fs::read(&path)?;
        fs::write(&path, [bytes.as_slice(), b"\n"].concat())?;
        error(&drift(&report, &inputs)?, "DRIFT-INPUT");
        fs::write(&path, bytes)?;
    }

    // Extra blank lines preserve parsed JSON and rendered Markdown but change report bytes.
    let mut differences = Vec::new();
    for file in ["parity.md", "status.json"] {
        let path = report.join(file);
        let mut bytes = fs::read(&path)?;
        let line = bytes.iter().filter(|&&b| b == b'\n').count() + 1;
        bytes.extend_from_slice(b"\n\n");
        fs::write(&path, &bytes)?;
        differences.push((path, bytes, format!("DRIFT-DIFF {file}:{line}")));
    }
    let changed = drift(&report, &inputs)?;
    for (path, bytes, expected) in differences {
        error(&changed, &expected);
        assert_eq!(fs::read(path)?, bytes, "the drift check must be read-only");
    }
    Ok(())
}
