//! `UNC.RDL.LINT` AC-3 and AC-4: the denylist that `fid-rdl` makes, in the whole lint. If the lint
//! stopped finding a planted reference value, this test would fail, and with it CI.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_rdl::denylist::denylist;
use fid_rdl::RdlDataset;
use std::path::PathBuf;
use std::process::Command;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/rdl/lint")
}

/// The exit code of `check` on a crate of the fixtures, and its report.
fn check(krate: &str) -> (Option<i32>, String) {
    let base = std::env::temp_dir().join(format!("fid-rdl-canary-{}-{krate}", std::process::id()));
    std::fs::create_dir_all(&base).unwrap();
    // The denylist of this build, not the one in the fixtures.
    let records = std::fs::read_dir(fixtures().join("records")).unwrap();
    let records = records.map(|e| RdlDataset::from_json(&std::fs::read(e.unwrap().path()).unwrap()).unwrap());
    let records: Vec<_> = records.collect();
    let (list, out) = (base.join("rdl-denylist.json"), base.join("report.json"));
    std::fs::write(&list, denylist(&records).unwrap()).unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_fid-knp1-lint"))
        .arg("check")
        .arg("--config")
        .arg(fixtures().join(krate).join("knp1-lint.toml"))
        .arg("--denylist")
        .arg(&list)
        .arg("--skip-typed")
        .arg("--out")
        .arg(&out)
        .output()
        .unwrap();
    let report =
        std::fs::read_to_string(&out).unwrap_or_else(|_| panic!("no report: {}", String::from_utf8_lossy(&run.stderr)));
    std::fs::remove_dir_all(base).unwrap();
    (run.status.code(), report)
}

#[test]
fn ac3_the_planted_reference_value_is_found() {
    let (code, report) = check("canary_crate");
    assert_eq!(code, Some(1), "{report}");
    assert_eq!(report.matches("\"rule\":\"KNP1-DATA-").count(), 1, "{report}");
    assert!(report.contains("KNP1-DATA-VALUE") && report.contains("src/lib.rs"), "{report}");
}

#[test]
fn ac4_the_crate_without_it_passes() {
    let (code, report) = check("clean_crate");
    assert_eq!(code, Some(0), "{report}");
}
