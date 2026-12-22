//! What the journal says about GD&T: the adopted rules, the governing specs, the characteristics,
//! the datums and frames, and which results there are.
//!
//! An event of `fid-gdt` holds its own command's record. In the project journal it is wrapped, as
//! `{context, event}`: `context` says what the event does not, which is the parameters and the stage
//! of a check. The state is made by running the records again in their
//! order, so a journal that no longer gives the same records is refused.

use super::{failed, obj, refuse, text_of};
use fid_bus::error::BusError;
use fid_bus::handler::{Event, EventType, StateView};
use fid_canon::{to_canonical_bytes, CValue};
use fid_gdt::chars::cmds::{self, GdtState};
use fid_gdt::chars::dprof::store::parse_principal;
use fid_gdt::chars::dprof::{Branch, CharId, ProfileContent};
use fid_gdt::chars::record::{ResultStore, RunId};
use fid_gdt::chars::spec::{plan, SET_COMMAND};
use fid_gdt::drf::build::{DrfEvent, DrfStore, BUILD_COMMAND};
use fid_gdt::drf::datum::{self, DatumModel, DEFINE_COMMAND};
use fid_gdt::rules::{self, RuleSet};
use fid_io_reg::Principal;
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};

/// The events of the commands here, for the project fold.
pub(crate) const EVENTS: &[&str] = &[
    "check.eval_angle@1",
    "check.eval_angularity@1",
    "check.eval_caliper@1",
    "check.eval_cylindricity@1",
    "check.eval_deviation@1",
    "check.eval_diameter@1",
    "check.eval_distance@1",
    "check.eval_flatness@1",
    "check.eval_parallelism@1",
    "check.eval_perpendicularity@1",
    "check.eval_position@1",
    "check.eval_radius@1",
    "check.eval_roundness@1",
    "check.eval_scalar@1",
    "check.eval_straightness@1",
    "gdt.adopt_rules@1",
    "gdt.build_drf@1",
    "gdt.create_characteristic@1",
    "gdt.define_datum@1",
    "gdt.edit_characteristic@1",
    "gdt.set_governing_spec@1",
    "gdt.set_plan_spec@1",
];

/// The GD&T state of a project at one point of its journal.
pub(super) struct State {
    pub rules: RuleSet,
    /// The digest of the adopted table.
    pub in_use: Option<Digest>,
    pub gdt: GdtState,
    pub datums: BTreeMap<String, DatumModel>,
    /// The stated direction of each datum, by plan, branch and label.
    directions: BTreeMap<(String, Branch, String), [f64; 3]>,
    pub drfs: DrfStore,
    /// The plans whose datums each frame was built from.
    pub drf_plans: BTreeMap<String, BTreeSet<String>>,
    pub results: ResultStore,
}

/// Profiles come into a project only with the rules, never by an event of their own.
struct NoProfiles;
impl ProfileContent for NoProfiles {
    fn content(&self, _: &Digest) -> Option<(&[u8], &Digest)> {
        None
    }
}

/// Wraps a record for the project journal.
pub(super) fn journaled(command: &str, record: &[u8], context: CValue) -> Result<Event, BusError> {
    let record = fid_canon::parse_with_limits(record, record.len(), 128).map_err(|e| failed("event", &e))?;
    Ok(Event::new(EventType::new(command)?, obj([("context", context), ("event", record)])))
}

fn part<'a>(body: &'a CValue, k: &str) -> Result<&'a CValue, BusError> {
    match body {
        CValue::Obj(o) => o.get(k),
        _ => None,
    }
    .ok_or_else(|| failed("event", &"a GD&T event without its record"))
}

/// The record of an event and its context.
pub(super) fn unwrap(body: &CValue) -> Result<(&CValue, &CValue), BusError> {
    Ok((part(body, "event")?, part(body, "context")?))
}

/// The feature of a datum, its type and its nominal faces.
pub(super) fn feature_type_of(record: &CValue) -> Option<(&str, &str, Vec<&str>)> {
    let faces = match part(record, "faces").ok()? {
        CValue::Arr(a) => {
            a.iter().filter_map(|f| if let CValue::Str(s) = f { Some(s.as_str()) } else { None }).collect()
        }
        _ => return None,
    };
    Some((text_of(record, "feature")?, text_of(record, "feature_type")?, faces))
}

impl State {
    /// The state after every event of `view`.
    pub fn read(view: &dyn StateView) -> Result<State, BusError> {
        State::until(view, view.project_events().len())
    }

    /// The state after the first `n` events.
    pub fn until(view: &dyn StateView, n: usize) -> Result<State, BusError> {
        let mut state = State {
            rules: RuleSet::shipped().map_err(|e| failed("rules", &e))?,
            in_use: None,
            gdt: GdtState::default(),
            datums: BTreeMap::new(),
            directions: BTreeMap::new(),
            drfs: DrfStore::new(),
            drf_plans: BTreeMap::new(),
            results: ResultStore::new(),
        };
        for (_, event) in view.project_events().iter().take(n) {
            let kind = event.type_id().as_str();
            if EVENTS.contains(&kind) {
                state.apply(kind, event.body())?;
            }
        }
        Ok(state)
    }

    fn apply(&mut self, kind: &str, body: &CValue) -> Result<(), BusError> {
        let (record, context) = unwrap(body)?;
        let bytes = to_canonical_bytes(record).map_err(|e| failed(kind, &e))?;
        let identical = |outcome: fid_replay::ReplayOutcome| {
            if outcome == fid_replay::ReplayOutcome::Identical {
                Ok(())
            } else {
                Err(failed(kind, &"the journal does not give this event again"))
            }
        };
        match kind {
            rules::ADOPT_COMMAND => {
                self.rules = rules::adopted(record).map_err(|e| failed(kind, &e))?;
                self.rules.install(&mut self.gdt.dprof).map_err(|e| failed(kind, &e))?;
                self.in_use = Some(self.rules.table().digest());
                Ok(())
            }
            plan::SET_PLAN_COMMAND => {
                plan::apply_plan_event(&mut self.gdt.specs, &self.gdt.dprof, record).map_err(|e| failed(kind, &e))
            }
            cmds::CREATE_COMMAND | cmds::EDIT_COMMAND | SET_COMMAND => {
                identical(cmds::step(&mut self.gdt, &bytes, &NoProfiles, self.rules.vocabulary()))
            }
            DEFINE_COMMAND => {
                let plan = text_of(record, "plan").ok_or_else(|| failed(kind, &"no plan"))?.to_owned();
                let datum = part(record, "new")?;
                let (feature, feature_type, faces) =
                    feature_type_of(datum).ok_or_else(|| failed(kind, &"no datum feature"))?;
                let model = self.datums_of(&plan)?;
                model.ensure_feature(feature, feature_type, &faces).map_err(|e| failed(kind, &e))?;
                identical(datum::replay::step(model, &bytes))?;
                let label = text_of(datum, "label").map(str::to_owned);
                let direction = part(context, "direction").ok().and_then(vector);
                let principal = text_of(record, "principal").and_then(parse_principal);
                let (Some(label), Some(direction), Some(principal)) = (label, direction, principal) else {
                    return Err(failed(kind, &"no label, direction or principal"));
                };
                self.directions.insert((plan, Branch::for_principal(principal), label), direction);
                Ok(())
            }
            BUILD_COMMAND => {
                let event = DrfEvent::from_canonical_bytes(&bytes).map_err(|e| failed(kind, &e))?;
                let stored = self.gdt.get(event.branch(), event.char());
                let plan = stored.ok_or_else(|| failed(kind, &"no such characteristic"))?.plan().as_str().to_owned();
                self.drf_plans.entry(event.drf_id().as_str().to_owned()).or_default().insert(plan);
                self.drfs.restore(&event).map_err(|e| failed(kind, &e))
            }
            _ => {
                let id = |k: &str| text_of(record, k).ok_or_else(|| failed(kind, &"no run or characteristic"));
                let (run, char) = (RunId::parse(id("run")?), CharId::parse(id("char")?));
                let principal = id("principal").ok().and_then(parse_principal);
                let (Ok(run), Some(char), Some(principal)) = (run, char, principal) else {
                    return Err(failed(kind, &"a bad run, characteristic or principal"));
                };
                self.results.reserve(principal, run, char);
                Ok(())
            }
        }
    }

    /// The datums of a plan, which are none until the first is defined.
    pub fn datums_of(&mut self, plan: &str) -> Result<&mut DatumModel, BusError> {
        if !self.datums.contains_key(plan) {
            let model = DatumModel::new(plan).map_err(|e| refuse(e.code(), &e))?;
            self.datums.insert(plan.to_owned(), model);
        }
        self.datums.get_mut(plan).ok_or_else(|| failed("datums", &"lost"))
    }

    /// The direction stated with the datum that `principal` sees.
    pub fn direction(&self, principal: Principal, plan: &str, label: &str) -> Option<[f64; 3]> {
        let on = |b: Branch| self.directions.get(&(plan.to_owned(), b, label.to_owned())).copied();
        on(Branch::for_principal(principal)).or_else(|| on(Branch::Working))
    }

    /// Refuses an evaluation before the project has rules.
    pub fn need_rules(&self) -> Result<(), BusError> {
        if self.in_use.is_some() {
            return Ok(());
        }
        Err(refuse(
            "rules_not_adopted",
            &"this project has no evaluation rules yet; read them with gdt.show_rules, then a person runs gdt.adopt_rules",
        ))
    }
}

/// The last event of a check on `run` and `char` that `principal` sees, and its place.
pub(super) fn find_check(
    view: &dyn StateView,
    principal: Principal,
    run: &str,
    char: &str,
) -> Result<Option<(usize, String, Digest)>, BusError> {
    let mut found = None;
    let agent = principal != Principal::Human;
    for (i, (hash, event)) in view.project_events().iter().enumerate() {
        let kind = event.type_id().as_str();
        if !(kind.starts_with("check.eval_") && EVENTS.contains(&kind)) {
            continue;
        }
        let (record, _) = unwrap(event.body())?;
        let theirs = text_of(record, "principal") != Some("human");
        let same = text_of(record, "run") == Some(run) && text_of(record, "char") == Some(char);
        // An agent's own result comes before the working one, and a person never sees the agent's.
        let better = match &found {
            None => agent || !theirs,
            Some(_) => agent && theirs,
        };
        if same && better {
            found = Some((i, kind.to_owned(), Digest::from_bytes(hash.0)));
        }
    }
    Ok(found)
}

/// Three numbers that are not all 0.
pub(super) fn vector(v: &CValue) -> Option<[f64; 3]> {
    let CValue::Arr(a) = v else { return None };
    let [CValue::Num(x), CValue::Num(y), CValue::Num(z)] = a.as_slice() else { return None };
    let v = [*x, *y, *z];
    (v.iter().all(|x| x.is_finite()) && v.iter().any(|x| *x != 0.0)).then_some(v)
}
