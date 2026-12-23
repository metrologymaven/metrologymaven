//! What the journal says about GD&T: the adopted rules, the governing specs, the characteristics,
//! the datums and frames, and which results there are.
//!
//! An event of `fid-gdt` holds its own command's record. In the project journal it is wrapped, as
//! `{context, event}`: `context` says what the event does not, which is the parameters and the stage
//! of a check. The state is made by running the records again in their
//! order, so a journal that no longer gives the same records is refused.

use super::history::{char_name, datum_name, Author, History};
use super::{failed, obj, refuse, text, text_of};
use fid_bus::error::BusError;
use fid_bus::handler::{Event, EventType, StateView};
use fid_canon::{to_canonical_bytes, CValue};
use fid_gdt::chars::cmds::{self, GdtState};
use fid_gdt::chars::dprof::store::parse_principal;
use fid_gdt::chars::dprof::{
    Branch, CharId, DprofError, DprofEvent, ProfileContent, PublishEvent, PUBLISH_COMMAND, REPOINT_COMMAND,
};
use fid_gdt::chars::model::Wire;
use fid_gdt::chars::record::{ResultStore, RunId};
use fid_gdt::chars::spec::{plan, SET_COMMAND};
use fid_gdt::conform::Who;
use fid_gdt::dmt_flow::status::EXPORT_COMMAND;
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
    "check.record_decision@1",
    "gdt.adopt_rules@1",
    "gdt.build_drf@1",
    "gdt.create_characteristic@1",
    "gdt.define_datum@1",
    "gdt.edit_characteristic@1",
    "gdt.export_rule_status@1",
    "gdt.publish_defaults_profile@1",
    "gdt.repoint_defaults_profile@1",
    "gdt.set_governing_spec@1",
    "gdt.set_plan_spec@1",
];

/// Where the context of a published profile has the profile.
pub(super) const PROFILE: &str = "profile";

/// Those that change what a check asks for.
const CHANGES: [&str; 4] = [cmds::CREATE_COMMAND, cmds::EDIT_COMMAND, SET_COMMAND, DEFINE_COMMAND];

/// The GD&T state of a project at one point of its journal.
pub(super) struct State {
    pub rules: RuleSet,
    /// The digest of the adopted table.
    pub in_use: Option<Digest>,
    /// Who accepted them for this project, in words.
    pub rules_by: Option<String>,
    pub gdt: GdtState,
    pub datums: BTreeMap<String, DatumModel>,
    /// The stated direction of each datum, by plan and label.
    directions: BTreeMap<(String, String), [f64; 3]>,
    pub drfs: DrfStore,
    /// The plans whose datums each frame was built from.
    pub drf_plans: BTreeMap<String, BTreeSet<String>>,
    /// Always empty: what the journal holds does not keep a check from running again
    /// (`Call::check`).
    pub results: ResultStore,
    /// The last change of every field.
    pub history: History,
    /// The plan of each characteristic that a person created.
    theirs: BTreeMap<String, String>,
}

/// The profile that comes with the event that published it, under the keys of the rules of that time.
struct OneProfile {
    content: Vec<u8>,
    vocabulary: Digest,
}
impl ProfileContent for OneProfile {
    fn content(&self, digest: &Digest) -> Option<(&[u8], &Digest)> {
        let same = fid_canon::digest_bytes(&self.content).0 == digest.to_bytes();
        same.then_some((self.content.as_slice(), &self.vocabulary))
    }
}

/// No other event needs a profile that the project does not have.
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
    /// Takes a published profile in, so that everybody can use it at once, whoever published it (D-072). The
    /// record of it says who.
    fn published(&mut self, record: &CValue, profile: &CValue) -> Result<(), BusError> {
        let wrong = |e: &dyn std::fmt::Display| failed(PUBLISH_COMMAND, e);
        let content = to_canonical_bytes(profile).map_err(|e| wrong(&e))?;
        let vocabulary = self.rules.vocabulary();
        let given = OneProfile { content, vocabulary: *vocabulary.digest() };
        let bytes = to_canonical_bytes(record).map_err(|e| wrong(&e))?;
        if cmds::step(&mut self.gdt, &bytes, &given, vocabulary) != fid_replay::ReplayOutcome::Identical {
            return Err(wrong(&"the journal does not give this event again"));
        }
        let DprofEvent::Publish(event) = DprofEvent::from_canonical_bytes(&bytes).map_err(|e| wrong(&e))? else {
            return Err(wrong(&"not a published profile"));
        };
        self.offer(&event).map_err(|e| wrong(&e))
    }

    /// Lets the characteristics of the project use the profile of `event`.
    pub fn offer(&mut self, event: &PublishEvent) -> Result<(), DprofError> {
        if event.branch() == Branch::Working {
            return Ok(());
        }
        self.gdt.dprof.adopt(event.reference())
    }

    /// The state after every event of `view`.
    pub fn read(view: &dyn StateView) -> Result<State, BusError> {
        State::until(view, view.project_events().len())
    }

    /// The state of `view` before its first event.
    pub fn start(view: &dyn StateView) -> Result<State, BusError> {
        Ok(State {
            rules: RuleSet::shipped().map_err(|e| failed("rules", &e))?,
            in_use: None,
            rules_by: None,
            gdt: GdtState::default(),
            datums: BTreeMap::new(),
            directions: BTreeMap::new(),
            drfs: DrfStore::new(),
            drf_plans: BTreeMap::new(),
            results: ResultStore::new(),
            history: History::default(),
            theirs: plans_of_persons(view)?,
        })
    }

    /// The state after the first `n` events.
    pub fn until(view: &dyn StateView, n: usize) -> Result<State, BusError> {
        let mut state = State::start(view)?;
        for (hash, event) in view.project_events().iter().take(n) {
            state.take(event, Digest::from_bytes(hash.0))?;
        }
        Ok(state)
    }

    /// The state after one more event, which may be of another crate.
    pub fn take(&mut self, event: &Event, entry: Digest) -> Result<(), BusError> {
        let kind = event.type_id().as_str();
        if EVENTS.contains(&kind) {
            self.apply(kind, event.body(), entry)?;
        }
        Ok(())
    }

    fn apply(&mut self, kind: &str, body: &CValue, entry: Digest) -> Result<(), BusError> {
        // It changes nothing in the project.
        if kind == EXPORT_COMMAND {
            return Ok(());
        }
        let (record, context) = unwrap(body)?;
        if kind == PUBLISH_COMMAND {
            return self.published(record, part(context, PROFILE)?);
        }
        let (mut record, layered) = one_layer(record);
        if layered && CHANGES.contains(&kind) {
            self.history.hidden += 1;
        }
        if layered {
            let id = text_of(&record, "char").or_else(|| text_of(part(&record, "characteristic").ok()?, "id"));
            let id = id.unwrap_or_default().to_owned();
            let plan = self.theirs.get(&id);
            if kind == cmds::CREATE_COMMAND && plan.is_some_and(|p| Some(p.as_str()) != text_of(&record, "plan")) {
                self.history.apart.insert(id.clone());
            }
            if self.history.apart.contains(&id) {
                return Ok(());
            }
        }
        // In a project that was written with two layers, an event can disagree with what the other
        // layer holds.
        let given = kind;
        let mut kind = kind;
        if self.history.hidden > 0 {
            kind = self.join(kind, &mut record)?;
        }
        let whole = given == cmds::CREATE_COMMAND;
        let record = &record;
        let by = text_of(record, "principal").and_then(parse_principal);
        let by = by.ok_or_else(|| failed(kind, &"no principal"))?;
        let who = who_did(context, by);
        let author = Author { by, who: who.clone(), entry };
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
                self.rules_by = Some(who);
                Ok(())
            }
            plan::SET_PLAN_COMMAND => {
                plan::apply_plan_event(&mut self.gdt.specs, &self.gdt.dprof, record).map_err(|e| failed(kind, &e))
            }
            cmds::CREATE_COMMAND | cmds::EDIT_COMMAND => {
                let id = part(record, "characteristic")?;
                let id = text_of(id, "id").and_then(CharId::parse).ok_or_else(|| failed(kind, &"no ID"))?;
                let old = self.gdt.get(Branch::Working, &id).map(|s| s.characteristic().clone());
                identical(cmds::step(&mut self.gdt, &bytes, &NoProfiles, self.rules.vocabulary()))?;
                let new = self.gdt.get(Branch::Working, &id).ok_or_else(|| failed(kind, &"lost"))?;
                let old = old.map(|c| c.to_value());
                let name = char_name(new.plan().as_str(), id.as_str());
                let after = new.characteristic();
                self.history.note(name.clone(), author, whole, old.as_ref(), &after.to_value());
                self.history.compare(&name, after);
                Ok(())
            }
            REPOINT_COMMAND => {
                identical(cmds::step(&mut self.gdt, &bytes, &NoProfiles, self.rules.vocabulary()))?;
                let CValue::Arr(changes) = part(record, "changes")? else {
                    return Err(failed(kind, &"no changes"));
                };
                for change in changes {
                    let id = text_of(change, "char").and_then(CharId::parse);
                    let id = id.ok_or_else(|| failed(kind, &"no ID"))?;
                    let Some(of) = self.gdt.get(Branch::Working, &id) else { continue };
                    let name = char_name(of.plan().as_str(), id.as_str());
                    let under = |v: &CValue| obj([("rules", obj([("defaults_profile", v.clone())]))]);
                    let (old, new) = (under(part(change, "old")?), under(part(change, "new")?));
                    self.history.note(name, author.clone(), false, Some(&old), &new);
                }
                Ok(())
            }
            SET_COMMAND => {
                let id = text_of(record, "char").and_then(CharId::parse).ok_or_else(|| failed(kind, &"no ID"))?;
                identical(cmds::step(&mut self.gdt, &bytes, &NoProfiles, self.rules.vocabulary()))?;
                // One that a characteristic gets with its creation is no change of its own.
                if let (Some(of), CValue::Null) = (self.gdt.get(Branch::Working, &id), part(record, "plan")?) {
                    let under = |v: &CValue| obj([("rules", v.clone())]);
                    let name = char_name(of.plan().as_str(), id.as_str());
                    let old = under(part(record, "old")?);
                    self.history.note(name, author, false, Some(&old), &under(part(record, "new")?));
                }
                Ok(())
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
                let (Some(label), Some(direction)) = (label, direction) else {
                    return Err(failed(kind, &"no label or direction"));
                };
                let whole = |datum: &CValue, direction: &[f64; 3]| {
                    let direction = CValue::Arr(direction.map(CValue::Num).to_vec());
                    obj([("datum", datum.clone()), ("direction", direction)])
                };
                let before = self.directions.insert((plan.clone(), label.clone()), direction);
                let old = part(record, "old")?;
                let old = before.filter(|_| *old != CValue::Null).map(|d| whole(old, &d));
                let new = whole(datum, &direction);
                self.history.note(datum_name(&plan, &label), author, true, old.as_ref(), &new);
                Ok(())
            }
            BUILD_COMMAND => {
                let event = DrfEvent::from_canonical_bytes(&bytes).map_err(|e| failed(kind, &e))?;
                let stored = self.gdt.get(Branch::Working, event.char());
                let plan = stored.ok_or_else(|| failed(kind, &"no such characteristic"))?.plan().as_str().to_owned();
                self.drf_plans.entry(event.drf_id().as_str().to_owned()).or_default().insert(plan);
                self.drfs.restore(&event).map_err(|e| failed(kind, &e))
            }
            _ => {
                let id = |k: &str| text_of(record, k).ok_or_else(|| failed(kind, &"no run or characteristic"));
                let (run, char) = (RunId::parse(id("run")?), CharId::parse(id("char")?));
                if run.is_err() || char.is_none() {
                    return Err(failed(kind, &"a bad run or characteristic"));
                }
                Ok(())
            }
        }
    }

    /// Fits an event from the time of two layers to the one state, where the layer that its author did
    /// not see holds something already: the event then replaces it. Gives the command to read it as.
    fn join<'a>(&mut self, kind: &'a str, record: &mut CValue) -> Result<&'a str, BusError> {
        let CValue::Obj(o) = record else { return Ok(kind) };
        let named = |o: &BTreeMap<String, CValue>, k: &str| match o.get(k) {
            Some(CValue::Str(s)) => Some(s.clone()),
            _ => None,
        };
        match kind {
            cmds::CREATE_COMMAND => {
                let id = o.get("characteristic").and_then(|c| text_of(c, "id")).and_then(CharId::parse);
                if id.is_some_and(|id| self.gdt.get(Branch::Working, &id).is_some()) {
                    o.retain(|k, _| ["branch", "characteristic", "command", "principal"].contains(&k.as_str()));
                    o.insert("command".to_owned(), text(cmds::EDIT_COMMAND));
                    return Ok(cmds::EDIT_COMMAND);
                }
            }
            SET_COMMAND if o.get("plan") == Some(&CValue::Null) => {
                let id = named(o, "char").and_then(|c| CharId::parse(&c));
                if let Some(held) = id.and_then(|id| self.gdt.specs.governing_spec(Branch::Working, &id)) {
                    o.insert("old".to_owned(), held.map_or(CValue::Null, |s| s.to_cvalue()));
                }
            }
            DEFINE_COMMAND => {
                let label = o.get("new").and_then(|d| text_of(d, "label")).map(str::to_owned);
                if let (Some(plan), Some(label)) = (named(o, "plan"), label) {
                    if let Some(held) = self.datums_of(&plan)?.datum(Principal::Human, &label) {
                        o.insert("old".to_owned(), held.to_cvalue());
                        o.insert("replace".to_owned(), CValue::Bool(true));
                    }
                }
            }
            _ => {}
        }
        Ok(kind)
    }

    /// The datums of a plan, which are none until the first is defined.
    pub fn datums_of(&mut self, plan: &str) -> Result<&mut DatumModel, BusError> {
        if !self.datums.contains_key(plan) {
            let model = DatumModel::new(plan).map_err(|e| refuse(e.code(), &e))?;
            self.datums.insert(plan.to_owned(), model);
        }
        self.datums.get_mut(plan).ok_or_else(|| failed("datums", &"lost"))
    }

    /// The direction stated with the datum.
    pub fn direction(&self, plan: &str, label: &str) -> Option<[f64; 3]> {
        self.directions.get(&(plan.to_owned(), label.to_owned())).copied()
    }

    /// Refuses an evaluation before the project has rules.
    pub fn need_rules(&self) -> Result<(), BusError> {
        if self.in_use.is_some() {
            return Ok(());
        }
        Err(refuse("rules_not_adopted", &"this project has no evaluation rules yet"))
    }
}

/// The member of the context of an event that says in words who made it.
pub(super) const WHO: &str = "who";

/// Who made the event with this context, in words. Events from before D-072 name the kind only.
pub(super) fn who_did(context: &CValue, by: Principal) -> String {
    text_of(context, WHO).unwrap_or(who_is(by).words()).to_owned()
}

/// The kind of whoever states something.
pub(super) fn who_is(by: Principal) -> Who {
    match by {
        Principal::Human => Who::Person,
        Principal::Script => Who::Script,
        Principal::Agent => Who::Agent,
    }
}

/// Whether an event is that of a check, and so holds a result.
pub(crate) fn is_check(kind: &str) -> bool {
    kind.starts_with("check.eval_") && EVENTS.contains(&kind)
}

/// What a result is of: its run, the stage of its piece, and its characteristic. Only a check with the same
/// three replaces it.
pub(super) type Piece = (String, String, String);

/// The [`Piece`] of the check with this body.
pub(super) fn piece_of(body: &CValue) -> Result<Piece, BusError> {
    let (record, context) = unwrap(body)?;
    let of = |v, k| text_of(v, k).map(str::to_owned).ok_or_else(|| failed("a check", &format!("no {k}")));
    Ok((of(record, "run")?, of(context, "stage")?, of(record, "char")?))
}

/// The check that gives a result.
pub(super) struct Found {
    /// Its place in the events of the project.
    pub at: usize,
    pub command: String,
    pub entry: Digest,
    /// The stage that the measured elements are in.
    pub stage: String,
}

/// The checks that give the results of `char` in `run`: the last one for each stage, in the order they ran.
pub(super) fn find_checks(view: &dyn StateView, run: &str, char: &str) -> Result<Vec<Found>, BusError> {
    let mut out: Vec<Found> = Vec::new();
    for (at, (hash, event)) in view.project_events().iter().enumerate() {
        let kind = event.type_id().as_str();
        if !is_check(kind) {
            continue;
        }
        let (of, stage, what) = piece_of(event.body())?;
        if of == run && what == char {
            out.retain(|f| f.stage != stage);
            out.push(Found { at, command: kind.to_owned(), entry: Digest::from_bytes(hash.0), stage });
        }
    }
    Ok(out)
}

/// The plan of each characteristic that a person created. A program could use the same imported ID in
/// another plan before D-105, because neither saw the other.
fn plans_of_persons(view: &dyn StateView) -> Result<BTreeMap<String, String>, BusError> {
    let mut out = BTreeMap::new();
    for (_, event) in view.project_events() {
        if event.type_id().as_str() == cmds::CREATE_COMMAND {
            let (record, _) = unwrap(event.body())?;
            let id = text_of(part(record, "characteristic")?, "id");
            if let (Some("human"), Some(id), Some(plan)) = (text_of(record, "principal"), id, text_of(record, "plan")) {
                out.insert(id.to_owned(), plan.to_owned());
            }
        }
    }
    Ok(out)
}

/// An event as it reads since D-105. Before, the change of a program went to a layer of its own
/// (`branch: agent`), which persons did not see. Gives also whether it was such a change.
pub(super) fn one_layer(record: &CValue) -> (CValue, bool) {
    let mut record = record.clone();
    let layered = text_of(&record, "branch") == Some("agent") && text_of(&record, "principal") != Some("human");
    if let (true, CValue::Obj(o)) = (layered, &mut record) {
        o.insert("branch".to_owned(), text(Branch::Working.as_str()));
    }
    (record, layered)
}

/// Three numbers that are not all 0.
pub(super) fn vector(v: &CValue) -> Option<[f64; 3]> {
    let CValue::Arr(a) = v else { return None };
    let [CValue::Num(x), CValue::Num(y), CValue::Num(z)] = a.as_slice() else { return None };
    let v = [*x, *y, *z];
    (v.iter().all(|x| x.is_finite()) && v.iter().any(|x| *x != 0.0)).then_some(v)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::super::history::{char_name, datum_name};
    use super::*;
    use fid_bus::handler::{EntityId, EntityRef, SettingKey};
    use fid_canon::{digest_bytes, parse};
    use std::sync::Arc;

    /// The events of a project from the time of two layers, in their order.
    struct Old(Vec<(fid_canon::Digest, Arc<Event>)>);

    impl StateView for Old {
        fn project_events(&self) -> &[(fid_canon::Digest, Arc<Event>)] {
            &self.0
        }
        fn entity(&self, _: &EntityId) -> Option<EntityRef<'_>> {
            None
        }
        fn head(&self) -> fid_canon::Digest {
            digest_bytes(b"head")
        }
        fn setting(&self, _: &SettingKey) -> Option<CValue> {
            None
        }
    }

    impl Old {
        fn add(&mut self, record: CValue, context: CValue) {
            let command = text_of(&record, "command").unwrap().to_owned();
            let event = journaled(&command, &to_canonical_bytes(&record).unwrap(), context).unwrap();
            self.0.push((digest_bytes(&self.0.len().to_be_bytes()), Arc::new(event)));
        }

        /// A characteristic that `by` creates, or edits without a plan.
        fn char(&mut self, by: &str, id: &str, tolerance: &str, plan: Option<&str>) {
            let branch = if by == "human" { "working" } else { "agent" };
            let (command, more) = match plan {
                Some(plan) => (
                    cmds::CREATE_COMMAND,
                    format!(r#","governing_spec":null,"plan":"{plan}","qpid":{{"source":"imported","text":"{id}"}}"#),
                ),
                None => (cmds::EDIT_COMMAND, String::new()),
            };
            let record = format!(
                r#"{{"branch":"{branch}","characteristic":{{"definition":{{}},"fcf":{{"segments":[{{"tolerance":
                {{"text":"{tolerance}","unit":"mm"}}}}],"symbol":"Flatness"}},"id":"{id}","kind":{{"qif":"Flatness"}}}},
                "command":"{command}","principal":"{by}"{more}}}"#
            );
            // As the model writes it.
            let mut record = parse(record.as_bytes()).unwrap();
            if let CValue::Obj(o) = &mut record {
                let char = fid_gdt::chars::model::Characteristic::from_value(&o["characteristic"]).unwrap();
                o.insert("characteristic".to_owned(), char.to_value());
            }
            self.add(record, obj([]));
        }
    }

    const C1: &str = "0b0a7c56-6c0b-4a38-9c56-1d2f4c6d8e01";
    const C2: &str = "0b0a7c56-6c0b-4a38-9c56-1d2f4c6d8e02";

    struct NoTimes;
    impl fid_inbox::EntrySource for NoTimes {
        fn visit(&self, _: &mut dyn FnMut(fid_journal::VerifiedEntry) -> Result<(), BusError>) -> Result<(), BusError> {
            Ok(())
        }
    }

    fn tolerance(state: &State, id: &str) -> String {
        let char = state.gdt.get(Branch::Working, &CharId::parse(id).unwrap()).unwrap();
        let limits = fid_gdt::decide::limits(char.characteristic()).unwrap();
        format!("{:?}", limits.usl.unwrap())
    }

    /// Before D-105 neither saw the edits of the other. Now they count in the order in which they were
    /// made, and the project says how many a person did not see.
    #[test]
    fn hidden_edits_count_and_are_counted() {
        let mut old = Old(Vec::new());
        old.char("human", C1, "0.012", Some("p1"));
        old.char("script", C1, "0.050", None);
        old.char("script", C2, "0.1", Some("p1"));
        let state = State::read(&old).unwrap();
        let name = char_name("p1", C1);
        let (_, lines) = state.history.of(std::slice::from_ref(&name), &NoTimes).unwrap();
        assert!(lines[0].contains("was 0.012 mm and is 0.050 mm; the tolerance is wider"), "{lines:?}");
        let [line] = &state.history.joined()[..] else { panic!() };
        assert!(line.starts_with("2 changes that programs made"), "{line}");
        assert!(state.gdt.get(Branch::Working, &CharId::parse(C2).unwrap()).is_some());

        // The person goes on from what they saw then.
        let hidden = tolerance(&state, C1);
        old.char("human", C1, "0.014", None);
        let state = State::read(&old).unwrap();
        assert_ne!(tolerance(&state, C1), hidden);
        assert!(state.history.of(&[name], &NoTimes).unwrap().1.is_empty());
    }

    /// The same imported ID, once by a person and once by a program that did not see it.
    #[test]
    fn an_id_that_both_used_is_that_of_the_person() {
        for program_first in [true, false] {
            let mut old = Old(Vec::new());
            let (by, plan) = if program_first { ("script", "p2") } else { ("human", "p1") };
            old.char(by, C1, "0.012", Some(plan));
            let (by, plan) = if program_first { ("human", "p1") } else { ("script", "p2") };
            old.char(by, C1, "0.012", Some(plan));
            old.char("script", C1, "0.050", None);
            let state = State::read(&old).unwrap();
            let held = state.gdt.get(Branch::Working, &CharId::parse(C1).unwrap()).unwrap();
            assert_eq!(held.plan().as_str(), "p1");
            assert!(state.history.of(&[char_name("p1", C1)], &NoTimes).unwrap().1.is_empty());
            assert!(state.history.joined().iter().any(|l| l.contains(C1)), "{:?}", state.history.joined());
        }
        // In the same plan it is the same characteristic, and the later one counts.
        let mut old = Old(Vec::new());
        old.char("human", C1, "0.012", Some("p1"));
        old.char("script", C1, "0.050", Some("p1"));
        let state = State::read(&old).unwrap();
        let (_, lines) = state.history.of(&[char_name("p1", C1)], &NoTimes).unwrap();
        assert!(lines[0].contains("the tolerance is wider"), "{lines:?}");
    }

    /// Both defined a datum A, each without seeing that of the other.
    #[test]
    fn a_datum_that_both_defined_is_the_later_one() {
        let mut old = Old(Vec::new());
        let pattern = fid_gdt::drf::datum::LabelPattern::parse("[A-Z]{1,2}").unwrap();
        for (by, feature) in [("human", "f1"), ("script", "f2")] {
            let mut model = DatumModel::new("p1").unwrap();
            model.ensure_feature(feature, "plane", &["n"]).unwrap();
            let raw = format!(r#"{{"faces":["n"],"feature":"{feature}","feature_type":"plane","label":"A"}}"#);
            let who = parse_principal(by).unwrap();
            let done = datum::invoke_mcp(&mut model, who, &pattern, datum::DEFINE_DATUM_MCP, raw.as_bytes()).unwrap();
            let mut record = parse(&done.event().unwrap().canonical_bytes().unwrap()).unwrap();
            if let (CValue::Obj(o), "script") = (&mut record, by) {
                o.insert("branch".to_owned(), text("agent"));
            }
            old.add(record, obj([("direction", CValue::Arr([0.0, 0.0, 1.0].map(CValue::Num).to_vec()))]));
        }
        let state = State::read(&old).unwrap();
        let held = state.datums["p1"].datum(Principal::Human, "A").unwrap();
        assert_eq!(held.feature_ref().as_str(), "f2");
        let (_, lines) = state.history.of(&[datum_name("p1", "A")], &NoTimes).unwrap();
        assert!(lines.iter().any(|l| l.contains("was f1 and is f2")), "{lines:?}");
    }
}
