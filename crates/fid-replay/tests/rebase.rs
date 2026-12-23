//! CORE.RPL.RETGT.REBASE, decision D-126: AC-1 to AC-6 and AC-8 to AC-12 on the small world of the fixtures.
#![cfg(not(target_family = "wasm"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, CValue};
use fid_journal::{
    build, AiAssistance, CommandDraft, ConfirmMethod, DraftBody, EntryDraft, EntryTime, EventSource, Field, HeadMove,
    Manifests, ObservedInput, OutputDigest, OutputValue, PrincipalDraft, PrincipalKind, Promoted, RecordedCall,
    RecordedSalts, ReplayRecord, Salt, SessionInfo, TaggedDigest, UpgradeDraft, VerifiedEntry, FIRST_SEQ, GENESIS_PREV,
};
use fid_kci::AlgorithmId;
use fid_replay::rebase::{
    rebase, Entries, History, Kept, LeftOut, Limits, RebaseError, RebaseResult, Side, Stop, Taken, Target,
    OTHER_INPUTS, READS_THE_JOURNAL,
};
use fid_replay::{CancelCheck, NeverCancel, ReplayOutcome};
use fid_types::{Determinism, Digest, SideEffect};
use std::cell::Cell;
use std::collections::BTreeMap;

const MAIN: &str = "main";
const AGENT: &str = "agent/claude/1";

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

fn canon(d: &Digest) -> fid_canon::Digest {
    fid_canon::Digest(d.to_bytes())
}

fn draft(branch: &str, parent: Option<Digest>, body: DraftBody) -> EntryDraft {
    EntryDraft {
        stream: "record".to_string(),
        branch: branch.to_string(),
        logical_parent: parent.as_ref().map(canon),
        time: EntryTime { utc: "2026-12-22T10:00:00Z".to_string(), mono_ns: 1, sync: "synced".to_string() },
        principal: PrincipalDraft {
            kind: PrincipalKind::Agent,
            identity: text("tester"),
            on_behalf_of: Some(text("somebody")),
        },
        ai_assistance: AiAssistance::Executed,
        manifests: Manifests {
            registry: fid_canon::Digest([3; 32]),
            kernel: fid_canon::Digest([4; 32]),
            kernel_state: None,
        },
        reason: Some("because".to_string()),
        human_assertion: None,
        agent_coedited: false,
        promoted: None,
        body,
    }
}

fn command(name: &str, args: &CValue, event: CValue) -> CommandDraft {
    let (id, major) = name.split_once('@').unwrap();
    let digest = fid_canon::digest_bytes(&fid_canon::to_canonical_bytes(&event).unwrap());
    let clock = ObservedInput::Inline { kind: "clock".to_string(), value: CValue::Num(7.0) };
    CommandDraft {
        id: id.to_string(),
        major: major.parse().unwrap(),
        class: if name == "demo.set@1" { SideEffect::W1 } else { SideEffect::W2 },
        determinism: Determinism::D0,
        seed: 5,
        args: args.clone(),
        events: vec![event],
        inputs: Vec::new(),
        consumed_r1: Vec::new(),
        // Each element of the world is one of its own.
        outputs: vec![OutputDigest { entity: Some(format!("e-{}", st(&obj(args)["id"]))), digest }],
        algorithms: Vec::new(),
        event_sources: Vec::new(),
        replay: Some(Box::new(ReplayRecord {
            observations: vec![clock],
            decisions: vec!["CONFORMS".to_string()],
            ..ReplayRecord::default()
        })),
    }
}

fn valued(name: &str, id: &str, value: f64) -> CValue {
    let args = BTreeMap::from([("id".to_string(), text(id)), ("value".to_string(), CValue::Num(value))]);
    CValue::Obj(BTreeMap::from([("command".to_string(), text(name)), ("args".to_string(), CValue::Obj(args))]))
}

/// `demo.add@1` of an element `z`.
fn add_z() -> CommandDraft {
    let c = valued("demo.add@1", "z", 1.0);
    let args = &obj(&c)["args"];
    command("demo.add@1", args, args.clone())
}

/// A journal, whose entries are in the order in which they were added.
#[derive(Default)]
struct Journal {
    entries: BTreeMap<Digest, VerifiedEntry>,
    history: History,
}

impl Journal {
    fn try_add(&mut self, draft: &EntryDraft) -> Result<Digest, RebaseError> {
        let n = self.entries.len() as u64;
        let mut salts = RecordedSalts(Field::ALL.iter().map(|f| (*f, Salt([n as u8; 16]))).collect());
        let prev = if n == 0 { GENESIS_PREV } else { fid_canon::Digest([9; 32]) };
        let made = build(draft, FIRST_SEQ + n, prev, &mut salts).unwrap();
        let hash = Digest::from_bytes(made.header.hash.0);
        self.history.push(&made.header)?;
        self.entries.insert(hash, VerifiedEntry::check(made.header, made.payload).unwrap());
        Ok(hash)
    }

    fn add(&mut self, draft: &EntryDraft) -> Digest {
        self.try_add(draft).unwrap()
    }

    /// Runs `commands` on `world` from `head` on, and gives the new head.
    fn run(&mut self, branch: &str, world: &mut World, mut head: Option<Digest>, commands: &[CValue]) -> Digest {
        for c in commands {
            let (name, args) = (st(&obj(c)["command"]), &obj(c)["args"]);
            let event = act(world, name, args).unwrap();
            head = Some(self.add(&draft(branch, head, DraftBody::Command(command(name, args, event)))));
        }
        head.unwrap()
    }

    fn undo(&mut self, branch: &str, from: Digest, to: Digest) -> Digest {
        let moved = HeadMove { from: canon(&from), to: canon(&to) };
        self.add(&draft(branch, Some(to), DraftBody::HeadMove(moved)))
    }

    fn parent(&self, entry: &Digest) -> Option<Digest> {
        self.entries[entry].header().logical_parent.map(|d| Digest::from_bytes(d.0))
    }

    /// Writes the drafts of `result` onto its target, as the commit stage does, and gives the new head.
    fn take_over(&mut self, branch: &str, result: &RebaseResult) -> Digest {
        assert!(result.conflict.is_none());
        let mut head = result.target;
        for step in &result.steps {
            let promoted = Some(Promoted { from: canon(&result.source), entry: canon(&step.source_entry) });
            let draft = EntryDraft {
                logical_parent: head.as_ref().map(canon),
                branch: branch.to_string(),
                promoted,
                ..step.draft.clone()
            };
            head = Some(self.add(&draft));
        }
        head.unwrap()
    }
}

impl Entries for Journal {
    fn entry(&self, entry: &Digest) -> Result<VerifiedEntry, String> {
        self.entries.get(entry).cloned().ok_or_else(|| format!("{entry} is not there"))
    }
}

/// The world at the target head. `change` is what is wrong with its drafts.
struct Copy {
    world: World,
    ran: usize,
    change: fn(&mut EntryDraft),
}

impl Copy {
    fn new(world: World) -> Copy {
        Copy { world, ran: 0, change: |_| {} }
    }
}

impl Target for Copy {
    fn run(&mut self, _: &VerifiedEntry, call: &RecordedCall, _: &dyn CancelCheck) -> Result<EntryDraft, Stop> {
        self.ran += 1;
        let event = act(&mut self.world, call.command.as_str(), &call.params)
            .map_err(|(code, why)| Stop::Conflict { code: code.to_string(), why })?;
        let mut made = draft(MAIN, None, DraftBody::Command(command(call.command.as_str(), &call.params, event)));
        (self.change)(&mut made);
        Ok(made)
    }
}

struct Case {
    journal: Journal,
    fork: Digest,
    source: Digest,
    target: Digest,
    copy: Copy,
    ours: World,
    expected: CValue,
}

fn case(name: &str) -> Case {
    let file = format!("{}/../../fixtures/core/rpl/retgt/rebase/{name}.json", env!("CARGO_MANIFEST_DIR"));
    let doc = parse(&std::fs::read(file).unwrap()).unwrap();
    let doc = obj(&doc);
    let mut journal = Journal::default();
    let mut ours = World::new();
    let fork = journal.run(MAIN, &mut ours, None, arr(&doc["common"]));
    let mut theirs = ours.clone();
    let target = journal.run(MAIN, &mut theirs, Some(fork), arr(&doc["main"]));
    let source = journal.run(AGENT, &mut ours, Some(fork), arr(&doc["agent"]));
    Case { journal, fork, source, target, copy: Copy::new(theirs), ours, expected: doc["expected"].clone() }
}

impl Case {
    fn with(
        &mut self,
        target: Option<Digest>,
        limits: Limits,
        cancel: &dyn CancelCheck,
    ) -> Result<RebaseResult, RebaseError> {
        let source = Side { branch: AGENT, head: Some(self.source) };
        let target = Side { branch: MAIN, head: target };
        rebase(&self.journal.history, &self.journal, source, target, &mut self.copy, limits, cancel)
    }

    fn go(&mut self) -> Result<RebaseResult, RebaseError> {
        self.with(Some(self.target), Limits::default(), &NeverCancel)
    }

    /// Adds a command to the branch.
    fn more(&mut self, name: &str, id: &str, value: f64) {
        self.source = self.journal.run(AGENT, &mut self.ours, Some(self.source), &[valued(name, id, value)]);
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

fn counts(r: &RebaseResult) -> (usize, usize, usize, usize) {
    (r.steps.len(), r.taken.len(), r.left_out.len(), r.kept.len())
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
            assert_eq!(c.journal.parent(&step.source_entry), at, "{name}");
            at = Some(step.source_entry);
        }
        if let Some(conflict) = &result.conflict {
            assert_eq!(c.journal.parent(&conflict.source_entry), at, "{name}");
            assert!(!conflict.why.is_empty());
        }
        let changed: Vec<usize> = result.changed().map(|(n, _)| n).collect();
        assert_eq!(changed, if name == "changed" { vec![2] } else { vec![] });
        assert_eq!(result.to_show(), name != "diverged");
    }
}

/// The target is the fork itself, an entry on the way, the source, or the empty state.
#[test]
fn ac3_a_source_ahead_of_its_target() {
    let mut c = case("forward");
    assert_eq!(c.target, c.fork);
    is_expected(&c.go().unwrap(), &c.expected.clone());

    let on_the_way = c.journal.parent(&c.source).unwrap();
    c.copy.world.insert("b".to_string(), 1.0);
    let one = c.with(Some(on_the_way), Limits::default(), &NeverCancel).unwrap();
    assert_eq!((one.steps.len(), one.ancestor), (1, Some(on_the_way)));
    let none = c.with(Some(c.source), Limits::default(), &NeverCancel).unwrap();
    assert_eq!((none.steps.len(), none.conflict, none.ancestor), (0, None, Some(c.source)));

    c.copy = Copy::new(World::new());
    let all = c.with(None, Limits::default(), &NeverCancel).unwrap();
    assert_eq!((all.steps.len(), all.ancestor, all.target), (10, None, None));
    assert!(!all.to_show());
}

/// Every kind of entry that D-126 (3) excludes, as the last of the branch: nothing before it runs either.
#[test]
fn ac4_an_excluded_entry_refuses_the_whole_branch() {
    let with = |change: &dyn Fn(&mut CommandDraft)| {
        let mut made = add_z();
        change(&mut made);
        draft(AGENT, None, DraftBody::Command(made))
    };
    let gap = |r: &mut ReplayRecord| {
        r.gaps.insert("host.scan".to_string());
    };
    let short = CValue::Obj(BTreeMap::from([("path".to_string(), text("file:part.csv"))]));
    let mut confirmed = with(&|_| {});
    confirmed.human_assertion = Some("ref".to_string());
    let excluded = [
        ("supersession", with(&|c| c.id = "journal.supersede_record".to_string())),
        ("promotion", with(&|c| c.id = "journal.promote_branch".to_string())),
        ("setting of a branch", with(&|c| c.id = "journal.set_branch_coediting".to_string())),
        ("class W3", with(&|c| c.class = SideEffect::W3)),
        ("confirmed", confirmed),
        ("gap", with(&|c| gap(c.replay.as_mut().unwrap()))),
        ("no record", with(&|c| c.replay = None)),
        ("shortened path", with(&|c| c.args = short.clone())),
    ];
    for (what, last) in excluded {
        let mut c = case("diverged");
        c.source = c.journal.add(&EntryDraft { logical_parent: Some(canon(&c.source)), ..last.clone() });
        let Err(RebaseError::Refused { entry, why }) = c.go() else { panic!("{what} was not refused") };
        assert_eq!((entry, c.copy.ran), (c.source, 0), "{what}");
        assert!(!why.is_empty());
        // On the target it is no matter.
        let mut c = case("diverged");
        let there = EntryDraft { logical_parent: Some(canon(&c.target)), branch: MAIN.to_string(), ..last };
        c.target = c.journal.add(&there);
        assert_eq!(c.go().unwrap().steps.len(), 6, "{what}");
    }
    // Control: the same command as it should be.
    let mut c = case("diverged");
    c.source = c.journal.add(&EntryDraft { logical_parent: Some(canon(&c.source)), ..with(&|_| {}) });
    assert_eq!(c.go().unwrap().steps.len(), 7);
}

/// REQ-010: a command that was undone on the branch does not run, and a request or a new branch is listed.
#[test]
fn ac4_what_changes_nothing_in_the_project_is_left_out() {
    let mut c = case("diverged");
    let stays = c.source;
    let made = |id: &str| DraftBody::Command(CommandDraft { id: id.to_string(), ..add_z() });
    let undone = c.journal.add(&draft(AGENT, Some(stays), made("demo.add")));
    let undo = c.journal.undo(AGENT, undone, stays);
    let branch = c.journal.add(&draft(AGENT, Some(undo), made("journal.create_branch")));
    let request = c.journal.add(&draft(AGENT, Some(branch), made("journal.request_promote_branch")));
    c.source = c.journal.add(&draft(AGENT, Some(request), made("demo.add")));
    let result = c.go().unwrap();
    is_expected(&RebaseResult { steps: result.steps[..6].to_vec(), ..result.clone() }, &c.expected);
    assert_eq!((counts(&result), result.steps[6].source_entry, c.copy.ran), ((7, 0, 2, 0), c.source, 7));
    let left: Vec<_> = result.left_out.iter().map(|l| (l.source_entry, l.command.as_str())).collect();
    assert_eq!(left, [(branch, "journal.create_branch@1"), (request, "journal.request_promote_branch@1")]);
    assert!(result.to_show());

    // The head may be the undo itself.
    let mut c = case("diverged");
    let undone = c.journal.add(&draft(AGENT, Some(c.source), made("demo.add")));
    c.source = c.journal.undo(AGENT, undone, c.source);
    assert_eq!(counts(&c.go().unwrap()), (6, 0, 0, 0));
}

/// The bus writes a session and the confirmation of a person without a logical parent, and the next command
/// names them as its own. Neither may cut a branch in two, wherever it is.
#[test]
fn an_entry_that_says_who_works_does_not_cut_the_path() {
    let info = SessionInfo { session_id: "s".to_string(), app_version: "1".to_string(), profile_digest: None };
    let upgrade = UpgradeDraft {
        session_id: "s".to_string(),
        method: ConfirmMethod::GuiPrompt,
        identity: text("ada"),
        confirmed_at: "2026-12-22T10:00:00Z".to_string(),
    };
    for body in [DraftBody::SessionHeader(info), DraftBody::PrincipalUpgrade(upgrade)] {
        let mut c = case("diverged");
        c.source = c.journal.add(&draft(AGENT, None, body.clone()));
        c.more("demo.set@1", "a", 5.0);
        c.source = c.journal.add(&draft(AGENT, None, body.clone()));
        c.target = c.journal.add(&draft(MAIN, None, body.clone()));
        let again = valued("demo.set@1", "c", 6.0);
        c.target = c.journal.run(MAIN, &mut c.copy.world, Some(c.target), &[again]);
        c.target = c.journal.add(&draft(MAIN, None, body));
        let result = c.go().unwrap();
        assert_eq!((counts(&result), result.ancestor), ((7, 0, 0, 0), Some(c.fork)));
        assert_eq!((result.source, result.target), (c.source, Some(c.target)));
    }
}

/// D-126 (5): each part of a result counts, above all a decision that comes out the other way.
#[test]
fn ac5_another_decision_output_or_event_is_another_result() {
    let changes: [fn(&mut CommandDraft); 4] = [
        |c| c.replay.as_mut().unwrap().decisions = vec!["NONCONFORMS".to_string()],
        |c| c.outputs[0].digest = fid_canon::Digest([1; 32]),
        |c| c.outputs[0].entity = Some("f".to_string()),
        |c| c.events.push(CValue::Null),
    ];
    // The world does the same on both sides, and the entry on the branch is the changed one.
    for change in changes {
        let mut c = case("diverged");
        let mut made = add_z();
        change(&mut made);
        c.source = c.journal.add(&draft(AGENT, Some(c.source), DraftBody::Command(made)));
        let result = c.go().unwrap();
        assert_eq!(result.changed().map(|(n, _)| n).collect::<Vec<_>>(), [7]);
        assert!(result.to_show());
    }
}

/// The newest entry of the journal is another one on the target, so nothing may be made of the recorded one.
#[test]
fn a_command_that_read_the_journal_is_a_conflict() {
    let mut c = case("diverged");
    let mut made = add_z();
    let read = ObservedInput::Inline { kind: "journal_tail".to_string(), value: text(c.fork.as_str()) };
    made.replay.as_mut().unwrap().observations.push(read);
    c.source = c.journal.add(&draft(AGENT, Some(c.source), DraftBody::Command(made)));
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
        match c.with(Some(c.target), Limits::default(), &After(Cell::new(looks))) {
            Err(RebaseError::Cancelled) => looks += 1,
            Ok(result) => {
                assert_eq!(result.steps.len(), 6);
                break;
            }
            Err(e) => panic!("{e}"),
        }
    }
    // Once before anything, once for the target, for each entry when it is checked and when it runs, and for
    // each of the three on the target, whose changes are compared with those of the steps.
    assert_eq!(looks, 17);
}

/// REQ-008: a cancel is seen within 1,024 entries of the target.
#[test]
fn ac6_a_cancel_is_seen_on_a_long_target() {
    let mut j = Journal::default();
    let mut world = World::new();
    let fork = j.run(MAIN, &mut world, None, &[valued("demo.add@1", "a", 1.0)]);
    let source = j.run(AGENT, &mut world.clone(), Some(fork), &[valued("demo.add@1", "b", 1.0)]);
    let target = j.run(MAIN, &mut world, Some(fork), &vec![valued("demo.set@1", "a", 1.0); 2_100]);
    let (source, target) = (Side { branch: AGENT, head: Some(source) }, Side { branch: MAIN, head: Some(target) });
    // One look before anything and one at the target's entries 0, 1,024 and 2,048.
    for looks in 0..4 {
        let mut copy = Copy::new(world.clone());
        let r = rebase(&j.history, &j, source, target, &mut copy, Limits::default(), &After(Cell::new(looks)));
        assert_eq!(r, Err(RebaseError::Cancelled));
        assert_eq!(copy.ran, 0);
    }
    let looks = Looks(Cell::new(0));
    rebase(&j.history, &j, source, target, &mut Copy::new(world), Limits::default(), &looks).unwrap();
    // And at each of the 2,100, when it is read.
    assert_eq!(looks.0.get(), 6 + 2_100);
}

struct Looks(Cell<usize>);

impl CancelCheck for Looks {
    fn is_cancelled(&self) -> bool {
        self.0.set(self.0.get() + 1);
        false
    }
}

/// AC-12: whatever else an entry says of what its command did is part of the result.
#[test]
fn ac12_all_that_a_command_did_is_its_result() {
    fn made(d: &mut EntryDraft) -> &mut CommandDraft {
        let DraftBody::Command(c) = &mut d.body else { panic!() };
        c
    }
    let changes: [fn(&mut EntryDraft); 5] = [
        |d| made(d).determinism = Determinism::D1,
        |d| made(d).algorithms.push(AlgorithmId::parse("fit.plane.gauss@1.0.0").unwrap()),
        |d| {
            let digest = made(d).outputs[0].digest;
            made(d).inputs.push(TaggedDigest { tag: "part".to_string(), digest });
        },
        |d| made(d).event_sources = vec![EventSource::BusRelease],
        |d| {
            let value = OutputValue { entity: "e".to_string(), quantity: "length".to_string(), value: 1.5 };
            made(d).replay.as_mut().unwrap().values.push(value);
        },
    ];
    for (i, change) in changes.into_iter().enumerate() {
        let mut c = case("diverged");
        c.copy.change = change;
        let result = c.go().unwrap();
        assert!(result.conflict.is_none() && result.steps.len() == 6 && result.to_show(), "{i}");
        assert!(result.steps.iter().all(|s| s.outcome == ReplayOutcome::Divergent && s.before != s.after), "{i}");
    }
    // To write out that the handler made every event says nothing new.
    let mut c = case("diverged");
    c.copy.change = |d| made(d).event_sources = vec![EventSource::Handler];
    assert!(!c.go().unwrap().to_show());
}

/// AC-12: a command whose arguments were chosen after a reading says so.
#[test]
fn ac12_a_command_after_a_reading_is_marked() {
    const READ: fid_canon::Digest = fid_canon::Digest([6; 32]);
    let mut c = case("diverged");
    let args = &obj(&valued("demo.add@1", "z", 1.0))["args"].clone();
    let event = act(&mut c.ours, "demo.add@1", args).unwrap();
    let with = CommandDraft { consumed_r1: vec![READ], ..command("demo.add@1", args, event) };
    c.source = c.journal.add(&draft(AGENT, Some(c.source), DraftBody::Command(with)));
    assert!(matches!(c.go(), Err(RebaseError::Failed(why)) if why.ends_with("consumed_r1")));
    c.copy = Copy::new(case("diverged").copy.world);
    c.copy.change = |d| {
        let DraftBody::Command(c) = &mut d.body else { panic!() };
        if matches!(&obj(&c.args)["id"], CValue::Str(id) if id == "z") {
            c.consumed_r1 = vec![READ];
        }
    };
    let result = c.go().unwrap();
    let marked: Vec<bool> = result.steps.iter().map(|s| s.used_a_reading).collect();
    assert_eq!(marked, [false, false, false, false, false, false, true]);
    assert!(result.changed().next().is_none() && result.to_show());
}

#[test]
fn a_target_that_stops_or_fails_has_no_result() {
    struct Stops(Stop);
    impl Target for Stops {
        fn run(&mut self, _: &VerifiedEntry, _: &RecordedCall, _: &dyn CancelCheck) -> Result<EntryDraft, Stop> {
            Err(self.0.clone())
        }
    }
    let why = || "the disk".to_string();
    for (stop, error) in [(Stop::Cancelled, RebaseError::Cancelled), (Stop::Failed(why()), RebaseError::Failed(why()))]
    {
        let c = case("diverged");
        let (source, target) =
            (Side { branch: AGENT, head: Some(c.source) }, Side { branch: MAIN, head: Some(c.target) });
        let mut stops = Stops(stop);
        let limits = Limits::default();
        let result = rebase(&c.journal.history, &c.journal, source, target, &mut stops, limits, &NeverCancel);
        assert_eq!(result, Err(error));
    }
}

#[test]
fn ac6_what_is_too_much_is_a_limit() {
    let limits = Limits::default();
    assert_eq!((limits.steps, limits.bytes), (10_000, 256 << 20));
    let mut c = case("diverged");
    let target = Some(c.target);
    assert!(matches!(c.with(target, Limits { steps: 5, ..limits }, &NeverCancel), Err(RebaseError::Limit(_))));
    assert_eq!(c.copy.ran, 0);
    assert_eq!(c.with(target, Limits { steps: 6, ..limits }, &NeverCancel).unwrap().steps.len(), 6);

    // The drafts are counted as they come.
    let mut c = case("diverged");
    assert!(matches!(c.with(target, Limits { bytes: 500, ..limits }, &NeverCancel), Err(RebaseError::Limit(_))));
    assert!(c.copy.ran > 0 && c.copy.ran < 6, "{}", c.copy.ran);
    // With everything in them.
    let size = |bytes: usize, change: fn(&mut EntryDraft)| {
        let mut c = case("diverged");
        c.copy.change = change;
        c.with(target, Limits { bytes, ..limits }, &NeverCancel).is_ok()
    };
    assert!(size(20_000, |_| {}));
    assert!(!size(20_000, |d| {
        let DraftBody::Command(c) = &mut d.body else { panic!() };
        c.outputs = vec![c.outputs[0].clone(); 200];
    }));
    assert!(!size(20_000, |d| {
        let DraftBody::Command(c) = &mut d.body else { panic!() };
        c.inputs = vec![TaggedDigest { tag: "part".to_string(), digest: c.outputs[0].digest }; 200];
    }));
    assert!(!size(20_000, |d| {
        let DraftBody::Command(c) = &mut d.body else { panic!() };
        c.algorithms = vec![AlgorithmId::parse("fit.plane.gauss@1.0.0").unwrap(); 1000];
    }));
}

#[test]
fn a_damaged_journal_is_an_error() {
    // A head that is not there, an entry that is gone, and another one in its place.
    let damaged = |mut c: Case| {
        assert!(matches!(c.go(), Err(RebaseError::Damaged(_))));
        assert_eq!(c.copy.ran, 0);
    };
    let mut c = case("diverged");
    c.source = Digest::from_bytes([7; 32]);
    damaged(c);
    let mut c = case("diverged");
    c.target = Digest::from_bytes([7; 32]);
    damaged(c);
    let mut c = case("diverged");
    c.journal.entries.remove(&c.source);
    damaged(c);
    let mut c = case("diverged");
    let other = c.journal.entries[&c.target].clone();
    c.journal.entries.insert(c.source, other);
    damaged(c);
    let mut c = case("diverged");
    let nowhere = Some(Digest::from_bytes([7; 32]));
    let bad = c.journal.try_add(&draft(AGENT, nowhere, DraftBody::Command(add_z())));
    assert!(matches!(bad, Err(RebaseError::Damaged(_))));
}

/// A program that ran something else, or for somebody else, has no draft for the branch.
#[test]
fn a_draft_of_another_command_is_a_failure() {
    fn made(d: &mut EntryDraft) -> &mut CommandDraft {
        let DraftBody::Command(c) = &mut d.body else { panic!() };
        c
    }
    let changes: [fn(&mut EntryDraft); 16] = [
        |d| made(d).consumed_r1.push(fid_canon::Digest([7; 32])),
        |d| made(d).id.push('x'),
        |d| made(d).major = 2,
        |d| made(d).class = SideEffect::W3,
        |d| made(d).seed = 6,
        |d| made(d).args = CValue::Null,
        |d| made(d).replay = None,
        |d| d.principal.kind = PrincipalKind::Human,
        |d| d.principal.identity = text("somebody"),
        |d| d.principal.on_behalf_of = None,
        |d| d.ai_assistance = AiAssistance::None,
        |d| d.reason = None,
        |d| d.agent_coedited = true,
        |d| d.human_assertion = Some("ref".to_string()),
        |d| d.promoted = Some(Promoted { from: d.manifests.kernel, entry: d.manifests.kernel }),
        |d| d.body = DraftBody::HeadMove(HeadMove { from: d.manifests.kernel, to: d.manifests.kernel }),
    ];
    for (i, change) in changes.into_iter().enumerate() {
        let mut c = case("diverged");
        c.copy.change = change;
        assert!(matches!(c.go(), Err(RebaseError::Failed(_))), "{i}");
    }
}

/// REQ-004: other inputs than recorded are a conflict, also if the result is the same.
#[test]
fn a_command_that_reads_other_inputs_is_a_conflict() {
    fn record(d: &mut EntryDraft) -> &mut ReplayRecord {
        let DraftBody::Command(c) = &mut d.body else { panic!() };
        c.replay.as_mut().unwrap()
    }
    let changes: [fn(&mut EntryDraft); 5] = [
        |d| {
            record(d).context.insert("namespace".to_string(), "other".to_string());
        },
        |d| record(d).observations.clear(),
        |d| {
            let twice = record(d).observations[0].clone();
            record(d).observations.push(twice);
        },
        |d| record(d).observations = vec![ObservedInput::Inline { kind: "clock".to_string(), value: CValue::Num(8.0) }],
        |d| {
            record(d).gaps.insert("host.scan".to_string());
        },
    ];
    for change in changes {
        let mut c = case("diverged");
        c.copy.change = change;
        let result = c.go().unwrap();
        assert_eq!((result.steps.len(), result.conflict.unwrap().code.as_str()), (0, OTHER_INPUTS));
    }
}

/// AC-8: an agent goes on working after its work was taken over, and is promoted again.
#[test]
fn ac8_a_second_promotion_runs_only_what_is_new() {
    let mut c = case("diverged");
    let first = c.go().unwrap();
    c.target = c.journal.take_over(MAIN, &first);
    // Nothing new: nothing runs, and everything is listed with its copy.
    let ran = c.copy.ran;
    let again = c.go().unwrap();
    assert_eq!((counts(&again), c.copy.ran), ((0, 6, 0, 0), ran));
    assert!(again.to_show());
    for (taken, step) in again.taken.iter().zip(&first.steps) {
        assert_eq!((taken.source_entry, &taken.command), (step.source_entry, &step.command));
        let origin = c.journal.entries[&taken.on_target].header().promoted.unwrap();
        assert_eq!(origin.entry, canon(&taken.source_entry));
    }
    // Two more, which need what was taken over; and main has gone on.
    c.more("demo.set@1", "p", 1.0);
    c.more("demo.set@1", "a", 2.0);
    let on_main = valued("demo.set@1", "a", 9.0);
    c.target = c.journal.run(MAIN, &mut c.copy.world, Some(c.target), &[on_main]);
    let second = c.go().unwrap();
    assert_eq!((counts(&second), second.conflict.clone(), c.copy.ran), ((2, 6, 0, 0), None, ran + 2));
    c.target = c.journal.take_over(MAIN, &second);

    // A trial branch from the fork takes all of main, so it has copies of copies. For the agent they are its
    // own work, and for main those of the agent are.
    let trial = "trial/a";
    let (agent, main) = (c.source, c.target);
    let mut world = World::new();
    for d in ["a", "b", "c", "d"].iter().zip(arr_values(&c.journal, &c.fork)) {
        world.insert(d.0.to_string(), d.1);
    }
    let side = |branch, head| Side { branch, head: Some(head) };
    let go = |j: &Journal, from, to, world: &World| {
        let mut copy = Copy::new(world.clone());
        rebase(&j.history, j, from, to, &mut copy, Limits::default(), &NeverCancel).unwrap()
    };
    let all = go(&c.journal, side(MAIN, main), side(trial, c.fork), &world);
    assert_eq!(counts(&all), (3 + 6 + 1 + 2, 0, 0, 0));
    let copies = c.journal.take_over(trial, &all);
    let same = go(&c.journal, side(AGENT, agent), side(trial, copies), &World::new());
    assert_eq!((counts(&same), same.ancestor), ((0, 8, 0, 0), Some(c.fork)));
    // The other way round only what main did itself is new.
    let back = go(&c.journal, side(trial, copies), side(AGENT, agent), &c.ours);
    assert_eq!((counts(&back), back.conflict), ((4, 8, 0, 0), None));
}

/// The values of the first four elements at the fork.
fn arr_values(journal: &Journal, fork: &Digest) -> Vec<f64> {
    let mut at = Some(*fork);
    let mut out = Vec::new();
    while let Some(d) = at {
        let call = RecordedCall::from_entry(&journal.entries[&d]).unwrap();
        out.push(num(&obj(&call.params)["value"]));
        at = journal.parent(&d);
    }
    out.reverse();
    out
}

/// D-126 (12): what somebody has undone on the target would come back, so the step says it.
#[test]
fn what_was_undone_on_the_target_is_marked() {
    // The work of the branch that was taken over before.
    let mut c = case("diverged");
    let (main, world) = (c.target, c.copy.world.clone());
    let first = c.go().unwrap();
    assert!(first.steps.iter().all(|s| !s.undone_on_target));
    let copies = c.journal.take_over(MAIN, &first);
    let kept = c.journal.parent(&c.journal.parent(&copies).unwrap()).unwrap();
    c.target = c.journal.undo(MAIN, copies, kept);
    c.copy.world.insert("b".to_string(), 0.0);
    let again = c.go().unwrap();
    assert_eq!(counts(&again), (2, 4, 0, 0));
    assert!(again.steps.iter().all(|s| s.undone_on_target) && again.to_show());
    // Done again, it is there as before.
    let redo = HeadMove { from: canon(&kept), to: canon(&copies) };
    c.target = c.journal.add(&draft(MAIN, Some(copies), DraftBody::HeadMove(redo)));
    assert_eq!(counts(&c.go().unwrap()), (0, 6, 0, 0));
    c.target = c.journal.undo(MAIN, copies, main);
    c.copy = Copy::new(world);
    assert_eq!(c.go().unwrap().steps.iter().filter(|s| s.undone_on_target).count(), 6);

    // The same if it comes back as a copy on a third branch.
    let mut c = case("diverged");
    let (main, before) = (c.target, c.copy.world.clone());
    let first = c.go().unwrap();
    let copies = c.journal.take_over(MAIN, &first);
    c.target = c.journal.undo(MAIN, copies, main);
    let trial = c.journal.take_over("trial/a", &RebaseResult { target: Some(c.fork), ..first });
    let (source, target) = (Side { branch: "trial/a", head: Some(trial) }, Side { branch: MAIN, head: Some(c.target) });
    let mut copy = Copy::new(before);
    let limits = Limits::default();
    let r = rebase(&c.journal.history, &c.journal, source, target, &mut copy, limits, &NeverCancel).unwrap();
    assert_eq!((counts(&r), r.steps.iter().all(|s| s.undone_on_target)), ((6, 0, 0, 0), true));

    // Work of main itself, which the branch was started from.
    let mut j = Journal::default();
    let mut world = World::new();
    let keep = j.run(MAIN, &mut world, None, &[valued("demo.add@1", "a", 1.0)]);
    let before = world.clone();
    let wrong = j.run(MAIN, &mut world, Some(keep), &[valued("demo.set@1", "a", 2.0)]);
    let own = j.run(AGENT, &mut world, Some(wrong), &[valued("demo.add@1", "b", 3.0)]);
    let undo = j.undo(MAIN, wrong, keep);
    let (source, target) = (Side { branch: AGENT, head: Some(own) }, Side { branch: MAIN, head: Some(undo) });
    let mut copy = Copy::new(before);
    let r = rebase(&j.history, &j, source, target, &mut copy, Limits::default(), &NeverCancel).unwrap();
    assert_eq!(r.steps.iter().map(|s| s.undone_on_target).collect::<Vec<_>>(), [true, false]);
    assert_eq!(r.ancestor, Some(keep));

    // What was undone on a third branch is no decision of the two.
    let mut c = case("diverged");
    let first = c.go().unwrap();
    let copies = c.journal.take_over("trial/a", &first);
    c.journal.undo("trial/a", copies, c.target);
    c.copy = Copy::new(case("diverged").copy.world);
    let r = c.go().unwrap();
    assert_eq!(counts(&r), (6, 0, 0, 0));
    assert!(!r.to_show());
}

/// D-126 (12): what the branch has undone stays on the target, so the result lists it.
#[test]
fn what_was_undone_on_the_branch_and_stays_is_listed() {
    // Shared work from before the fork.
    let mut c = case("diverged");
    let below = c.journal.parent(&c.fork).unwrap();
    let undo = c.journal.undo(AGENT, c.source, below);
    let mut own = World::from([("a".to_string(), 0.0)]);
    c.source = c.journal.run(AGENT, &mut own, Some(undo), &[valued("demo.set@1", "a", 4.0)]);
    let result = c.go().unwrap();
    assert_eq!((counts(&result), result.ancestor), ((1, 0, 0, 1), Some(below)));
    assert_eq!(result.kept, [Kept { on_target: c.fork, command: "demo.add@1".to_string() }]);
    assert!(result.to_show());

    // Work that was taken over before.
    let mut c = case("diverged");
    let first = c.go().unwrap();
    c.target = c.journal.take_over(MAIN, &first);
    let (undone, last) = (c.source, c.journal.parent(&c.source).unwrap());
    c.source = c.journal.undo(AGENT, c.source, last);
    let result = c.go().unwrap();
    assert_eq!(counts(&result), (0, 5, 0, 1));
    assert_eq!(result.kept[0].on_target, c.target);
    // Done again on the branch, it is no difference any more.
    let first = result.taken.last().unwrap().source_entry;
    assert_eq!(first, last);
    let again = HeadMove { from: canon(&last), to: canon(&undone) };
    c.source = c.journal.add(&draft(AGENT, Some(undone), DraftBody::HeadMove(again)));
    assert_eq!(counts(&c.go().unwrap()), (0, 6, 0, 0));
}

/// AC-8: an entry that says it is a copy and is none, and one that is a copy of nothing before it.
#[test]
fn ac8_a_false_copy_is_damage() {
    let changes: [fn(&mut CommandDraft); 3] = [
        |c| c.seed += 1,
        |c| c.id = "demo.add".to_string(),
        |c| {
            let CValue::Obj(args) = &mut c.args else { panic!() };
            args.insert("value".to_string(), CValue::Num(-1.0));
        },
    ];
    for change in changes {
        let mut c = case("diverged");
        let mut first = c.go().unwrap();
        let DraftBody::Command(made) = &mut first.steps[3].draft.body else { panic!() };
        change(made);
        c.target = c.journal.take_over(MAIN, &first);
        c.copy.ran = 0;
        assert!(matches!(c.go(), Err(RebaseError::Damaged(_))));
        assert_eq!(c.copy.ran, 0);
    }
    let mut c = case("diverged");
    let nothing = fid_canon::Digest([8; 32]);
    for promoted in
        [Promoted { from: canon(&c.source), entry: nothing }, Promoted { from: nothing, entry: canon(&c.source) }]
    {
        let promoted = Some(promoted);
        let copy = EntryDraft { promoted, ..draft(MAIN, Some(c.target), DraftBody::Command(add_z())) };
        assert!(matches!(c.journal.try_add(&copy), Err(RebaseError::Damaged(_))));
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
    let other = Digest::from_bytes([1; 32]);
    let name = || "a.b@1".to_string();
    let changes: [&dyn Fn(&mut RebaseResult); 14] = [
        &|r| r.steps[1].used_a_reading = true,
        &|r| r.left_out.push(LeftOut { source_entry: other, command: name() }),
        &|r| r.taken.push(Taken { source_entry: other, on_target: other, command: name() }),
        &|r| r.kept.push(Kept { on_target: other, command: name() }),
        &|r| r.source = other,
        &|r| r.target = None,
        &|r| r.ancestor = None,
        &|r| r.steps[1].source_entry = other,
        &|r| r.steps[1].command.push('1'),
        &|r| r.steps[1].outcome = ReplayOutcome::Identical,
        &|r| r.steps[1].before = other,
        &|r| r.steps[1].after = other,
        &|r| r.steps[1].undone_on_target = true,
        &|r| r.steps.truncate(2),
    ];
    for (i, change) in changes.iter().enumerate() {
        let mut changed = result.clone();
        change(&mut changed);
        assert_ne!(changed.digest().unwrap(), digest, "{i}");
    }
    let result = case("conflict").go().unwrap();
    let digest = result.digest().unwrap();
    let without = RebaseResult { conflict: None, ..result.clone() };
    assert_ne!(without.digest().unwrap(), digest);
    let changes: [fn(&mut fid_replay::rebase::Conflict); 5] = [
        |c| c.step += 1,
        |c| c.source_entry = Digest::from_bytes([1; 32]),
        |c| c.command.push('1'),
        |c| c.code.push('1'),
        |c| c.why.push('1'),
    ];
    for change in changes {
        let mut changed = result.clone();
        change(changed.conflict.as_mut().unwrap());
        assert_ne!(changed.digest().unwrap(), digest);
    }
}
