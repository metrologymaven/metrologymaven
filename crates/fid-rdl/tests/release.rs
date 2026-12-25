//! UNC.RDL.FREEZE.SET acceptance tests against `fixtures/rdl/freeze/` (written by
//! `fixtures/rdl/freeze/make_fixtures.py`, independently of this crate). Also built for
//! wasm32-wasip1 in CI.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_rdl::{
    check_input, input_path, parse_selection, record_path, release_name_ok, RdlDataset, RdlRelease, RdlStore,
    ReleaseError, MAX_RELEASE_BYTES, MAX_SELECTION_BYTES, MAX_SELECTION_LINES, RELEASE_FILE,
};
use fid_types::Digest;
use std::path::PathBuf;

const NAME: &str = "rdl-release-0.0.0-fixture.1";
const BLIND: &str = "rdl:B/fit.plane.mz/sealed/0001";

fn read(rel: &str) -> Vec<u8> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/rdl");
    std::fs::read(dir.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

fn release_file() -> Vec<u8> {
    read(&format!("freeze/release/{RELEASE_FILE}"))
}

fn digest(which: &str) -> String {
    let text = String::from_utf8(read("freeze/digests.txt")).unwrap();
    let line = text.lines().find_map(|l| l.strip_prefix(which)).unwrap();
    line.trim().to_string()
}

/// The five data sets of the release and the blind one.
fn store() -> RdlStore {
    let release = RdlRelease::from_json(&release_file()).unwrap();
    let mut store = RdlStore::new();
    for (id, digest) in release.members() {
        store
            .insert(release.open_record(id, &read(&format!("freeze/release/{}", record_path(digest)))).unwrap())
            .unwrap();
    }
    store.load_json(&read("format/valid/b_plane_0001.json")).unwrap();
    store
}

fn selected(file: &str) -> Vec<String> {
    parse_selection(&read(&format!("freeze/{file}"))).unwrap()
}

fn freeze(name: &str, ids: &[String]) -> Result<RdlRelease, ReleaseError> {
    RdlRelease::freeze(name, ids.iter().map(String::as_str), &store())
}

/// AC-1: the release of the five records is, to the byte, the one computed without this crate.
#[test]
fn ac1_the_release_and_its_digest() {
    let release = freeze(NAME, &selected("sel_v0.txt")).unwrap();
    assert_eq!(release.suite_digest().as_str(), digest("suite_digest"));
    assert_eq!(release.canonical_bytes().unwrap(), release_file());
    assert_eq!(release.members().len(), 5);
    assert_eq!(release.name(), NAME);
}

/// AC-2: order, repeats, empty lines and line ends of the selection do not matter, and a name
/// changes the digest of the suite but not that of the members.
#[test]
fn ac2_the_order_does_not_matter() {
    assert_ne!(read("freeze/sel_v0.txt"), read("freeze/sel_shuffled.txt"));
    assert_eq!(freeze(NAME, &selected("sel_shuffled.txt")).unwrap(), freeze(NAME, &selected("sel_v0.txt")).unwrap());
    let mut reversed = selected("sel_v0.txt");
    reversed.reverse();
    let other = freeze("rdl-release-0.2.0", &reversed).unwrap();
    assert_eq!(other.members_digest().unwrap().as_str(), digest("members_digest"));
    assert_ne!(other.suite_digest().as_str(), digest("suite_digest"));
}

/// AC-3: a blind or missing data set is named, and so is a line that is no ID.
#[test]
fn ac3_what_cannot_be_frozen() {
    let mut ids = selected("sel_v0.txt");
    ids.push(BLIND.to_string());
    let blind = ReleaseError::BlindNotAllowed { id: BLIND.to_string() };
    assert_eq!(freeze(NAME, &ids), Err(blind.clone()));
    assert_eq!(blind.to_string(), format!("blind_not_allowed: {BLIND} is blind"));
    // Blind is blind whether or not the store has it.
    assert_eq!(RdlRelease::freeze(NAME, [BLIND], &RdlStore::new()), Err(blind));

    let missing = "rdl:G/fit.line.ls/basic/0002".to_string();
    ids = vec![selected("sel_v0.txt")[0].clone(), missing.clone()];
    assert_eq!(freeze(NAME, &ids), Err(ReleaseError::DatasetNotFound { id: missing }));
    assert_eq!(freeze(NAME, &[]), Err(ReleaseError::SelectionEmpty));
    assert_eq!(freeze(NAME, &["line".to_string()]), Err(ReleaseError::SelectionInvalid { line: 0 }));

    let line = |text: &str| parse_selection(text.as_bytes()).unwrap_err();
    assert_eq!(line("rdl:G/fit.line.ls/basic/0001\n\n# a note\n"), ReleaseError::SelectionInvalid { line: 3 });
    assert_eq!(line(" rdl:G/fit.line.ls/basic/0001"), ReleaseError::SelectionInvalid { line: 1 });
    assert_eq!(parse_selection(b"\xff"), Err(ReleaseError::SelectionInvalid { line: 0 }));
    assert_eq!(parse_selection(b"\n\r\n"), Ok(Vec::new()));
}

/// AC-3: a generated record needs an oracle that agrees, and no record may have one that disagrees.
#[test]
fn ac3_cross_checks_have_to_be_done() {
    let try_with = |file: &str, from: &str, to: &str| {
        let text = String::from_utf8(read(&format!("format/valid/{file}"))).unwrap();
        let value = fid_canon::parse(text.as_bytes()).unwrap();
        let text = String::from_utf8(fid_canon::to_canonical_bytes(&value).unwrap()).unwrap();
        assert!(text.contains(from), "{file} {from}");
        let record = RdlDataset::from_json(text.replacen(from, to, 1).as_bytes()).unwrap();
        let id = record.id().to_string();
        let mut store = RdlStore::new();
        store.insert(record).unwrap();
        (RdlRelease::freeze(NAME, [id.as_str()], &store), ReleaseError::CrossCheckOpen { id: id.clone() })
    };
    let check = r#"{"max_deviation_hex":"0x0000000000000000","oracle":"oracle.mpmath.lsq","outcome":"agree","version":"1.0.0"}"#;
    let (pending, open) = try_with("g_line_0001.json", check, "");
    assert_eq!(pending, Err(open));
    let against = check.replace("agree", "disagree");
    let (one_of_two, open) = try_with("g_line_0001.json", check, &format!("{check},{against}"));
    assert_eq!(one_of_two, Err(open));
    // The generator is no oracle for its own record.
    let (own, open) = try_with("g_line_0001.json", "oracle.mpmath.lsq", "rdl.gen.null_space");
    assert_eq!(own, Err(open));
    let (not_generated, open) = try_with("x_reference_only.json", "[]", &format!("[{against}]"));
    assert_eq!(not_generated, Err(open));
    // Data that is not generated needs no oracle.
    assert!(try_with("x_reference_only.json", "[]", "[]").0.is_ok());
}

#[test]
fn limits_of_a_selection() {
    let full = "\n".repeat(MAX_SELECTION_LINES);
    assert_eq!(parse_selection(full.as_bytes()), Ok(Vec::new()));
    assert_eq!(parse_selection(format!("{full}\n").as_bytes()), Err(ReleaseError::SelectionTooLarge));
    let ids: Vec<String> =
        (0..=MAX_SELECTION_LINES).map(|i| format!("rdl:G/fit.line.ls/c{}/{:04}", i / 10_000, i % 10_000)).collect();
    assert_eq!(freeze(NAME, &ids), Err(ReleaseError::SelectionTooLarge));
    assert_eq!(freeze(NAME, &ids[1..]).unwrap_err().code(), "dataset_not_found");
    assert_eq!(parse_selection(&vec![b'x'; MAX_SELECTION_BYTES + 1]), Err(ReleaseError::SelectionTooLarge));
}

#[test]
fn names() {
    for ok in ["rdl-release-0.1.0", "rdl-release-10.0.3", "rdl-release-1.0.0-rc.1", "rdl-release-1.0.0-0a"] {
        assert!(release_name_ok(ok), "{ok}");
    }
    let long = format!("rdl-release-1.0.0-{}", "a".repeat(64));
    for bad in [
        "",
        "0.1.0",
        "rdl-release-",
        "rdl-release-1.0",
        "rdl-release-1.0.0.0",
        "rdl-release-01.0.0",
        "rdl-release-1.0.x",
        "rdl-release-1.0.0-",
        "rdl-release-1.0.0-01",
        "rdl-release-1.0.0-a..b",
        "rdl-release-1.0.0+b",
        "rdl-release-1.0.0 ",
        "rdl-release-1.0.0-a/b",
        "RDL-release-1.0.0",
        "rdl-release-+1.0.0",
        long.as_str(),
    ] {
        assert!(!release_name_ok(bad), "{bad}");
        assert_eq!(freeze(bad, &selected("sel_v0.txt")), Err(ReleaseError::InvalidName), "{bad}");
    }
}

/// AC-4: a release file that was changed in any way is refused.
#[test]
fn ac4_a_changed_release_is_refused() {
    let text = String::from_utf8(release_file()).unwrap();
    assert!(RdlRelease::from_json(text.as_bytes()).is_ok());
    let refused = |from: &str, to: &str| {
        assert!(text.contains(from), "{from}");
        let changed = text.replacen(from, to, 1);
        RdlRelease::from_json(changed.as_bytes()).unwrap_err().to_string()
    };
    let digests = "release_invalid: suite_digest is not that of the members and the name";
    // `sha256:` and the first digits of the digests of the first two members and of the suite.
    let mut starts = text.match_indices("sha256:").map(|(i, _)| &text[i..i + 15]);
    let (member, next, suite) = (starts.next().unwrap(), starts.next().unwrap(), starts.last().unwrap());
    let other = |start: &str| format!("{}{}", &start[..14], if start.ends_with('0') { '1' } else { '0' });
    assert!([member, next, suite].iter().all(|start| text.matches(start).count() == 1));
    assert_eq!(refused(member, &other(member)), digests);
    assert_eq!(refused("basic/0001", "basic/0002"), digests);
    assert_eq!(refused(NAME, "rdl-release-0.0.0-fixture.2"), digests);
    assert_eq!(refused(suite, &other(suite)), digests);
    assert_eq!(refused("rdl:G/", "rdl:B/"), "blind_not_allowed: rdl:B/fit.circle.ls/basic/0001 is blind");
    assert_eq!(refused("rdl:G/", "rdl:H/"), "release_invalid: a member's id is not a dataset ID");
    assert_eq!(refused(member, &member[..14]), "release_invalid: a member's digest is malformed");
    assert_eq!(refused("rdl-release/v1", "rdl-release/v2"), "release_invalid: not rdl-release/v1");
    assert_eq!(refused(NAME, "release-0.1.0"), ReleaseError::InvalidName.to_string());
    // The digest covers none of these.
    let form = "release_invalid: not the canonical form";
    assert_eq!(refused("\"name\"", " \"name\""), form);
    assert_eq!(refused("{\"members\"", "{\"a\":\"\",\"members\""), form);
    let (first, second) = (&text[13..text.find("},{").unwrap()], format!("{{\"digest\":\"{next}"));
    assert_eq!(refused(&second, &format!("{{{first}}},{second}")), form);
    let members = text.find("],").unwrap();
    let empty = format!("{{\"members\":[{}", &text[members..]);
    assert_eq!(
        RdlRelease::from_json(empty.as_bytes()).unwrap_err().to_string(),
        "release_invalid: no members or too many"
    );
    for not_one in ["", "[]", "{}", "null"] {
        assert_eq!(RdlRelease::from_json(not_one.as_bytes()).unwrap_err().code(), "release_invalid");
    }
}

fn opened(release: &RdlRelease, id: &str, digest: &Digest) -> RdlDataset {
    release.open_record(id, &read(&format!("freeze/release/{}", record_path(digest)))).unwrap()
}

/// A release file with the given members and the right digest, as anybody can write it.
fn by_hand(members: &[(&str, &str)]) -> Vec<u8> {
    let members: Vec<String> = members.iter().map(|(id, d)| format!(r#"{{"digest":"{d}","id":"{id}"}}"#)).collect();
    let body = format!(r#""members":[{}],"name":"{NAME}","schema":"rdl-release/v1""#, members.join(","));
    let suite = sha256(format!("{{{body}}}").as_bytes());
    format!(r#"{{{body},"suite_digest":"{suite}"}}"#).into_bytes()
}

fn sha256(bytes: &[u8]) -> Digest {
    Digest::from_bytes(fid_canon::digest_bytes(bytes).0)
}

/// AC-6: a release file with a right digest that freezing would never have written.
#[test]
fn ac6_a_release_written_by_hand() {
    let id = "rdl:G/fit.line.ls/basic/0001";
    let open = |text: &[u8]| {
        let release = RdlRelease::from_json(&by_hand(&[(id, sha256(text).as_str())])).unwrap();
        release.open_record(id, text).map(|r| r.id().to_string()).map_err(|e| e.code())
    };
    let canonical = |file: &str| {
        let value = fid_canon::parse(&read(&format!("format/valid/{file}"))).unwrap();
        String::from_utf8(fid_canon::to_canonical_bytes(&value).unwrap()).unwrap()
    };
    let good = canonical("g_line_0001.json");
    assert_eq!(open(good.as_bytes()), Ok(id.to_string()));
    // Another record and a blind one under the ID of a member.
    assert_eq!(open(canonical("x_reference_only.json").as_bytes()), Err("record_mismatch"));
    assert_eq!(open(canonical("b_plane_0001.json").as_bytes()), Err("record_mismatch"));
    assert_eq!(open(good.replace("\"agree\"", "\"disagree\"").as_bytes()), Err("cross_check_open"));
    assert_eq!(open(b"{}"), Err("record_invalid"));
    // The record of the member, but not in the canonical form.
    assert_eq!(open(format!("{good}\n").as_bytes()), Err("record_mismatch"));
}

/// The largest release fits, and one with more members is refused.
#[test]
fn limits_of_a_release() {
    let id = format!("rdl:G/fit.{}.ls/{}/0001", "a".repeat(121), "c".repeat(64));
    assert!(fid_rdl::parse_id(&id).is_some());
    for longer in [id.replace(".ls/", "a.ls/"), id.replace("c/", "cc/")] {
        assert!(fid_rdl::parse_id(&longer).is_none());
    }
    let digest = sha256(b"");
    let one = by_hand(&[(&id, digest.as_str())]).len();
    let member = by_hand(&[(&id, digest.as_str()), (&id, digest.as_str())]).len() - one;
    assert!(one + (MAX_SELECTION_LINES - 1) * member + 64 <= MAX_RELEASE_BYTES);

    let reason = |n: usize| {
        let text = format!(r#"{{"members":[{}""],"name":"{NAME}","schema":"rdl-release/v1"}}"#, r#""","#.repeat(n - 1));
        RdlRelease::from_json(text.as_bytes()).unwrap_err().to_string()
    };
    assert_eq!(reason(MAX_SELECTION_LINES), "release_invalid: a member is not an object");
    assert_eq!(reason(MAX_SELECTION_LINES + 1), "release_invalid: no members or too many");
}

/// AC-5: the files of a release are tied to its digests.
#[test]
fn ac5_the_files_of_a_release() {
    let release = RdlRelease::from_json(&release_file()).unwrap();
    let mut inputs = 0;
    for (id, digest) in release.members() {
        let bytes = read(&format!("freeze/release/{}", record_path(digest)));
        let record = release.open_record(id, &bytes).unwrap();
        assert_eq!(record.id(), id);
        for input in record.inputs() {
            let data = read(&format!("freeze/release/{}", input_path(&input.digest)));
            assert_eq!(check_input(input, &data), Ok(()));
            let mut changed = data;
            changed.push(b'\n');
            let refused = Err(ReleaseError::InputMismatch { role: input.role.clone() });
            assert_eq!(check_input(input, &changed), refused);
            assert_eq!(check_input(input, b""), refused);
            // The points of another record.
            let other = release.members().flat_map(|(i, d)| opened(&release, i, d).inputs().to_vec());
            let other = other.into_iter().find(|o| o.digest != input.digest).unwrap();
            assert_eq!(check_input(input, &read(&format!("freeze/release/{}", input_path(&other.digest)))), refused);
            inputs += 1;
        }
    }
    assert_eq!(inputs, 8);

    let (id, digest) = release.members().next().unwrap();
    let bytes = read(&format!("freeze/release/{}", record_path(digest)));
    let changed = String::from_utf8(bytes.clone()).unwrap().replacen("0.1.0", "0.1.1", 1);
    assert!(RdlDataset::from_json(changed.as_bytes()).is_ok());
    let id = id.to_string();
    assert_eq!(release.open_record(&id, changed.as_bytes()), Err(ReleaseError::RecordMismatch { id: id.clone() }));
    // A valid record in the place of another one.
    let other = release.members().nth(1).unwrap().0.to_string();
    assert_eq!(release.open_record(&other, &bytes), Err(ReleaseError::RecordMismatch { id: other }));
    // The same record in another form.
    let spaced = [b" ".as_slice(), &bytes].concat();
    assert_eq!(release.open_record(&id, &spaced), Err(ReleaseError::RecordMismatch { id: id.clone() }));
    // An error never repeats text that is no ID.
    assert_eq!(release.open_record("a\nsecret", &bytes), Err(ReleaseError::SelectionInvalid { line: 0 }));
    assert_eq!(release.open_record(BLIND, &bytes), Err(ReleaseError::NotAMember { id: BLIND.to_string() }));
}
