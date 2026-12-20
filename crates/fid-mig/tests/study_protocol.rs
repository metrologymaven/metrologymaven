//! MIG.STUDY.PROTO through an approved JSON root.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_bus::{
    policy::fs::Roots,
    principal::{Channel, ChannelKind, Identity, PrincipalId, SessionId, SessionKey, SessionTable},
};
use fid_canon::CValue as V;
use fid_mig::study::proto::{command_def, DeclarationError, StudyStore, PROTOCOL, VERSION};
use std::collections::BTreeMap;
struct Script(SessionKey);
impl Channel for Script {
    fn kind(&self) -> ChannelKind {
        ChannelKind::Cli
    }
    fn authenticated_identity(&self) -> Option<Identity> {
        Some(Identity::new(PrincipalId::new("fixture").unwrap()))
    }
    fn session(&self) -> &SessionKey {
        &self.0
    }
}
fn s(v: &str) -> V {
    V::Str(v.into())
}
fn input(path: &str) -> V {
    V::Obj(BTreeMap::from([("declaration".into(), s(path))]))
}
#[test]
fn declaration_is_immutable_and_replays_identically() {
    assert!(PROTOCOL.contains(VERSION));
    assert_eq!(command_def().unwrap().id.to_string(), "correlate.declare_study");
    let mut sessions = SessionTable::new();
    let channel = Script(sessions.open_session(SessionId::new("session").unwrap()).unwrap());
    let principal = sessions.derive_principal(&channel).unwrap();
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("fixtures/mig/study/proto");
    let roots = Roots::from_value(&V::Arr(vec![V::Obj(BTreeMap::from([
        ("id".into(), s("sample")),
        ("kind".into(), s("import")),
        ("path".into(), s(dir.to_str().unwrap())),
        ("extensions".into(), V::Arr(vec![s("json")])),
    ]))]))
    .unwrap();
    let mut store = StudyStore::default();
    let declare = |store: &mut StudyStore, h: &str| store.declare(&principal, &roots, &input(h));
    for h in ["ref-decl.json", "root:sample/../ref-decl.json", "root:sample/ref-decl.digest"] {
        assert!(declare(&mut store, h).is_err())
    }
    assert_eq!(
        declare(&mut store, "root:sample/incumbent-nosettings.json").unwrap_err(),
        DeclarationError::Incomplete(vec!["comparator.settings".into()])
    );
    assert_eq!(declare(&mut store, "root:sample/bad-digest.json").unwrap_err().code(), "declaration_dataset_mismatch");
    assert_eq!(
        declare(&mut store, "root:sample/bad-threshold.json").unwrap_err().code(),
        "declaration_threshold_invalid"
    );
    assert_eq!(declare(&mut store, "root:sample/amendment.json").unwrap_err().code(), "declaration_incomplete");
    assert!(store.journal().is_empty());
    let handle = "root:sample/ref-decl.json";
    let result = declare(&mut store, handle).unwrap();
    let first = store.get("REF-001").unwrap();
    let expected = include_str!("../../../fixtures/mig/study/proto/ref-decl.digest").trim();
    assert_eq!(first.digest.as_str(), expected);
    assert_eq!(first.datasets.len(), 2);
    assert_eq!(first.thresholds.len(), 3);
    let mut duplicate = StudyStore::default();
    assert_eq!(duplicate.replay(first.canonical_bytes(), b"{}").unwrap_err(), DeclarationError::Replay);
    assert_eq!(duplicate.replay(first.canonical_bytes(), &store.journal()[0]).unwrap(), result);
    assert_eq!(duplicate.journal(), store.journal());
    assert_eq!(declare(&mut store, handle).unwrap_err(), DeclarationError::AlreadyDeclared);
    assert_eq!(store.journal().len(), 1);
    declare(&mut store, "root:sample/amendment.json").unwrap();
    assert_eq!(store.get("REF-002").unwrap().amends.as_deref(), Some("REF-001"));
    assert_eq!(store.get("REF-001").unwrap().digest.as_str(), expected);
}
