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
use fid_gdt::chars::model::{Characteristic, Wire};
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
    assert_eq!((ok, run.steps.len() - ok), (16, 27));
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
    assert_eq!((working, run.state.characteristics(Branch::Agent).count()), (4, 5));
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
    assert_eq!(run.journal.len(), 14);
    assert_eq!(run.replay(&run.journal), (ReplayOutcome::Identical, 14));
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
    assert_eq!(changed(0, &|_| {}), (ReplayOutcome::Identical, 14));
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
        ("imported", "", (ReplayOutcome::Identical, 14)),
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

/// REQ-003: any part of any characteristic can be set. Every member of the model's fixtures is
/// taken away and put back by its path.
#[test]
fn every_member_can_be_set_by_its_path() {
    fn paths(v: &CValue, at: &str, out: &mut Vec<(String, CValue)>) {
        let mut child = |name: &str, v: &CValue| {
            let path = if at.is_empty() { name.to_owned() } else { format!("{at}/{name}") };
            // A payload belongs to its owner and is set as a whole.
            if name != "payload" {
                paths(v, &path, out);
            }
            out.push((path, v.clone()));
        };
        match v {
            CValue::Obj(m) => m.iter().for_each(|(k, v)| child(k, v)),
            CValue::Arr(a) => a.iter().enumerate().for_each(|(i, v)| child(&i.to_string(), v)),
            _ => {}
        }
    }
    let CValue::Arr(all) = read("model/characteristics.json") else { panic!() };
    let frames = read("model/fcf_all_modifiers.json");
    let framed = arr(&frames).iter().map(|f| {
        let kind = CValue::Obj([("qif".to_owned(), obj(f)["symbol"].clone())].into());
        let empty = CValue::Obj(Map::new());
        let c = [("definition", empty), ("fcf", f.clone()), ("id", CValue::Str("f".into())), ("kind", kind)];
        CValue::Obj(c.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
    });
    let mut count = 0;
    for c in all.iter().cloned().chain(framed) {
        let mut all = Vec::new();
        paths(&c, "", &mut all);
        for (path, value) in all.into_iter().filter(|(p, _)| p != "id") {
            FieldPatch::new(vec![SetField { path: path.clone(), value }]).unwrap_or_else(|e| panic!("{path}: {e}"));
            count += 1;
        }
        assert!(Characteristic::from_value(&c).is_ok());
    }
    assert!(count > 3000, "{count}");
}
