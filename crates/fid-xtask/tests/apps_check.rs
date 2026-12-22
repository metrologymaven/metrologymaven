//! ECO.APPS.LIST. Exercise the real CLI with synthetic maintainer handles and RFC records.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/apps").join(name)
}

fn run(list: &Path, base: Option<&Path>) -> io::Result<Output> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fid-xtask"));
    cmd.arg("apps-check").arg("--list").arg(list);
    if let Some(base) = base {
        cmd.arg("--base").arg(base).arg("--records").arg(fixture("records"));
    }
    cmd.output()
}

fn check(result: &Output, code: i32, stdout: &str) {
    assert_eq!(result.status.code(), Some(code), "{result:?}");
    assert_eq!(String::from_utf8_lossy(&result.stdout), stdout, "{result:?}");
}

#[test]
fn ac1_to_ac6_exit_findings_and_repeatability() -> io::Result<()> {
    let valid = fixture("valid.toml");
    for (name, base, code, expected) in [
        ("valid.toml", None, 0, ""),
        ("dup-id.toml", None, 1, "APPS-DUP inspect\n"),
        ("reused.toml", None, 1, "APPS-RETIRED inspect\n"),
        ("added-no-rfc.toml", Some(valid.as_path()), 1, "APPS-NO-RFC gauge\n"),
        ("added-rfc-3day.toml", Some(valid.as_path()), 1, "APPS-RFC-PERIOD gauge\n"),
        ("added-rfc-ok.toml", Some(valid.as_path()), 0, ""),
        ("vacant.toml", None, 0, "warn APPS-VACANT network\nwarn APPS-VACANT probe\n"),
    ] {
        let first = run(&fixture(name), base)?;
        check(&first, code, expected);
        let second = run(&fixture(name), base)?;
        assert_eq!(second.status, first.status, "{name}");
        assert_eq!(second.stdout, first.stdout, "{name}");
        assert_eq!(second.stderr, first.stderr, "{name}");
    }
    Ok(())
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> io::Result<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("fid-apps-check-{}-{n}", std::process::id()));
        fs::create_dir(&dir)?;
        Ok(Self(dir))
    }

    fn head(&self, bytes: impl AsRef<[u8]>, base: Option<&Path>) -> io::Result<Output> {
        let path = self.0.join("head.toml");
        fs::write(&path, bytes)?;
        run(&path, base)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn removal_needs_matching_retirement_and_an_accepted_seven_day_record() -> io::Result<()> {
    let dir = Scratch::new()?;
    let base = fixture("valid.toml");
    let valid = fs::read_to_string(&base)?;
    let (removed, _) = valid.rsplit_once("[[app]]").ok_or(io::ErrorKind::InvalidData)?;
    check(&dir.head(removed, Some(&base))?, 1, "APPS-NO-RFC report\n");
    for (id, record, code, expected) in [
        ("other", "RFC-002", 1, "APPS-NO-RFC report\n"),
        ("report", "RFC-001", 1, "APPS-RFC-PERIOD report\n"),
        ("report", "RFC-003", 1, "APPS-RFC-STATUS report\n"),
        ("report", "RFC-002", 0, ""),
    ] {
        let head = format!("{removed}[[retired]]\nid = \"{id}\"\nretired_in = \"0.2.0\"\nrfc = \"{record}\"\n");
        check(&dir.head(head, Some(&base))?, code, expected);
    }
    Ok(())
}

#[test]
fn additions_cannot_borrow_the_original_decision_or_use_a_record_path() -> io::Result<()> {
    let dir = Scratch::new()?;
    let base = fixture("valid.toml");
    let added = fs::read_to_string(fixture("added-rfc-ok.toml"))?;
    // The traversal would resolve to the real seven-day record if joined as a path.
    for link in [r#"rfc = "../records/RFC-002""#, r#"rfc = '..\records\RFC-002'"#, r#"decision = "D-004""#] {
        let head = added.replace(r#"rfc = "RFC-002""#, link);
        let out = dir.head(head, Some(&base))?;
        assert_eq!(out.status.code(), Some(1), "{link}: {out:?}");
        assert!(String::from_utf8_lossy(&out.stdout).contains("APPS-"), "{out:?}");
    }
    let proposed = added.replace("RFC-002", "RFC-003");
    check(&dir.head(proposed, Some(&base))?, 1, "APPS-RFC-STATUS gauge\n");
    Ok(())
}

#[test]
fn schema_rejects_invalid_fields_and_counts_characters_not_bytes() -> io::Result<()> {
    let dir = Scratch::new()?;
    let valid = fs::read_to_string(fixture("valid.toml"))?;
    let job = "Scan-to-CAD inspection";
    check(&dir.head(valid.replace(job, &"µ".repeat(120)), None)?, 0, "");
    for head in [
        valid.replace(r#"id = "inspect""#, r#"id = "a""#),
        valid.replace(r#"id = "inspect""#, r#"id = "A_b""#),
        valid.replace(r#"id = "inspect""#, r#"id = "abcdef01234567890""#),
        valid.replace(job, &"µ".repeat(121)),
        valid.replace(job, r#"two\nlines"#),
        valid.replace("fixture-inspect", "two handles"),
        valid.replace("P1b", "P9"),
        valid.replace("phase = \"P1b\"", "phase = \"P1b\"\nstatus = \"alpha\""),
        "[[app]".to_owned(),
        "app = []".to_owned(),
    ] {
        let out = dir.head(head, None)?;
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert!(String::from_utf8_lossy(&out.stdout).contains("APPS-SCHEMA"), "{out:?}");
    }
    Ok(())
}

#[test]
fn input_size_limit_applies_to_both_head_and_base() -> io::Result<()> {
    let dir = Scratch::new()?;
    let mut bytes = fs::read(fixture("valid.toml"))?;
    bytes.resize(64 * 1024, b' ');
    check(&dir.head(&bytes, None)?, 0, "");
    bytes.push(b' ');
    let head = dir.head(&bytes, None)?;
    let base = run(&fixture("valid.toml"), Some(&dir.0.join("head.toml")))?;
    let missing = run(&dir.0.join("missing.toml"), None)?;
    for result in [head, base, missing] {
        assert_eq!(result.status.code(), Some(1), "{result:?}");
        assert!(String::from_utf8_lossy(&result.stdout).contains("APPS-"), "{result:?}");
    }
    Ok(())
}

#[test]
fn diagnostics_sort_by_code_then_id_across_errors_and_warnings() -> io::Result<()> {
    let dir = Scratch::new()?;
    let head = fs::read_to_string(fixture("dup-id.toml"))?
        .replace("fixture-probe", "vacant")
        .replace("fixture-network", "vacant");
    check(&dir.head(head, None)?, 1, "APPS-DUP inspect\nwarn APPS-VACANT network\nwarn APPS-VACANT probe\n");
    Ok(())
}
