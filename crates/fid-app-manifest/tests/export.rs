//! ECO.APPS.MANIFEST.EXPORT. The golden file and its four raw SHA-256 inputs
//! are computed separately by fixtures/manifest/export/make_fixtures.py.

use fid_canon::{digest_bytes, parse, to_canonical_bytes, CValue};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/manifest/export").join(name)
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> std::io::Result<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("fid-app-export-{}-{id}", std::process::id()));
        fs::create_dir(&root)?;
        Ok(Self(root))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn export(manifests: &Path, out: &Path) -> std::io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_fid-app-manifest"))
        .arg("export-status")
        .arg("--manifests")
        .arg(manifests)
        .arg("--apps")
        .arg(fixture("apps.toml"))
        .arg("--registry-manifest")
        .arg(fixture("registry-manifest.json"))
        .arg("--out")
        .arg(out)
        .output()
}

fn successful_export(manifests: &Path, out: &Path) -> TestResult<Vec<u8>> {
    let result = export(manifests, out)?;
    assert_eq!(result.status.code(), Some(0), "{result:?}");
    Ok(fs::read(out.join("apps-status.json"))?)
}

#[test]
fn ac1_exact_canonical_status_includes_absent_apps_and_only_effective_commands() -> TestResult {
    let tmp = Scratch::new()?;
    let bytes = successful_export(&fixture("manifests"), &tmp.0)?;
    assert_eq!(bytes, fs::read(fixture("apps-status.json"))?);
    assert_eq!(bytes, to_canonical_bytes(&parse(&bytes)?)?);
    assert_eq!(fs::read_dir(&tmp.0)?.count(), 1);
    Ok(())
}

#[test]
fn ac2_forbidden_class_never_creates_or_replaces_the_export() -> TestResult {
    let tmp = Scratch::new()?;
    let dir = tmp.0.join("manifests");
    fs::create_dir(&dir)?;
    fs::copy(fixture("manifests/report.toml"), dir.join("report.toml"))?;
    let inspect = fs::read_to_string(fixture("manifests/inspect.toml"))?;
    fs::write(dir.join("inspect.toml"), inspect.replace(r#""project""#, r#""cmm""#))?;
    let out = tmp.0.join("out");
    fs::create_dir(&out)?;
    let destination = out.join("apps-status.json");
    for previous in [false, true] {
        if previous {
            fs::write(&destination, b"previous export")?;
        }
        let result = export(&dir, &out)?;
        assert_eq!(result.status.code(), Some(1), "{result:?}");
        let findings = String::from_utf8(result.stdout)?;
        assert!(findings.contains("EXPORT-INVALID"), "{findings}");
        assert!(findings.contains("MAN-FORBIDDEN-CLASS cmm.run_program@1 M1"), "{findings}");
        if previous {
            assert_eq!(fs::read(&destination)?, b"previous export");
        } else {
            assert!(!destination.try_exists()?);
        }
        assert_eq!(fs::read_dir(&out)?.count(), usize::from(previous));
    }
    Ok(())
}

#[test]
fn ac2_oversized_manifest_and_other_validation_errors_are_reported_together() -> TestResult {
    let tmp = Scratch::new()?;
    let dir = tmp.0.join("manifests");
    fs::create_dir(&dir)?;
    fs::write(dir.join("inspect.toml"), vec![b' '; fid_app_manifest::MAX_MANIFEST_BYTES + 1])?;
    let report = fs::read_to_string(fixture("manifests/report.toml"))?;
    fs::write(dir.join("report.toml"), report.replace(r#""project""#, r#""cmm""#))?;
    let out = tmp.0.join("out");
    let result = export(&dir, &out)?;
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    assert_eq!(
        String::from_utf8(result.stdout)?.lines().collect::<Vec<_>>(),
        ["EXPORT-INVALID", "MAN-FORBIDDEN-CLASS cmm.run_program@1 M1", "MAN-IO manifest too_large"]
    );
    assert!(!out.join("apps-status.json").try_exists()?);
    Ok(())
}

fn field<'a>(value: &'a CValue, key: &str) -> TestResult<&'a CValue> {
    let CValue::Obj(map) = value else { return Err(format!("expected object for {key}").into()) };
    map.get(key).ok_or_else(|| format!("missing {key}").into())
}

#[test]
fn ac3_header_commits_to_exact_input_bytes() -> TestResult {
    let tmp = Scratch::new()?;
    let doc = parse(&successful_export(&fixture("manifests"), &tmp.0)?)?;
    let inputs = field(field(&doc, "header")?, "inputs")?;
    let manifests = field(inputs, "manifests")?;
    for (parent, key, path) in [
        (inputs, "apps_toml", "apps.toml"),
        (inputs, "registry_manifest", "registry-manifest.json"),
        (manifests, "inspect", "manifests/inspect.toml"),
        (manifests, "report", "manifests/report.toml"),
    ] {
        let digest = digest_bytes(&fs::read(fixture(path))?);
        assert_eq!(field(parent, key)?, &CValue::Str(digest.to_string()), "{path}");
    }
    Ok(())
}

#[test]
fn ac4_reversed_creation_order_and_nested_manifests_are_byte_identical() -> TestResult {
    let tmp = Scratch::new()?;
    let expected = fs::read(fixture("apps-status.json"))?;
    let out = tmp.0.join("out");
    fs::create_dir(&out)?;
    for (name, order) in
        [("forward", ["inspect", "report"]), ("reverse", ["report", "inspect"]), ("nested", ["report", "inspect"])]
    {
        let dir = tmp.0.join(name);
        fs::create_dir(&dir)?;
        for id in order {
            let target = if name == "nested" {
                fs::create_dir(dir.join(id))?;
                dir.join(id).join(if id == "inspect" { "APP.TOML" } else { "app.toml" })
            } else {
                dir.join(format!("{id}.toml"))
            };
            fs::copy(fixture(&format!("manifests/{id}.toml")), target)?;
        }
        fs::write(out.join("apps-status.json"), b"old bytes")?;
        assert_eq!(successful_export(&dir, &out)?, expected, "{name}");
        assert_eq!(fs::read_dir(&out)?.count(), 1);
    }
    Ok(())
}

#[test]
fn non_directory_output_reports_io_without_clobbering_it() -> TestResult {
    let tmp = Scratch::new()?;
    let file = tmp.0.join("file");
    fs::write(&file, b"keep")?;
    let result = export(&fixture("manifests"), &file)?;
    assert_eq!(result.status.code(), Some(2), "{result:?}");
    assert!(String::from_utf8(result.stderr)?.contains("EXPORT-IO"));
    assert_eq!(fs::read(file)?, b"keep");
    Ok(())
}

#[test]
fn flat_and_nested_manifests_share_one_discovery_limit() -> TestResult {
    let tmp = Scratch::new()?;
    let dir = tmp.0.join("manifests");
    let out = tmp.0.join("out");
    fs::create_dir_all(dir.join("nested"))?;
    fs::create_dir(&out)?;
    fs::write(out.join("apps-status.json"), b"previous")?;
    for index in 0..512 {
        fs::write(dir.join(format!("{index}.toml")), b"")?;
    }
    fs::write(dir.join("nested/app.toml"), b"")?;
    let result = export(&dir, &out)?;
    assert_eq!(result.status.code(), Some(1));
    assert!(String::from_utf8(result.stdout)?.contains("EXPORT-INVALID manifests limit_exceeded"));
    assert_eq!(fs::read(out.join("apps-status.json"))?, b"previous");
    Ok(())
}
