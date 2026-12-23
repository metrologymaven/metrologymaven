//! Acceptance criteria of spec node GDT.CHAR.MODEL.CMDS. Each call, its result and its event come
//! from the independent Python reference `fixtures/gdt/model/cmds/make_fixtures.py`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::error::{BusError, Detail, ValidationReason};
use fid_bus::unit::Normalised;
use fid_bus::validate::{Compiled, Hooks, RefLookup};
use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_gdt::chars::cmds::{
    command_defs, replay, CharError, CharEvent, CreateEnv, Done, FieldPatch, GdtState, SetField, CREATE_COMMAND,
    EDIT_COMMAND,
};
use fid_gdt::chars::dprof::{Branch, CharId, KeyVocabulary};
use fid_gdt::chars::model::Wire;
use fid_gdt::chars::qpid::{CounterRng, QpidAssigner};
use fid_gdt::chars::spec::{load_project, PlanId};
use fid_io_reg::Principal;
use fid_project::{IdIndex, Uuid};
use fid_replay::ReplayOutcome;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

type Map = BTreeMap<String, CValue>;

struct NoHooks;

impl Hooks for NoHooks {
    fn literal(&self, _: &str, _: &CValue) -> Result<Normalised, BusError> {
        Err(BusError::Validation(ValidationReason::UnitMismatch, Detail::new("no quantities")))
    }
    fn entity(&self, _: &str) -> RefLookup {
        RefLookup::Missing
    }
}

fn read(name: &str) -> CValue {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/gdt").join(name);
    parse(&std::fs::read(path).unwrap()).unwrap()
}

fn obj(v: &CValue) -> &Map {
    match v {
        CValue::Obj(m) => m,
        _ => panic!("not an object: {v:?}"),
    }
}

fn arr(v: &CValue) -> &[CValue] {
    match v {
        CValue::Arr(a) => a,
        _ => panic!("not a list: {v:?}"),
    }
}

fn st(v: &CValue) -> &str {
    match v {
        CValue::Str(s) => s,
        _ => panic!("not a string: {v:?}"),
    }
}

fn vocab() -> KeyVocabulary {
    let v = read("dprof/vocabulary.json");
    KeyVocabulary::new(arr(&obj(&v)["keys"]).iter().map(st)).unwrap()
}

/// `plan_asme.fidproj`: `plan-1` has a default governing spec, `plan-2` has none.
fn start() -> GdtState {
    let project = to_canonical_bytes(&read("spec/plan_asme.fidproj")).unwrap();
    let (specs, dprof) = load_project(&project, &vocab()).unwrap();
    GdtState::new(specs, dprof)
}

/// The fixture's steps with the project they run in.
struct Run {
    state: GdtState,
    rng: CounterRng,
    plans: BTreeSet<PlanId>,
    journal: Vec<Vec<u8>>,
    steps: Vec<Map>,
}

impl Run {
    fn new() -> Run {
        let f = read("model/cmds/steps.json");
        let f = obj(&f);
        let int = |k: &str| st(&f[k]).parse::<u64>().unwrap();
        Run {
            state: start(),
            rng: CounterRng::new(int("seed"), int("clock_ms")),
            plans: arr(&f["plans"]).iter().map(|p| PlanId::parse(st(p)).unwrap()).collect(),
            journal: Vec::new(),
            steps: arr(&f["steps"]).iter().map(|s| obj(s).clone()).collect(),
        }
    }

    fn call(&mut self, command: &str, who: Principal, params: &CValue, dry_run: bool) -> Result<Done, CharError> {
        let done = match command {
            CREATE_COMMAND => {
                let taken: Vec<Uuid> = Vec::new();
                let mut ids = QpidAssigner::new(Uuid::NIL, &mut self.rng, &taken);
                let mut env = CreateEnv { ids: &mut ids, plans: &self.plans };
                self.state.execute_create(&mut env, who, params, dry_run)?
            }
            EDIT_COMMAND => self.state.execute_edit(who, params, dry_run)?,
            other => panic!("{other}"),
        };
        if let Some(e) = done.event() {
            self.journal.push(e.canonical_bytes().unwrap());
        }
        Ok(done)
    }

    fn step(&mut self, step: &Map) -> Result<Done, CharError> {
        let dry_run = step["dry_run"] == CValue::Bool(true);
        self.call(st(&step["command"]), principal(step), &step["params"], dry_run)
    }

    /// Every step of the fixture.
    fn all() -> Run {
        let mut run = Run::new();
        for step in run.steps.clone() {
            let _ = run.step(&step);
        }
        run
    }

    fn replay(&self, events: &[Vec<u8>]) -> (ReplayOutcome, usize) {
        let from = start();
        let out = replay(&from, events, &from.dprof, &vocab());
        if out.outcome == ReplayOutcome::Identical && events.len() == self.journal.len() {
            assert_eq!(out.state, self.state);
        }
        (out.outcome, out.steps.len())
    }
}

fn principal(step: &Map) -> Principal {
    match st(&step["principal"]) {
        "human" => Principal::Human,
        "agent" => Principal::Agent,
        other => panic!("{other}"),
    }
}

fn named(run: &Run, name: &str) -> Map {
    run.steps.iter().find(|s| st(&s["name"]) == name).unwrap().clone()
}

// ------------------------------------------------------------------ the steps

/// AC-1 to AC-5: results, events and errors as the reference has them. A refusal and a dry run
/// leave the state and the journal as they were (REQ-004, REQ-005).
#[test]
fn every_step_gives_what_the_reference_says() {
    let mut run = Run::new();
    let mut ok = 0;
    for step in run.steps.clone() {
        let name = st(&step["name"]);
        let (before, events) = (run.state.clone(), run.journal.len());
        match (run.step(&step), step.get("error")) {
            (Ok(done), None) => {
                ok += 1;
                assert_eq!(done.to_value(), step["result"], "{name}");
                assert_eq!(done.event().map(CharEvent::to_value).as_ref(), step.get("event"), "{name}");
                assert_eq!(run.journal.len() - events, usize::from(step.contains_key("event")), "{name}");
                if !step.contains_key("event") {
                    assert_eq!(run.state, before, "{name}");
                }
            }
            (Err(e), Some(code)) => {
                assert_eq!(e.code(), st(code), "{name}: {e}");
                assert!(e.to_string().starts_with(e.code()), "{e}");
                assert_eq!((&run.state, run.journal.len()), (&before, events), "{name}");
            }
            (got, _) => panic!("{name}: {:?}", got.map(|d| d.to_value())),
        }
    }
    assert_eq!((ok, run.steps.len() - ok), (17, 28));
}

/// The journal event holds the characteristic as the state has it (REQ-GDT.CHAR.MODEL-005), and a
/// refused create draws no identity.
#[test]
fn the_state_is_the_last_event_of_each_characteristic() {
    let run = Run::all();
    let mut last: BTreeMap<(Branch, CharId), CharEvent> = BTreeMap::new();
    for bytes in &run.journal {
        let e = CharEvent::from_canonical_bytes(bytes).unwrap();
        assert_eq!(&e.canonical_bytes().unwrap(), bytes);
        last.insert((e.branch(), e.characteristic().parts().id.clone()), e);
    }
    let working = run.state.characteristics(Branch::Working).count();
    assert_eq!((working, run.state.characteristics(Branch::Agent).count()), (5, 5));
    for ((branch, id), e) in &last {
        assert_eq!(run.state.get(*branch, id).unwrap().characteristic(), e.characteristic());
    }
    // Two outputs for each of the five identities drawn: one dry run, three creates of a human and
    // one of an agent.
    assert_eq!(run.rng.counter(), 10);
    // An imported identity keeps its text.
    let kept = CharId::parse("4f2a9c3e-1b7d-4e8a-9c21-7d3b5e6f8a10").unwrap();
    let stored = run.state.get(Branch::Working, &kept).unwrap();
    assert_eq!(stored.identity().as_str(), "4F2A9C3E-1B7D-4E8A-9C21-7D3B5E6F8A10");
    assert_eq!(stored.plan().as_str(), "plan-1");
    // The governing spec is in force for the gate of every evaluation.
    for (branch, id) in last.keys() {
        let spec = run.state.specs.governing_spec(*branch, id).unwrap();
        assert_eq!(spec.is_some(), run.state.get(*branch, id).unwrap().plan().as_str() == "plan-1");
    }
}

/// An ID that the project has elsewhere is taken too.
#[test]
fn a_taken_identity_is_refused() {
    let mut run = Run::new();
    let step = named(&run, "imported_qpid");
    let taken = vec![Uuid::parse(st(&obj(&step["params"])["qpid"])).unwrap()];
    assert!(taken.contains_id(&taken[0]));
    let mut ids = QpidAssigner::new(Uuid::NIL, &mut run.rng, &taken);
    let mut env = CreateEnv { ids: &mut ids, plans: &run.plans };
    let e = run.state.execute_create(&mut env, Principal::Human, &step["params"], false).unwrap_err();
    assert_eq!(e.code(), "id_collision");
    assert_eq!(run.state, start());
}

// ------------------------------------------------------------------ replay

/// AC-6.
#[test]
fn exact_replay_is_identical() {
    let run = Run::all();
    assert_eq!(run.journal.len(), 15);
    assert_eq!(run.replay(&run.journal), (ReplayOutcome::Identical, 15));
}

/// An explicit governing spec between the events of this node replays with them.
#[test]
fn replay_takes_governing_spec_events_in_between() {
    let mut run = Run::new();
    let made = run.step(&named(&run, "position_mmc")).unwrap();
    let id = made.characteristic().parts().id.clone();
    let spec = run.state.specs.governing_spec(Branch::Working, &id).unwrap().unwrap().clone();
    let profile = spec.defaults_profile().to_string();
    let req = fid_gdt::chars::spec::SetRequest {
        char: id.as_str(),
        dialect: "ASME",
        standards: &["std:asme:y14.5:2018"],
        defaults_profile: &profile,
    };
    let set = run.state.specs.set_governing_spec(&mut run.state.dprof, Principal::Human, &req, false).unwrap();
    run.journal.push(set.event().unwrap().canonical_bytes().unwrap());
    let params = format!(r#"{{"char":"{}","set":[{{"path":"definition/name","value":"x"}}]}}"#, id.as_str());
    run.call(EDIT_COMMAND, Principal::Human, &parse(params.as_bytes()).unwrap(), false).unwrap();
    assert_eq!(run.replay(&run.journal), (ReplayOutcome::Identical, 3));
}

#[test]
fn a_changed_journal_does_not_replay() {
    let run = Run::all();
    let changed = |i: usize, f: &dyn Fn(&mut Map)| {
        let mut events = run.journal.clone();
        let mut m = obj(&parse(&events[i]).unwrap()).clone();
        f(&mut m);
        events[i] = to_canonical_bytes(&CValue::Obj(m)).unwrap();
        run.replay(&events)
    };
    let text = |t: &str| CValue::Str(t.to_owned());
    assert_eq!(changed(0, &|_| {}), (ReplayOutcome::Identical, 15));
    // Readable, but not what the commands give.
    assert_eq!(changed(0, &|m| drop(m.insert("governing_spec".into(), CValue::Null))), (ReplayOutcome::Divergent, 1));
    assert_eq!(changed(0, &|m| drop(m.insert("plan".into(), text("plan-2")))), (ReplayOutcome::Divergent, 1));
    let mut events = run.journal.clone();
    events.remove(0);
    assert_eq!(run.replay(&events), (ReplayOutcome::Divergent, 1), "an edit of nothing");
    let mut events = run.journal.clone();
    events.insert(1, events[0].clone());
    assert_eq!(run.replay(&events), (ReplayOutcome::Divergent, 2), "the same identity twice");
    let spaced = [b" ".as_slice(), &run.journal[0]].concat();
    assert_eq!(run.replay(&[spaced]), (ReplayOutcome::Divergent, 1), "not the canonical bytes");
    // Not readable.
    let unreadable = (ReplayOutcome::NotReplayable, 1);
    let drop_key = |k: &'static str| move |m: &mut Map| drop(m.remove(k));
    for k in ["branch", "characteristic", "command", "governing_spec", "plan", "principal", "qpid"] {
        assert_eq!(changed(0, &drop_key(k)), unreadable, "{k}");
    }
    assert_eq!(changed(0, &|m| drop(m.insert("branch".into(), text("agent")))), unreadable);
    assert_eq!(changed(0, &|m| drop(m.insert("extra".into(), CValue::Null))), unreadable);
    assert_eq!(changed(0, &|m| drop(m.insert("command".into(), text(EDIT_COMMAND)))), unreadable);
    for (source, spelling, want) in [
        ("assigned", "4f2a9c3e-1b7d-4e8a-9c21-7d3b5e6f8a10", unreadable),
        ("given", "", unreadable),
        ("imported", "", (ReplayOutcome::Identical, 15)),
    ] {
        let got = changed(0, &|m| {
            let mut q = obj(&m["qpid"]).clone();
            q.insert("source".into(), text(source));
            if !spelling.is_empty() {
                q.insert("text".into(), text(spelling));
            }
            m.insert("qpid".into(), CValue::Obj(q));
        });
        if want.0 == ReplayOutcome::Identical {
            // Where the identity came from is on record only; nothing can be derived from it.
            assert_eq!(got.0, want.0);
        } else {
            assert_eq!(got, want, "{source}");
        }
    }
    let upper = changed(0, &|m| {
        let mut q = obj(&m["qpid"]).clone();
        q.insert("text".into(), text(&st(&q["text"]).to_uppercase()));
        m.insert("qpid".into(), CValue::Obj(q));
    });
    assert_eq!(upper, unreadable, "an assigned identity has one spelling");
    let more = changed(0, &|m| {
        let mut q = obj(&m["qpid"]).clone();
        q.insert("extra".into(), CValue::Null);
        m.insert("qpid".into(), CValue::Obj(q));
    });
    assert_eq!(more, unreadable);
}

// ------------------------------------------------------------------ registry

/// The definitions are valid and take every good call; what the schema refuses, the command
/// refuses too.
#[test]
fn definitions_match_the_commands() {
    let defs = command_defs().unwrap();
    assert_eq!(defs.len(), 2);
    let mut run = Run::new();
    for (def, id) in defs.iter().zip([CREATE_COMMAND, EDIT_COMMAND]) {
        assert_eq!(format!("{}@{}", def.id, def.major), id);
        assert_eq!(def.side_effect, fid_registry::SideEffect::W2);
        assert!(!def.human_only);
        let wire = def.to_value();
        let wire = obj(&wire);
        assert_eq!((st(&wire["undo"]), st(&wire["determinism"])), ("head_move", "D0"));
        assert_eq!((st(&wire["idempotency"]), st(&wire["mcp_projection"])), ("none", "exposed"));
        assert_eq!(arr(&wire["effects"]).iter().map(st).collect::<Vec<_>>(), [id]);
        assert_eq!(arr(&wire["exposure"]).iter().map(st).collect::<Vec<_>>(), ["cli", "mcp"]);
        let params = Compiled::compile(&def.params_schema).unwrap();
        let result = Compiled::compile(&def.result_schema).unwrap();
        let mut refused = Vec::new();
        for step in run.steps.clone().iter().filter(|s| st(&s["command"]) == id) {
            let valid = params.evaluate(&step["params"], &NoHooks).is_ok();
            let done = run.step(step);
            assert!(valid || done.is_err(), "{}", st(&step["name"]));
            if let Ok(done) = done {
                assert!(result.evaluate(&done.to_value(), &NoHooks).is_ok(), "{}", st(&step["name"]));
            } else if !valid {
                refused.push(st(&step["name"]).to_owned());
            }
        }
        let want: &[&str] = match id {
            CREATE_COMMAND => &["bad_qpid", "five_segments", "id_in_input", "bad_plan_id", "unknown_parameter"],
            _ => &["bad_char_id", "no_fields", "too_many_fields"],
        };
        assert_eq!(refused, want);
    }
}

#[test]
fn malformed_parameters_are_bad_requests() {
    let mut run = Run::new();
    let pos = run.step(&named(&run, "position_mmc")).unwrap().characteristic().parts().id.clone();
    let pos = pos.as_str();
    let before = run.state.clone();
    let edit = |set: &str| format!(r#"{{"char":"{pos}","set":{set}}}"#);
    let long = format!(r#"[{{"path":"{}","value":1}}]"#, "a/".repeat(128) + "a");
    for (command, params) in [
        (CREATE_COMMAND, "[]".to_owned()),
        (CREATE_COMMAND, r#"{"plan":"plan-1"}"#.to_owned()),
        (CREATE_COMMAND, r#"{"characteristic":{"kind":{"qif":"Flatness"}}}"#.to_owned()),
        (EDIT_COMMAND, "{}".to_owned()),
        (EDIT_COMMAND, format!(r#"{{"char":"{pos}"}}"#)),
        (EDIT_COMMAND, edit("{}")),
        (EDIT_COMMAND, edit("[1]")),
        (EDIT_COMMAND, edit(r#"[{"path":"item"}]"#)),
        (EDIT_COMMAND, edit(r#"[{"path":"item","value":null,"op":"add"}]"#)),
        (EDIT_COMMAND, edit(&long)),
    ] {
        let e = run.call(command, Principal::Human, &parse(params.as_bytes()).unwrap(), false).unwrap_err();
        assert_eq!(e.code(), "bad_request", "{params}");
        assert_eq!(run.state, before);
    }
}

/// A characteristic whose event could not be read back is refused, by both commands.
#[test]
fn a_characteristic_that_is_too_large_is_refused() {
    let mut run = Run::new();
    let step = named(&run, "position_mmc");
    let note = CValue::Str("x".repeat(16_384));
    let one = CValue::Obj([("name".to_owned(), CValue::Str("n".into())), ("value".to_owned(), note)].into());
    let attrs = CValue::Arr(vec![one; 1100]);
    let mut params = obj(&step["params"]).clone();
    let mut given = obj(&params["characteristic"]).clone();
    given.insert("ext_attrs".into(), attrs.clone());
    params.insert("characteristic".into(), CValue::Obj(given));
    let e = run.call(CREATE_COMMAND, Principal::Human, &CValue::Obj(params), false).unwrap_err();
    assert_eq!(e.to_string(), "bad_request: characteristic_too_large");
    assert_eq!(run.state, start());

    let id = run.step(&step).unwrap().characteristic().parts().id.clone();
    let before = run.state.clone();
    let patch = FieldPatch::new(vec![SetField { path: "ext_attrs".into(), value: attrs }]).unwrap();
    let e = run.state.edit(Principal::Human, id.as_str(), &patch, false).unwrap_err();
    assert_eq!(e.to_string(), "bad_request: characteristic_too_large");
    assert_eq!(run.state, before);
}

/// The paths to every member of `v` with their values, and whether putting a removed one back by
/// its path gives the same: not for an entry with others after it.
fn paths(v: &CValue, at: &str, out: &mut Vec<(String, CValue, bool)>) {
    let mut child = |name: &str, v: &CValue, last: bool| {
        let path = if at.is_empty() { name.to_owned() } else { format!("{at}/{name}") };
        // A payload belongs to its owner and is set as a whole.
        if name != "payload" {
            paths(v, &path, out);
        }
        out.push((path, v.clone(), last));
    };
    match v {
        CValue::Obj(m) => m.iter().for_each(|(k, v)| child(k, v, true)),
        CValue::Arr(a) => a.iter().enumerate().for_each(|(i, v)| child(&i.to_string(), v, i + 1 == a.len())),
        _ => {}
    }
}

/// REQ-003: any part of any characteristic can be set. Every characteristic of the model's fixtures
/// is created; each of its members is set to what it is, and if it can be left out, taken away and
/// put back.
#[test]
fn every_member_can_be_set_by_its_path() {
    let CValue::Arr(all) = read("model/characteristics.json") else { panic!() };
    let frames = read("model/fcf_all_modifiers.json");
    let framed = arr(&frames).iter().map(|f| {
        let kind = CValue::Obj([("qif".to_owned(), obj(f)["symbol"].clone())].into());
        let empty = CValue::Obj(Map::new());
        let c = [("definition", empty), ("fcf", f.clone()), ("id", CValue::Str("f".into())), ("kind", kind)];
        CValue::Obj(c.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
    });
    let mut run = Run::new();
    let (mut set, mut put_back) = (0, 0);
    for c in all.iter().cloned().chain(framed) {
        let mut input = obj(&c).clone();
        input.remove("id");
        let params = [("characteristic", CValue::Obj(input)), ("plan", CValue::Str("plan-2".into()))];
        let params = CValue::Obj(params.into_iter().map(|(k, v)| (k.to_owned(), v)).collect());
        let made = run.call(CREATE_COMMAND, Principal::Human, &params, false).unwrap().characteristic().clone();
        let mut edit = |path: &str, value: CValue| {
            let patch = FieldPatch::new(vec![SetField { path: path.to_owned(), value }]).unwrap();
            run.state
                .edit(Principal::Human, made.parts().id.as_str(), &patch, false)
                .map(|d| d.characteristic().clone())
        };
        let mut all = Vec::new();
        paths(&made.to_value(), "", &mut all);
        for (path, value, last) in all {
            assert_eq!(edit(&path, value.clone()).as_ref(), Ok(&made), "{path}");
            set += 1;
            if path != "id" && last && edit(&path, CValue::Null).is_ok() {
                assert_eq!(edit(&path, value).as_ref(), Ok(&made), "{path} put back");
                put_back += 1;
            }
            // Where an entry from the middle was taken away, nothing changed; see `last`.
        }
        assert_eq!(run.state.get(Branch::Working, &made.parts().id).unwrap().characteristic(), &made);
    }
    assert!(set > 4000 && put_back > 400, "{set} {put_back}");
}

/// The borders of what an edit takes.
#[test]
fn the_limits_of_an_edit() {
    let mut run = Run::new();
    let id = run.step(&named(&run, "position_mmc")).unwrap().characteristic().parts().id.clone();
    let attr = |i: usize| {
        let text = |t: String| CValue::Str(t);
        let entry = [("name".to_owned(), text(format!("n{i}"))), ("value".to_owned(), text("v".into()))];
        SetField { path: format!("ext_attrs/{i}"), value: CValue::Obj(entry.into()) }
    };
    // 64 fields, the first of which starts the list.
    let patch = FieldPatch::new((0..64).map(attr).collect()).unwrap();
    let done = run.state.edit(Principal::Human, id.as_str(), &patch, false).unwrap();
    assert_eq!(done.characteristic().parts().ext_attrs.len(), 64);
    assert_eq!(FieldPatch::new((0..65).map(attr).collect()).unwrap_err().to_string(), "bad_request: too_many_fields");
    // The same path again, not next to the first.
    let twice = [0, 1, 2, 0].map(attr).to_vec();
    assert_eq!(FieldPatch::new(twice).unwrap_err().to_string(), "bad_request: repeated_path");
    // The longest path is looked up; a longer one is not.
    let at = |n: usize| FieldPatch::new(vec![SetField { path: "x".repeat(n), value: CValue::Null }]).unwrap_err();
    assert_eq!((at(256).code(), at(257).to_string()), ("unknown_field", "bad_request: path_too_long".to_owned()));
    // Control characters of a path do not reach the message.
    let odd = FieldPatch::new(vec![SetField { path: "a\n\u{1b}[2J".into(), value: CValue::Null }]).unwrap_err();
    assert_eq!(odd.to_string(), "unknown_field: a\\n\\u{1b}[2J");
    // Nothing to remove after the last entry.
    let past = FieldPatch::new(vec![SetField { path: "ext_attrs/64".into(), value: CValue::Null }]).unwrap();
    let e = run.state.edit(Principal::Human, id.as_str(), &past, false).unwrap_err();
    assert_eq!(e.code(), "field_absent");
}

/// What an agent does is there for a person too, and the other way round (D-105).
#[test]
fn a_person_and_an_agent_have_one_state() {
    let mut run = Run::new();
    let step = named(&run, "imported_qpid");
    let params = &step["params"];
    let made = run.call(CREATE_COMMAND, Principal::Agent, params, false).unwrap().characteristic().clone();
    let id = made.parts().id.clone();
    assert_eq!(run.state.get(Branch::Working, &id).unwrap().characteristic(), &made);
    let e = run.call(CREATE_COMMAND, Principal::Human, params, false).unwrap_err();
    assert_eq!(e.code(), "id_collision");
    let rename = vec![SetField { path: "definition/name".into(), value: CValue::Str("by a person".into()) }];
    let patch = FieldPatch::new(rename).unwrap();
    let edited = run.state.edit(Principal::Human, id.as_str(), &patch, false).unwrap();
    let on = |b: Branch| run.state.characteristics(b).map(|(_, s)| s.characteristic().clone()).collect::<Vec<_>>();
    assert_eq!(on(Branch::Working), [edited.characteristic().clone()]);
    assert_eq!(on(Branch::Agent), on(Branch::Working));
}

/// No identity is drawn for a call that is wrong in anything else.
#[test]
fn a_refused_create_draws_no_identity() {
    let mut run = Run::new();
    let good = named(&run, "position_mmc");
    run.step(&good).unwrap();
    let drawn = run.rng.counter();
    run.plans.insert(PlanId::parse("PLAN-1").unwrap());
    let mut params = obj(&good["params"]).clone();
    params.insert("plan".into(), CValue::Str("PLAN-1".into()));
    let e = run.call(CREATE_COMMAND, Principal::Human, &CValue::Obj(params.clone()), false).unwrap_err();
    assert_eq!(e.to_string(), "bad_request{plan_case_conflict}");
    // White space around an ID, which the schema refuses too.
    params.insert("plan".into(), CValue::Str("plan-1".into()));
    params.insert("qpid".into(), CValue::Str(" 4F2A9C3E-1B7D-4E8A-9C21-7D3B5E6F8A10".into()));
    let e = run.call(CREATE_COMMAND, Principal::Human, &CValue::Obj(params), false).unwrap_err();
    assert_eq!(e.to_string(), "bad_request: bad_qpid");
    assert_eq!(run.rng.counter(), drawn);
}

/// No part can meet a tolerance below zero. Zero is one, with a bonus.
#[test]
fn a_tolerance_below_zero_is_refused() {
    let mut run = Run::new();
    let step = named(&run, "position_mmc");
    let id = run.step(&step).unwrap().characteristic().parts().id.clone();
    let before = run.state.clone();
    for (value, good) in [("-0.04", false), ("0", true)] {
        let tolerance = [("text", value), ("unit", "mm")].map(|(k, v)| (k.to_owned(), CValue::Str(v.into())));
        let set = |path: &str, value| FieldPatch::new(vec![SetField { path: path.into(), value }]).unwrap();
        let patch = set("fcf/segments/0/tolerance", CValue::Obj(tolerance.clone().into()));
        let edited = run.state.edit(Principal::Human, id.as_str(), &patch, true);
        assert_eq!(edited.is_ok(), good, "{edited:?}");
        if let Err(e) = edited {
            assert_eq!(e.to_string(), "invalid_fcf: tolerance_below_zero");
        }
        let mut params = obj(&step["params"]).clone();
        let mut given = obj(&params["characteristic"]).clone();
        let mut fcf = obj(&given["fcf"]).clone();
        let CValue::Arr(mut segments) = fcf["segments"].clone() else { panic!() };
        let mut first = obj(&segments[0]).clone();
        first.insert("tolerance".into(), CValue::Obj(tolerance.into()));
        segments[0] = CValue::Obj(first);
        fcf.insert("segments".into(), CValue::Arr(segments));
        given.insert("fcf".into(), CValue::Obj(fcf));
        params.insert("characteristic".into(), CValue::Obj(given));
        let made = run.call(CREATE_COMMAND, Principal::Human, &CValue::Obj(params), true);
        assert_eq!(made.is_ok(), good, "{made:?}");
    }
    assert_eq!(run.state, before);
}

/// A journal has no separate inheritance event: the create holds what it handed down. And an ID
/// with a governing spec but no characteristic is taken.
#[test]
fn a_governing_spec_without_a_characteristic() {
    let mut run = Run::new();
    let id = "4f2a9c3e-1b7d-4e8a-9c21-7d3b5e6f8a10";
    let made = run.state.specs.create_characteristic(&mut run.state.dprof, Principal::Human, "plan-1", id, false);
    let event = made.unwrap().event().unwrap().canonical_bytes().unwrap();
    assert_eq!(run.replay(&[event]), (ReplayOutcome::Divergent, 1));
    let e = run.step(&named(&run, "imported_qpid")).unwrap_err();
    assert_eq!(e.code(), "id_collision");
}

/// The limits in the other unit system have an order too.
#[test]
fn reversed_dual_limits_are_refused() {
    for (min_dual, good) in [("0.03", true), ("0.04", true), ("0.05", false)] {
        let mut run = Run::new();
        let limits = format!(
            r#"{{"max":{{"text":"1","unit":"mm"}},"min":{{"text":"0","unit":"mm"}},"as_limits":true,
                "max_dual":{{"text":"0.04","unit":"in"}},"min_dual":{{"text":"{min_dual}","unit":"in"}}}}"#
        );
        let params = format!(
            r#"{{"plan":"plan-2","characteristic":{{"kind":{{"qif":"Width"}},"definition":{{}},
                "dimension":{{"limits":{{"linear":{limits}}}}}}}}}"#
        );
        let got = run.call(CREATE_COMMAND, Principal::Human, &parse(params.as_bytes()).unwrap(), false);
        match got {
            Ok(_) => assert!(good, "{min_dual}"),
            Err(e) => assert_eq!((good, e.code()), (false, "invalid_characteristic"), "{min_dual}: {e}"),
        }
    }
}

/// An assigned identity is a UUIDv7, so one of version 4 can only be an imported one.
#[test]
fn an_imported_identity_does_not_pass_as_assigned() {
    let mut run = Run::new();
    let e = run.step(&named(&run, "imported_qpid")).unwrap();
    let recorded = |source: &str| {
        let mut m = obj(&e.event().unwrap().to_value()).clone();
        let text = CValue::Str("4f2a9c3e-1b7d-4e8a-9c21-7d3b5e6f8a10".into());
        m.insert(
            "qpid".into(),
            CValue::Obj([("source".into(), CValue::Str(source.into())), ("text".into(), text)].into()),
        );
        CharEvent::from_canonical_bytes(&to_canonical_bytes(&CValue::Obj(m)).unwrap())
    };
    assert!(recorded("imported").is_ok());
    assert_eq!(recorded("assigned").unwrap_err().to_string(), "event_invalid: bad_qpid");
}
