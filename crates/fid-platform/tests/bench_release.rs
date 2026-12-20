//! Hand-labelled release examples, not measurements.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_platform::{
    bench_compare::{compare, Release},
    bench_schema::*,
    os_eol::Date,
    plat_hw_suite::check_suite,
    ref_machines,
};
use std::{path::Path, process::Command};

fn cli(args: &[&str]) -> (bool, String) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output =
        Command::new(env!("CARGO_BIN_EXE_fid-platform")).current_dir(root).arg("plat-hw").args(args).output().unwrap();
    (
        output.status.success(),
        format!("{}{}", String::from_utf8_lossy(&output.stderr), String::from_utf8_lossy(&output.stdout)),
    )
}

#[test]
fn registry_and_doctor() {
    for (file, error) in
        [("valid", ""), ("short", "field: ram_gib, required: 16, found: 8"), ("no-recommended", "NoMachineForProfile")]
    {
        let (ok, s) = cli(&[
            "validate-machines",
            "--machines",
            &format!("fixtures/plat/hw/ref-machines-{file}.toml"),
            "--profiles",
            "fixtures/plat/hw/profiles-valid.toml",
        ]);
        assert_eq!(ok, error.is_empty(), "{s}");
        assert!(s.contains(error), "{s}");
    }
    let valid = include_str!("../../../platform/ref-machines.toml");
    let no_instance = valid.lines().filter(|s| !s.starts_with("instance_type")).collect::<Vec<_>>().join("\n");
    assert!(ref_machines::parse(no_instance.as_bytes()).unwrap_err().contains("MissingInstanceType"));
    assert!(ref_machines::parse(format!("{valid}\nother=1").as_bytes()).is_err());
    assert!(ref_machines::parse(&vec![0; 65537]).is_err());
    let (ok, msg) = cli(&["machines-page", "--check"]);
    assert!(ok, "{msg}");
}
#[test]
fn catalogue_and_budget() {
    let cat = include_str!("../../../datasets.toml");
    let s = parse_suite(include_bytes!("../../../platform/bench-suite.toml")).unwrap();
    assert_eq!(s.workloads.len(), 6);
    assert_eq!(check_suite(&s, cat.as_bytes(), None), Ok(810));
    let mut changed = s.clone();
    changed.workloads[0].timeout_s += 130;
    assert_eq!(check_suite(&changed, cat.as_bytes(), None), Err("OverBudget { total_s: 1200 }".into()));
    changed.workloads[0].dataset = s.workloads[2].dataset.clone();
    assert!(check_suite(&s, cat.as_bytes(), Some(&changed)).unwrap_err().contains("DigestChangedWithoutBump"));
    for version in ["0.9.0", "1.0.0+metadata", "1.0.0-rc.1", "bogus"] {
        let mut next = s.clone();
        next.suite_version = version.into();
        assert!(check_suite(&next, cat.as_bytes(), Some(&changed)).unwrap_err().contains("DigestChangedWithoutBump"));
    }
    let mut next = s.clone();
    next.suite_version = "1.0.1".into();
    assert_eq!(check_suite(&next, cat.as_bytes(), Some(&changed)), Ok(810));
    for (text, code) in [
        (cat.replace("mirror", "fetch-only"), "NotRedistributable"),
        (cat.replace(&s.workloads[0].dataset.sha256.as_str()[7..], "00"), "DigestMismatch"),
    ] {
        assert!(check_suite(&s, text.as_bytes(), None).unwrap_err().contains(code));
    }
    let (ok, out) = cli(&["check-suite", "--suite", "fixtures/plat/bench/suite-not-in-catalogue.toml"]);
    assert!(!ok && out.contains("NotInCatalogue"), "{out}");
    let (ok, out) = cli(&["check-suite"]);
    assert!(ok && out.contains("810"), "{out}");
}
#[test]
fn release_verdicts() {
    let s = parse_suite(include_bytes!("../../../fixtures/plat/bench/mini-suite.toml")).unwrap();
    let reg = ref_machines::parse(include_bytes!("../../../fixtures/plat/hw/ref-machines-valid.toml")).unwrap();
    let changed = ref_machines::parse(include_bytes!("../../../fixtures/plat/hw/ref-machines-changed.toml")).unwrap();
    let prev = Release {
        date: Date::parse("2026-01-01").unwrap(),
        results: vec![validate_result(include_bytes!("../../../fixtures/plat/hw/run/prev/min-1.json")).unwrap()],
    };
    let mut cur = Release {
        date: Date::parse("2026-03-01").unwrap(),
        results: vec![validate_result(include_bytes!("../../../fixtures/plat/hw/run/cur/min-1.json")).unwrap()],
    };
    let report = |a: &Release, b: &Release, r: &ref_machines::RefMachines| {
        String::from_utf8(compare(a, b, r, &s, 0.1).unwrap()).unwrap()
    };
    let out = report(&cur, &prev, &reg);
    assert_eq!(out, report(&cur, &prev, &reg));
    for value in ["\"regressed_count\":1", "\"change\":0.15", "\"verdict\":\"regressed\"", "\"verdict\":\"improved\""] {
        assert!(out.contains(value), "{out}");
    }
    assert_eq!(report(&cur, &prev, &changed).matches("not_comparable").count(), 2);
    cur.results[0].workloads[0].metrics[0].status = Status::Timeout;
    assert!(report(&cur, &prev, &reg).contains("not_ok"));
    let missing = Release { date: prev.date, results: vec![] };
    assert!(report(&cur, &missing, &reg).contains("missing_previous"));
    let path = std::env::temp_dir().join(format!("fid-bench-compare-{}.json", std::process::id()));
    let (ok, msg) = cli(&[
        "compare",
        "--current",
        "fixtures/plat/hw/run/cur",
        "--previous",
        "fixtures/plat/hw/run/prev",
        "--suite",
        "fixtures/plat/bench/mini-suite.toml",
        "--out",
        path.to_str().unwrap(),
    ]);
    assert!(ok, "{msg}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), out);
    std::fs::remove_file(path).unwrap();
}
