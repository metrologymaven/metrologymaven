//! Acceptance criteria of spec node QUAL.SBOM.COMPLETE over `fixtures/qual/sbom/complete/`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_xtask::rel::sbom;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

fn repo(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(name)
}

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Temp {
        // Tests run side by side and check the same cases.
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("fid-sbom-complete-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Temp(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Exit code, standard error and the report.
fn check(inputs: &Path, name: &str) -> (i32, String, Option<String>) {
    let out = Temp::new(name);
    let policy = repo("security/sbom/policy.toml");
    let o = Command::new(env!("CARGO_BIN_EXE_fid-xtask"))
        .args(["qual", "sbom-check", "--inputs"])
        .arg(inputs)
        .arg("--out")
        .arg(&out.0)
        .arg("--policy")
        .arg(policy)
        .output()
        .unwrap();
    let report = std::fs::read_to_string(out.0.join("sbom/completeness.json")).ok();
    (o.status.code().unwrap(), String::from_utf8(o.stderr).unwrap(), report)
}

fn case(name: &str) -> (i32, String, Option<String>) {
    check(&repo("fixtures/qual/sbom/complete").join(name), name)
}

/// AC-1 and AC-6: a complete candidate, twice.
#[test]
fn ac1_a_complete_candidate_passes() {
    let expected = std::fs::read_to_string(repo("fixtures/qual/sbom/complete/ok/expected.json")).unwrap();
    for _ in 0..2 {
        assert_eq!(case("ok"), (0, String::new(), Some(expected.clone())));
    }
}

/// AC-6: the order of the artefacts in the plan does not matter.
#[test]
fn ac6_the_order_of_the_inputs_does_not_matter() {
    let t = Temp::new("order");
    let from = repo("fixtures/qual/sbom/complete/ok");
    for dir in ["cargo-metadata", "sbom"] {
        std::fs::create_dir(t.0.join(dir)).unwrap();
        for e in std::fs::read_dir(from.join(dir)).unwrap() {
            let p = e.unwrap().path();
            std::fs::copy(&p, t.0.join(dir).join(p.file_name().unwrap())).unwrap();
        }
    }
    for f in ["Cargo.lock", "native-components.toml"] {
        std::fs::copy(from.join(f), t.0.join(f)).unwrap();
    }
    let reversed = repo("fixtures/qual/sbom/complete/missing-crate/package-plan.json");
    assert_ne!(std::fs::read(&reversed).unwrap(), std::fs::read(from.join("package-plan.json")).unwrap());
    std::fs::copy(reversed, t.0.join("package-plan.json")).unwrap();
    assert_eq!(check(&t.0, "order-out").2, case("ok").2);
}

/// AC-2 to AC-5: each fault is named.
#[test]
fn faults_are_named() {
    const APP: &str = "app-1.4.0-linux.tar.gz";
    for (name, line, json) in [
        (
            "missing-crate",
            format!("SBOM-COMPONENT {APP}: tokens@1.5.0\n"),
            r#""component":"tokens@1.5.0","field":null,"kind":"MissingComponent""#,
        ),
        (
            "missing-native",
            format!("SBOM-COMPONENT {APP}: Fixture Sans@1.0\n"),
            r#""component":"Fixture Sans@1.0","field":null,"kind":"MissingComponent""#,
        ),
        (
            "no-purl",
            format!("SBOM-FIELD {APP}: numbers@2.3.4: purl\n"),
            r#""component":"numbers@2.3.4","field":"purl","kind":"MissingField""#,
        ),
        (
            "extra-sbom",
            format!("SBOM-DUPLICATE {APP}: {APP}-again.spdx.json, {APP}.spdx.json\n"),
            r#""component":null,"field":null,"kind":"DuplicateSbom""#,
        ),
    ] {
        let (code, err, report) = case(name);
        let report = report.unwrap();
        assert_eq!((code, err), (1, line), "{name}");
        assert!(report.contains(json), "{name}: {report}");
        assert_eq!(report.matches("\"kind\"").count(), 1, "{name}: {report}");
    }
}

/// REQ-003: a wrong checksum counts as none; REQ-002: no SBOM; an SBOM of something else; exit 2 for
/// a file that is no SPDX 2.3 document, with no report left.
#[test]
fn changed_documents_are_found() {
    let t = Temp::new("changed");
    let from = repo("fixtures/qual/sbom/complete/ok");
    let args = |s: &Path, d: &Path| std::fs::copy(s, d).unwrap();
    for dir in ["cargo-metadata", "sbom", "."] {
        std::fs::create_dir_all(t.0.join(dir)).unwrap();
        for e in std::fs::read_dir(from.join(dir)).unwrap() {
            let p = e.unwrap().path();
            if p.is_file() {
                args(&p, &t.0.join(dir).join(p.file_name().unwrap()));
            }
        }
    }
    let file = t.0.join("sbom/checker-1.4.0-linux.tar.gz.spdx.json");
    let original = std::fs::read_to_string(&file).unwrap();
    let lock = std::fs::read_to_string(from.join("Cargo.lock")).unwrap();
    let sum = lock.split("name = \"numbers\"").nth(1).unwrap().split('"').nth(5).unwrap();
    assert_eq!(sum.len(), 64);
    std::fs::write(&file, original.replace(sum, &"0".repeat(64))).unwrap();
    let r = check(&t.0, "changed-out");
    assert_eq!((r.0, r.1.as_str()), (1, "SBOM-FIELD checker-1.4.0-linux.tar.gz: numbers@2.3.4: checksum\n"));

    let own = original.split("\"checksumValue\":\"").nth(1).unwrap()[..64].to_string();
    std::fs::write(&file, original.replace(&own, &"1".repeat(64))).unwrap();
    let r = check(&t.0, "changed-out");
    let want = "SBOM-MISSING checker-1.4.0-linux.tar.gz\nSBOM-UNPLANNED checker-1.4.0-linux.tar.gz.spdx.json\n";
    assert_eq!((r.0, r.1.as_str()), (1, want));

    std::fs::write(&file, original.replace("SPDX-2.3", "SPDX-2.2")).unwrap();
    let r = check(&t.0, "changed-out");
    assert!(r.0 == 2 && r.1.contains("SBOM-PARSE") && r.2.is_none(), "{r:?}");
}

/// AC-7: the documents `rel sbom` writes for its own fixture pass.
#[test]
fn ac7_generated_sboms_are_complete() {
    let (t, from) = (Temp::new("joint"), repo("fixtures/rel/sbom"));
    let ws = from.join("ws");
    let plan = from.join("plan.json");
    let native = from.join("native-components.toml");
    let options = sbom::Options { plan: &plan, workspace: &ws, native: &native, artefacts: None, commit_time: None };
    let (_, docs) = sbom::run(&options, &t.0.join("sbom")).unwrap();
    assert_eq!(docs.len(), 2);
    std::fs::copy(&plan, t.0.join("package-plan.json")).unwrap();
    std::fs::copy(&native, t.0.join("native-components.toml")).unwrap();
    std::fs::copy(ws.join("Cargo.lock"), t.0.join("Cargo.lock")).unwrap();
    std::fs::create_dir(t.0.join("cargo-metadata")).unwrap();
    for a in sbom::parse_plan(&std::fs::read(&plan).unwrap()).unwrap().artefacts {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let args = ["metadata", "--format-version", "1", "--locked", "--offline", "--filter-platform", &a.target];
        let out = Command::new(cargo).args(args).current_dir(&ws).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        std::fs::write(t.0.join("cargo-metadata").join(format!("{}.json", a.file_name)), out.stdout).unwrap();
    }
    let r = check(&t.0, "joint-out");
    assert_eq!((r.0, r.1.as_str()), (0, ""), "{:?}", r.2);
}

/// Policy rule 4 and what would leave nothing to check: a component from elsewhere without its
/// location, an empty plan, and a native component for an artefact that does not exist.
#[test]
fn a_check_of_nothing_does_not_pass() {
    let from = repo("fixtures/qual/sbom/complete/ok");
    let t = Temp::new("nothing");
    for dir in ["cargo-metadata", "sbom", "."] {
        std::fs::create_dir_all(t.0.join(dir)).unwrap();
        for e in std::fs::read_dir(from.join(dir)).unwrap() {
            let p = e.unwrap().path();
            if p.is_file() {
                std::fs::copy(&p, t.0.join(dir).join(p.file_name().unwrap())).unwrap();
            }
        }
    }
    let change = |name: &str, old: &str, new: &str| {
        let original = std::fs::read_to_string(t.0.join(name)).unwrap();
        assert!(original.contains(old), "{name}");
        std::fs::write(t.0.join(name), original.replace(old, new)).unwrap();
        let r = check(&t.0, "nothing-out");
        std::fs::write(t.0.join(name), original).unwrap();
        r
    };
    let sbom = "sbom/checker-1.4.0-linux.tar.gz.spdx.json";
    let r = change(sbom, "https://crates.io/api/v1/crates/numbers/2.3.4/download", "NOASSERTION");
    let line = "SBOM-FIELD checker-1.4.0-linux.tar.gz: numbers@2.3.4: downloadLocation\n";
    assert_eq!((r.0, r.1.as_str()), (1, line));
    let r = change("native-components.toml", "[\"app\"]", "[\"aap\"]");
    assert!(r.0 == 2 && r.1.contains("no artefact or package \"aap\"") && r.2.is_none(), "{r:?}");

    std::fs::remove_dir_all(t.0.join("sbom")).unwrap();
    std::fs::create_dir(t.0.join("sbom")).unwrap();
    std::fs::write(t.0.join("package-plan.json"), r#"{"artefacts":[],"version":"1.4.0"}"#).unwrap();
    let r = check(&t.0, "nothing-out");
    assert!(r.0 == 2 && r.1.contains("nothing to check"), "{r:?}");
}
