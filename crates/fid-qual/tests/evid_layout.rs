//! Acceptance criteria of spec node QUAL.EVID.LAYOUT. The fixtures, the codes of the cases and the
//! signature come from `fixtures/qual/evid/layout/make_fixtures.py`, not from this crate.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_qual::evid::layout::{
    Channel, EvidError, Member, MemberKind, PassStatus, Statement, MAX_STATEMENT_BYTES, PAYLOAD_TYPE,
};
use fid_sign_core::{verify_json, Envelope, SigError};
use std::path::{Path, PathBuf};

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures")
}

fn read(name: &str) -> Vec<u8> {
    std::fs::read(fixtures().join("qual/evid/layout").join(name)).unwrap()
}

fn list(name: &str) -> Vec<CValue> {
    let CValue::Arr(items) = parse(&read(name)).unwrap() else { panic!("{name} is no list") };
    items
}

fn members() -> Vec<Member> {
    list("members.json").iter().map(|m| Member::from_value(m).unwrap()).collect()
}

fn golden() -> Statement {
    Statement::from_json(&read("statement.golden.json")).unwrap()
}

fn one(m: Member) -> Result<Statement, EvidError> {
    Statement::new("1.4.0", Channel::Stable, COMMIT, vec![m])
}

#[test]
fn ac1_the_order_of_the_members_does_not_matter() {
    let commit = golden().commit().to_string();
    let mut members = members();
    for _ in 0..members.len() {
        members.rotate_left(1);
        let s = Statement::new("1.4.0", Channel::Stable, &commit, members.clone()).unwrap();
        assert_eq!(s.to_json().unwrap(), read("statement.golden.json"));
    }
    members.reverse();
    let s = Statement::new("1.4.0", Channel::Stable, &commit, members).unwrap();
    assert_eq!(s.to_json().unwrap(), read("statement.golden.json"));
}

#[test]
fn the_golden_statement_reads_back() {
    let s = golden();
    assert_eq!((s.release(), s.channel()), ("1.4.0", Channel::Stable));
    assert_eq!(s.members().iter().map(|m| m.kind).collect::<Vec<_>>(), MemberKind::ALL);
    let restricted: Vec<&Member> = s.members().iter().filter(|m| !m.published).collect();
    assert_eq!(restricted.len(), 1);
    assert_eq!(restricted[0].kind, MemberKind::ValidationReport);
    assert_eq!((restricted[0].pass_status, restricted[0].size), (Some(PassStatus::Pass), 120_034));
    assert!(restricted[0].omission_reason.as_deref().unwrap().starts_with("The terms of the \"external\" test"));
}

#[test]
fn ac2_a_restricted_member_needs_a_reason() {
    let restricted = members().into_iter().find(|m| !m.published).unwrap();
    let path = restricted.path.clone();
    let e = one(Member { omission_reason: None, ..restricted }).unwrap_err();
    assert_eq!(e, EvidError::Restricted(path));
    assert!(e.to_string().starts_with("EVID-RESTRICTED(\"validation_report/validation.json\"): "), "{e}");
}

#[test]
fn ac3_a_path_stays_in_the_bundle() {
    let m = members().swap_remove(0);
    let e = one(Member { path: "../x".into(), ..m.clone() }).unwrap_err();
    assert_eq!(e, EvidError::Path("../x".into()));
    // A path from outside is cut, and its line break does not reach the message.
    let e = one(Member { path: "a\n".repeat(500), ..m }).unwrap_err().to_string();
    assert!(e.len() < 250 && !e.contains('\n'), "{e}");
}

#[test]
fn ac4_the_golden_envelope_verifies() {
    let envelope = read("statement.golden.dsse.json");
    let pem = std::fs::read_to_string(fixtures().join("dsse/keys/ed25519-test.pub.pem")).unwrap();
    verify_json(&envelope, &pem).unwrap();
    let read_back = Envelope::from_json(&envelope).unwrap();
    assert_eq!(read_back.payload_type, PAYLOAD_TYPE);
    assert_eq!(read_back.payload, read("statement.golden.json"));
    assert_eq!(Statement::from_json(&read_back.payload).unwrap(), golden());
    // The type is signed too.
    let other = Envelope { payload_type: "application/vnd.in-toto+json".into(), ..read_back };
    assert_eq!(verify_json(&other.to_json().unwrap(), &pem).unwrap_err(), SigError::Invalid);
}

/// Each case has the code that the reader must give. The fixture script checks the same cases
/// against the JSON Schema.
#[test]
fn every_case_gives_its_code() {
    let mut seen = std::collections::BTreeSet::new();
    for case in list("cases.json") {
        let CValue::Obj(case) = case else { panic!("a case is an object") };
        let bytes = to_canonical_bytes(&case["statement"]).unwrap();
        let got = Statement::from_json(&bytes);
        let code = got.as_ref().err().map(|e| CValue::Str(e.code().into())).unwrap_or(CValue::Null);
        assert_eq!(code, case["code"], "{:?}: {got:?}", case["name"]);
        if let Ok(s) = &got {
            assert_eq!(s.to_json().unwrap(), bytes);
        }
        seen.extend(got.err().map(|e| e.code()));
    }
    assert_eq!(seen.len(), 5, "{seen:?}");
}

#[test]
fn only_the_canonical_bytes_are_read() {
    let text = String::from_utf8(read("statement.golden.json")).unwrap();
    let spaced = text.replace("\":\"", "\": \"");
    let escaped = text.replacen("stable", "stabl\\u0065", 1);
    let twice = text.replacen("{\"channel\":\"stable\"", "{\"channel\":\"stable\",\"channel\":\"stable\"", 1);
    for other in [format!("{text}\n"), format!("\u{feff}{text}"), spaced, escaped, twice, String::new()] {
        assert_ne!(other, text);
        assert_eq!(Statement::from_json(other.as_bytes()).unwrap_err().code(), "EVID-SCHEMA", "{other}");
    }
    // The message names the schema, not a field that a later one may add.
    let later =
        text.replacen("{\"channel\"", "{\"added\":\"x\",\"channel\"", 1).replacen("statement/1", "statement/2", 1);
    let e = Statement::from_json(later.as_bytes()).unwrap_err();
    assert_eq!(e.to_string(), "EVID-SCHEMA: schema must be qual-evidence-statement/1");
    assert_eq!(Statement::from_json(&vec![b' '; MAX_STATEMENT_BYTES + 1]).unwrap_err().code(), "EVID-SCHEMA");
}

/// What a caller builds is held to the same rules as what is read.
#[test]
fn new_refuses_what_the_reader_refuses() {
    let m = members().swap_remove(0);
    for bad in [
        Member { size: 0, ..m.clone() },
        Member { size: 1_000_000_000_000_000, ..m.clone() },
        Member { sha256: "0".repeat(63), ..m.clone() },
    ] {
        assert_eq!(one(bad).unwrap_err().code(), "EVID-SCHEMA");
    }
    assert_eq!(Statement::new("1.4.0", Channel::Stable, COMMIT, vec![]).unwrap_err().code(), "EVID-SCHEMA");
    assert_eq!(Statement::new("1.4.0", Channel::Beta, COMMIT, vec![m]).unwrap_err().code(), "EVID-SCHEMA");
    assert!(MemberKind::ALL.windows(2).all(|w| w[0].name() < w[1].name()));
    assert!(MemberKind::ALL.iter().all(|k| MemberKind::parse(k.name()) == Some(*k)));
}

/// The largest statement that the limits allow can be read again.
#[test]
fn the_largest_statement_fits() {
    let mut many: Vec<Member> = (0..1000)
        .map(|i| Member {
            kind: MemberKind::ValidationReport,
            path: format!("validation_report/{i:04}{}", "x".repeat(98)),
            sha256: "f".repeat(64),
            size: 999_999_999_999_999,
            published: false,
            pass_status: Some(PassStatus::Fail),
            omission_reason: Some("\u{1f4a0}".repeat(500)),
        })
        .collect();
    let s = Statement::new("1.4.0", Channel::Stable, COMMIT, many.clone()).unwrap();
    let bytes = s.to_json().unwrap();
    assert!(bytes.len() <= MAX_STATEMENT_BYTES, "{}", bytes.len());
    assert_eq!(Statement::from_json(&bytes).unwrap(), s);
    many.extend(members().into_iter().take(1));
    assert_eq!(Statement::new("1.4.0", Channel::Stable, COMMIT, many).unwrap_err().code(), "EVID-SCHEMA");
}

/// A file that nobody has checked yet must not fill the memory or the message.
#[test]
fn a_file_of_the_wrong_form_gives_a_short_message() {
    let twice = format!("{{\"{0}\":1,\"{0}\":2}}", "k".repeat(100_000));
    let many = format!("{{\"members\":[{}0]}}", "0,".repeat(1_000_000));
    for (bytes, message) in [(twice, "is there twice"), (many, "cannot be read as JSON")] {
        let e = Statement::from_json(bytes.as_bytes()).unwrap_err();
        let shown = e.to_string();
        assert!(e.code() == "EVID-SCHEMA" && shown.contains(message) && shown.len() < 200, "{shown:.300}");
    }
}
