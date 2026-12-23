//! CORE.JRN.CHAIN.VERIFY, bus half: what the handlers of `journal.verify_chain@1` and
//! `journal.list_entries@1` ask of the journal, and the v3 mapping of every refusal. The reads
//! themselves are tested in `fid-journal`, and over a real project in `fid-compose`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::error::BusError;
use fid_bus::handler::{
    CancelSource, CancelToken, EntityId, EntityRef, Handler, HandlerCtx, HandlerError, HandlerSet, SettingKey,
    StateView, ValidParams,
};
use fid_bus::principal::{Channel, ChannelKind, Identity, PrincipalId, SessionId, SessionKey, SessionTable};
use fid_bus::unit::Normalised;
use fid_bus::validate::{Compiled, Hooks, RefLookup};
use fid_canon::{parse, CValue};
use fid_journal::entry::HEADER_SHAPE;
use fid_journal::verify::loss::LostEnd;
use fid_journal::verify::{
    Anchor, Checked, Failure, FailureKind, ListPage, ListQuery, ReadError, VerifyOptions, VerifyReport, LIST_ENTRIES,
    VERIFY_CHAIN,
};
use fid_journal_cmd::{read_bus_error, register_history, HistoryHandler, HistoryOp, HistorySource};
use fid_types::SideEffect;
use std::sync::{Arc, Mutex};

const BUS_V3: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/core/bus/pipe/err/bus-errors.v3.json");

struct NoView;

impl StateView for NoView {
    fn entity(&self, _: &EntityId) -> Option<EntityRef<'_>> {
        None
    }
    fn head(&self) -> fid_canon::Digest {
        fid_canon::Digest([0; 32])
    }
    fn setting(&self, _: &SettingKey) -> Option<CValue> {
        None
    }
}

struct TestChannel {
    kind: ChannelKind,
    session: SessionKey,
}

impl Channel for TestChannel {
    fn kind(&self) -> ChannelKind {
        self.kind
    }
    fn authenticated_identity(&self) -> Option<Identity> {
        Some(Identity::new(PrincipalId::new("alice").unwrap()))
    }
    fn session(&self) -> &SessionKey {
        &self.session
    }
}

fn ctx(kind: ChannelKind, cancel: CancelToken) -> HandlerCtx {
    let mut table = SessionTable::new();
    let session = table.open_session(SessionId::new("s-1").unwrap()).unwrap();
    HandlerCtx::derive(&table, &TestChannel { kind, session }, 0, cancel).unwrap()
}

/// Keeps what it was asked; the answer to a verification is a failure.
#[derive(Default)]
struct Asked {
    verify: Mutex<Vec<VerifyOptions>>,
    list: Mutex<Vec<ListQuery>>,
    lost: Option<LostEnd>,
}

fn failed() -> Failure {
    Failure {
        stream: "record".into(),
        seq: Some(7),
        kind: FailureKind::Link,
        reason: "broken",
        checkpoint: None,
        detail: "not in the result".into(),
    }
}

impl HistorySource for Asked {
    fn verify(&self, opts: &VerifyOptions) -> Result<VerifyReport, ReadError> {
        self.verify.lock().unwrap().push(opts.clone());
        Ok(VerifyReport {
            stream: "record".into(),
            from_seq: 1,
            anchor: Anchor::Genesis,
            checked: Checked::default(),
            failure: Some(failed()),
            damage: None,
        })
    }

    fn list(&self, query: &ListQuery) -> Result<ListPage, ReadError> {
        self.list.lock().unwrap().push(query.clone());
        Ok(ListPage { headers: Vec::new(), next: Some("token".into()), incomplete: None })
    }

    fn lost_end(&self) -> Result<Option<LostEnd>, ReadError> {
        Ok(self.lost.clone())
    }
}

fn run(op: HistoryOp, source: &Arc<Asked>, json: &str, cx: &HandlerCtx) -> Result<CValue, HandlerError> {
    let handler = HistoryHandler::new(op, Arc::clone(source) as Arc<dyn HistorySource>);
    let params = ValidParams::for_tests(parse(json.as_bytes()).unwrap());
    let (events, result) = handler.run_with_result(&NoView, &params, cx)?;
    assert_eq!(events.len(), 0);
    Ok(result.unwrap())
}

fn refusal(r: Result<CValue, HandlerError>) -> (String, String) {
    let e = r.unwrap_err().into_bus_error();
    (e.code().as_str().to_string(), e.reason().to_string())
}

#[test]
fn both_commands_are_registered_as_reads() {
    let source: Arc<dyn HistorySource> = Arc::new(Asked::default());
    let mut set = HandlerSet::new();
    register_history(&mut set, &source).unwrap();
    for id in [VERIFY_CHAIN, LIST_ENTRIES] {
        let def = set.def(&format!("{id}@1")).unwrap();
        assert_eq!((def.id.as_str(), def.side_effect), (id, SideEffect::R0));
    }
    assert!(register_history(&mut set, &source).is_err());
}

/// REQ-018: the caller names the last entry that is there, and the event holds what is known of the lost ones.
#[test]
fn a_loss_is_accepted_with_its_last_entry_only() {
    let human = ctx(ChannelKind::Gui, CancelToken::never());
    let hash = |n: u8| format!("sha256:{}", format!("{n:02x}").repeat(32));
    let ask = |lost: Option<LostEnd>, json: &str| {
        let source: Arc<dyn HistorySource> = Arc::new(Asked { lost, ..Asked::default() });
        let handler = HistoryHandler::new(HistoryOp::AcceptLoss, source);
        handler.run_with_result(&NoView, &ValidParams::for_tests(parse(json.as_bytes()).unwrap()), &human)
    };
    let lost = LostEnd {
        last: (7, fid_canon::Digest([7; 32])),
        entries: [[9; 32], [8; 32]].into_iter().collect(),
        known_to: Some(10),
    };
    let (events, result) = ask(Some(lost.clone()), r#"{"last_entry":"7"}"#).unwrap();
    assert_eq!(result.unwrap(), parse(br#"{"known_lost":"2","last_entry":"7"}"#).unwrap());
    let [event] = &events[..] else { panic!("{events:?}") };
    assert_eq!(event.type_id().as_str(), "LostEntriesAccepted");
    let want = format!(
        r#"{{"entries":["{}","{}"],"known_to":"10","last_entry":"7","last_hash":"{}"}}"#,
        hash(8),
        hash(9),
        hash(7)
    );
    assert_eq!(event.body(), &parse(want.as_bytes()).unwrap());
    let none = |r: Result<_, HandlerError>| refusal(r.map(|_| CValue::Null));
    for (lost, json) in [(Some(lost.clone()), r#"{"last_entry":"8"}"#), (None, r#"{"last_entry":"7"}"#)] {
        assert_eq!(none(ask(lost, json)), ("precondition".to_string(), "false".to_string()));
    }
    for json in ["{}", r#"{"last_entry":"x"}"#] {
        assert_eq!(none(ask(Some(lost.clone()), json)).0, "validation");
    }
}

/// Every parameter reaches the read, and what is left out stays left out.
#[test]
fn the_parameters_reach_the_journal() {
    let source = Arc::new(Asked::default());
    let human = ctx(ChannelKind::Gui, CancelToken::never());
    let list = r#"{"stream":"record","branch":"main","from_seq":"2","to_seq":"18446744073709551615",
        "command":"a.b@1","principal_kind":"agent","page_token":"t"}"#;
    let page = run(HistoryOp::List, &source, list, &human).unwrap();
    assert_eq!(page, parse(br#"{"headers":[],"next":"token"}"#).unwrap());
    run(HistoryOp::List, &source, "{}", &human).unwrap();
    let full = ListQuery {
        stream: Some("record".into()),
        branch: Some("main".into()),
        from_seq: Some(2),
        to_seq: Some(u64::MAX),
        command: Some("a.b@1".into()),
        principal_kind: Some("agent".into()),
        page_token: Some("t".into()),
    };
    assert_eq!(*source.list.lock().unwrap(), [full, ListQuery::default()]);

    run(HistoryOp::Verify, &source, r#"{"stream":"record","from_seq":"3"}"#, &human).unwrap();
    run(HistoryOp::Verify, &source, "{}", &human).unwrap();
    let asked = source.verify.lock().unwrap();
    assert_eq!((asked[0].stream.as_deref(), asked[0].from_seq), (Some("record"), Some(3)));
    assert_eq!((asked[1].stream.as_deref(), asked[1].from_seq), (None, None));
}

/// A chain that does not verify is the answer, and no error.
#[test]
fn a_failed_verification_is_a_result() {
    let source = Arc::new(Asked::default());
    let human = ctx(ChannelKind::Cli, CancelToken::never());
    let CValue::Obj(result) = run(HistoryOp::Verify, &source, "{}", &human).unwrap() else { panic!() };
    assert_eq!(result["ok"], CValue::Bool(false));
    let want = parse(br#"{"kind":"link","reason":"broken","seq":"7","stream":"record"}"#).unwrap();
    assert_eq!(result["failure"], want);
}

/// Each caller gets its bounds, the one of the diff on entries, and the cancel flag of the call is the one that the
/// walk reads.
#[test]
fn the_walk_is_bounded_and_can_be_cancelled() {
    let source = Arc::new(Asked::default());
    let cancel = CancelSource::new();
    for (kind, entries, blobs) in [
        (ChannelKind::Gui, 10_000_000, 1_000_000),
        (ChannelKind::Cli, 10_000_000, 1_000_000),
        (ChannelKind::Mcp, 1_000_000, 500_000),
    ] {
        run(HistoryOp::Verify, &source, "{}", &ctx(kind, cancel.token())).unwrap();
        let opts = source.verify.lock().unwrap().pop().unwrap();
        assert_eq!((opts.max_entries, opts.max_blobs), (entries, blobs), "{kind:?}");
        assert!(!opts.cancel.unwrap()());
    }
    run(HistoryOp::Verify, &source, "{}", &ctx(ChannelKind::Gui, cancel.token())).unwrap();
    cancel.cancel();
    let flag = source.verify.lock().unwrap().pop().unwrap().cancel.unwrap();
    assert!(flag());
    for op in HistoryOp::ALL {
        let r = run(op, &source, "{}", &ctx(ChannelKind::Gui, cancel.token()));
        assert_eq!(refusal(r), ("cancelled".into(), "requested".into()));
    }
    assert!(source.verify.lock().unwrap().is_empty() && source.list.lock().unwrap().is_empty());
}

/// The schema lets a number through that is no 64-bit one.
#[test]
fn a_sequence_out_of_range_is_refused() {
    let source = Arc::new(Asked::default());
    let human = ctx(ChannelKind::Gui, CancelToken::never());
    for (op, field) in [(HistoryOp::Verify, "from_seq"), (HistoryOp::List, "from_seq"), (HistoryOp::List, "to_seq")] {
        let r = run(op, &source, &format!(r#"{{"{field}":"18446744073709551616"}}"#), &human);
        assert_eq!(refusal(r), ("validation".into(), "bad_range".into()), "{field}");
    }
    let r = run(HistoryOp::List, &source, r#"{"branch":1}"#, &human);
    assert_eq!(refusal(r), ("validation".into(), "schema".into()));
}

/// Every refusal keeps its code and reason, and both are in the frozen v3 catalogue.
#[test]
fn refusals_map_to_v3() {
    let v3 = fid_bus::parse_catalog(&std::fs::read(BUS_V3).unwrap()).unwrap();
    for e in [
        ReadError::UnknownStream("x".into()),
        ReadError::UnknownBranch("x".into()),
        ReadError::BadRange("x".into()),
        ReadError::BadParam("x".into()),
        ReadError::BadToken,
        ReadError::StaleToken,
        ReadError::InputLimit("x".into()),
        ReadError::Cancelled,
        ReadError::Storage("x".into()),
        ReadError::Corrupt(failed()),
    ] {
        let b = read_bus_error(&e);
        assert_eq!((b.code().as_str(), b.reason()), e.bus_code(), "{e}");
        assert!(v3.get(b.code().as_str()).is_some_and(|r| r.contains(b.reason())), "{e} not in v3");
        assert_eq!(HandlerError::Refused(b.clone()).into_bus_error(), b);
    }
}

/// Every header that the checker accepts fits the schema of the list, which the bus holds results to,
/// and nothing else does. The schema is made from the shapes of the checker.
#[test]
fn the_list_has_the_schema_of_a_header() {
    struct NoHooks;
    impl Hooks for NoHooks {
        fn literal(&self, _: &str, _: &CValue) -> Result<Normalised, BusError> {
            panic!("no quantities")
        }
        fn entity(&self, _: &str) -> RefLookup {
            RefLookup::Missing
        }
    }
    let defs = fid_journal::verify::command_defs().unwrap();
    let schema =
        Compiled::compile(&defs.iter().find(|d| d.id == LIST_ENTRIES.trim_end_matches("@1")).unwrap().result_schema);
    let schema = schema.unwrap();
    let page = |header: &CValue| CValue::Obj([("headers".to_string(), CValue::Arr(vec![header.clone()]))].into());
    let fits = |header: &CValue| schema.evaluate(&page(header), &NoHooks).is_ok();

    // Of every schema version.
    let mut vectors = Vec::new();
    for file in ["vectors", "replay_record", "profile_digest", "promoted"] {
        let file = format!("{}/../../fixtures/core/jrn/entry/{file}.json", env!("CARGO_MANIFEST_DIR"));
        let mut read = parse(&std::fs::read(file).unwrap()).unwrap();
        if let CValue::Obj(o) = &mut read {
            read = o.remove("vectors").unwrap();
        }
        let CValue::Arr(read) = read else { panic!("vectors") };
        vectors.extend(read);
    }
    let mut keys = std::collections::BTreeSet::new();
    for v in &vectors {
        let CValue::Obj(v) = v else { panic!("a vector") };
        let header = match &v["header"] {
            CValue::Str(text) => parse(text.as_bytes()).unwrap(),
            header => header.clone(),
        };
        assert!(fits(&header), "{:?}", v["name"]);
        let CValue::Obj(members) = &header else { panic!("a header") };
        keys.extend(members.keys().cloned());
        for (key, value) in
            [("more", CValue::Null), ("hash", CValue::Str("sha256:0".into())), ("seq", CValue::Num(1.0))]
        {
            let mut changed = members.clone();
            changed.insert(key.to_string(), value);
            assert!(!fits(&CValue::Obj(changed)), "{key}");
        }
        // The fixtures have small numbers only.
        let mut late = members.clone();
        late.insert("seq".to_string(), CValue::Str("9007199254740991".to_string()));
        assert!(fits(&CValue::Obj(late)));
    }
    // The fixtures have every member that a header can have.
    let all: Vec<&str> = HEADER_SHAPE.props.iter().map(|(key, _)| *key).collect();
    assert_eq!(keys, all.iter().map(|k| (*k).to_string()).collect());
}
