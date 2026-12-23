//! D-076, 9: every place where a crate that `fid` is made of reads a file, the environment, the
//! network, a clock or a random source is known.
//!
//! A replay record is complete only if the handler reads through `fid_compose::observe`. The test of
//! AC-18 shows that for the commands it runs. This one helps to find a read that somebody adds later,
//! by the names of the calls in [`CALLS`]; one that is spelt in another way, or that is added to a file
//! already on the list, is not found. It
//! searches the source of `fid-compose` and of every workspace crate it is built from, and holds the
//! files with such a call to the list below, which says for each why no entry lacks it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

/// What reads something outside.
const CALLS: &[&str] = &[
    "std::fs",
    "fs::read",
    "fs::File",
    "fs::metadata",
    "fs::symlink_metadata",
    "File::open",
    "OpenOptions",
    "env::var",
    "env::temp_dir",
    "env::current_dir",
    "env::args",
    "std::net",
    "TcpStream",
    "UdpSocket",
    "SystemTime::now",
    "Instant::now",
    "SystemSource",
    "getrandom",
    "OsRng",
    "OsSalts",
    "std::process",
    "resolve_import(",
    "open_read(",
];

const PROJECT: &str = "the project's own storage: the state that a replay starts from";
const SCRATCH: &str = "temporary files that hold what the command itself has computed";
const NO_ROOTS: &str = "reads through approved roots, of which the composition gives it none";
const WRITES: &str = "writes a target and looks at its folder; the result goes to the user, not into the state";
const ROOTS: &str = "opens files by handle for a command, which records each one through `observe::Files`";
const BUS: &str =
    "the bus: entry time and salts, which the entry has, timeouts, and the policy that opens files by handle";
const SURFACE: &str = "a program or window around the bus, not a handler";
const LIMIT: &str = "time limits and progress of a job: they can stop a command and change nothing in what it commits";
const SEGMENTS: &str = "how long a host waits for finished segments, around the calls and not in a handler";
const NOT_CALLED: &str = "for the program or the tests of its crate; no handler of the composition calls it";
const RAW_ARGS: &str = "reads a file named on the command line of its crate; the bus passes values";
const OBSERVED: &str = "the wrapper itself, or read outside a command";
const REPLAYS: &str = "runs recorded commands again, in a scratch folder and a process of its own; commits nothing";
const READS: &str = "used by commands that commit nothing";
const CATALOG: &str = "the user's catalog of projects, which its commands name as the gap `host.projects`";
const TYPES: &str = "defines or passes on the source that the composition replaces by `observe`";
const STUDY: &str =
    "the store of the acceptance tests, read by commands that commit nothing; what they import is observed";
const LIFECYCLE: &str =
    "the list of recent projects, which is no part of a project; the IDs of a new project, which its entry has";
const NOT_AUDITED: &str = "files that commands name which are not on the audited list; their entries name that gap";
const RUNS: &str =
    "the files of a program run, whose digests its entry has; what a step reads of them is observed in its own entry";
const DOCTOR: &str = "looks at the computer for `doctor.*`, which needs no project and commits nothing";
const SUITES: &str =
    "`load_dir`, by which `ors-ci` and the tests read suites; the handler in this file does not call it";
const DENYLIST: &str = "a program that builds the list of refused bytes, not a handler";
const AGE: &str =
    "the age of a file that is written and not yet in place; it can stop an export and changes nothing in it";

const FOLDERS: &str =
    "the folders that the settings of the user and of the computer approve: read around the bus, and for commands \
                       whose entries stand in the user's own journal and in no project";

/// `(path under crates/, reason)`. A path that ends in `/` stands for all below it.
const KNOWN: &[(&str, &str)] = &[
    ("fid-accept/src/", STUDY),
    ("fid-agent/src/", NOT_CALLED),
    ("fid-bus/src/", BUS),
    ("fid-catalog/src/", CATALOG),
    ("fid-cli/src/", SURFACE),
    ("fid-compose/src/bin/", SURFACE),
    ("fid-compose/src/capture/export.rs", WRITES),
    ("fid-compose/src/capture/session.rs", SEGMENTS),
    ("fid-compose/src/compose.rs", OBSERVED),
    ("fid-compose/src/compose/replay.rs", REPLAYS),
    ("fid-compose/src/compose/worker.rs", REPLAYS),
    ("fid-compose/src/folders.rs", FOLDERS),
    ("fid-compose/src/host.rs", SURFACE),
    ("fid-compose/src/interop/formats.rs", ROOTS),
    ("fid-compose/src/jobs.rs", LIMIT),
    ("fid-compose/src/leftover.rs", SURFACE),
    ("fid-compose/src/lifecycle.rs", LIFECYCLE),
    ("fid-compose/src/managed.rs", SURFACE),
    ("fid-compose/src/mcp.rs", SURFACE),
    ("fid-compose/src/observe.rs", OBSERVED),
    ("fid-compose/src/presence.rs", NOT_CALLED),
    ("fid-compose/src/pins.rs", RUNS),
    ("fid-compose/src/places.rs", SURFACE),
    ("fid-compose/src/programs.rs", NOT_AUDITED),
    ("fid-compose/src/quality.rs", STUDY),
    ("fid-compose/src/run_jobs.rs", SURFACE),
    ("fid-compose/src/refdata.rs", NOT_AUDITED),
    ("fid-compose/src/session.rs", OBSERVED),
    ("fid-compose/src/settings.rs", NOT_AUDITED),
    ("fid-compose/src/suites.rs", SUITES),
    ("fid-compose/src/uncertainty.rs", NOT_AUDITED),
    ("fid-compose/src/views/interactive/display.rs", READS),
    ("fid-ctrl-acl/src/", SURFACE),
    ("fid-ctrl/src/", SURFACE),
    ("fid-design-pkg/src/", NOT_CALLED),
    ("fid-doctor/src/", DOCTOR),
    ("fid-fixes/src/", NOT_CALLED),
    ("fid-geo-cmd/src/", RAW_ARGS),
    ("fid-geo-ooc/src/", SCRATCH),
    ("fid-gpu-select/src/", DOCTOR),
    ("fid-inbox/src/panel.rs", SURFACE),
    ("fid-install/src/", DOCTOR),
    ("fid-io-reg/src/budget.rs", LIMIT),
    ("fid-io-cloud/src/", SCRATCH),
    ("fid-io-reg/src/env/export/", WRITES),
    ("fid-io-reg/src/prov/", TYPES),
    ("fid-io-reg/src/folder.rs", READS),
    ("fid-io-reg/src/roots.rs", ROOTS),
    ("fid-io-reg/src/write.rs", WRITES),
    ("fid-io-res/src/csv/out/write.rs", WRITES),
    ("fid-jobs/src/", LIMIT),
    ("fid-journal/src/", PROJECT),
    ("fid-kernel-wasm/src/", NOT_CALLED),
    ("fid-mcp/src/", SURFACE),
    ("fid-mig/src/cover/", NOT_CALLED),
    ("fid-mig/src/templ/", ROOTS),
    ("fid-pkg/src/", READS),
    ("fid-project-cmd/src/lifecycle.rs", PROJECT),
    ("fid-project-cmd/src/stage_switch.rs", PROJECT),
    ("fid-project/src/", TYPES),
    ("fid-qif/src/", NOT_CALLED),
    ("fid-qual/src/", NOT_CALLED),
    ("fid-registry-build/src/", NOT_CALLED),
    ("fid-rdl/src/bin/", DENYLIST),
    ("fid-render/src/", SURFACE),
    ("fid-report-out/src/", AGE),
    ("fid-scan-cmd/src/poly/scratch.rs", SCRATCH),
    ("fid-compose/src/reads.rs", READS),
    ("fid-gdt/src/chars/dprof/", NOT_CALLED),
    ("fid-io-reg/src/env/import/", ROOTS),
    ("fid-io-res/src/csv/in.rs", ROOTS),
    ("fid-io-res/src/exchange/command.rs", ROOTS),
    ("fid-io-score/src/", READS),
    ("fid-mig/src/study/", ROOTS),
    ("fid-profile-cmd/src/", NOT_CALLED),
    ("fid-project-cmd/src/template_pkg.rs", NOT_CALLED),
    ("fid-report/src/balloon/", NOT_CALLED),
    ("fid-report/src/blocks/text.rs", NOT_CALLED),
    ("fid-report/src/tmpl/ver/command.rs", NO_ROOTS),
    ("fid-shell/src/", SURFACE),
    ("fid-store/src/", PROJECT),
    ("fid-surface/src/", SURFACE),
    ("fid-unc/src/", NOT_CALLED),
    ("fid-verify/src/", NOT_CALLED),
    ("fid-view/src/", SURFACE),
    ("fid-vreplay/src/", NOT_CALLED),
];

fn crates() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").canonicalize().unwrap()
}

/// `fid-compose` and every workspace crate in its `[dependencies]` and in theirs.
fn built_from() -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut open = vec!["fid-compose".to_string()];
    while let Some(name) = open.pop() {
        if !found.insert(name.clone()) {
            continue;
        }
        let manifest = fs::read_to_string(crates().join(&name).join("Cargo.toml")).unwrap();
        let mut wanted = false;
        for line in manifest.lines() {
            if line.starts_with('[') {
                wanted = line.ends_with("dependencies]") && !line.contains("dev-") && !line.contains("build-");
            } else if wanted {
                if let Some((dep, _)) = line.split_once('=').filter(|(_, v)| v.contains("path = \"../fid-")) {
                    open.push(dep.trim().to_string());
                }
            }
        }
    }
    found
}

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("tests.rs") {
            out.push(path);
        }
    }
}

/// The calls in the code of a file, up to its tests and without comments.
fn calls(text: &str) -> BTreeSet<&'static str> {
    let code = text.split("\n#[cfg(test)]").next().unwrap();
    let lines = code.lines().filter(|l| !l.trim_start().starts_with("//"));
    lines.flat_map(|l| CALLS.iter().copied().filter(move |c| l.contains(c))).collect()
}

#[test]
fn every_read_outside_the_wrapper_is_known() {
    let mut unknown = BTreeMap::new();
    let mut used = BTreeSet::new();
    let built = built_from();
    assert!(built.contains("fid-io-reg") && built.contains("fid-store"), "{built:?}");
    for name in built {
        let mut files = Vec::new();
        sources(&crates().join(&name).join("src"), &mut files);
        for file in files {
            let found = calls(&fs::read_to_string(&file).unwrap());
            if found.is_empty() {
                continue;
            }
            let path = file.strip_prefix(crates()).unwrap().to_str().unwrap().replace('\\', "/");
            match KNOWN.iter().find(|(p, _)| path == *p || (p.ends_with('/') && path.starts_with(p))) {
                Some((p, _)) => {
                    used.insert(*p);
                }
                None => {
                    unknown.insert(path, found);
                }
            }
        }
    }
    assert!(unknown.is_empty(), "read through `fid_compose::observe`, or say why not: {unknown:#?}");
    let stale: Vec<_> = KNOWN.iter().map(|(p, _)| *p).filter(|p| !used.contains(p)).collect();
    assert!(stale.is_empty(), "nothing is read there any more: {stale:?}");
}

#[test]
fn the_search_finds_what_it_should() {
    let found =
        calls("use std::fs;\n// env::var in a comment\nlet t = Instant::now();\n#[cfg(test)]\nmod t { File::open }");
    assert_eq!(found.into_iter().collect::<Vec<_>>(), ["Instant::now", "std::fs"]);
}
