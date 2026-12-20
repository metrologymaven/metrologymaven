//! CLI regression tests for MIG.PROJ.PROFILE and MIG.SRC.GATE.
use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
};
fn fixture(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/mig").join(path)
}

fn profiles(dir: &Path, tax: &Path) -> std::io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_fid-xtask"))
        .args(["mig", "profile-check", "--profiles"])
        .arg(dir)
        .arg("--taxonomies")
        .arg(tax)
        .arg("--sources")
        .arg(fixture("src/gate/register.json"))
        .output()
}

#[test]
fn builtin_profile_closure_and_unknown_construct() -> std::io::Result<()> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../fid-mig/data/profiles");
    let tax = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../taxonomies");
    let ok = profiles(&dir, &tax)?;
    assert!(ok.status.success(), "{ok:?}");
    let bad = profiles(&fixture("proj/profile"), &tax)?;
    assert_eq!(bad.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&bad.stdout);
    assert!(stdout.contains("PROFILE-CONSTRUCT") && stdout.contains("point_set.weighted"), "{stdout}");
    Ok(())
}

#[test]
fn undeclared_manifest_import_is_a_build_error() -> std::io::Result<()> {
    let run = |name: &str| {
        Command::new(env!("CARGO_BIN_EXE_fid-xtask"))
            .args(["mig", "sources-gate-check", "--register"])
            .arg(fixture("src/gate/register.json"))
            .arg("--manifest")
            .arg(fixture(name))
            .output()
    };
    assert!(run("src/gate/manifest.json")?.status.success());
    let bad = run("src/gate/manifest-undeclared.json")?;
    assert_eq!(bad.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&bad.stdout).contains("GATE-UNDECLARED migrate.import_form@1"));
    Ok(())
}
