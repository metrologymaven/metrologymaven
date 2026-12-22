//! UNC.RDL.GEN.MAKE acceptance tests. `fixtures/rdl/gen/make/` has the results of the independent
//! oracle (`tools/rdl/cross_check.py`) and the candidate made with them.

// The tool reads and writes directories, so it is tested on the hosts.
#![cfg(not(target_family = "wasm"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_rdl::{input_path, record_path, RdlRelease, RELEASE_FILE};
use fid_rdl_gen::make::{candidate, generate, oracle_version, write_draft, Candidate, MakeError, ORACLE_ID};
use fid_rdl_gen::GeneratedCase;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

const NAME: &str = "rdl-release-0.0.0-candidate.1";
const FAMILIES: [&str; 7] =
    ["ls.line", "ls.plane", "ls.circle", "ls.sphere", "ls.cylinder", "ls.cone", "ls.cylinder.partial"];

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/rdl/gen/make").join(rel)
}

/// An empty directory of this test.
fn scratch(test: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rdl-make").join(test);
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn cases() -> Vec<GeneratedCase> {
    let cases = generate(1, 1, &FAMILIES.map(String::from)).unwrap();
    assert_eq!(cases.len(), 11);
    cases
}

/// Path and content of every file below `dir`.
fn tree(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut open = vec![dir.to_owned()];
    while let Some(at) = open.pop() {
        for entry in std::fs::read_dir(at).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                open.push(path);
            } else {
                let name = path.strip_prefix(dir).unwrap().to_str().unwrap().replace('\\', "/");
                out.insert(name, std::fs::read(&path).unwrap());
            }
        }
    }
    out
}

/// AC-1: the same seed and the same oracle results give the same directory to the byte.
#[test]
fn ac1_the_committed_candidate() {
    let dir = scratch("ac1");
    let made = candidate(&cases(), &fixture("oracle.json"), NAME).unwrap();
    made.write(&dir).unwrap();
    let (found, wanted) = (tree(&dir), tree(&fixture("release")));
    assert_eq!(found.keys().collect::<Vec<_>>(), wanted.keys().collect::<Vec<_>>());
    assert!(found == wanted);
    assert_eq!(wanted.len(), 1 + 2 * 11);

    let release = RdlRelease::from_json(&wanted[RELEASE_FILE]).unwrap();
    for (id, digest) in release.members() {
        let record = release.open_record(id, &wanted[&record_path(digest)]).unwrap();
        assert_eq!(record.cross_check().len(), 1);
        assert!(wanted.contains_key(&input_path(&record.inputs()[0].digest)));
    }
}

/// The candidate that waits for a review in `data/rdl/` is what the program makes, to the byte: all
/// families, seed 20261222.
#[test]
fn the_candidate_for_review_can_be_made_again() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/rdl/candidate-0.1.0");
    let cases = generate(20_261_222, 1, &[]).unwrap();
    let made = candidate(&cases, &dir.join("oracle.json"), "rdl-release-0.1.0-candidate.1").unwrap();
    let again = scratch("review");
    made.write(&again).unwrap();
    let (found, wanted) = (tree(&again), tree(&dir.join("release")));
    assert_eq!(found.keys().collect::<Vec<_>>(), wanted.keys().collect::<Vec<_>>());
    assert!(found == wanted);
    assert_eq!(wanted.len(), 1 + 2 * 64);
}

/// `oracle.json` of the fixture after `change`, with the cases of the fixture.
fn with_oracle(test: &str, change: impl FnOnce(&str) -> String) -> Result<Candidate, MakeError> {
    let dir = scratch(test);
    std::fs::create_dir_all(&dir).unwrap();
    let text = std::fs::read_to_string(fixture("oracle.json")).unwrap();
    let changed = change(&text);
    assert_ne!(changed, text);
    std::fs::write(dir.join("oracle.json"), changed).unwrap();
    candidate(&cases(), &dir.join("oracle.json"), NAME)
}

/// The text with another digit at the significant digit `digit` of the first `name`.
fn other_digit(text: &str, name: &str, digit: usize) -> String {
    let at = text.find(&format!("\"{name}\":\"")).unwrap() + name.len() + 4;
    let point = text[at..].find('.').unwrap() + at;
    let mut bytes = text.as_bytes().to_vec();
    let at = point + digit - 1;
    bytes[at] = if bytes[at] == b'5' { b'7' } else { b'5' };
    String::from_utf8(bytes).unwrap()
}

/// AC-2: an oracle that disagrees, has no result for a record, or has one for another, stops it.
#[test]
fn ac2_every_record_needs_an_oracle_that_agrees() {
    let cross_check = |found: Result<Candidate, MakeError>| match found {
        Err(MakeError::CrossCheck(e)) => e.to_string(),
        other => panic!("{other:?}"),
    };
    let found = cross_check(with_oracle("ac2-value", |t| other_digit(t, "dir_x", 9)));
    assert!(found.starts_with("oracle_disagreement: [rdl:G/fit."), "{found}");
    // Inside the test uncertainty of the record, which is about 1e-17, and still too far away.
    match with_oracle("ac2-digit-40", |t| other_digit(t, "dir_x", 40)) {
        Err(MakeError::Deviation { ids }) => assert_eq!(ids.len(), 1),
        other => panic!("{other:?}"),
    }
    with_oracle("ac2-digit-58", |t| other_digit(t, "dir_x", 58)).unwrap();

    let first = |t: &str| {
        let (start, end) = (t.find("\"sha256:").unwrap(), t.find("},\"sha256:").unwrap());
        (start, end + 2)
    };
    let found = cross_check(with_oracle("ac2-missing", |t| {
        let (start, end) = first(t);
        format!("{}{}", &t[..start], &t[end..])
    }));
    assert!(found.starts_with("oracle_missing: [rdl:G/fit."), "{found}");
    let found = with_oracle("ac2-more", |t| {
        let (start, end) = first(t);
        let digest = &t[start + 8..start + 72];
        format!("{}{}{}", &t[..start], t[start..end].replace(digest, &"0".repeat(64)), &t[start..])
    });
    assert!(matches!(found, Err(MakeError::OtherRecords { count: 1 })), "{found:?}");
}

/// AC-4: only the results of the oracle in this repository, in its present version.
#[test]
fn ac4_results_of_other_code_are_refused() {
    let other = |found: Result<Candidate, MakeError>| match found {
        Err(MakeError::OtherOracle { found }) => found,
        other => panic!("{other:?}"),
    };
    let version = oracle_version();
    assert_eq!(version.len(), 32);
    let found = other(with_oracle("ac4-id", |t| t.replace(ORACLE_ID, "fid-rdl-gen")));
    assert_eq!(found, format!("fid-rdl-gen {version}"));
    let found = other(with_oracle("ac4-version", |t| t.replace(&version, "1")));
    assert_eq!(found, format!("{ORACLE_ID} 1"));
}

/// AC-3: only names of candidates, and no directory that has something in it.
#[test]
fn ac3_names_and_directories() {
    let dir = scratch("ac3");
    let cases = cases();
    let named = |name: &str| candidate(&cases, &fixture("oracle.json"), name);
    for name in ["", "-rc.1", "-fixture.1", "-candidate", "-candidate.", "-candidate.x", "-candidate.1.2"] {
        let found = named(&format!("rdl-release-0.1.0{name}"));
        assert!(matches!(found, Err(MakeError::NotACandidate)), "{name}: {found:?}");
    }
    let found = named("release-0.1.0-candidate.1").unwrap_err().to_string();
    assert!(found.starts_with("invalid_name"), "{found}");

    write_draft(&dir, &cases).unwrap();
    assert_eq!(tree(&dir).len(), 22);
    assert!(matches!(named(NAME).unwrap().write(&dir), Err(MakeError::NotEmpty { .. })));
    assert!(matches!(write_draft(&dir, &[]), Err(MakeError::NotEmpty { .. })));
    let Err(MakeError::NoFamily { name }) = generate(1, 1, &["ls.torus".to_string()]) else { panic!() };
    assert_eq!(name, "ls.torus");
    for count in [0, 10_000] {
        assert!(matches!(generate(1, count, &[]), Err(MakeError::Cases)));
    }
}

/// A directory without a release file is not complete, so that file comes last.
#[test]
fn the_release_file_is_written_last() {
    let dir = scratch("last");
    let made = candidate(&cases(), &fixture("oracle.json"), NAME).unwrap();
    let order = made.paths();
    assert_eq!(order.last().map(String::as_str), Some(RELEASE_FILE));
    assert_eq!(order.len(), 23);
    made.write(&dir).unwrap();
    assert!(tree(&dir).keys().all(|name| order.contains(name)));
}

#[test]
fn the_program() {
    let dir = scratch("program");
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_fid-rdl-make")).args(args).output().unwrap();
        let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
        (out.status.code().unwrap(), text(out.stdout), text(out.stderr))
    };
    let path = |name: &str| dir.join(name).to_str().unwrap().to_string();
    let (draft, release, oracle) = (path("draft"), path("release"), fixture("oracle.json"));
    let oracle = oracle.to_str().unwrap();
    let mut cases = vec!["--seed", "1", "--cases", "1"];
    cases.extend(FAMILIES.iter().flat_map(|f| ["--family", f]));
    let with = |command: &str, more: &[&str]| {
        let mut args = vec![command];
        args.extend(&cases);
        args.extend(more);
        run(&args)
    };
    let (code, out, _) = with("draft", &["--out", &draft]);
    assert_eq!((code, out.split(" in ").next()), (0, Some("11 records without a cross-check")));
    let (code, out, _) = with("candidate", &["--oracle", oracle, "--name", NAME, "--out", &release]);
    assert!(code == 0 && out.starts_with(&format!("{NAME} with 11 data sets, suite digest sha256:")), "{out}");
    assert!(tree(Path::new(&release)) == tree(&fixture("release")));
    let (code, out, _) = run(&["--help"]);
    assert!(code == 0 && out.starts_with("usage: "));

    // The work fails.
    assert_eq!(with("draft", &["--out", &draft]).0, 1);
    assert_eq!(with("candidate", &["--oracle", &release, "--name", NAME, "--out", &path("other")]).0, 1);
    // The command line is wrong.
    let usage = |args: &[&str], why: &str| {
        let (code, _, err) = run(args);
        assert!(code == 2 && err.contains(why) && err.contains("usage: "), "{args:?}: {code} {err}");
    };
    usage(&[], "expected draft");
    usage(&["draft", "--seed", "1", "--cases", "1"], "--out is needed once");
    usage(&["draft", "--seed", "1", "--seed", "2", "--cases", "1", "--out", "x"], "--seed is needed once");
    usage(&["draft", "--seed", "-1", "--cases", "1", "--out", "x"], "--seed is not a whole number");
    usage(&["draft", "--seed", "1", "--cases", "0", "--out", "x"], "1 to 9999 cases");
    usage(&["draft", "--seed", "1", "--cases"], "--cases needs a value");
    usage(&["draft", "--sed", "1"], "unknown option --sed");
    let twice = ["draft", "--seed", "1", "--cases", "1", "--family", "ls.line", "--family", "ls.line", "--out", "x"];
    usage(&twice, "--family ls.line is there twice");
    let real = ["--oracle", oracle, "--name", "rdl-release-0.1.0", "--out", "x"];
    assert_eq!(with("candidate", &real).0, 2);
}
