//! D-107: only the replay module uses `fid_bus::recorded_run`. Rust cannot say that, so this looks for
//! the names of the module and of its types in every source file of the repository. They occur nowhere
//! else, so a renamed, a grouped and a glob import are found as well: each has to spell one of them.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};

const NAMES: [&str; 5] = ["recorded_run", "RecordedRun", "RecordedRunParts", "RecordedState", "Rerun"];

/// The files that may name them: the module itself, its crate root, its proofs, and its one user.
const MAY: [&str; 7] = [
    "crates/fid-bus/src/lib.rs",
    "crates/fid-bus/src/recorded_run.rs",
    "crates/fid-bus/tests/compile_fail/recorded_run_port.rs",
    "crates/fid-bus/tests/compile_fail/recorded_run_port_control.rs",
    "crates/fid-bus/tests/handler.rs",
    "crates/fid-compose/src/compose/replay.rs",
    "crates/fid-compose/tests/recorded_run.rs",
];

/// The names of [`NAMES`] in `source`, outside line comments.
fn named(source: &str) -> Vec<&'static str> {
    let code: Vec<&str> = source.lines().map(|l| l.split("//").next().unwrap_or("")).collect();
    let words = |l: &'static str| {
        code.iter().any(|c| c.split(|c: char| !c.is_alphanumeric() && c != '_').any(|word| word == l))
    };
    NAMES.into_iter().filter(|n| words(n)).collect()
}

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            if name != "target" && !name.starts_with('.') && name != "node_modules" {
                sources(&path, out);
            }
        } else if name.ends_with(".rs") {
            out.push(path);
        }
    }
}

#[test]
fn only_the_replay_uses_recorded_run() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let mut files = Vec::new();
    sources(&root, &mut files);
    assert!(files.len() > 1000, "{}", files.len());
    let mut found = Vec::new();
    for file in files {
        let path = file.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
        let names = named(&std::fs::read_to_string(&file).unwrap());
        if !names.is_empty() && !MAY.contains(&path.as_str()) {
            found.push((path, names));
        }
    }
    assert!(found.is_empty(), "only the replay may use it: {found:?}");
}

#[test]
fn every_way_to_import_it_is_found() {
    for source in [
        "use fid_bus::recorded_run::RecordedRun;",
        "use fid_bus::recorded_run as harmless;",
        "use fid_bus::{port::LocalPort, recorded_run::{RecordedRun as Bus2, RecordedState}};",
        "use fid_bus::{\n    handler,\n    recorded_run,\n};",
        "use fid_bus::*;\nfn f() { recorded_run::RecordedRun::new(p); }",
        "extern crate fid_bus as b;\nuse b::recorded_run::*;",
        "fn f() { fid_bus::recorded_run::RecordedRun::new(p); }",
    ] {
        assert!(!named(source).is_empty(), "{source}");
    }
    assert!(named("// recorded_run\n/// [`RecordedRun`]\nlet recorded_running = 1;").is_empty());
}
