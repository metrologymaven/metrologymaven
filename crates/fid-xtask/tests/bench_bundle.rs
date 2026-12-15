//! ECO.DATA.BENCH.BUNDLE through the public runner and parity drift entry points.

use fid_canon::{digest_bytes, parse, to_canonical_bytes, CValue};
use fid_xtask::bench::BenchRecord;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
const REV: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OTHER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const BUNDLE: &str = "release-numbers.json";

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/bundle")
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> TestResult<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        // macOS may expose the system temp directory through /var or /tmp aliases.
        let dir = std::env::temp_dir().canonicalize()?.join(format!("fid-bench-bundle-{}-{n}", std::process::id()));
        fs::create_dir(&dir)?;
        Ok(Self(dir))
    }

    fn inputs(&self) -> TestResult<PathBuf> {
        let dir = self.0.join("inputs");
        for subdir in [format!("history/{REV}/min-2026"), format!("history/{OTHER}/min-2026"), "fidelity".into()] {
            let dest = dir.join(&subdir);
            fs::create_dir_all(&dest)?;
            for entry in fs::read_dir(fixture().join(subdir))? {
                let file = entry?;
                fs::copy(file.path(), dest.join(file.file_name()))?;
            }
        }
        Ok(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn generate(inputs: &Path, out: &Path, revision: &str) -> TestResult<Output> {
    Ok(Command::new(env!("CARGO_BIN_EXE_fid-xtask"))
        .args(["bench", "bundle", "--release", "v0.2.0", "--revision", revision, "--history"])
        .arg(inputs.join("history"))
        .arg("--fidelity")
        .arg(inputs.join("fidelity"))
        .arg("--out")
        .arg(out)
        .output()?)
}

fn drift(out: &Path, inputs: &Path) -> TestResult<Output> {
    Ok(Command::new(env!("CARGO_BIN_EXE_fid-xtask"))
        .args(["parity", "drift", "--report"])
        .arg(out)
        .arg("--inputs")
        .arg(inputs)
        .output()?)
}

fn success(run: &Output) {
    assert!(run.status.success(), "{run:?}");
}

fn error(run: &Output, code: &str) {
    assert_eq!(run.status.code(), Some(1), "{run:?}");
    assert!(String::from_utf8_lossy(&run.stderr).contains(code), "expected {code} in {run:?}");
}

#[test]
fn ac1_ac5_golden_copies_payloads_and_hashes_every_input() -> TestResult {
    let tmp = Scratch::new()?;
    let src = fixture();
    success(&generate(&src, &tmp.0, REV)?);
    let bytes = fs::read(tmp.0.join(BUNDLE))?;
    assert_eq!(bytes, fs::read(src.join("release-numbers.golden.json"))?);
    let root = parse(&bytes)?;
    let mut canonical = to_canonical_bytes(&root)?;
    canonical.push(b'\n');
    assert_eq!(canonical, bytes);

    let CValue::Obj(doc) = root else { return Err("missing bundle".into()) };
    let Some(CValue::Obj(header)) = doc.get("header") else { return Err("missing header".into()) };
    let Some(CValue::Obj(index)) = header.get("inputs") else { return Err("missing inputs".into()) };
    assert_eq!(index.len(), 6);
    assert!(index.contains_key(&format!("history/{OTHER}/min-2026/bench.load.json")));
    for (path, digest) in index {
        let source = fs::read(src.join(path))?;
        assert_eq!(digest, &CValue::Str(digest_bytes(&source).to_string()), "{path}");
    }
    let mut skipped = 0;
    for (name, field, count) in [("benchmarks", "record", 3), ("fidelity", "report", 2)] {
        let Some(CValue::Arr(rows)) = doc.get(name) else { return Err(name.into()) };
        assert_eq!(rows.len(), count);
        let mut paths = Vec::new();
        for row in rows {
            let CValue::Obj(row) = row else { return Err("invalid entry".into()) };
            let Some(CValue::Str(path)) = row.get("path") else { return Err("missing path".into()) };
            paths.push(path);
            let source = fs::read(src.join(path))?;
            assert_eq!(row.get("sha256"), index.get(path));
            assert_eq!(row.get(field), Some(&parse(&source)?));
            if field == "record" {
                let record = BenchRecord::from_json(&source)?;
                assert_eq!(record.to_canonical_bytes()?, source);
                assert_eq!(record.revision, REV);
                if record.status == "not-run" {
                    skipped += 1;
                    assert_eq!(record.reason.as_deref(), Some("NOT-IN-CATALOGUE"));
                } else {
                    assert_eq!(record.results.len(), 3);
                }
            }
        }
        assert!(paths.windows(2).all(|pair| pair[0] < pair[1]));
    }
    assert_eq!(skipped, 1);
    success(&generate(&tmp.inputs()?, &tmp.0, REV)?);
    assert_eq!(fs::read(tmp.0.join(BUNDLE))?, bytes, "absolute paths must not affect the output");
    Ok(())
}

#[test]
fn uppercase_hash_selects_the_same_records_without_rewriting_sources() -> TestResult {
    let tmp = Scratch::new()?;
    let src = tmp.inputs()?;
    let upper = REV.to_ascii_uppercase();
    success(&generate(&src, &tmp.0, &upper)?);
    assert_eq!(fs::read(tmp.0.join(BUNDLE))?, fs::read(fixture().join("release-numbers.golden.json"))?);
    success(&drift(&tmp.0, &src)?);

    let path = src.join(format!("history/{REV}/min-2026/bench.fit.json"));
    let changed = fs::read_to_string(&path)?.replace(REV, &upper);
    fs::write(&path, &changed)?;
    success(&generate(&src, &tmp.0, REV)?);
    let CValue::Obj(doc) = parse(&fs::read(tmp.0.join(BUNDLE))?)? else { return Err("missing bundle".into()) };
    let Some(CValue::Arr(rows)) = doc.get("benchmarks") else { return Err("missing records".into()) };
    assert_eq!(rows.len(), 3);
    let original = parse(changed.as_bytes())?;
    assert!(rows.iter().any(|row| matches!(row, CValue::Obj(o) if o.get("record") == Some(&original))));
    success(&drift(&tmp.0, &src)?);
    Ok(())
}

#[test]
fn ac2_empty_revision_still_publishes_fidelity_and_a_note() -> TestResult {
    let tmp = Scratch::new()?;
    success(&generate(&fixture(), &tmp.0, &"c".repeat(40))?);
    let CValue::Obj(doc) = parse(&fs::read(tmp.0.join(BUNDLE))?)? else { return Err("missing bundle".into()) };
    assert_eq!(doc.get("benchmarks"), Some(&CValue::Arr(Vec::new())));
    assert_eq!(doc.get("notes"), Some(&parse(br#"["no-benchmark-records"]"#)?));
    assert!(matches!(doc.get("fidelity"), Some(CValue::Arr(reports)) if reports.len() == 2));
    success(&drift(&tmp.0, &fixture())?);
    Ok(())
}

#[test]
fn ac3_bad_inputs_name_the_file_and_leave_no_partial_output() -> TestResult {
    let tmp = Scratch::new()?;
    let src = tmp.inputs()?;
    let out = tmp.0.join("out");
    fs::create_dir(&out)?;
    for (file, invalid) in [
        (format!("history/{REV}/min-2026/bench.fit.json"), "{"),
        (format!("history/{OTHER}/min-2026/bench.load.json"), r#"{"schema":2}"#),
        ("fidelity/mesh.ply.json".into(), r#"{"schema_version":2}"#),
        ("fidelity/mesh.stl.json".into(), r#"{"schema_version":1,"schema":2}"#),
    ] {
        let path = src.join(&file);
        fs::write(&path, invalid)?;
        let run = generate(&src, &out, REV)?;
        error(&run, "BUNDLE-INPUT");
        assert!(String::from_utf8_lossy(&run.stderr).contains(&file), "{run:?}");
        assert!(fs::read_dir(&out)?.next().is_none());
        fs::copy(fixture().join(&file), &path)?;
    }
    fs::write(out.join(BUNDLE), "previous bundle")?;
    fs::write(src.join("fidelity/mesh.stl.json"), b"{")?;
    error(&generate(&src, &out, REV)?, "BUNDLE-INPUT");
    assert_eq!(fs::read(out.join(BUNDLE))?, b"previous bundle");
    Ok(())
}

#[test]
fn ac4_drift_detects_a_single_edited_measurement_without_rewriting_the_bundle() -> TestResult {
    let tmp = Scratch::new()?;
    success(&generate(&fixture(), &tmp.0, REV)?);
    success(&drift(&tmp.0, &fixture())?);
    let path = tmp.0.join(BUNDLE);
    let original = fs::read_to_string(&path)?;
    let changed = original.replacen(r#""median":100"#, r#""median":101"#, 1);
    assert_ne!(changed, original);
    fs::write(&path, &changed)?;
    error(&drift(&tmp.0, &fixture())?, "DRIFT-DIFF release-numbers.json:1");
    assert_eq!(fs::read_to_string(&path)?, changed);
    fs::write(&path, b"{}")?;
    error(&drift(&tmp.0, &fixture())?, "DRIFT-HEADER");
    Ok(())
}

#[test]
fn drift_catches_new_removed_and_changed_inputs_even_for_other_revisions() -> TestResult {
    let tmp = Scratch::new()?;
    let src = tmp.inputs()?;
    let out = tmp.0.join("out");
    success(&generate(&src, &out, REV)?);
    let file = src.join(format!("history/{OTHER}/min-2026/bench.load.json"));
    let bytes = fs::read(&file)?;
    fs::write(&file, [bytes.as_slice(), b"\n"].concat())?;
    error(&drift(&out, &src)?, "DRIFT-INPUT");
    fs::remove_file(&file)?;
    error(&drift(&out, &src)?, "DRIFT-INPUT");
    fs::write(&file, &bytes)?;
    success(&drift(&out, &src)?);
    fs::write(file.with_file_name("bench.load-1.json"), &bytes)?;
    error(&drift(&out, &src)?, "DRIFT-INPUT");
    Ok(())
}

#[test]
fn bundle_cannot_overwrite_its_own_inputs() -> TestResult {
    let tmp = Scratch::new()?;
    let src = tmp.inputs()?;
    for dir in ["history", "history/new", "fidelity", "fidelity/new"] {
        let out = src.join(dir);
        error(&generate(&src, &out, REV)?, "BUNDLE-IO");
        assert!(!out.join(BUNDLE).exists());
    }
    Ok(())
}
