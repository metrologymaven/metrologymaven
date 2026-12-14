//! Acceptance criteria of spec node RPT.BALLOON.CHAR. Each call, its result and its event come from
//! the independent Python reference `fixtures/rpt/balloon/char/make_fixtures.py`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use fid_bus::error::{BusError, Detail, ValidationReason};
use fid_bus::unit::Normalised;
use fid_bus::validate::{Compiled, Hooks, RefLookup};
use fid_canon::digest_bytes;
use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_gdt::chars::cmds::event::MAX_EVENT_BYTES;
use fid_gdt::chars::cmds::{CreateEnv, FieldPatch, GdtState, SetField};
use fid_gdt::chars::dprof::{Branch, CharId, KeyVocabulary};
use fid_gdt::chars::model::{QifKind, Wire};
use fid_gdt::chars::qpid::{CounterRng, QpidAssigner};
use fid_gdt::chars::spec::{load_project, PlanId, SetRequest};
use fid_io_reg::Principal;
use fid_project::Uuid;
use fid_replay::ReplayOutcome;
use fid_report::balloon::char::{
    command_defs, execute, replay, CharBalloon, CharBalloonEnv, CharBalloonError, CharBalloonEvent, CharBalloonReplay,
    CharsOn, ReplaySources, ADD_CHAR_BALLOON,
};
use fid_report::balloon::register::{
    self, AddBalloonParams, BalloonEvent, BalloonRegister, MoveBalloonParams, RegisterEnv, RenumberMode, SheetPoint,
};
use fid_report::balloon::sheet::{DeterministicV7Gen, DrawingRevId, SheetId, SheetInfo};
use fid_store::cas::BlobRef;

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
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures").join(name);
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

fn set(v: &mut CValue, path: &[&str], to: CValue) {
    let CValue::Obj(m) = v else { panic!("not an object") };
    match path {
        [last] => {
            m.insert((*last).to_string(), to);
        }
        [first, rest @ ..] => set(m.get_mut(*first).unwrap(), rest, to),
        [] => *v = to,
    }
}

fn text(t: &str) -> CValue {
    CValue::Str(t.to_string())
}

/// The event with the digest that fits what it says now.
fn signed(mut v: CValue) -> CValue {
    let CValue::Obj(m) = &mut v else { panic!("not an object") };
    m.remove("result_digest");
    let digest = digest_bytes(&to_canonical_bytes(&CValue::Obj(m.clone())).unwrap());
    m.insert("result_digest".to_string(), text(&digest.to_string()));
    v
}

/// The sheets of the drawing revision, 420 x 297 mm.
struct Sheets(DrawingRevId, BTreeSet<SheetId>);

impl SheetInfo for Sheets {
    fn bounds(&self, s: SheetId) -> Option<(i64, i64)> {
        self.1.contains(&s).then_some((42000, 29700))
    }
    fn revision(&self, s: SheetId) -> Option<DrawingRevId> {
        self.1.contains(&s).then_some(self.0)
    }
    fn image(&self, _: SheetId) -> Option<BlobRef> {
        None
    }
    fn ready(&self, s: SheetId) -> bool {
        self.1.contains(&s)
    }
}

fn vocab() -> KeyVocabulary {
    let v = read("gdt/dprof/vocabulary.json");
    KeyVocabulary::new(arr(&obj(&v)["keys"]).iter().map(st)).unwrap()
}

fn start() -> GdtState {
    let project = to_canonical_bytes(&read("gdt/spec/plan_asme.fidproj")).unwrap();
    let (specs, dprof) = load_project(&project, &vocab()).unwrap();
    GdtState::new(specs, dprof)
}

struct Project {
    gdt: GdtState,
    register: BalloonRegister,
    sheets: Sheets,
    plans: BTreeSet<PlanId>,
    rng: CounterRng,
    balloon_ids: DeterministicV7Gen,
    journal: Vec<Vec<u8>>,
    steps: Vec<Map>,
}

impl Project {
    fn new() -> Project {
        let f = read("rpt/balloon/char/steps.json");
        let f = obj(&f);
        let int = |k: &str| st(&f[k]).parse::<u64>().unwrap();
        let sheets = obj(&f["sheets"]).values().map(|s| SheetId::parse(st(s)).unwrap()).collect();
        Project {
            gdt: start(),
            register: BalloonRegister::new(),
            sheets: Sheets(DrawingRevId::parse(st(&f["drawing_rev"])).unwrap(), sheets),
            plans: ["plan-1", "plan-2"].iter().map(|p| PlanId::parse(p).unwrap()).collect(),
            rng: CounterRng::new(int("seed"), int("clock_ms")),
            balloon_ids: DeterministicV7Gen::new(int("clock_ms")),
            journal: Vec::new(),
            steps: arr(&f["steps"]).iter().map(|s| obj(s).clone()).collect(),
        }
    }

    fn call(&mut self, who: Principal, params: &CValue, dry_run: bool) -> Result<CharBalloon, CharBalloonError> {
        let taken: Vec<Uuid> = Vec::new();
        let mut ids = QpidAssigner::new(Uuid::NIL, &mut self.rng, &taken);
        let mut env = CharBalloonEnv {
            gdt: CreateEnv { ids: &mut ids, plans: &self.plans },
            sheets: &self.sheets,
            balloon_ids: &mut self.balloon_ids,
        };
        let done = execute(&mut self.gdt, &mut self.register, &mut env, who, params, dry_run)?;
        if let Some(e) = done.event() {
            self.journal.push(e.canonical_bytes().unwrap());
        }
        Ok(done)
    }

    fn params(&self, name: &str) -> CValue {
        self.steps.iter().find(|s| st(&s["name"]) == name).unwrap()["params"].clone()
    }

    /// Every step of the fixture, run.
    fn all() -> Project {
        let mut p = Project::new();
        for step in p.steps.clone() {
            let _ = p.call(Principal::Human, &step["params"], step["dry_run"] == CValue::Bool(true));
        }
        p
    }

    fn replay(&self, events: &[Vec<u8>]) -> CharBalloonReplay {
        let from = start();
        let vocabs = vocab();
        replay(&from, events, ReplaySources { sheets: &self.sheets, content: &from.dprof, vocabs: &vocabs })
    }

    /// The journal replays to exactly the present state.
    fn assert_replays(&self) {
        let out = self.replay(&self.journal);
        assert_eq!(out.outcome, ReplayOutcome::Identical, "step {}", out.steps.len());
        assert_eq!(out.steps.len(), self.journal.len());
        assert_eq!((&out.gdt, &out.register), (&self.gdt, &self.register));
    }

    fn numbers(&self) -> Vec<(String, String)> {
        self.register.list(self.sheets.0).iter().map(|b| (b.number.to_string(), b.id.to_string())).collect()
    }

    /// Journals the last event of the register, which another command made.
    fn record_register_event(&mut self) {
        let e = self.register.journal().last().unwrap();
        self.journal.push(to_canonical_bytes(&e.to_value()).unwrap());
    }
}

/// AC-1, AC-3, AC-4 and every other step: results, events, numbers and errors; refusals and dry
/// runs change nothing.
#[test]
fn every_step_gives_what_the_reference_says() {
    let mut p = Project::new();
    let mut made = 0;
    for step in p.steps.clone() {
        let name = st(&step["name"]);
        let before = (p.gdt.clone(), p.register.clone(), p.journal.len());
        let dry_run = step["dry_run"] == CValue::Bool(true);
        let got = p.call(Principal::Human, &step["params"], dry_run);
        let Some(result) = step.get("result") else {
            let e = got.unwrap_err();
            assert_eq!(e.code(), st(&step["error"]), "{name}");
            assert!(e.to_string().starts_with(e.code()), "{name}: {e}");
            assert_eq!(before, (p.gdt.clone(), p.register.clone(), p.journal.len()), "{name}");
            continue;
        };
        let done = got.unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(&done.to_value(), result, "{name}");
        if dry_run {
            assert!(done.event().is_none());
            assert_eq!(before, (p.gdt.clone(), p.register.clone(), p.journal.len()), "{name}");
            continue;
        }
        made += 1;
        assert_eq!(p.journal.len(), before.2 + 1, "{name}");
        assert_eq!(p.journal.last().unwrap(), &to_canonical_bytes(&step["event"]).unwrap(), "{name}");
        assert_eq!(p.register.journal().len(), made, "{name}");
        let want: Vec<(String, String)> =
            arr(&step["numbers"]).iter().map(|e| (st(&arr(e)[0]).to_string(), st(&arr(e)[1]).to_string())).collect();
        assert_eq!(p.numbers(), want, "{name}");
    }
    assert_eq!(made, 9);
}

/// AC-2: the characteristic is there for the GDT commands, with its values as authored.
#[test]
fn the_characteristic_keeps_its_authored_values() {
    let mut p = Project::new();
    let params = p.params("diameter");
    let done = p.call(Principal::Human, &params, false).unwrap();
    let held = p.gdt.get(Branch::Working, &done.balloon().characteristic).unwrap();
    assert_eq!(held.plan().as_str(), "plan-1");
    let v = held.characteristic().to_value();
    let quantity = |t: &str| CValue::Obj([("text".to_string(), text(t)), ("unit".to_string(), text("mm"))].into());
    assert_eq!(obj(&obj(&obj(&v)["nominal"])["target"])["length"], quantity("12.000"));
    let limits = &obj(&obj(&obj(&v)["dimension"])["limits"])["linear"];
    assert_eq!((&obj(limits)["max"], &obj(limits)["min"]), (&quantity("+0.018"), &quantity("0")));
    // Nothing in the event is a rounded number.
    fn no_number(v: &CValue) {
        match v {
            CValue::Num(n) => panic!("number {n}"),
            CValue::Arr(a) => a.iter().for_each(no_number),
            CValue::Obj(m) => m.values().for_each(no_number),
            _ => {}
        }
    }
    no_number(&done.planned().to_value());
}

/// AC-5: exact replay, alone and together with the other commands of both domains.
#[test]
fn journals_replay_exactly() {
    let mut p = Project::all();
    p.assert_replays();
    // The register replays its half alone.
    let chars = CharsOn(&p.gdt, Branch::Working);
    let run = register::replay_exact(p.register.journal(), &RegisterEnv { sheets: &p.sheets, chars: &chars });
    assert_eq!((run.outcome, run.register), (ReplayOutcome::Identical, p.register.clone()));

    // Edit the first characteristic, then move, renumber, relink and remove balloons.
    let list = p.register.list(p.sheets.0);
    let nominal = SetField { path: "nominal".to_string(), value: CValue::Null };
    let patch = FieldPatch::new(vec![nominal]).unwrap();
    let edited = p.gdt.edit(Principal::Human, list[0].characteristic.as_str(), &patch, false).unwrap();
    p.journal.push(edited.event().unwrap().canonical_bytes().unwrap());

    let (gdt, sheets) = (p.gdt.clone(), Sheets(p.sheets.0, p.sheets.1.clone()));
    let chars = CharsOn(&gdt, Branch::Working);
    let env = RegisterEnv { sheets: &sheets, chars: &chars };
    let to =
        MoveBalloonParams { balloon: list[1].id, anchor: Some(SheetPoint { x: 1, y: 2 }), label: None, sheet: None };
    p.register.move_balloon(&env, &to).unwrap();
    p.record_register_event();
    p.register.remove_balloon(list[2].id).unwrap();
    p.record_register_event();
    p.register.relink_balloon(&env, list[1].id, &list[2].characteristic).unwrap();
    p.record_register_event();
    p.register.renumber_balloon(p.sheets.0, RenumberMode::Compact).unwrap();
    p.record_register_event();
    let params = p.params("diameter");
    p.call(Principal::Human, &params, false).unwrap();
    p.assert_replays();
}

/// AC-5: a changed event does not replay, whatever was changed. With a digest that fits the change,
/// what follows from the rest of the journal is still found out; what the caller chose is not.
#[test]
fn changed_events_do_not_replay() {
    let p = Project::all();
    let position = parse(&p.journal[1]).unwrap();
    let replays = |v: &CValue| {
        let mut events = p.journal.clone();
        events[1] = to_canonical_bytes(v).unwrap();
        let out = p.replay(&events);
        (out.outcome, out.steps.len())
    };
    assert_eq!(replays(&position).0, ReplayOutcome::Identical);

    let other = obj(&obj(&parse(&p.journal[2]).unwrap())["balloon"])["characteristic"].clone();
    let diverges: &[(&[&str], CValue)] = &[
        // The balloon's half.
        (&["balloon", "number"], text("3")),
        (&["balloon", "anchor", "x"], text("1")),
        (&["balloon", "zone"], CValue::Null),
        // The characteristic's half.
        (&["characteristic", "governing_spec"], CValue::Null),
    ];
    for (path, to) in diverges {
        let mut v = position.clone();
        set(&mut v, path, to.clone());
        assert_eq!(replays(&v), (ReplayOutcome::NotReplayable, 2), "{path:?}");
        assert_eq!(replays(&signed(v)), (ReplayOutcome::Divergent, 2), "{path:?}");
    }
    let chosen: &[(&[&str], CValue)] = &[
        (&["characteristic", "plan"], text("no-such-plan")),
        (&["characteristic", "qpid", "source"], text("imported")),
        (&["characteristic", "characteristic", "definition", "name"], text("Other")),
        (&["balloon", "requested"], text("2")),
        (&["result_digest"], text(&format!("sha256:{}", "0".repeat(64)))),
        (&["result_digest"], CValue::Null),
    ];
    for (path, to) in chosen {
        let mut v = position.clone();
        set(&mut v, path, to.clone());
        assert_eq!(replays(&v), (ReplayOutcome::NotReplayable, 2), "{path:?}");
        assert_eq!(CharBalloonEvent::from_value(&v), Err(CharBalloonError::Event("result_digest")), "{path:?}");
    }
    let unreadable: &[(&[&str], CValue)] = &[
        (&["dialect"], text("ISO")),
        (&["dialect"], text("asme")),
        (&["kind"], text("report.add_char_balloon@2")),
        (&["extra"], CValue::Null),
        (&["balloon", "extra"], CValue::Null),
        (&["balloon", "characteristic"], other),
        (&["characteristic", "command"], text("gdt.edit_characteristic@1")),
        (&["characteristic", "branch"], text("agent")),
    ];
    for (path, to) in unreadable {
        let mut v = position.clone();
        set(&mut v, path, to.clone());
        let v = signed(v);
        assert_eq!(replays(&v), (ReplayOutcome::NotReplayable, 2), "{path:?}");
        assert!(CharBalloonEvent::from_value(&v).is_err(), "{path:?}");
    }
    // Not canonical, twice, and after an event that is missing.
    let mut events = p.journal.clone();
    events[1].push(b' ');
    assert_eq!(p.replay(&events).outcome, ReplayOutcome::Divergent);
    let mut events = p.journal.clone();
    events.insert(1, events[0].clone());
    assert_eq!(p.replay(&events).steps.len(), 2);
    let mut events = p.journal.clone();
    events.remove(0);
    assert_ne!(p.replay(&events).outcome, ReplayOutcome::Identical);
}

/// An event reads back as what was written, on its own and as an event of the register.
#[test]
fn events_read_back() {
    let p = Project::all();
    for (bytes, held) in p.journal.iter().zip(p.register.journal()) {
        let v = parse(bytes).unwrap();
        let event = BalloonEvent::from_value(&v).unwrap();
        assert_eq!((&event, event.kind()), (held, ADD_CHAR_BALLOON));
        assert_eq!(to_canonical_bytes(&event.to_value()).unwrap(), *bytes);
    }
}

/// An agent's characteristic goes to its overlay, and its balloon to the register of its branch.
#[test]
fn an_agent_works_on_its_branch() {
    let mut p = Project::new();
    let params = p.params("diameter");
    let human = p.call(Principal::Human, &params, false).unwrap();
    let theirs = p.register.clone();
    let agent = p.call(Principal::Agent, &params, false).unwrap();
    assert_eq!(obj(&agent.to_value())["branch"], text("agent"));
    let on = |b, c: &CharId| p.gdt.get(b, c).is_some();
    let (h, a) = (&human.balloon().characteristic, &agent.balloon().characteristic);
    assert_eq!([on(Branch::Working, h), on(Branch::Agent, h)], [true, true]);
    assert_eq!([on(Branch::Working, a), on(Branch::Agent, a)], [false, true]);
    assert_eq!((theirs.list(p.sheets.0).len(), p.register.list(p.sheets.0).len()), (1, 2));
    p.assert_replays();

    // The journal above is that of the agent's branch. If the human goes on with the register as it was,
    // that is another journal: both have a balloon 2.
    let agents = p.journal.pop().unwrap();
    p.register = theirs;
    p.gdt = start();
    let first = p.replay(&p.journal);
    p.gdt = first.gdt;
    p.call(Principal::Human, &params, false).unwrap();
    p.assert_replays();
    let mixed = [p.journal[0].clone(), agents, p.journal[1].clone()];
    assert_eq!(p.replay(&mixed).steps[1..], [ReplayOutcome::Identical, ReplayOutcome::Divergent]);
}

/// The other events that this journal can hold: a governing spec, a balloon for a characteristic that
/// is already there, and a carry.
#[test]
fn events_of_the_other_commands_replay_in_between() {
    let mut p = Project::new();
    let iso = p.params("iso_without_default");
    let made = p.call(Principal::Human, &iso, false).unwrap().balloon().clone();
    let spec = p.gdt.specs.plan_default(&PlanId::parse("plan-1").unwrap()).unwrap().clone();
    let profile = spec.defaults_profile().to_string();
    let req = SetRequest {
        char: made.characteristic.as_str(),
        dialect: "ASME",
        standards: &["std:asme:y14.5:2018"],
        defaults_profile: &profile,
    };
    let set = p.gdt.specs.set_governing_spec(&mut p.gdt.dprof, Principal::Human, &req, false).unwrap();
    p.journal.push(set.event().unwrap().canonical_bytes().unwrap());

    p.register.remove_balloon(made.id).unwrap();
    p.record_register_event();
    let chars = CharsOn(&p.gdt, Branch::Working);
    let env = RegisterEnv { sheets: &p.sheets, chars: &chars };
    let again = AddBalloonParams {
        drawing_rev: p.sheets.0,
        sheet: made.sheet,
        characteristic: made.characteristic.clone(),
        anchor: made.anchor,
        label: made.label,
        number: Some(10),
        insert: false,
        zone: None,
    };
    p.register.add_balloon(&env, &mut p.balloon_ids, &again).unwrap();
    p.record_register_event();

    // A carry from one empty revision to another.
    let none = digest_bytes(b"[]").to_string();
    let mut carry = Map::new();
    for k in ["carried", "not_carried", "sheet_map", "target_sheets"] {
        carry.insert(k.to_string(), CValue::Arr(Vec::new()));
    }
    for (k, v) in [
        ("balloons_digest", none.as_str()),
        ("result_digest", none.as_str()),
        ("kind", "report.carry_drawing_balloon@1"),
        ("from", "01930000-00d0-7000-8000-000000000008"),
        ("to", "01930000-00d0-7000-8000-000000000009"),
    ] {
        carry.insert(k.to_string(), text(v));
    }
    carry.insert("default_map".to_string(), CValue::Bool(true));
    let before = p.journal.clone();
    p.journal.push(to_canonical_bytes(&CValue::Obj(carry.clone())).unwrap());
    let out = p.replay(&p.journal);
    assert_eq!((out.outcome, out.steps.len()), (ReplayOutcome::Identical, 5));
    assert_eq!(out.gdt, p.gdt);
    assert_eq!(out.register.list(p.sheets.0), p.register.list(p.sheets.0));
    carry.insert("balloons_digest".to_string(), text(&digest_bytes(b"[1]").to_string()));
    let wrong = [before, vec![to_canonical_bytes(&CValue::Obj(carry)).unwrap()]].concat();
    assert_eq!(p.replay(&wrong).steps.last(), Some(&ReplayOutcome::Divergent));
}

/// The events of the register do not say who acted, so replay lets them link to what an agent sees.
#[test]
fn a_balloon_on_an_agent_characteristic_replays() {
    let mut p = Project::new();
    let params = p.params("diameter");
    p.call(Principal::Human, &params, false).unwrap();
    let agents = p.call(Principal::Agent, &params, false).unwrap().balloon().clone();
    let (theirs, first) = (agents.characteristic, p.register.list(p.sheets.0)[0].id);
    // A characteristic has one balloon on a drawing.
    p.register.remove_balloon(agents.id).unwrap();
    p.record_register_event();
    let chars = CharsOn(&p.gdt, Branch::Agent);
    let env = RegisterEnv { sheets: &p.sheets, chars: &chars };
    p.register.relink_balloon(&env, first, &theirs).unwrap();
    p.record_register_event();
    p.assert_replays();
}

/// An event that says it made a characteristic of a kind the command refuses is not one of its own.
#[test]
fn an_event_of_an_unsupported_kind_is_unreadable() {
    let p = Project::all();
    let mut v = parse(&p.journal[1]).unwrap();
    let id = obj(&obj(&obj(&v)["characteristic"])["characteristic"])["id"].clone();
    let kind = CValue::Obj([("qif".to_string(), text("Thread"))].into());
    let c = [("definition", CValue::Obj(Map::new())), ("id", id), ("kind", kind)];
    let c = CValue::Obj(c.into_iter().map(|(k, v)| (k.to_string(), v)).collect());
    set(&mut v, &["characteristic", "characteristic"], c);
    let want = CharBalloonError::Event("characteristic without a requirement");
    assert_eq!(CharBalloonEvent::from_value(&signed(v)), Err(want));
}

/// The size limit is on the whole event: here the characteristic alone would fit.
#[test]
fn an_event_that_could_not_be_read_back_is_refused() {
    let mut p = Project::new();
    let with_notes = |p: &Project, notes: &[usize]| {
        let one = |n: &usize| {
            CValue::Obj([("name".to_string(), text("n")), ("value".to_string(), text(&"x".repeat(*n)))].into())
        };
        let mut params = p.params("diameter");
        set(&mut params, &["characteristic", "ext_attrs"], CValue::Arr(notes.iter().map(one).collect()));
        params
    };
    let mut notes = vec![16_000; 1045];
    let params = with_notes(&p, &notes);
    let made = p.call(Principal::Human, &params, true).unwrap();
    let room = MAX_EVENT_BYTES - made.planned().canonical_bytes().unwrap().len();
    assert!(room > 16_000, "{room}");
    // Fill the event up to its last byte, then go one over.
    let per_note = r#"{"name":"n","value":""},"#.len();
    notes.extend([room / 2 - per_note, room - room / 2 - per_note]);
    let full = with_notes(&p, &notes);
    let made = p.call(Principal::Human, &full, true).unwrap();
    assert_eq!(made.planned().canonical_bytes().unwrap().len(), MAX_EVENT_BYTES);
    notes[0] += 1;
    let over = with_notes(&p, &notes);
    let e = p.call(Principal::Human, &over, false).unwrap_err();
    assert_eq!(e.to_string(), "report.bad_params: characteristic too large");
    assert_eq!((&p.gdt, p.register.journal().len()), (&start(), 0));
}

/// REQ-005: a kind is supported exactly when the model can hold its tolerance or its limits.
#[test]
fn kinds_without_a_requirement_are_refused_by_name() {
    let mut p = Project::new();
    let mut unsupported = Vec::new();
    for kind in QifKind::ALL {
        let mut params = p.params("diameter");
        set(&mut params, &["characteristic", "kind", "qif"], text(kind.as_str()));
        match p.call(Principal::Human, &params, true) {
            Err(CharBalloonError::CharTypeUnsupported { kind: named }) => {
                assert_eq!(named, kind.as_str());
                unsupported.push(named);
            }
            Ok(_) | Err(CharBalloonError::Char(_)) => {}
            Err(e) => panic!("{}: {e}", kind.as_str()),
        }
    }
    let (welds, others): (Vec<&str>, Vec<&str>) = unsupported.iter().partition(|k| k.starts_with("Weld"));
    assert_eq!(welds.len(), 17);
    assert_eq!(
        others,
        [
            "UserDefinedAttribute",
            "UserDefinedTemperature",
            "UserDefinedArea",
            "UserDefinedForce",
            "UserDefinedMass",
            "UserDefinedPressure",
            "UserDefinedSpeed",
            "UserDefinedTime",
            "UserDefinedUnit",
            "SurfaceTexture",
            "Thread",
        ]
    );
}

#[test]
fn results_and_params_conform_to_the_published_schemas() {
    let defs = command_defs().unwrap();
    let [def] = &defs[..] else { panic!("one command") };
    assert_eq!(format!("{}@{}", def.id, def.major), ADD_CHAR_BALLOON);
    let params = Compiled::compile(&def.params_schema).unwrap();
    let results = Compiled::compile(&def.result_schema).unwrap();
    for step in Project::new().steps {
        let name = st(&step["name"]);
        if let Some(result) = step.get("result") {
            params.evaluate(&step["params"], &NoHooks).unwrap_or_else(|e| panic!("{name}: {e:?}"));
            results.evaluate(result, &NoHooks).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        }
    }
    // The command itself says that the dialect is missing.
    for name in ["no_dialect", "null_dialect"] {
        assert!(params.evaluate(&Project::new().params(name), &NoHooks).is_ok(), "{name}");
    }
    for name in ["misspelt_dialect", "bad_plan_id", "unknown_parameter", "no_characteristic"] {
        assert!(params.evaluate(&Project::new().params(name), &NoHooks).is_err(), "{name}");
    }
}
