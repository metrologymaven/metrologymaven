//! CORE.RPL.RETGT.REBASE, decision D-124: AC-1 to AC-6 on the small world of the fixtures.
#![cfg(not(target_family = "wasm"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, CValue, Digest};
use fid_journal::{
    build, AiAssistance, CommandDraft, DraftBody, EntryDraft, EntryTime, Field, HeadMove, Manifests, ObservedInput,
    OutputDigest, PrincipalDraft, PrincipalKind, RecordedCall, RecordedSalts, ReplayRecord, Salt, SessionInfo,
    VerifiedEntry, FIRST_SEQ, GENESIS_PREV,
};
use fid_replay::rebase::{
    rebase, Entries, LeftOut, RebaseError, RebaseResult, Stop, Target, MAX_STEPS, READS_THE_JOURNAL,
};
use fid_replay::{CancelCheck, NeverCancel, ReplayOutcome};
use fid_types::{Determinism, SideEffect};
use std::cell::Cell;
use std::collections::BTreeMap;

type World = BTreeMap<String, f64>;

fn obj(v: &CValue) -> &BTreeMap<String, CValue> {
    let CValue::Obj(o) = v else { panic!("no object: {v:?}") };
    o
}

fn arr(v: &CValue) -> &[CValue] {
    let CValue::Arr(a) = v else { panic!("no array: {v:?}") };
    a
}

fn st(v: &CValue) -> &str {
    let CValue::Str(s) = v else { panic!("no text: {v:?}") };
    s
}

fn num(v: &CValue) -> f64 {
    let CValue::Num(n) = v else { panic!("no number: {v:?}") };
    *n
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

/// Runs a command as make_fixtures.py describes it, and gives its event.
fn act(world: &mut World, command: &str, args: &CValue) -> Result<CValue, (&'static str, String)> {
    let args = obj(args);
    let id = st(&args["id"]).to_string();
    let there = world.contains_key(&id);
    let value = match command {
        "demo.add@1" | "demo.sum@1" if there => return Err(("conflict", format!("{id} is on the target already"))),
        "demo.add@1" => num(&args["value"]),
        "demo.sum@1" => {
            let of = arr(&args["of"]).iter().map(|o| world.get(st(o)).copied());
            of.sum::<Option<f64>>().ok_or(("precondition", "a part is missing".to_string()))?
        }
        _ if !there => return Err(("precondition", format!("there is no {id}"))),
        "demo.set@1" => num(&args["value"]),
        "demo.drop@1" => {
            world.remove(&id);
            return Ok(CValue::Obj(BTreeMap::from([("dropped".to_string(), text(&id))])));
        }
        other => panic!("{other}"),
    };
    world.insert(id.clone(), value);
    Ok(CValue::Obj(BTreeMap::from([("id".to_string(), text(&id)), ("value".to_string(), CValue::Num(value))])))
}

fn draft(parent: Option<Digest>, body: DraftBody) -> EntryDraft {
    EntryDraft {
        stream: "record".to_string(),
        branch: "main".to_string(),
        logical_parent: parent,
        time: EntryTime { utc: "2026-12-22T10:00:00Z".to_string(), mono_ns: 1, sync: "synced".to_string() },
        principal: PrincipalDraft { kind: PrincipalKind::Script, identity: text("tester"), on_behalf_of: None },
        ai_assistance: AiAssistance::None,
        manifests: Manifests { registry: Digest([3; 32]), kernel: Digest([4; 32]) },
        reason: None,
        human_assertion: None,
        agent_coedited: false,
        body,
    }
}

fn command(name: &str, args: &CValue, event: CValue) -> CommandDraft {
    let (id, major) = name.split_once('@').unwrap();
    let digest = fid_canon::digest_bytes(&fid_canon::to_canonical_bytes(&event).unwrap());
    CommandDraft {
        id: id.to_string(),
        major: major.parse().unwrap(),
        class: SideEffect::W2,
        determinism: Determinism::D0,
        seed: 5,
        args: args.clone(),
        events: vec![event],
        inputs: Vec::new(),
        consumed_r1: Vec::new(),
        outputs: vec![OutputDigest { entity: Some("e".to_string()), digest }],
        algorithms: Vec::new(),
        event_sources: Vec::new(),
        replay: Some(Box::new(ReplayRecord::default())),
    }
}

/// The entries of a project, on whatever branches.
#[derive(Default)]
struct Journal {
    entries: BTreeMap<[u8; 32], VerifiedEntry>,
    /// What the index says instead of the header.
    lies: BTreeMap<[u8; 32], Option<Digest>>,
}

impl Journal {
    fn add(&mut self, draft: &EntryDraft) -> Digest {
        let n = self.entries.len() as u64;
        let mut salts = RecordedSalts(Field::ALL.iter().map(|f| (*f, Salt([n as u8; 16]))).collect());
        let prev = if n == 0 { GENESIS_PREV } else { Digest([9; 32]) };
        let made = build(draft, FIRST_SEQ + n, prev, &mut salts).unwrap();
        let hash = made.header.hash;
        self.entries.insert(hash.0, VerifiedEntry::check(made.header, made.payload).unwrap());
        hash
    }

    /// Runs `commands` on `world` from `head` on, and gives the new head.
    fn run(&mut self, world: &mut World, mut head: Option<Digest>, commands: &[CValue]) -> Option<Digest> {
        for c in commands {
            let (name, args) = (st(&obj(c)["command"]), &obj(c)["args"]);
            let event = act(world, name, args).unwrap();
            head = Some(self.add(&draft(head, DraftBody::Command(command(name, args, event)))));
        }
        head
    }
}

impl Entries for Journal {
    fn parent(&self, entry: &Digest) -> Result<Option<Digest>, String> {
        if let Some(lie) = self.lies.get(&entry.0) {
            return Ok(*lie);
        }
        self.entry(entry).map(|e| e.header().logical_parent)
    }

    fn entry(&self, entry: &Digest) -> Result<VerifiedEntry, String> {
        self.entries.get(&entry.0).cloned().ok_or_else(|| format!("{entry} is not there"))
    }
}

/// The world at the target head.
struct Copy {
    world: World,
    ran: usize,
}

impl Target for Copy {
    fn run(&mut self, entry: &VerifiedEntry, call: &RecordedCall, _: &dyn CancelCheck) -> Result<EntryDraft, Stop> {
        self.ran += 1;
        let event = act(&mut self.world, call.command.as_str(), &call.params)
            .map_err(|(code, why)| Stop::Conflict { code: code.to_string(), why })?;
        let made = command(call.command.as_str(), &call.params, event);
        assert_eq!(entry.header().principal.kind, PrincipalKind::Script);
        Ok(draft(None, DraftBody::Command(made)))
    }
}

struct Case {
    journal: Journal,
    fork: Digest,
    source: Digest,
    target: Digest,
    copy: Copy,
    expected: CValue,
}

fn case(name: &str) -> Case {
    let file = format!("{}/../../fixtures/core/rpl/retgt/rebase/{name}.json", env!("CARGO_MANIFEST_DIR"));
    let doc = parse(&std::fs::read(file).unwrap()).unwrap();
    let doc = obj(&doc);
    let mut journal = Journal::default();
    let mut world = World::new();
    let fork = journal.run(&mut world, None, arr(&doc["common"]));
    let mut theirs = world.clone();
    let target = journal.run(&mut theirs, fork, arr(&doc["main"])).unwrap();
    let source = journal.run(&mut world, fork, arr(&doc["agent"])).unwrap();
    let copy = Copy { world: theirs, ran: 0 };
    Case { journal, fork: fork.unwrap(), source, target, copy, expected: doc["expected"].clone() }
}

impl Case {
    fn go(&mut self) -> Result<RebaseResult, RebaseError> {
        rebase(&self.journal, &self.source, Some(&self.target), &mut self.copy, &NeverCancel)
    }
}

fn is_expected(result: &RebaseResult, expected: &CValue) {
    let steps = arr(&obj(expected)["steps"]);
    assert_eq!(result.steps.len(), steps.len());
    for (step, want) in result.steps.iter().zip(steps) {
        let want = obj(want);
        assert_eq!(step.outcome.as_str(), st(&want["outcome"]));
        assert_eq!(step.before == step.after, step.outcome == ReplayOutcome::Identical);
        let DraftBody::Command(made) = &step.draft.body else { panic!() };
        assert_eq!(format!("{}@{}", made.id, made.major), step.command);
        if want["after"] != CValue::Null {
            assert_eq!(obj(&made.events[0])["value"], want["after"]);
        }
    }
    let conflict = match &obj(expected)["conflict"] {
        CValue::Null => None,
        c => Some((num(&obj(c)["step"]) as usize, st(&obj(c)["code"]).to_string())),
    };
    assert_eq!(result.conflict.as_ref().map(|c| (c.step, c.code.clone())), conflict);
}

#[test]
fn ac1_ac2_ac5_the_steps_are_those_of_the_reference() {
    for name in ["diverged", "conflict", "changed", "same_id"] {
        let mut c = case(name);
        let before = c.journal.entries.clone();
        let result = c.go().unwrap();
        is_expected(&result, &c.expected);
        assert_eq!((result.source, result.target, result.ancestor), (c.source, Some(c.target), Some(c.fork)));
        assert_eq!(c.journal.entries, before);
        // Each step names its own entry, in the order of the branch.
        let mut at = Some(c.fork);
        for step in &result.steps {
            assert_eq!(c.journal.entry(&step.source_entry).unwrap().header().logical_parent, at, "{name}");
            at = Some(step.source_entry);
        }
        if let Some(conflict) = &result.conflict {
            assert_eq!(c.journal.entry(&conflict.source_entry).unwrap().header().logical_parent, at, "{name}");
            assert!(!conflict.why.is_empty());
        }
        let changed: Vec<usize> = result.changed().map(|(n, _)| n).collect();
        assert_eq!(changed, if name == "changed" { vec![2] } else { vec![] });
    }
}

/// The target is the fork itself, an entry on the way, the source, or the empty state.
#[test]
fn ac3_a_source_ahead_of_its_target() {
    let mut c = case("forward");
    assert_eq!(c.target, c.fork);
    is_expected(&c.go().unwrap(), &c.expected.clone());

    let on_the_way = c.journal.entry(&c.source).unwrap().header().logical_parent.unwrap();
    let mut world = c.copy.world.clone();
    world.insert("b".to_string(), 1.0);
    let mut copy = Copy { world, ran: 0 };
    let one = rebase(&c.journal, &c.source, Some(&on_the_way), &mut copy, &NeverCancel).unwrap();
    assert_eq!((one.steps.len(), one.ancestor), (1, Some(on_the_way)));

    let none = rebase(&c.journal, &c.source, Some(&c.source), &mut copy, &NeverCancel).unwrap();
    assert_eq!((none.steps.len(), none.conflict, none.ancestor), (0, None, Some(c.source)));

    let mut empty = Copy { world: World::new(), ran: 0 };
    let all = rebase(&c.journal, &c.source, None, &mut empty, &NeverCancel).unwrap();
    assert_eq!((all.steps.len(), all.ancestor, all.target), (10, None, None));
    assert!(all.changed().next().is_none());
}

/// Every kind of entry that D-124 (3) excludes, as the last of the branch: nothing before it runs either.
#[test]
fn ac4_an_excluded_entry_refuses_the_whole_branch() {
    let args = CValue::Obj(BTreeMap::from([("id".to_string(), text("z")), ("value".to_string(), CValue::Num(1.0))]));
    let plain = || command("demo.add@1", &args, CValue::Obj(BTreeMap::from([("id".to_string(), text("z"))])));
    let with = |change: &dyn Fn(&mut CommandDraft)| {
        let mut made = plain();
        change(&mut made);
        draft(None, DraftBody::Command(made))
    };
    let gap = |r: &mut ReplayRecord| {
        r.gaps.insert("host.scan".to_string());
    };
    let short = CValue::Obj(BTreeMap::from([("path".to_string(), text("file:part.csv"))]));
    let mut confirmed = with(&|_| {});
    confirmed.human_assertion = Some("ref".to_string());
    let excluded = [
        ("supersession", with(&|c| c.id = "journal.supersede_entry".to_string())),
        ("promotion", with(&|c| c.id = "journal.promote_branch".to_string())),
        ("setting of a branch", with(&|c| c.id = "journal.set_branch_coediting".to_string())),
        ("class W3", with(&|c| c.class = SideEffect::W3)),
        ("confirmed", confirmed),
        ("gap", with(&|c| gap(c.replay.as_mut().unwrap()))),
        ("no record", with(&|c| c.replay = None)),
        ("shortened path", with(&|c| c.args = short.clone())),
    ];
    for (what, mut last) in excluded {
        let mut c = case("diverged");
        last.logical_parent = Some(c.source);
        c.source = c.journal.add(&last);
        let Err(RebaseError::Refused { entry, why }) = c.go() else { panic!("{what} was not refused") };
        assert_eq!((entry, c.copy.ran), (c.source, 0), "{what}");
        assert!(!why.is_empty());
        // On the target or before the fork it is no matter.
        let mut c = case("diverged");
        last.logical_parent = Some(c.target);
        c.target = c.journal.add(&last);
        assert_eq!(c.go().unwrap().steps.len(), 6, "{what}");
    }
    // Control: the same command as it should be; and an entry that only says who works.
    let mut c = case("diverged");
    c.source = c.journal.add(&EntryDraft { logical_parent: Some(c.source), ..with(&|_| {}) });
    let info = SessionInfo { session_id: "s".to_string(), app_version: "1".to_string(), profile_digest: None };
    c.source = c.journal.add(&draft(Some(c.source), DraftBody::SessionHeader(info)));
    assert_eq!(c.go().unwrap().steps.len(), 7);
}

/// REQ-010: an undone command does not run, and what changes nothing in the project is only listed.
#[test]
fn ac4_what_changes_nothing_in_the_project_is_left_out() {
    let mut c = case("diverged");
    let args = CValue::Obj(BTreeMap::from([("id".to_string(), text("z")), ("value".to_string(), CValue::Num(1.0))]));
    let event = CValue::Obj(BTreeMap::from([("id".to_string(), text("z")), ("value".to_string(), CValue::Num(1.0))]));
    let made = |id: &str| DraftBody::Command(command(id, &args, event.clone()));
    let stays = c.source;
    let undone = c.journal.add(&draft(Some(stays), made("demo.add@1")));
    let undo = DraftBody::HeadMove(HeadMove { from: undone, to: stays });
    let undo = c.journal.add(&draft(Some(stays), undo));
    let branch = c.journal.add(&draft(Some(undo), made("journal.create_branch@1")));
    let request = c.journal.add(&draft(Some(branch), made("journal.request_promote_branch@1")));
    c.source = c.journal.add(&draft(Some(request), made("demo.add@1")));
    let result = c.go().unwrap();
    is_expected(&RebaseResult { steps: result.steps[..6].to_vec(), ..result.clone() }, &c.expected);
    assert_eq!((result.steps.len(), result.steps[6].source_entry, c.copy.ran), (7, c.source, 7));
    let left: Vec<_> = result.left_out.iter().map(|l| (l.source_entry, l.what.as_str())).collect();
    let journal = "journal.create_branch@1";
    assert_eq!(left, [(undo, "head_move"), (branch, journal), (request, "journal.request_promote_branch@1")]);

    // A head move whose parent is not where it led to would bring the undone command back.
    let mut c = case("diverged");
    let bad = DraftBody::HeadMove(HeadMove { from: c.source, to: c.fork });
    c.source = c.journal.add(&draft(Some(c.source), bad));
    assert!(matches!(c.go(), Err(RebaseError::Damaged(_))));
    assert_eq!(c.copy.ran, 0);
}

/// The newest entry of the journal is another one on the target, so nothing may be made of the recorded one.
#[test]
fn a_command_that_read_the_journal_is_a_conflict() {
    let mut c = case("diverged");
    let args = CValue::Obj(BTreeMap::from([("id".to_string(), text("z")), ("value".to_string(), CValue::Num(1.0))]));
    let mut made = command("demo.add@1", &args, CValue::Null);
    made.events = Vec::new();
    let read = ObservedInput::Inline { kind: "journal_tail".to_string(), value: text(&c.fork.to_string()) };
    made.replay.as_mut().unwrap().observations.push(read);
    c.source = c.journal.add(&draft(Some(c.source), DraftBody::Command(made)));
    let result = c.go().unwrap();
    let conflict = result.conflict.unwrap();
    assert_eq!((result.steps.len(), conflict.step, conflict.code.as_str()), (6, 7, READS_THE_JOURNAL));
    assert_eq!(c.copy.ran, 6);
}

struct After(Cell<usize>);

impl CancelCheck for After {
    fn is_cancelled(&self) -> bool {
        let left = self.0.get();
        self.0.set(left.saturating_sub(1));
        left == 0
    }
}

#[test]
fn ac6_a_cancel_is_seen_at_every_look() {
    let mut looks = 0;
    loop {
        let mut c = case("diverged");
        let cancel = After(Cell::new(looks));
        match rebase(&c.journal, &c.source, Some(&c.target), &mut c.copy, &cancel) {
            Err(RebaseError::Cancelled) => looks += 1,
            Ok(result) => {
                assert_eq!(result.steps.len(), 6);
                break;
            }
            Err(e) => panic!("{e}"),
        }
    }
    // One in each of the two searches, one for each entry that is checked, one for each step.
    assert_eq!(looks, 14);

    struct Stops;
    impl Target for Stops {
        fn run(&mut self, _: &VerifiedEntry, _: &RecordedCall, _: &dyn CancelCheck) -> Result<EntryDraft, Stop> {
            Err(Stop::Cancelled)
        }
    }
    let c = case("diverged");
    let stopped = rebase(&c.journal, &c.source, Some(&c.target), &mut Stops, &NeverCancel);
    assert_eq!(stopped, Err(RebaseError::Cancelled));
}

/// A chain of `n` entries that nobody may open.
struct Long(u64);

impl Entries for Long {
    fn parent(&self, entry: &Digest) -> Result<Option<Digest>, String> {
        let n = u64::from_be_bytes(entry.0[..8].try_into().unwrap());
        Ok((n > 1).then(|| nth(n - 1)))
    }

    fn entry(&self, _: &Digest) -> Result<VerifiedEntry, String> {
        Err("opened".to_string())
    }
}

fn nth(n: u64) -> Digest {
    let mut d = [0; 32];
    d[..8].copy_from_slice(&n.to_be_bytes());
    Digest(d)
}

#[test]
fn ac6_a_branch_that_is_too_long_runs_nothing() {
    let max = MAX_STEPS as u64;
    let mut copy = Copy { world: World::new(), ran: 0 };
    let long = Long(max + 100);
    let top = nth(long.0);
    let mut at = |target: u64| rebase(&long, &top, Some(&nth(target)), &mut copy, &NeverCancel);
    assert_eq!(at(99), Err(RebaseError::Limit));
    assert_eq!(at(100), Err(RebaseError::Damaged("opened".to_string())));
    // The way of the target has no such limit, but a cancel ends it.
    let cancel = After(Cell::new(3));
    assert_eq!(rebase(&long, &nth(1), Some(&top), &mut copy, &cancel), Err(RebaseError::Cancelled));
    assert_eq!(copy.ran, 0);
}

#[test]
fn a_damaged_chain_is_an_error() {
    let damaged = |c: &mut Case| matches!(c.go(), Err(RebaseError::Damaged(_))) && c.copy.ran == 0;
    // A cycle on either side, a missing entry, and an index that knows another parent.
    for side in [true, false] {
        let mut c = case("diverged");
        let head = if side { c.source } else { c.target };
        let below = c.journal.entry(&head).unwrap().header().logical_parent.unwrap();
        c.journal.lies.insert(below.0, Some(head));
        assert!(damaged(&mut c));
        c.journal.lies.insert(below.0, Some(Digest([7; 32])));
        assert!(damaged(&mut c));
    }
    let mut c = case("diverged");
    c.journal.lies.insert(c.source.0, Some(c.fork));
    assert!(damaged(&mut c));
    let mut c = case("diverged");
    c.source = Digest([7; 32]);
    assert!(damaged(&mut c));
}

/// A program that ran something else, or for somebody else, has no draft for the branch.
#[test]
fn a_draft_of_another_command_is_a_failure() {
    type Change = fn(&mut EntryDraft);
    struct Wrong(Copy, Change);
    impl Target for Wrong {
        fn run(&mut self, e: &VerifiedEntry, c: &RecordedCall, n: &dyn CancelCheck) -> Result<EntryDraft, Stop> {
            let mut made = self.0.run(e, c, n)?;
            (self.1)(&mut made);
            Ok(made)
        }
    }
    let changes: [(bool, Change); 5] = [
        (true, |_| {}),
        (false, |d| d.principal.kind = PrincipalKind::Human),
        (false, |d| d.principal.identity = text("somebody")),
        (false, |d| d.human_assertion = Some("ref".to_string())),
        (false, |d| {
            let DraftBody::Command(c) = &mut d.body else { panic!() };
            c.major = 2;
        }),
    ];
    for (good, change) in changes {
        let c = case("diverged");
        let mut target = Wrong(c.copy, change);
        let result = rebase(&c.journal, &c.source, Some(&c.target), &mut target, &NeverCancel);
        assert_eq!(result.is_ok(), good);
        assert!(good || matches!(result, Err(RebaseError::Failed(_))));
    }
}

/// The digest changes with everything that the person has seen, and only with that.
#[test]
fn the_digest_covers_the_list() {
    let result = case("changed").go().unwrap();
    let digest = result.digest().unwrap();
    assert_eq!(case("changed").go().unwrap().digest().unwrap(), digest);
    let mut drafted = result.clone();
    drafted.steps[0].draft.time.mono_ns = 77;
    assert_eq!(drafted.digest().unwrap(), digest);
    let other = Digest([1; 32]);
    let left = LeftOut { source_entry: other, what: "head_move".to_string() };
    let changes: [&dyn Fn(&mut RebaseResult); 10] = [
        &|r| r.left_out.push(left.clone()),
        &|r| r.source = other,
        &|r| r.target = None,
        &|r| r.ancestor = None,
        &|r| r.steps[1].source_entry = other,
        &|r| r.steps[1].command.push('1'),
        &|r| r.steps[1].outcome = ReplayOutcome::Identical,
        &|r| r.steps[1].before = other,
        &|r| r.steps[1].after = other,
        &|r| r.steps.truncate(2),
    ];
    for (i, change) in changes.iter().enumerate() {
        let mut changed = result.clone();
        change(&mut changed);
        assert_ne!(changed.digest().unwrap(), digest, "{i}");
    }
    let conflicts = case("conflict").go().unwrap();
    let without = RebaseResult { conflict: None, ..conflicts.clone() };
    assert_ne!(conflicts.digest().unwrap(), without.digest().unwrap());
}
