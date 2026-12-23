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

/// The list of places that ask for a person or an agent names the file of the module. That one text is no use of it;
/// anything else in this file is.
const LISTED: (&str, &str) = ("crates/fid-compose/tests/who_may.rs", "\"fid-bus/src/recorded_run.rs\"");

/// The names of [`NAMES`] in `source`, comments included: leaving those out would need a parser, or
/// something could hide behind what looks like one.
fn named(source: &str) -> Vec<&'static str> {
    let words: std::collections::BTreeSet<&str> = source.split(|c: char| !c.is_alphanumeric() && c != '_').collect();
    NAMES.into_iter().filter(|n| words.contains(n)).collect()
}

/// Every file below `dir` that could be compiled, whatever its extension, but no build output.
fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            if name != ".git" && name != "node_modules" && !path.join("CACHEDIR.TAG").exists() {
                sources(&path, out);
            }
        } else if ![".md", ".json", ".png", ".db"].iter().any(|end| name.ends_with(end)) {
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
        let bytes = std::fs::read(&file).unwrap();
        let mut source = String::from_utf8_lossy(&bytes).into_owned();
        if path == LISTED.0 {
            source = source.replacen(LISTED.1, "", 1);
        }
        let names = named(&source);
        if !names.is_empty() && !MAY.contains(&path.as_str()) {
            found.push((path, names));
        }
    }
    assert!(found.is_empty(), "only the replay may use it: {found:?}");
}

/// The files that may name it pass it on under no other name.
#[test]
fn it_is_not_exported_again() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for file in MAY.iter().filter(|f| f.contains("/src/")) {
        let source = std::fs::read_to_string(root.join(file)).unwrap();
        for statement in source.split(';').filter(|s| !named(s).is_empty()) {
            let last = statement.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join(" ");
            let again = ["pub use ", "pub type ", "pub(crate) use ", "pub(super) use "];
            assert!(!again.iter().any(|a| last.trim_start().starts_with(a)), "{file}: {last}");
        }
    }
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
        "open(\"https://x\", fid_bus::recorded_run::RecordedRun::new(p))",
        "/* // */ use fid_bus::recorded_run::RecordedRun;",
        "use fid_bus::r#recorded_run::*;",
    ] {
        assert!(!named(source).is_empty(), "{source}");
    }
    assert!(named("let recorded_running = 1;").is_empty());
}
