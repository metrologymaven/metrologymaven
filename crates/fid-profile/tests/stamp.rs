//! Acceptance criteria of TRUST.PROFILE.GATE.STAMP, on the journals of `fixtures/profile/stamp`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{digest_bytes, parse, CValue};
use fid_profile::query::{SelectionSlot, StoredSelection};
use fid_profile::stamp::{check_consistency, digest_at, read_entries, session_digest, stamp, Says, StampEntry, Start};
use fid_profile::ProfileName;
use fid_types::Digest;
use std::path::{Path, PathBuf};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/profile").join(name)
}

/// The digest that is pinned for a profile.
fn pinned(name: &str) -> Digest {
    let CValue::Obj(all) = parse(&std::fs::read(fixture("digests.json")).unwrap()).unwrap() else { panic!() };
    let CValue::Str(digest) = &all[name] else { panic!() };
    Digest::parse(digest).unwrap()
}

fn active(name: ProfileName) -> SelectionSlot {
    SelectionSlot::new(StoredSelection::Named { name, tenant_file: None })
}

fn journal(name: &str) -> Vec<StampEntry> {
    read_entries(&std::fs::read(fixture("stamp").join(format!("{name}.jsonl"))).unwrap()).unwrap()
}

/// AC-1, as far as this crate goes: the value for the header. The journal has no field for it yet.
#[test]
fn ac1_a_session_gets_the_digest_of_the_active_profile() {
    assert_eq!(session_digest(&active(ProfileName::Regulated).query()).unwrap(), pinned("regulated"));
    assert_eq!(session_digest(&SelectionSlot::unset().query()).unwrap(), pinned("lean"));
}

#[test]
fn ac2_the_stamp_is_the_document_and_its_digest() {
    for (name, pin) in [(ProfileName::Lean, "lean"), (ProfileName::AssistiveOnly, "assistive_only")] {
        let made = stamp(&active(name).query()).unwrap();
        assert_eq!((made.name, made.digest), (name, pinned(pin)));
        assert_eq!(made.digest.to_bytes(), digest_bytes(&made.document).0);
    }
    let broken = SelectionSlot::new(StoredSelection::CanonicalDocument(b"{}".to_vec()));
    assert_eq!(stamp(&broken.query()).unwrap_err().code(), "profile.malformed");
}

#[test]
fn ac3_the_digest_in_force_follows_the_journal() {
    let j = journal("change-mid-session");
    let (lean, regulated) = (Some(pinned("lean")), Some(pinned("regulated")));
    assert_eq!(
        [0, 1, 11, 12, 13, 14, 99].map(|s| digest_at(&j, s)),
        [None, lean, lean, regulated, regulated, regulated, regulated]
    );
    let j = journal("no-change");
    assert_eq!([12, 13, 14].map(|s| digest_at(&j, s)), [lean; 3], "only main counts");
    let j = journal("removed-content");
    let assistive = Some(pinned("assistive_only"));
    assert_eq!([11, 12, 13, 14].map(|s| digest_at(&j, s)), [lean, None, None, assistive]);
    let j = journal("old-headers");
    assert_eq!([1, 2, 3, 4].map(|s| digest_at(&j, s)), [None, None, regulated, regulated]);
}

#[test]
fn ac4_a_header_that_disagrees_is_found() {
    let found = |name: &str, start| check_consistency(&journal(name), start).map_err(|e| (e.code(), e.to_string()));
    for name in ["change-mid-session", "no-change", "old-headers"] {
        assert_eq!(found(name, Start::Genesis), Ok(()), "{name}");
        assert_eq!(found(name, Start::Segment), Ok(()), "{name}");
    }
    let at = |r: Result<(), (&'static str, String)>, seq: u64| {
        let (code, text) = r.unwrap_err();
        assert!(code == "profile.stamp_mismatch" && text.contains(&format!("entry {seq} has")), "{text}");
    };
    at(found("edited-header", Start::Segment), 14);
    // Only whoever has the journal from its beginning knows that it began with Lean.
    at(found("edited-first-header", Start::Genesis), 1);
    assert_eq!(found("edited-first-header", Start::Segment), Ok(()));
    // After a change that nobody can read, the next header is believed and the one after it checked.
    at(found("removed-content", Start::Genesis), 15);
}

#[test]
fn what_is_no_entry_is_refused() {
    let digest = pinned("lean");
    let header = |seq: &str, rest: &str| format!(r#"{{"header":{{"branch":"main","kind":{rest},"seq":"{seq}"}}}}"#);
    let session = |d: &str| format!(r#""session_header","session":{{"profile_digest":{d}}}"#);
    let good = header("4", &session(&format!("\"{digest}\"")));
    let read = |t: &str| read_entries(t.as_bytes());
    assert_eq!(read(&format!("{good}\n")).unwrap(), [StampEntry { seq: 4, says: Says::Session(Some(digest)) }]);
    let set = r#""command","command":{"id":"sign.set_profile","major":1}"#;
    assert_eq!(read(&header("5", set)).unwrap(), [StampEntry { seq: 5, says: Says::Set(None) }]);
    for bad in [
        "x",
        "[]",
        "{}",
        r#"{"header":{"kind":"command","seq":"1"}}"#,
        &header("-1", r#""head_move""#),
        &header("1", &session("\"sha256:00\"")),
        &header("1", &session("null")),
        &header("1", r#""session_header""#),
        &format!("{good}\n{good}"),
        &header("1", set).replace("}}", r#"},"payload":{"events":[{"type":"ProfileSet","body":{}}]}}"#),
        &header("1", set).replace("}}", r#"},"payload":{"events":7}}"#),
    ] {
        let e = read(bad).map_err(|e| e.code());
        assert_eq!(e, Err("profile.malformed"), "{bad}");
    }
}
