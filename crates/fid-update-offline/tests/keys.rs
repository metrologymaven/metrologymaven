//! Acceptance criteria of spec node PLAT.DEPLOY.UPDATE.KEYROT over
//! `fixtures/plat/deploy/update/keys/` (test keys, written by `make_fixtures.py`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_sign_core::PublicKey;
use fid_update_offline::keys::{KeyClass, KeySet, TooManyTransitions, TransitionOutcome};
use std::path::Path;

fn read(name: &str) -> Vec<u8> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/plat/deploy/update/keys");
    std::fs::read(dir.join(name)).unwrap()
}

fn key(name: &str) -> PublicKey {
    PublicKey::from_pem(&String::from_utf8(read(&format!("{name}.pem"))).unwrap()).unwrap()
}

fn all() -> Vec<PublicKey> {
    ["A", "B", "C", "D", "N"].map(key).to_vec()
}

fn shipped() -> KeySet {
    KeySet::from_installed([(KeyClass::Release, key("A")), (KeyClass::Nightly, key("N"))])
}

fn names(set: &KeySet) -> Vec<&'static str> {
    ["A", "B", "C", "D", "N"].into_iter().filter(|n| set.keys().contains_key(&key(n).fingerprint())).collect()
}

/// REQ-001: the shipped nightly key is not trusted.
#[test]
fn an_installation_trusts_its_release_keys() {
    assert_eq!(names(&shipped()), ["A"]);
}

/// AC-1 and AC-2: a chain is followed whatever the order, each key from its first version on.
#[test]
fn ac1_ac2_a_chain_of_transitions_is_followed() {
    let (ab, bc) = (read("a-to-b.dsse.json"), read("b-to-c.dsse.json"));
    let (set, reports) = shipped().extend(&[ab.clone(), bc.clone()], &all()).unwrap();
    assert_eq!(names(&set), ["A", "B", "C"]);
    let c = &set.keys()[&key("C").fingerprint()];
    assert_eq!(c.from_version.as_ref().unwrap().to_string(), "1.3.0");
    assert_eq!(c.via, [key("A").fingerprint(), key("B").fingerprint()]);
    assert_eq!(set.keys()[&key("A").fingerprint()].from_version, None);
    assert!(reports.iter().all(|r| r.outcome == TransitionOutcome::Added));
    assert_eq!(reports[0].published_at.as_deref(), Some("2027-03-01T00:00:00Z"));
    assert_eq!(shipped().extend(&[bc.clone(), ab], &all()).unwrap(), (set, reports));
    // The middle of the chain is needed.
    let (set, reports) = shipped().extend(&[bc], &all()).unwrap();
    assert_eq!((names(&set), reports[0].outcome), (vec!["A"], TransitionOutcome::UntrustedSigner));
}

/// AC-3, AC-4 and what else adds no key.
#[test]
fn ac3_ac4_a_bad_statement_adds_no_key() {
    let mut altered = read("a-to-b.dsse.json");
    let at = altered.windows(11).position(|w| w == b"\"payload\":\"").unwrap() + 20;
    altered[at] = if altered[at] == b'A' { b'B' } else { b'A' };
    for (statement, outcome) in [
        (read("a-to-d-signed-by-d.dsse.json"), TransitionOutcome::UntrustedSigner),
        (read("a-to-n-nightly.dsse.json"), TransitionOutcome::WrongClass),
        (altered, TransitionOutcome::Malformed),
        (b"{}".to_vec(), TransitionOutcome::Malformed),
    ] {
        let (set, reports) = shipped().extend(&[statement], &all()).unwrap();
        assert_eq!((names(&set), reports[0].outcome), (vec!["A"], outcome));
    }
    // Without the key itself, or with another in its place, nothing is trusted.
    let (set, reports) = shipped().extend(&[read("a-to-b.dsse.json")], &[key("D")]).unwrap();
    assert_eq!((names(&set), reports[0].outcome), (vec!["A"], TransitionOutcome::KeyMissing));
}

/// AC-5: 64 statements are read, 65 are refused.
#[test]
fn ac5_the_number_of_statements_is_bounded() {
    let many = vec![read("a-to-b.dsse.json"); 65];
    assert_eq!(shipped().extend(&many, &all()), Err(TooManyTransitions(65)));
    assert_eq!(names(&shipped().extend(&many[..64], &all()).unwrap().0), ["A", "B"]);
}
