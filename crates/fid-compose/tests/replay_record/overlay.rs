//! D-111: a command that others may run inside their own reads the project from its view alone. Each one
//! runs here inside a command of the test, on the state at which it was recorded: first on that state as
//! it is, where it has to give what the entry holds, and then with another value laid over each of its
//! inputs in turn, which its result has to follow.

use super::*;
use fid_bus::handler::{
    EntityId, EntityRef, Event, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, SettingKey, StateView,
    ValidParams,
};
use fid_bus::sub_runs::{SubCall, SubOutcome, MAY_RUN_OTHERS, RUN_BY_OTHERS};
use fid_bus::BusError;
use fid_canon::Digest;
use fid_compose::{unwired_list, Composition, HandlerSource, InProcessHost, HANDLER_SOURCES};
use fid_journal::RecordedCall;
use fid_registry::CommandDef;
use std::cell::RefCell;

/// The state at the head with some entities in place of others.
struct Overlay<'a> {
    under: &'a dyn StateView,
    over: BTreeMap<String, (EntityId, String, CValue)>,
}

impl StateView for Overlay<'_> {
    fn entity(&self, id: &EntityId) -> Option<EntityRef<'_>> {
        match self.over.get(id.as_str()) {
            Some((id, kind, body)) => Some(EntityRef { id, kind, body }),
            None => self.under.entity(id),
        }
    }

    fn head(&self) -> Digest {
        self.under.head()
    }

    fn setting(&self, key: &SettingKey) -> Option<CValue> {
        self.under.setting(key)
    }
}

/// `value` with every place in it somewhere else, and nothing else changed.
fn moved(value: &CValue) -> CValue {
    fn place(v: &CValue, by: f64) -> CValue {
        let Arr(items) = v else { panic!("{v:?}") };
        let shift = [1.0, -2.0, 3.0];
        let all = items.iter().zip(shift).map(|(x, s)| match x {
            Num(x) => Num(x + s * by),
            other => panic!("{other:?}"),
        });
        Arr(all.collect())
    }
    match value {
        Obj(o) => Obj(o
            .iter()
            .map(|(k, v)| {
                let new = match (k.as_str(), v) {
                    ("points", Arr(rows)) => Arr(rows.iter().map(|p| place(p, 1e-4)).collect()),
                    ("p" | "c" | "apex", Arr(_)) => place(v, 1e-4),
                    _ => moved(v),
                };
                (k.clone(), new)
            })
            .collect()),
        other => other.clone(),
    }
}

/// The elements that `params` names.
fn elements(params: &CValue, view: &dyn StateView) -> Vec<String> {
    let mut found = Vec::new();
    let mut open = vec![params];
    while let Some(v) = open.pop() {
        match v {
            Obj(o) => open.extend(o.values()),
            Arr(a) => open.extend(a),
            Str(s) => {
                let body = EntityId::new(s).ok().and_then(|id| view.entity(&id).map(|e| e.body.clone()));
                if matches!(&body, Some(Obj(o)) if o.contains_key("slots")) {
                    found.push(s.clone());
                }
            }
            _ => {}
        }
    }
    found
}

/// The view with another value of each of `elements`, and the digests of those values.
fn over<'a>(view: &'a dyn StateView, elements: &[String]) -> (Overlay<'a>, Vec<String>) {
    let mut over = BTreeMap::new();
    let digests = elements.iter().map(|element| lay_over(view, element, &mut over)).collect();
    (Overlay { under: view, over }, digests)
}

fn lay_over(view: &dyn StateView, element: &str, over: &mut BTreeMap<String, (EntityId, String, CValue)>) -> String {
    let id = EntityId::new(element).unwrap();
    let entity = view.entity(&id).unwrap();
    let mut body = entity.body.clone();
    let Obj(o) = &mut body else { panic!() };
    let Obj(slots) = o.get_mut("slots").unwrap() else { panic!() };
    let mut digest = None;
    for slot in slots.values_mut() {
        let Obj(slot) = slot else { panic!() };
        let Some(Str(old)) = slot.get("digest").cloned() else { continue };
        let old = view.entity(&EntityId::new(&old).unwrap()).unwrap();
        let new = moved(old.body);
        assert_ne!(new, *old.body, "{element}: nothing to move in {:?}", old.body);
        let at = digest_bytes(&to_canonical_bytes(&new).unwrap()).to_string();
        slot.insert("digest".to_string(), s(&at));
        over.insert(at.clone(), (EntityId::new(&at).unwrap(), old.kind.to_string(), new));
        digest = Some(at);
    }
    over.insert(element.to_string(), (id, entity.kind.to_string(), body));
    digest.expect("a current value")
}

/// The value that the only event of `out` makes.
fn value(out: &SubOutcome) -> CValue {
    let [event] = out.events.as_slice() else { panic!("{:?}", out.events) };
    let Obj(body) = event.body() else { panic!() };
    body["value"].clone()
}

/// `value` without the digests of what it was made from.
fn alone(value: &CValue) -> CValue {
    match value {
        Obj(o) => Obj(o.iter().filter(|(k, _)| !k.ends_with("digest")).map(|(k, v)| (k.clone(), alone(v))).collect()),
        Arr(a) => Arr(a.iter().map(alone).collect()),
        other => other.clone(),
    }
}

thread_local! {
    static CALL: RefCell<Option<(RecordedCall, CValue)>> = const { RefCell::new(None) };
    static SEEN: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// Calls that the next command runs one after the other, and what it renames then.
    static CHAIN: RefCell<Option<(Vec<RecordedCall>, String)>> = const { RefCell::new(None) };
}

/// Runs the calls of [`CHAIN`] and renames an element to the IDs that they drew, so that the entry holds
/// what came from their random bits.
fn chain(view: &dyn StateView, caps: &ExecCaps<'_, '_>) -> Option<Result<HandlerOutcome, HandlerError>> {
    let (calls, element) = CHAIN.with_borrow(Clone::clone)?;
    let runs = caps.sub_runs().unwrap();
    let mut name = String::new();
    for call in &calls {
        let sub = SubCall { command: &call.command, params: &call.params, seed: call.seed };
        let out = match runs.run(&sub, view) {
            Ok(out) => out,
            Err(e) => return Some(Err(e.into())),
        };
        name += &text_at(out.events[0].body(), &["id"]).unwrap();
    }
    let body = obj(&[("id", s(&element)), ("name", s(&name))]);
    let event = Event::new(fid_bus::handler::EventType::new("Renamed").unwrap(), body);
    Some(Ok(HandlerOutcome::events_only(vec![event])))
}

/// Stands in for `project.recompute_dependents@1`.
struct Inside;

impl Handler for Inside {
    fn run(&self, _: &dyn StateView, _: &ValidParams, _: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        panic!("the bus calls run_extended")
    }

    fn run_extended(
        &self,
        view: &dyn StateView,
        _: &ValidParams,
        _: &HandlerCtx,
        caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        if let Some(done) = chain(view, caps) {
            return done;
        }
        let (call, recorded) = CALL.take().unwrap();
        let runs = caps.sub_runs().expect("this command may run others");
        let sub = SubCall { command: &call.command, params: &call.params, seed: call.seed };
        let name = call.command.as_str();
        let run = |view: &dyn StateView| -> Result<CValue, BusError> { runs.run(&sub, view).map(|out| value(&out)) };
        let plain = run(view).unwrap();
        assert_eq!(plain, recorded, "{name}: inside another command it gives something else");
        let inputs = elements(&call.params, view);
        let mut follows = inputs.is_empty();
        for element in &inputs {
            let (view, digests) = over(view, std::slice::from_ref(element));
            let made = match run(&view) {
                Ok(made) => made,
                // Such as two circles that are no longer in one plane: it has seen that.
                Err(BusError::Precondition(_, why)) if format!("{why:?}").contains("do not fit together") => {
                    follows = true;
                    continue;
                }
                Err(e) => panic!("{name} with another {element}: {e:?}"),
            };
            assert!(format!("{made:?}").contains(&digests[0]), "{name}: it did not take the value of the view");
            follows |= alone(&made) != alone(&plain);
        }
        // All of them moved together fit together still.
        let (view, digests) = over(view, &inputs);
        let made = format!("{:?}", run(&view).unwrap());
        assert!(digests.iter().all(|d| made.contains(d)), "{name}: it did not take the values of the view");
        assert!(follows, "{name}: its result does not follow the view");
        SEEN.with_borrow_mut(|seen| seen.push(name.to_string()));
        // Nothing of the test is committed.
        Err(BusError::Precondition(fid_bus::error::PreconditionReason::False, fid_bus::error::Detail::new("done"))
            .into())
    }
}

fn inside_def() -> CommandDef {
    let json = r#"{"id":"project.recompute_dependents","major":1,"title":"Stand-in","description":"For tests.",
"params_schema":{"type":"object","additionalProperties":false},"result_schema":{"type":"object"},
"side_effect":"W2","mcp_projection":"exposed","determinism":"D0","idempotency":"none","fs_effect":"none",
"undo":"head_move","preconditions":[],"effects":["Renamed"],"algorithms":[],"exposure":["cli","gui","mcp"],
"human_only":false,"network":"none","cli_bare":false,"lifecycle":{"state":"active","since":"2026-12-22"},
"web":"available"}"#;
    CommandDef::from_value(fid_canon::parse(json.as_bytes()).unwrap()).unwrap()
}

/// Runs the command of `entry` inside another, on the project as it was before `step`.
pub fn follows_its_view(step: &Step, entry: &VerifiedEntry, project: &Path) {
    if RUN_BY_OTHERS.binary_search(&step.command.as_str()).is_err() {
        return;
    }
    let store = Store::open(project, OpenMode::Read).unwrap();
    let call = RecordedCall::of(&store, &entry.header().hash).unwrap();
    assert!(call.whole, "{}", step.command);
    let Arr(events) = &entry.payload().values[&Field::Events] else { panic!() };
    let [Obj(event)] = events.as_slice() else { panic!("{events:?}") };
    let Obj(body) = &event["body"] else { panic!() };
    CALL.set(Some((call, body["value"].clone())));

    let envelope = send(&mut open_with_inside(&step.before), MAY_RUN_OTHERS[0], obj(&[]));
    assert!(envelope.error.as_ref().is_some_and(|e| e.message.contains("done")), "{}: {envelope:?}", step.command);
    assert!(SEEN.with_borrow(|seen| seen.last() == Some(&step.command)), "{}", step.command);
}

/// The project in `base` with a program that has [`Inside`].
fn open_with_inside(base: &Path) -> Track {
    let id = MAY_RUN_OTHERS[0];
    let own = |id: &str| id != "project.recompute_dependents";
    let mut defs = fid_compose::workspace_defs().unwrap();
    defs.retain(|def| own(&def.id));
    defs.push(inside_def());
    let inside =
        HandlerSource { krate: "test", project: |set, _| set.register(inside_def(), Box::new(Inside)), free: None };
    let sources = HANDLER_SOURCES.into_iter().chain([inside]).collect();
    let unwired = unwired_list().into_iter().filter(|(name, _)| name != id).collect();
    let catalogue = fid_registry_build::workspace_catalogue().unwrap();
    let comp = Composition::new(defs, catalogue, sources, unwired).unwrap();
    let roots = roots("work", "export", base);
    let mut h = InProcessHost::with_host(plain_host(), PortKind::Cli, roots, comp).unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    tracker(h.into_transport())
}

/// What the inner commands read is in the entry of the outer one, in the order of the runs, and a replay
/// gives them the same.
#[test]
fn a_command_that_runs_others_replays_from_its_entry() {
    let mut lab = Lab::new("replay-inside");
    let points = lab.points("square", &[[0.0, 0.0, 0.0], [0.1, 0.0, 0.0], [0.1, 0.1, 0.0], [0.0, 0.1, 0.0]]);
    lab.fit("plane", &points);
    // Its caller has chosen the ID, which is taken when the call runs again.
    let own = "0190a3b2-0000-7000-8000-000000000077";
    lab.run("fit.ls_circle3@1", &[("element", s(&points)), ("name", s("mine")), ("id", s(own))]);
    let dir = lab.base.join("p");
    let store = Store::open(&dir, OpenMode::Read).unwrap();
    let fits: Vec<_> = entries(&dir).iter().map(|e| e.header().hash).rev().take(3).collect();
    // The entries of the two fits; the header of the last session is between them.
    let calls: Vec<_> = fits.iter().filter_map(|hash| RecordedCall::of(&store, hash).ok()).collect();
    assert_eq!(calls.len(), 2);
    drop(store);
    CHAIN.set(Some((calls, points)));
    let before = lab.base.join("again");
    copy_dir(&dir, &before.join("p"));
    let id = MAY_RUN_OTHERS[0];
    let envelope = send(&mut open_with_inside(&lab.base), id, obj(&[]));
    assert_eq!(envelope.outcome, Outcome::Committed, "{envelope:?}");
    let entry = entries(&dir).pop().unwrap();
    let record = record_of(&entry);
    let kinds: Vec<_> = record.observations.iter().map(ObservedInput::kind).collect();
    assert_eq!(kinds, ["clock", "random_bits", "clock", "random_bits"]);
    // Nobody has audited the stand-in, and the inner commands lack nothing.
    assert_eq!(record.gaps, [UNAUDITED.to_string()].into());

    let complete = ReplayRecord { gaps: BTreeSet::new(), ..record };
    let mut t = open_with_inside(&before);
    let salts = entry.payload().recorded_salts();
    let (envelope, verdict) = with_recorded(&complete, &salts, || send(&mut t, id, obj(&[])));
    drop(t);
    assert_eq!((envelope.outcome, verdict), (Outcome::Committed, Ok(())));
    let second = entries(&before.join("p")).pop().unwrap();
    assert!(produced(&second) == produced(&entry), "{} {}", shown(&produced(&second)), shown(&produced(&entry)));
    assert!(record_of(&second).observations.is_empty());
    CHAIN.set(None);
    fs::remove_dir_all(&lab.base).unwrap();
}

/// Each command of the list is one that these tests run, so [`follows_its_view`] sees it.
#[test]
fn every_command_that_others_may_run_is_checked() {
    let missing: Vec<_> = RUN_BY_OTHERS.iter().filter(|id| AUDITED.binary_search(id).is_err()).collect();
    assert!(missing.is_empty(), "{missing:?}");
    // Nor has one a precondition on anything but its parameters, which would be judged on the head.
    for def in fid_compose::workspace_defs().unwrap() {
        if RUN_BY_OTHERS.binary_search(&format!("{}@{}", def.id, def.major).as_str()).is_ok() {
            assert!(def.preconditions.is_empty(), "{}: {:?}", def.id, def.preconditions);
        }
    }
}
