//! UNC.RDL.GEN.MAKE acceptance tests. `fixtures/rdl/gen/make/` has the results of the independent
//! oracle (`tools/rdl/cross_check.py`) and the candidate made with them.

// The tool reads and writes directories, so it is tested on the hosts.
#![cfg(not(target_family = "wasm"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_rdl::{input_path, record_path, RdlRelease, RELEASE_FILE};
use fid_rdl_gen::make::{candidate, generate, write_draft, MakeError, MAX_INPUT_BYTES};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const NAME: &str = "rdl-release-0.0.0-fixture.1";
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

fn draft(dir: &Path) {
    let cases = generate(1, 1, &FAMILIES.map(String::from)).unwrap();
    assert_eq!(cases.len(), 11);
    write_draft(dir, &cases).unwrap();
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
    draft(&dir.join("draft"));
    let made = candidate(&dir.join("draft"), &fixture("oracle.json"), NAME).unwrap();
    made.write(&dir.join("release")).unwrap();
    let (found, wanted) = (tree(&dir.join("release")), tree(&fixture("release")));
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

/// AC-2: an oracle that disagrees, or has no result for a record, stops it.
#[test]
fn ac2_every_record_needs_an_oracle_that_agrees() {
    let dir = scratch("ac2");
    draft(&dir.join("draft"));
    let text = String::from_utf8(std::fs::read(fixture("oracle.json")).unwrap()).unwrap();
    let attempt = |text: String| {
        std::fs::write(dir.join("oracle.json"), text).unwrap();
        match candidate(&dir.join("draft"), &dir.join("oracle.json"), NAME) {
            Err(MakeError::CrossCheck(e)) => e.to_string(),
            other => panic!("{other:?}"),
        }
    };
    // The first value is a direction of the first record: move it by 1e-9 of itself or more.
    let at = text.find("\"dir_x\":\"").unwrap() + 9;
    let digit = text[at..].find('.').unwrap() + at + 9;
    let mut other = text.clone().into_bytes();
    other[digit] = if other[digit] == b'5' { b'6' } else { b'5' };
    let found = attempt(String::from_utf8(other).unwrap());
    assert!(found.starts_with("oracle_disagreement: [rdl:G/fit."), "{found}");

    let (start, end) = (text.find("\"sha256:").unwrap(), text.find("},\"sha256:").unwrap());
    let found = attempt(format!("{}{}", &text[..start], &text[end + 2..]));
    assert!(found.starts_with("oracle_missing: [rdl:G/fit."), "{found}");
    let found = attempt(text.replace("rdl-oracle.null-space-decimal", "fid-rdl-gen"));
    assert_eq!(found, "oracle_not_independent: fid-rdl-gen");
}

/// AC-3: only names of candidates, and no directory that has something in it.
#[test]
fn ac3_names_and_directories() {
    let dir = scratch("ac3");
    draft(&dir.join("draft"));
    let named = |name: &str| candidate(&dir.join("draft"), &fixture("oracle.json"), name);
    assert!(matches!(named("rdl-release-0.1.0"), Err(MakeError::NotACandidate)));
    assert_eq!(named("release-0.1.0-draft").unwrap_err().to_string().split(':').next(), Some("invalid_name"));
    let made = named(NAME).unwrap();
    assert!(matches!(made.write(&dir.join("draft")), Err(MakeError::NotEmpty { .. })));
    assert!(matches!(write_draft(&dir.join("draft"), &[]), Err(MakeError::NotEmpty { .. })));
    let Err(MakeError::NoFamily { name }) = generate(1, 1, &["ls.torus".to_string()]) else { panic!() };
    assert_eq!(name, "ls.torus");
}

/// AC-4: a draft that was changed after the generator wrote it.
#[test]
fn ac4_a_changed_draft_is_refused() {
    let dir = scratch("ac4");
    draft(&dir.join("draft"));
    let refused = |folder: &str| {
        let path = std::fs::read_dir(dir.join("draft").join(folder)).unwrap().next().unwrap().unwrap().path();
        let bytes = std::fs::read(&path).unwrap();
        // Another digit in a point, or in the number of the case.
        let text = String::from_utf8(bytes.clone()).unwrap();
        let other =
            if folder == "inputs" { text.replacen("e-0", "e-1", 1) } else { text.replacen("/0001", "/0002", 1) };
        assert_ne!(text, other);
        std::fs::write(&path, other).unwrap();
        let found = candidate(&dir.join("draft"), &fixture("oracle.json"), NAME);
        assert!(
            matches!(&found, Err(MakeError::Misnamed { path: p }) if p.file_name() == path.file_name()),
            "{found:?}"
        );
        std::fs::write(&path, bytes).unwrap();
    };
    refused("inputs");
    refused("records");

    let path = std::fs::read_dir(dir.join("draft/inputs")).unwrap().next().unwrap().unwrap().path();
    let bytes = std::fs::read(&path).unwrap();
    std::fs::write(&path, vec![b' '; MAX_INPUT_BYTES + 1]).unwrap();
    let found = candidate(&dir.join("draft"), &fixture("oracle.json"), NAME);
    assert!(matches!(found, Err(MakeError::TooLarge { .. })), "{found:?}");
    std::fs::write(&path, bytes).unwrap();
    candidate(&dir.join("draft"), &fixture("oracle.json"), NAME).unwrap();
}
