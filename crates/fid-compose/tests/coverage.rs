//! `migrate.generate_coverage@1` on the fixtures of `MIG.COVER.GEN`, through the program.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[path = "common/lab.rs"]
mod lab;
#[path = "common/program.rs"]
mod program;

use common::text_at;
use lab::*;
use std::path::Path;

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &to.join(entry.file_name()));
        } else {
            std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
        }
    }
}

#[test]
fn the_program_makes_and_checks_the_coverage_tables() {
    let pc = program::Computer::new("coverage-program");
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/mig/cover/gen");
    copy(&fixtures, &pc.base.join("in"));
    let run = |format: &str, more: &[&str]| {
        let handle = |name: &str| format!("root:src/{format}/{name}");
        let (corpus, taxonomy, reports) = (handle("corpus.json"), handle("taxo.json"), handle("reports.json"));
        let mut args = vec!["migrate", "generate-coverage", "--format", format, "--corpus", &corpus];
        args.extend(["--taxonomy", &taxonomy, "--release", "0.1.0"]);
        // A later `--reports` replaces nothing: it is given once.
        if !more.contains(&"--reports") {
            args.extend(["--reports", &reports]);
        }
        args.extend(more);
        pc.try_fid(&args)
    };
    // AC-1 and AC-2: the tables, byte for byte. The program needs no project for them.
    for format in ["csv-points", "dmis-prog"] {
        let (code, made) = run(format, &[]);
        assert_eq!(code, 0, "{made:?}");
        let made = made.result.unwrap();
        let expected =
            |kind: &str| std::fs::read(fixtures.join(format!("{format}/expected/coverage-{format}.{kind}"))).unwrap();
        assert_eq!(text_at(&made, &["markdown"]).unwrap().as_bytes(), expected("md"));
        let table = fid_canon::to_canonical_bytes(at(&made, &["table"])).unwrap();
        assert_eq!(table, expected("json").trim_ascii_end());
    }
    // AC-3: a report on a file that the corpus does not have.
    let (code, foreign) = run("csv-points", &["--reports", "root:src/csv-points/foreign-reports.json"]);
    assert_eq!(code, 4);
    assert!(foreign.error.unwrap().message.contains("coverage_foreign_report"));
    // AC-4: committed tables that agree, and some that were changed by hand.
    let check = |folder: &str| {
        let file = |kind: &str| format!("root:src/csv-points/{folder}/coverage-csv-points.{kind}");
        run("csv-points", &["--check", &file("json"), "--check-md", &file("md")])
    };
    let (code, same) = check("expected");
    assert_eq!(code, 0, "{same:?}");
    let (code, drift) = check("drift");
    assert_eq!(code, 4);
    assert!(drift.error.unwrap().message.contains("DRIFT-DIFF coverage-csv-points."));
    let (code, _) = run("csv-points", &["--reports", "/etc/passwd"]);
    assert_eq!(code, 3);
}
