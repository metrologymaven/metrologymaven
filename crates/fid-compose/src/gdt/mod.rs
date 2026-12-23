//! GD&T and dimensional checks on the bus (`GDT.*`, D-071).
//!
//! `fid-gdt` holds the commands, over stores that its caller fills. This module is that caller: it
//! makes the GD&T state of the project from its journal ([`state`]), puts the point sets and
//! features that a call names into the stores ([`elements`], [`check`]) and journals the record the
//! command gives. Nothing here computes a GD&T value.

mod check;
mod elements;
mod history;
mod results;
mod state;

use crate::interop;
use crate::sources::{ProjectParts, RevisionSource};
use check::{readable, Check};
use elements::{flat, Element};
use fid_bus::error::{BusError, Detail, InternalReason, PreconditionReason, ValidationReason};
use fid_bus::handler::{
    Event, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet, StateView, ValidParams,
};
use fid_bus::policy::fs::Roots;
use fid_canon::{to_canonical_bytes, CValue};
use fid_gdt::chars::cmds::{self, CreateEnv, GdtState, PlanIndex};
use fid_gdt::chars::dprof::command::PUBLISHED_BY;
use fid_gdt::chars::dprof::store::parse_principal;
use fid_gdt::chars::dprof::{self, Branch, CharId, DprofError, DprofEvent, PUBLISH_COMMAND, REPOINT_COMMAND};
use fid_gdt::chars::list::LIST_CHARACTERISTICS_COMMAND;
use fid_gdt::chars::model::Wire;
use fid_gdt::chars::qpid::QpidAssigner;
use fid_gdt::chars::record::decided::{self, RECORD_DECISION_COMMAND};
use fid_gdt::chars::record::list::{self, LIST_RESULTS_COMMAND};
use fid_gdt::chars::record::{self, ResultStore, GET_RESULT_COMMAND, GET_RESULT_MCP};
use fid_gdt::chars::spec::{plan, PlanId, SetRequest, SET_COMMAND};
use fid_gdt::decide::{decide, DecideRequest, DECIDE_COMMAND, MAX_BASIS_BYTES, RULE_FROM};
use fid_gdt::dmt_flow::status::{self, EXPORT_COMMAND};
use fid_gdt::drf::build::{self, BuildInputs, FeaturePoints, BUILD_COMMAND, GET_COMMAND};
use fid_gdt::drf::datum::{self, active_label_pattern, FeatureType, DEFINE_COMMAND};
use fid_gdt::evidence::{Evidence, JUDGED_ON, STATED_BY};
use fid_gdt::requirement;
use fid_gdt::resolve::{self, CharacteristicRef, CHAR_SCHEMA, GET_DMT_ROW_COMMAND, RESOLVE_CHAIN_COMMAND};
use fid_gdt::rules::{self, RuleSet};
use fid_gps::drf::nominal::square_nominals;
use fid_inbox::EntrySource;
use fid_io_reg::Principal;
use fid_project::{uuid_v7, Container, ContainerKind, Hierarchy, IdIndex, StageListing, Uuid};
use fid_project_cmd::{BusView, SharedSource};
use fid_registry::CommandDef;
use fid_types::Digest;
use history::{char_name, datum_name, times};
use results::Placement;
use state::{find_checks, journaled, one_layer, unwrap, Found, State};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

pub(crate) use results::{catalog_row, checks_of, decided_on, has_record, is_decision, replaced};
pub use results::{project_result, project_results, ProjectResult, ProjectResults};
pub(crate) use state::{is_check, EVENTS};

/// The command of `fid-gdt` that the project has no input for yet.
pub(crate) const UNWIRED: [&str; 1] = ["check.eval_minmax@1"];

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

fn obj<const N: usize>(items: [(&str, CValue); N]) -> CValue {
    CValue::Obj(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

/// The text at `k` of an object.
fn text_of<'a>(v: &'a CValue, k: &str) -> Option<&'a str> {
    match v {
        CValue::Obj(o) => match o.get(k) {
            Some(CValue::Str(s)) => Some(s),
            _ => None,
        },
        _ => None,
    }
}

/// What every check needs first, for whoever is refused without it.
const WHAT_IS_NEEDED: &str = "A check needs two things first: \
    the evaluation rules of the project and the standard that the plan follows. gdt.set_plan_spec with the plan and \
    accept_rules gives both, with ASME Y14.5-2018 and the draft rules of this program that gdt.show_rules lists; \
    gdt.adopt_rules takes the rules alone.";

/// What to say when the accepted rules have nothing for a characteristic.
const NO_RULE: &str =
    "The accepted rules do not say how to evaluate this characteristic with these modifiers, so it gets no \
value. The rules are listed by gdt.show_rules@1; there are none for straightness yet";
/// What to say when the smallest cylinder around a datum was not found.
const NO_CYLINDER: &str =
    "The smallest cylinder around the points of this datum could not be proven, as it happens with a short \
shaft that is oval. Measure it over a greater length, or take a face as the first datum and the shaft as the second";

/// What to say when the points of a datum leave open where it is.
const SEVERAL_FITS: &str =
    "Several planes or cylinders fit the points of this datum about equally well, and none was proven to \
be the one. Measure more points, spread over the whole feature";

/// A refusal by a command of `fid-gdt`: a fault of the call, or of the state of the project. The
/// message starts with the stable code.
fn refuse(code: &str, e: &(impl fmt::Display + ?Sized)) -> BusError {
    let message = e.to_string();
    let mut detail = if message.starts_with(code) { message } else { format!("{code}: {message}") };
    if ["governing_spec_missing", "label_pattern_unavailable", "rules_not_adopted"].contains(&code) {
        detail.push_str(". ");
        detail.push_str(WHAT_IS_NEEDED);
    }
    for (says, what) in [
        (code == "chain_not_resolved" && detail.contains("{UNRESOLVED}"), NO_RULE),
        (code == "simulation_failed" && detail.contains(":solver}"), NO_CYLINDER),
        (code == "flagged_fit", SEVERAL_FITS),
    ] {
        if says {
            detail.push_str(". ");
            detail.push_str(what);
        }
    }
    let of_call = code.starts_with("bad_")
        || code.starts_with("malformed")
        || code.starts_with("invalid_")
        || ["unknown_field", "measurand_missing", "measurand_unknown", "rules_digest_mismatch"].contains(&code);
    if of_call {
        BusError::Validation(ValidationReason::Schema, Detail::new(&detail))
    } else {
        BusError::Precondition(PreconditionReason::False, Detail::new(&detail))
    }
}

/// What a value of a characteristic is stored under, as the project has it now ([`tolerances`]).
#[derive(Debug, Clone)]
pub struct Tolerances {
    /// The characteristics, with the standard of each and the defaults that it is bound to. Whoever asks reads
    /// the same.
    pub gdt: GdtState,
    /// The evaluation rules that the project uses, with their register.
    pub rules: RuleSet,
}

/// The characteristics of the project and the rules that it uses, rebuilt from its events. For values that no
/// check of the program made, such as a reading typed in by hand: `gdt.specs.require_governing_spec` and
/// `rules.register()` give what a record needs. `char` is the characteristic of the value; without rules or
/// without a standard for it the refusal names the one command that gives both.
pub fn tolerances(view: &dyn StateView, char: &str) -> Result<Tolerances, BusError> {
    let state = State::read(view)?;
    state.need_rules()?;
    let found = state.gdt.specs.require_governing_spec(Principal::Human, char, &state.gdt.dprof);
    found.map_err(|e| refuse(e.code(), &e))?;
    Ok(Tolerances { gdt: state.gdt, rules: state.rules })
}

/// What cannot happen in a sound project.
fn failed(what: &str, e: &(impl fmt::Display + ?Sized)) -> BusError {
    BusError::Internal(InternalReason::InvariantViolated, Detail::new(&format!("{what}: {e}")))
}

fn parsed(bytes: &[u8]) -> Result<CValue, BusError> {
    fid_canon::parse_with_limits(bytes, bytes.len(), 128).map_err(|e| failed("result", &e))
}

/// `value` as the bus takes it, which is what its canonical JSON reads as.
fn wire(value: &CValue) -> Result<CValue, BusError> {
    parsed(&to_canonical_bytes(value).map_err(|e| failed("result", &e))?)
}

struct Index<'a>(BusView<'a>);
impl IdIndex for Index<'_> {
    fn contains_id(&self, id: &Uuid) -> bool {
        fid_project::ContainerView::entity(&self.0, id).is_some()
    }
}

struct Plans<'a>(BusView<'a>);
impl PlanIndex for Plans<'_> {
    fn has_plan(&self, plan: &PlanId) -> bool {
        is_container(&self.0, plan.as_str(), ContainerKind::Plan)
    }
}

fn is_container(view: &BusView<'_>, id: &str, kind: ContainerKind) -> bool {
    Uuid::parse(id)
        .ok()
        .and_then(|id| fid_project::ContainerView::entity(view, &id).map(|(k, _)| k == kind.as_str()))
        .unwrap_or(false)
}

/// The characteristic of a call that names it as `<plan>/<ID>`, without the plan. It has to be the
/// plan of that characteristic, so a mixed-up part is refused before anything is read or changed. The
/// ID alone is that of one characteristic of the project, so no plan has to be guessed without one.
fn without_plan(view: &dyn StateView, params: &BTreeMap<String, CValue>) -> Result<Option<CValue>, BusError> {
    let Some(CValue::Str(given)) = params.get("char") else { return Ok(None) };
    if !given.contains('/') {
        return Ok(None);
    }
    Ok(Some(text(char_of(&State::read(view)?, given)?)))
}

/// The ID in `<plan>/<ID>`, which has to be in that plan, or the ID alone as it is.
fn char_of<'a>(state: &State, given: &'a str) -> Result<&'a str, BusError> {
    let Some((plan, char)) = given.split_once('/') else { return Ok(given) };
    let id = CharId::parse(char).ok_or_else(|| refuse("bad_params", "char"))?;
    let stored = state.gdt.get(Branch::Working, &id).ok_or_else(|| refuse("not_found", given))?;
    if stored.plan().as_str() != plan {
        let m = format!("characteristic {char} is of plan {}, not of plan {plan}", stored.plan().as_str());
        return Err(refuse("characteristic_of_another_plan", &m));
    }
    Ok(char)
}

/// The run that `active` stands for: that of the active stage.
fn active_run(
    view: &dyn StateView,
    namespace: Uuid,
    params: &BTreeMap<String, CValue>,
) -> Result<Option<CValue>, BusError> {
    if params.get("run") != Some(&text("active")) {
        return Ok(None);
    }
    let stages = StageListing::read(&BusView(view), namespace).map_err(|e| fid_project_cmd::tree::to_bus_error(&e))?;
    let found = stages.stages.iter().find(|s| s.id() == stages.active_stage);
    let run = found.ok_or_else(|| refuse("run_not_found", "no stage of a run is active; name the run"))?.run();
    Ok(Some(text(&run.to_string())))
}

/// The profile `given` with its digest, if the project has that version and `given` leaves the digest out.
fn with_digest(state: &State, given: &str) -> String {
    let mut held = state.gdt.dprof.profiles();
    let same = |p: &&_| {
        let p: &fid_gdt::chars::dprof::StoredProfile = p;
        p.selectable_on(Branch::Working) && p.doc().profile().id().to_string() == given
    };
    held.find(same).map_or_else(|| given.to_owned(), |p| p.reference().to_string())
}

/// Who makes a call, in words. The name of an assistant is what its program says of itself, and only
/// letters, digits and `-` of it.
fn who(principal: &fid_bus::Principal, kind: Principal) -> String {
    let words = state::who_is(kind).words();
    if kind != Principal::Agent {
        return words.to_owned();
    }
    let said = principal.self_asserted().and_then(|s| s.as_untrusted().client_name());
    let name = principal.client_id().map(|c| c.as_str()).or(said);
    let name = name.and_then(|n| fid_bus::reduce_client_name(n).ok());
    name.map_or_else(|| words.to_owned(), |n| format!("the assistant {n}"))
}

/// One call on the state of the project.
struct Call<'a> {
    view: &'a dyn StateView,
    params: BTreeMap<String, CValue>,
    principal: Principal,
    who: String,
    dry_run: bool,
    namespace: Uuid,
    ids: &'a SharedSource,
    entries: &'a dyn EntrySource,
    tree: Option<&'a crate::TreeSnapshot>,
    /// For the commands that read or write a file: the approved folders, and what their rules need.
    roots: &'a Roots,
    revisions: Option<&'a dyn RevisionSource>,
    def: &'a CommandDef,
    ctx: &'a HandlerCtx,
}

type Reply = Result<(Vec<Event>, CValue), BusError>;

/// A decision on a result, before anybody is told whether it is stored.
struct Decided {
    answer: CValue,
    changes: CValue,
    notice: Vec<String>,
    /// The tolerance is not that of the check any more.
    changed: bool,
    /// The check whose result it is, and the name of its stage.
    found: Found,
    piece: CValue,
}

impl Decided {
    fn reply(self, stored: bool, note: &str) -> CValue {
        let mut answer = self.answer;
        if let CValue::Obj(o) = &mut answer {
            o.insert("changes".to_owned(), self.changes);
            o.insert("notice".to_owned(), lines(&self.notice));
            o.insert(results::STAGE_LABEL.to_owned(), self.piece);
            o.insert("stored".to_owned(), CValue::Bool(stored));
            o.insert("stored_note".to_owned(), text(note));
        }
        answer
    }
}

/// The parameters as the commands of `fid-gdt` read them: a number under `mm` is in millimetres and one under
/// `deg` in degrees. One that was entered with a unit of its own is in metres or radians in `value`, and
/// `entered` is where that shows.
fn in_own_units(value: &CValue, entered: &CValue, si: Option<f64>) -> CValue {
    match (value, entered) {
        (CValue::Num(n), CValue::Obj(_)) => CValue::Num(si.map_or(*n, |one| n * one)),
        (CValue::Obj(a), CValue::Obj(b)) => {
            let of = |k: &str| match k {
                "mm" => Some(1e3),
                "deg" => Some(180.0 / std::f64::consts::PI),
                _ => si,
            };
            let member = |(k, v): (&String, &CValue)| (k.clone(), in_own_units(v, b.get(k).unwrap_or(v), of(k)));
            CValue::Obj(a.iter().map(member).collect())
        }
        (CValue::Arr(a), CValue::Arr(b)) => CValue::Arr(a.iter().zip(b).map(|(v, e)| in_own_units(v, e, si)).collect()),
        _ => value.clone(),
    }
}

/// The handler of every command of `fid-gdt`.
struct Adapter {
    command: String,
    namespace: Uuid,
    ids: SharedSource,
    entries: Arc<dyn EntrySource>,
    /// The tree of the project; absent only when checking coverage.
    tree: Option<crate::TreeSnapshot>,
    roots: Arc<Roots>,
    revisions: Option<Arc<dyn RevisionSource>>,
    def: CommandDef,
}

impl Adapter {
    fn reply(
        &self,
        view: &dyn StateView,
        p: &ValidParams,
        c: &HandlerCtx,
        dry_run: bool,
    ) -> Result<HandlerOutcome, HandlerError> {
        if c.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let CValue::Obj(mut params) = in_own_units(p.value(), p.entered(), None) else {
            return Err(refuse("bad_params", "params is not an object").into());
        };
        let principal = parse_principal(c.principal().kind().as_str())
            .ok_or_else(|| refuse("bad_principal", c.principal().kind().as_str()))?;
        if let Some(char) = without_plan(view, &params)? {
            params.insert("char".to_owned(), char);
        }
        if let Some(run) = active_run(view, self.namespace, &params)? {
            params.insert("run".to_owned(), run);
        }
        let (ids, entries, tree) = (&self.ids, &*self.entries, self.tree.as_ref());
        let who = who(c.principal(), principal);
        let (namespace, roots, def) = (self.namespace, &*self.roots, &self.def);
        let revisions = self.revisions.as_deref();
        let call = Call {
            view,
            params,
            principal,
            who,
            dry_run,
            namespace,
            ids,
            entries,
            tree,
            roots,
            revisions,
            def,
            ctx: c,
        };
        let (events, result) = call.run(&self.command)?;
        Ok(HandlerOutcome::with_result(events, Some(wire(&result)?)))
    }
}

impl Handler for Adapter {
    fn run(&self, view: &dyn StateView, p: &ValidParams, c: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.reply(view, p, c, false).map(|o| o.events)
    }
    fn run_with_result(
        &self,
        view: &dyn StateView,
        p: &ValidParams,
        c: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        self.reply(view, p, c, false).map(|o| (o.events, o.result))
    }
    fn run_extended(
        &self,
        view: &dyn StateView,
        p: &ValidParams,
        c: &HandlerCtx,
        caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        self.reply(view, p, c, caps.dry_run())
    }
}

/// `fid-gdt`: every command whose input a project has.
pub(crate) fn register(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    for def in fid_gdt::command_defs().map_err(|e| failed("definitions", &e))? {
        let command = format!("{}@{}", def.id, def.major);
        if UNWIRED.contains(&command.as_str()) {
            continue;
        }
        let (ids, entries, tree) = (Arc::clone(&parts.ids), Arc::clone(&parts.entries), parts.tree.clone());
        let (namespace, roots) = (parts.namespace, Arc::clone(&parts.free.roots));
        let revisions = parts.revisions.clone();
        let adapter = Adapter { command, namespace, ids, entries, tree, roots, revisions, def: def.clone() };
        set.register(def, Box::new(adapter))?;
    }
    Ok(())
}

impl Call<'_> {
    fn run(&self, command: &str) -> Reply {
        match command {
            rules::SHOW_COMMAND => self.show_rules(),
            rules::ADOPT_COMMAND => self.adopt_rules(),
            SET_COMMAND => self.set_spec(false),
            plan::SET_PLAN_COMMAND => self.set_spec(true),
            PUBLISH_COMMAND => self.publish_profile(),
            REPOINT_COMMAND => self.repoint_profile(),
            EXPORT_COMMAND => self.export_rules(),
            cmds::CREATE_COMMAND => self.create(),
            cmds::EDIT_COMMAND => self.edit(),
            LIST_CHARACTERISTICS_COMMAND => self.list_characteristics(),
            RESOLVE_CHAIN_COMMAND => self.resolve(),
            GET_DMT_ROW_COMMAND => self.dmt_row(),
            DEFINE_COMMAND => self.define_datum(),
            BUILD_COMMAND => self.build_drf(),
            GET_COMMAND => self.get_drf(),
            GET_RESULT_COMMAND => self.get_result(),
            LIST_RESULTS_COMMAND => self.list_results(),
            DECIDE_COMMAND => self.decide(),
            RECORD_DECISION_COMMAND => self.record_decision(),
            _ => self.check(command),
        }
    }

    /// The record of this call for the project journal, with who made it.
    fn journaled(&self, command: &str, record: &[u8], mut context: CValue) -> Result<Event, BusError> {
        if let CValue::Obj(o) = &mut context {
            o.insert(state::WHO.to_owned(), text(&self.who));
        }
        journaled(command, record, context)
    }

    fn str(&self, k: &str) -> Result<&str, BusError> {
        match self.params.get(k) {
            Some(CValue::Str(s)) => Ok(s),
            _ => Err(refuse("bad_params", &format!("{k} must be a text"))),
        }
    }

    fn number(&self, k: &str) -> Result<f64, BusError> {
        match self.params.get(k) {
            Some(CValue::Num(x)) => Ok(*x),
            _ => Err(refuse("bad_params", &format!("{k} must be a number"))),
        }
    }

    /// `{"mm": x}` or `{"deg": x}`.
    fn quantity(&self, k: &str) -> Result<(f64, &str), BusError> {
        match self.params.get(k) {
            Some(CValue::Obj(o)) if o.len() == 1 => match o.first_key_value() {
                Some((unit, CValue::Num(x))) => Ok((*x, unit)),
                _ => Err(refuse("bad_params", &format!("{k} must be a number under mm or deg"))),
            },
            _ => Err(refuse("bad_params", &format!("{k} must have one of mm and deg"))),
        }
    }

    fn raw(&self) -> Result<Vec<u8>, BusError> {
        to_canonical_bytes(&CValue::Obj(self.params.clone())).map_err(|e| failed("params", &e))
    }

    fn stage(&self) -> Result<Uuid, BusError> {
        let listing = StageListing::read(&BusView(self.view), self.namespace);
        Ok(listing.map_err(|e| fid_project_cmd::tree::to_bus_error(&e))?.active_stage)
    }

    /// The program run whose stage this is.
    fn program_run(&self, stage: &Uuid) -> Option<String> {
        let CValue::Str(label) = results::stage_label(self.view, &stage.to_string()) else { return None };
        crate::run_stage::run_of(self.namespace, stage, &label)
    }

    fn show_rules(&self) -> Reply {
        let state = State::read(self.view)?;
        let shipped = RuleSet::shipped().map_err(|e| failed("rules", &e))?;
        Ok((Vec::new(), shipped.to_value(state.in_use, state.rules_by.as_deref())))
    }

    fn adopt_rules(&self) -> Reply {
        let mut state = State::read(self.view)?;
        let event =
            rules::adopt(self.principal, self.str("table_digest")?, state.in_use).map_err(|e| refuse(e.code(), &e))?;
        let set = rules::adopted(&event).map_err(|e| failed("rules", &e))?;
        set.install(&mut state.gdt.dprof).map_err(|e| refuse(e.code(), &e))?;
        let result = obj([
            ("defaults_profile", text(&set.profile().reference().to_string())),
            ("dry_run", CValue::Bool(self.dry_run)),
            ("interpretation", text("provisional")),
            (rules::ACCEPTED_BY, text(&self.who)),
            ("table_digest", text(set.table().digest().as_str())),
        ]);
        let bytes = to_canonical_bytes(&event).map_err(|e| failed("event", &e))?;
        Ok((vec![self.journaled(rules::ADOPT_COMMAND, &bytes, obj([]))?], result))
    }

    /// `gdt.set_governing_spec@1`, and `gdt.set_plan_spec@1` when `of_plan`.
    fn set_spec(&self, of_plan: bool) -> Reply {
        let mut state = State::read(self.view)?;
        let mut events = Vec::new();
        if self.params.get(plan::ACCEPT_RULES) == Some(&CValue::Bool(true)) && state.in_use.is_none() {
            let shipped = RuleSet::shipped().map_err(|e| failed("rules", &e))?;
            let digest = shipped.table().digest();
            let event = rules::adopt(self.principal, digest.as_str(), None).map_err(|e| refuse(e.code(), &e))?;
            let set = rules::adopted(&event).map_err(|e| failed("rules", &e))?;
            set.install(&mut state.gdt.dprof).map_err(|e| refuse(e.code(), &e))?;
            let bytes = to_canonical_bytes(&event).map_err(|e| failed("event", &e))?;
            events.push(self.journaled(rules::ADOPT_COMMAND, &bytes, obj([]))?);
            (state.rules, state.in_use, state.rules_by) = (set, Some(digest), Some(self.who.clone()));
        }
        state.need_rules()?;
        // The digest of a profile is for programs. A person may leave it out: the project holds one
        // profile of each version.
        let of_rules = state.rules.profile();
        let given = if self.params.contains_key("defaults_profile") {
            self.str("defaults_profile")?.to_owned()
        } else {
            of_rules.reference().to_string()
        };
        let given = given.as_str();
        // An edition is written `y14.5-2018` in a profile and `y14.5:2018` in the name of a standard.
        let usual = of_rules.profile().edition().as_str().replacen('-', ":", 1);
        let usual = format!("std:asme:{usual}");
        let full = with_digest(&state, given);
        let standards: Vec<&str> = match self.params.get("standards") {
            Some(CValue::Arr(a)) => {
                a.iter().filter_map(|s| if let CValue::Str(s) = s { Some(s.as_str()) } else { None }).collect()
            }
            None => vec![usual.as_str()],
            _ => return Err(refuse("bad_params", "standards must be a list")),
        };
        let (key, command) = if of_plan { ("plan", plan::SET_PLAN_COMMAND) } else { ("char", SET_COMMAND) };
        let id = self.str(key)?;
        let dialect = if self.params.contains_key("dialect") { self.str("dialect")? } else { "ASME" };
        let req = SetRequest { char: id, dialect, standards: &standards, defaults_profile: &full };
        let refused = |e: fid_gdt::chars::spec::SpecError| refuse(e.code(), &e);
        let event = if of_plan {
            if !is_container(&BusView(self.view), id, ContainerKind::Plan) {
                return Err(refuse("plan_not_found", id));
            }
            let event =
                plan::set_plan_spec(&mut state.gdt.specs, &state.gdt.dprof, self.principal, &req).map_err(refused)?;
            to_canonical_bytes(&event).map_err(|e| failed("event", &e))?
        } else {
            let done = state
                .gdt
                .specs
                .set_governing_spec(&mut state.gdt.dprof, self.principal, &req, false)
                .map_err(refused)?;
            let event = done.event().ok_or_else(|| failed("event", "none"))?;
            event.canonical_bytes().map_err(refused)?
        };
        let record = parsed(&event)?;
        let spec = if let CValue::Obj(o) = &record { o.get("new").cloned() } else { None };
        let result = obj([
            ("branch", text(Branch::for_principal(self.principal).as_str())),
            ("dry_run", CValue::Bool(self.dry_run)),
            ("governing_spec", spec.unwrap_or(CValue::Null)),
            (rules::ACCEPTED_BY, accepted_by(&state)),
            (key, text(id)),
        ]);
        events.push(self.journaled(command, &event, obj([]))?);
        Ok((events, result))
    }

    /// `gdt.publish_defaults_profile@1`. The journal keeps the profile itself, so the file is read only now.
    fn publish_profile(&self) -> Reply {
        let mut state = State::read(self.view)?;
        state.need_rules()?;
        let before = state.gdt.dprof.clone();
        let file = interop::file(self.roots, self.ctx, self.def, "file", self.str("file")?)?;
        let roots = interop::root_set(self.roots)?;
        let refused = |e: DprofError| refuse(e.code(), &e);
        let vocabulary = state.rules.vocabulary();
        let done =
            dprof::publish_defaults_profile(&mut state.gdt.dprof, &roots, self.principal, &file, vocabulary, false)
                .map_err(refused)?;
        let reference = done.reference().clone();
        // The same profile can have come from somebody else, or with the rules.
        let there = before.resolve(Branch::Working, &reference).is_ok();
        let mut events = Vec::new();
        if let (Some(DprofEvent::Publish(event)), false) = (done.event(), there) {
            // One version never has two contents, whoever comes with the second.
            state.offer(event).map_err(|e| refuse("profile_immutable", &e))?;
            let doc = state.gdt.dprof.resolve(Branch::Working, &reference).map_err(refused)?;
            let context = obj([(state::PROFILE, parsed(doc.doc().canonical())?)]);
            let record = DprofEvent::Publish(event.clone()).canonical_bytes().map_err(refused)?;
            events.push(self.journaled(PUBLISH_COMMAND, &record, context)?);
        }
        // Whoever published it first did, and what no event published came with the rules.
        let mut by = there.then(|| state.rules_by.clone()).flatten().unwrap_or_else(|| self.who.clone());
        let name = reference.to_string();
        for (_, event) in self.view.project_events().iter().filter(|_| there) {
            if event.type_id().as_str() == PUBLISH_COMMAND {
                let (record, context) = unwrap(event.body())?;
                if text_of(record, "ref") == Some(name.as_str()) {
                    let kind = text_of(record, "principal").and_then(parse_principal);
                    by = state::who_did(context, kind.unwrap_or(Principal::Script));
                    break;
                }
            }
        }
        let result = obj([
            ("defaults_profile", text(&name)),
            ("dry_run", CValue::Bool(self.dry_run)),
            ("interpretation", text("provisional")),
            (PUBLISHED_BY, text(&by)),
            ("status", text(if there { "existing" } else { "created" })),
        ]);
        Ok((events, result))
    }

    fn repoint_profile(&self) -> Reply {
        let mut state = State::read(self.view)?;
        let Some(CValue::Arr(given)) = self.params.get("chars") else {
            return Err(refuse("bad_params", "chars must be a list"));
        };
        let mut chars = Vec::with_capacity(given.len());
        for char in given {
            let CValue::Str(char) = char else { return Err(refuse("bad_params", "chars must be a list of texts")) };
            chars.push(char_of(&state, char)?);
        }
        let to = with_digest(&state, self.str("to")?);
        let gdt = &mut state.gdt;
        let done = gdt
            .specs
            .repoint_defaults_profile(&mut gdt.dprof, self.principal, &chars, &to, false)
            .map_err(|e| refuse(e.code(), &e))?;
        let event = done.event().ok_or_else(|| failed("event", "none"))?;
        let event = event.canonical_bytes().map_err(|e| failed("event", &e))?;
        let result = obj([
            ("changes", CValue::Arr(done.changes().iter().map(dprof::Change::to_cvalue).collect())),
            ("defaults_profile", text(&to)),
            ("dry_run", CValue::Bool(self.dry_run)),
        ]);
        Ok((vec![self.journaled(REPOINT_COMMAND, &event, obj([]))?], result))
    }

    /// `gdt.export_rule_status@1`: the rules and profiles that came into the project, up to an entry of its journal.
    fn export_rules(&self) -> Reply {
        let (head, then) = match self.params.get("at") {
            Some(CValue::Str(at)) => {
                let missing = || refuse("not_found", &format!("the project has no journal entry {at}"));
                let head = Digest::parse(at).map_err(|_| missing())?;
                if times([head].into(), self.entries)?.is_empty() {
                    return Err(missing());
                }
                let source = self.revisions.ok_or_else(|| failed("journal", "no project history"))?;
                (head, Some(source.revision(head)?))
            }
            _ => (Digest::from_bytes(self.view.head().0), None),
        };
        let view: &dyn StateView = match &then {
            Some(then) => &*then.view,
            None => self.view,
        };
        State::read(view)?.need_rules()?;
        let mut taken = Vec::new();
        for (hash, event) in view.project_events() {
            let command = event.type_id().as_str();
            if [rules::ADOPT_COMMAND, PUBLISH_COMMAND].contains(&command) {
                taken.push((Digest::from_bytes(hash.0), command, unwrap(event.body())?.0.clone()));
            }
        }
        // The file says up to which entry the project was read.
        if taken.last().is_none_or(|(hash, ..)| *hash != head) {
            taken.push((head, "project", obj([])));
        }
        let when = times(taken.iter().map(|(hash, ..)| *hash).collect(), self.entries)?;
        // The clock of a computer can go back, and what is later in the journal is later.
        let mut last = "";
        let mut entries = Vec::new();
        for (hash, command, record) in &taken {
            let utc = when.get(hash).ok_or_else(|| failed("journal", "an entry without its time"))?;
            // Whole seconds are what the file has.
            let utc = utc.get(..19).ok_or_else(|| failed("journal", "an entry with a time of another form"))?;
            last = if utc > last { utc } else { last };
            let by = text_of(record, "principal").unwrap_or("script");
            entries.push(obj([
                ("command", text(command)),
                ("hash", text(hash.as_str())),
                ("principal", obj([("id", text(by)), ("kind", text(by))])),
                ("record", record.clone()),
                ("utc", text(&format!("{last}Z"))),
            ]));
        }
        let out = interop::file(self.roots, self.ctx, self.def, "out", self.str("out")?)?;
        let done =
            status::export_for_project(&interop::root_set(self.roots)?, self.principal, &out, entries, self.dry_run)
                .map_err(|e| refuse(e.code(), &e))?;
        let record = done.event.canonical_bytes().map_err(|e| failed("event", &e))?;
        Ok((vec![self.journaled(EXPORT_COMMAND, &record, obj([]))?], done.result()))
    }

    fn create(&self) -> Reply {
        let mut state = State::read(self.view)?;
        let refused = |e: cmds::CharError| refuse(e.code(), &e);
        let index = Index(BusView(self.view));
        let plans = Plans(BusView(self.view));
        let mut ids = self.ids.lock().map_err(|_| failed("ids", "the source of IDs is lost"))?;
        let mut assigner = QpidAssigner::new(self.namespace, &mut *ids, &index);
        let mut env = CreateEnv { ids: &mut assigner, plans: &plans };
        let params = CValue::Obj(self.params.clone());
        let done = state.gdt.execute_create(&mut env, self.principal, &params, self.dry_run).map_err(refused)?;
        let event = done.planned().canonical_bytes().map_err(refused)?;
        Ok((vec![self.journaled(cmds::CREATE_COMMAND, &event, obj([]))?], done.to_value()))
    }

    fn edit(&self) -> Reply {
        let mut state = State::read(self.view)?;
        let refused = |e: cmds::CharError| refuse(e.code(), &e);
        let params = CValue::Obj(self.params.clone());
        let done = state.gdt.execute_edit(self.principal, &params, self.dry_run).map_err(refused)?;
        let event = done.planned().canonical_bytes().map_err(refused)?;
        Ok((vec![self.journaled(cmds::EDIT_COMMAND, &event, obj([]))?], done.to_value()))
    }

    fn list_characteristics(&self) -> Reply {
        let state = State::read(self.view)?;
        let wanted = |k: &str, v: &str| self.params.get(k).is_none_or(|w| *w == text(v));
        let (mut chars, mut datums, mut names) = (Vec::new(), Vec::new(), Vec::new());
        for (id, stored) in state.gdt.characteristics(Branch::Working) {
            let (id, plan) = (id.as_str(), stored.plan().as_str());
            if wanted("char", id) && wanted("plan", plan) {
                let name = char_name(plan, id);
                chars.push(obj([
                    ("changes", state.history.of(std::slice::from_ref(&name), self.entries)?.0),
                    ("char", text(id)),
                    ("characteristic", stored.characteristic().to_value()),
                    ("name", text(&name)),
                    ("plan", text(plan)),
                ]));
                names.push(name);
            }
        }
        chars.sort_by(|a, b| text_of(a, "name").cmp(&text_of(b, "name")));
        for (plan, model) in state.datums.iter().filter(|(p, _)| wanted("plan", p) && !self.params.contains_key("char"))
        {
            for datum in model.datums(Branch::Working) {
                let label = datum.label().as_str();
                let name = datum_name(plan, label);
                datums.push(obj([
                    ("changes", state.history.of(std::slice::from_ref(&name), self.entries)?.0),
                    ("datum", datum.to_cvalue()),
                    ("label", text(label)),
                    ("plan", text(plan)),
                ]));
                names.push(name);
            }
        }
        let mut notice = state.history.joined();
        notice.extend(state.history.of(&names, self.entries)?.1);
        let result =
            obj([("characteristics", CValue::Arr(chars)), ("datums", CValue::Arr(datums)), ("notice", lines(&notice))]);
        Ok((Vec::new(), result))
    }

    fn resolve(&self) -> Reply {
        let state = State::read(self.view)?;
        state.need_rules()?;
        let get = |k: &str| self.params.get(k).cloned();
        let char = obj([
            ("char", text(self.str("char")?)),
            ("characteristic", text(self.str("characteristic")?)),
            ("modifiers", get("modifiers").unwrap_or(CValue::Arr(Vec::new()))),
            ("override", get("variant").unwrap_or(CValue::Null)),
            ("schema", text(CHAR_SCHEMA)),
        ]);
        let refused = |e: resolve::CommandError| refuse(e.code(), &e);
        let bytes = to_canonical_bytes(&char).map_err(|e| failed("params", &e))?;
        let char = CharacteristicRef::parse(&bytes).map_err(refused)?;
        let table = Some(state.rules.table());
        let found = resolve::resolve_chain(&state.gdt.specs, &state.gdt.dprof, self.principal, &char, table)
            .map_err(refused)?;
        Ok((Vec::new(), obj([("resolution", found.to_cvalue())])))
    }

    fn dmt_row(&self) -> Reply {
        let state = State::read(self.view)?;
        let row =
            resolve::get_dmt_row(Some(state.rules.table()), self.str("key")?).map_err(|e| refuse(e.code(), &e))?;
        Ok((Vec::new(), obj([("row", row.to_cvalue())])))
    }

    /// The plan a datum belongs to: the one named, or the only one with a governing spec, which the
    /// label of a datum needs.
    fn plan(&self) -> Result<String, BusError> {
        let view = BusView(self.view);
        if self.params.contains_key("plan") {
            let plan = self.str("plan")?;
            let known = is_container(&view, plan, ContainerKind::Plan);
            return if known { Ok(plan.to_owned()) } else { Err(refuse("plan_not_found", plan)) };
        }
        let mut plans = BTreeSet::new();
        for (_, event) in self.view.project_events() {
            if event.type_id().as_str() == plan::SET_PLAN_COMMAND {
                plans.extend(text_of(unwrap(event.body())?.0, "plan"));
            }
        }
        match (plans.pop_first(), plans.is_empty()) {
            (Some(one), true) => Ok(one.to_owned()),
            (None, _) => {
                Err(refuse("label_pattern_unavailable", "no plan has a governing spec; set one with gdt.set_plan_spec"))
            }
            _ => Err(refuse("bad_params", "more than one plan has a governing spec; name the plan")),
        }
    }

    fn define_datum(&self) -> Reply {
        let mut state = State::read(self.view)?;
        state.need_rules()?;
        let plan = self.plan()?;
        let refused = |e: datum::DatumError| refuse(e.code(), &e);
        let pattern =
            active_label_pattern(&state.gdt.specs, &state.gdt.dprof, self.principal, &plan).map_err(refused)?;
        let mut params = self.params.clone();
        params.remove("plan");
        let direction = params.remove("direction").as_ref().and_then(state::vector);
        let direction = direction.ok_or_else(|| refuse("bad_params", "direction must be three numbers, not all 0"))?;
        // Without a CAD model the nominal face has a name of its own and no geometry.
        let feature = self.str("feature")?;
        params.entry("faces".to_owned()).or_insert_with(|| CValue::Arr(vec![text(&nominal_face(feature))]));
        let params = CValue::Obj(params);
        let (feature, feature_type, faces) =
            state::feature_type_of(&params).ok_or_else(|| refuse("bad_params", "feature, feature_type and faces"))?;
        if feature_type == "cylinder" && !self.params.contains_key("side") {
            return Err(refuse("side_missing", SIDE_MISSING));
        }
        let stage = self.stage()?;
        if Element::get(self.view, &stage, feature)?.points().is_none() {
            let m = format!("{feature} was built, not measured; a datum feature needs measured points");
            return Err(refuse("datum_feature_not_measured", &m));
        }
        // The same datum on the next piece takes the place of that of the piece before without being asked to.
        let label = self.str("label")?;
        let stated = CValue::Arr(direction.map(CValue::Num).to_vec());
        let old = state.datums.get(&plan).and_then(|m| m.datum(Principal::Human, label)).map(|d| d.to_cvalue());
        let given = |d: CValue, direction: &CValue| CValue::Arr(vec![d, direction.clone()]);
        let next_piece = old.zip(state.direction(&plan, label)).is_some_and(|(old, along)| {
            let new = |k: &str| if let CValue::Obj(o) = &params { o.get(k).cloned() } else { None };
            let mut datum = BTreeMap::from([("targets".to_owned(), CValue::Arr(Vec::new()))]);
            let keys = ["label", "feature", "faces", "feature_type", "targets", "side"];
            datum.extend(keys.iter().filter_map(|k| Some(((*k).to_owned(), new(k)?))));
            let elsewhere = text_of(&old, "feature").is_some_and(|f| !measured_in(self.view, &stage.to_string(), f));
            let along = CValue::Arr(along.map(CValue::Num).to_vec());
            elsewhere && same_but_feature(&given(old, &along), &given(CValue::Obj(datum), &stated))
        });
        let mut params = params.clone();
        if let (true, CValue::Obj(o)) = (next_piece, &mut params) {
            o.insert("replace".to_owned(), CValue::Bool(true));
        }
        let raw = to_canonical_bytes(&params).map_err(|e| failed("params", &e))?;
        let model = state.datums_of(&plan)?;
        model.ensure_feature(feature, feature_type, &faces).map_err(refused)?;
        let done =
            datum::invoke_mcp(model, self.principal, &pattern, datum::DEFINE_DATUM_MCP, &raw).map_err(refused)?;
        let event = done.event().ok_or_else(|| failed("event", "none"))?.canonical_bytes().map_err(refused)?;
        let mut result = done.to_cvalue();
        if let CValue::Obj(o) = &mut result {
            o.insert("dry_run".to_owned(), CValue::Bool(self.dry_run));
        }
        let context = obj([("direction", stated)]);
        Ok((vec![self.journaled(DEFINE_COMMAND, &event, context)?], result))
    }

    fn build_drf(&self) -> Reply {
        let mut state = State::read(self.view)?;
        state.need_rules()?;
        let char = CharId::parse(self.str("char")?).ok_or_else(|| refuse("bad_params", "char"))?;
        let stored = state.gdt.get(Branch::Working, &char).ok_or_else(|| refuse("not_found", char.as_str()))?;
        let plan = stored.plan().as_str().to_owned();
        let labels: Vec<&str> = match self.params.get("datums") {
            Some(CValue::Arr(a)) => {
                a.iter().filter_map(|l| if let CValue::Str(l) = l { Some(l.as_str()) } else { None }).collect()
            }
            _ => Vec::new(),
        };
        let points = datum_points(self.view, &self.stage()?, &state, self.principal, &plan, &labels)?;
        state.datums_of(&plan)?;
        let State { rules, gdt, datums, drfs, .. } = &mut state;
        let datums = datums.get(&plan).ok_or_else(|| failed("datums", "lost"))?;
        let inputs = BuildInputs {
            spec: &gdt.specs,
            dprof: &gdt.dprof,
            table: Some(rules.table()),
            datums,
            points: &points,
            register: rules.register(),
        };
        let refused = |e: build::BuildError| refuse(e.code(), &e);
        let done =
            build::invoke_mcp(drfs, &inputs, self.principal, build::BUILD_DRF_MCP, &self.raw()?).map_err(refused)?;
        let build::command::Outcome::Built(built) = done else { return Err(failed("drf", "not built")) };
        let event = built.event().ok_or_else(|| failed("event", "none"))?.canonical_bytes().map_err(refused)?;
        let mut result = built.to_cvalue();
        if let CValue::Obj(o) = &mut result {
            o.insert("dry_run".to_owned(), CValue::Bool(self.dry_run));
        }
        Ok((vec![self.journaled(BUILD_COMMAND, &event, obj([]))?], result))
    }

    fn get_drf(&self) -> Reply {
        let state = State::read(self.view)?;
        let id = self.str("id")?;
        let bytes = state.drfs.get(self.principal, id).ok_or_else(|| refuse("drf_not_found", id))?;
        Ok((Vec::new(), parsed(bytes)?))
    }

    /// The stage whose values a check in `run` of `char` reads. The run has to be one of the plan
    /// that the characteristic is in, and an active stage has to be one of that run: anything else
    /// would put the measurements of one part against the tolerances of another.
    fn stage_of(&self, state: &State, run: &str, char: &str) -> Result<Placement, BusError> {
        let view = BusView(self.view);
        let id = Uuid::parse(run).map_err(|_| refuse("run_not_found", run))?;
        let Ok(Container::Run(found)) = Hierarchy::new(&view).expect(&id, ContainerKind::Run, "run") else {
            return Err(refuse("run_not_found", run));
        };
        let stored = CharId::parse(char).and_then(|c| state.gdt.get(Branch::Working, &c));
        let plan = stored.ok_or_else(|| refuse("not_found", char))?.plan().as_str();
        if Uuid::parse(plan).ok() != Some(found.plan) {
            let m = format!("run {run} is of plan {}, and characteristic {char} is of plan {plan}", found.plan);
            return Err(refuse("run_of_another_plan", &m));
        }
        let stages = StageListing::read(&view, self.namespace).map_err(|e| fid_project_cmd::tree::to_bus_error(&e))?;
        let active = stages.active_stage;
        match stages.stages.iter().find(|s| s.id() == active) {
            Some(s) if s.run() != id => {
                let m = format!("the active stage is of run {}; set a stage of run {run} active first", s.run());
                Err(refuse("stage_of_another_run", &m))
            }
            of_run => Placement::new(self.view, &found, active, of_run.is_some()),
        }
    }

    fn check(&self, command: &str) -> Reply {
        let state = State::read(self.view)?;
        state.need_rules()?;
        let run = self.str("run")?;
        let place = self.stage_of(&state, run, self.str("char")?)?;
        let stage = place.stage;
        let check = Check { view: self.view, state: &state, stage, principal: self.principal, command };
        let done = check.run(&self.params)?;
        let char = CharId::parse(self.str("char")?).ok_or_else(|| refuse("bad_params", "char"))?;
        let event = parsed(&done.event)?;
        // What the result rests on is stored with it, and not only shown. It is an input too: what a
        // script stated is another ground than the same words of a person.
        let shown = |k: &str| if let CValue::Obj(o) = &done.result { o.get(k).cloned() } else { None };
        let [judged_on, stated_by] = [JUDGED_ON, STATED_BY].map(|k| shown(k).unwrap_or(CValue::Null));
        let ground = [judged_on.clone(), stated_by.clone()];
        let inputs = self.inputs(&state, command, &stage, &char, &event, ground)?;
        // Of this piece: a check of the next piece leaves the result of this one as it is.
        let own = stage.to_string();
        let earlier = find_checks(self.view, run, char.as_str())?.into_iter().find(|f| f.stage == own);
        let earlier = earlier.and_then(|f| Some((&self.view.project_events().get(f.at)?.1, f.entry)));
        let mut events = Vec::new();
        let (mut existing, mut supersedes) = (CValue::Null, CValue::Null);
        // The ID of the result: of the one that is there, or a new one that may replace another.
        let (mut result_id, mut replaces) = (None, CValue::Null);
        if let Some((before, entry)) = earlier {
            let (before, context) = unwrap(before.body())?;
            if text_of(context, "inputs") == Some(inputs.as_str()) {
                if apart_from_author(before) != apart_from_author(&event) {
                    let m = format!("nothing changed since entry {entry}, and the check gives something else; please report this error");
                    return Err(refuse("result_not_reproduced", &m));
                }
                let when = times(BTreeSet::from([entry]), self.entries)?.remove(&entry);
                existing = obj([
                    ("by", text(text_of(before, "principal").unwrap_or_default())),
                    ("entry", text(entry.as_str())),
                    ("when", when.map_or(CValue::Null, |w| text(&w))),
                ]);
                result_id = text_of(context, "id").map(str::to_owned);
            } else {
                // A program run has one stage and cannot open another, so its next measurement may be of the
                // next piece. The verdict on the first must not go under then.
                if let (Some(run), true) = (self.program_run(&stage), measured_data(before) != measured_data(&event)) {
                    let m = format!(
                        "program run {run} has a result for {} already, from other points. A run measures one piece, \
                         and its result is not replaced; run the program once for each piece",
                        char.as_str()
                    );
                    return Err(refuse("second_measurement_in_run", &m));
                }
                supersedes = text(entry.as_str());
                replaces = text_of(context, "id").map_or(CValue::Null, text);
            }
        }
        if existing == CValue::Null {
            // The hash of the entry is not known yet; whoever reads the entry has it.
            let record = (done.record)(Digest::TOMBSTONE)?;
            let record = if place.of_run() { of_stage(record, &own)? } else { record };
            let record = list::uncommitted(&record).map_err(|e| failed("record", &e))?;
            let id = {
                let mut ids = self.ids.lock().map_err(|_| failed("ids", "the source of IDs is lost"))?;
                let (ms, bits) = ids.draw_v7().map_err(|e| failed("ids", &e))?;
                uuid_v7(ms, &bits).map_err(|e| failed("ids", &e))?.to_string()
            };
            let context = place.context([
                ("bonus", fid_gdt::loc::bonus_of(&done.result).map_or(CValue::Null, CValue::F64Bits)),
                ("id", text(&id)),
                ("inputs", text(inputs.as_str())),
                (JUDGED_ON, judged_on),
                (STATED_BY, stated_by),
                ("params", CValue::Obj(self.params.clone())),
                ("record", record),
                ("replaces", replaces),
                ("supersedes", supersedes.clone()),
            ]);
            result_id = (!self.dry_run).then_some(id);
            events.push(self.journaled(command, &done.event, context)?);
        }
        let (changes, notice) = state.history.of(&names_of(&state, &char), self.entries)?;
        let mut result = fid_gdt::with_measured(done.result);
        if let CValue::Obj(o) = &mut result {
            o.insert("changes".to_owned(), changes);
            o.insert("dry_run".to_owned(), CValue::Bool(self.dry_run));
            o.insert("existing".to_owned(), existing);
            o.insert("notice".to_owned(), lines(&notice));
            o.insert("part".to_owned(), text(&place.part()));
            o.insert(rules::ACCEPTED_BY.to_owned(), accepted_by(&state));
            o.extend(result_id.map(|id| ("result".to_owned(), text(&id))));
            o.insert("stage".to_owned(), text(&own));
            o.insert(results::STAGE_LABEL.to_owned(), results::stage_label(self.view, &own));
            o.insert("supersedes".to_owned(), supersedes);
        }
        Ok((events, result))
    }

    /// The digest of everything that the result of a check depends on. The check of the same inputs
    /// has to give the same result.
    fn inputs(
        &self,
        state: &State,
        command: &str,
        stage: &Uuid,
        char: &CharId,
        event: &CValue,
        ground: [CValue; 2],
    ) -> Result<Digest, BusError> {
        let all = obj([
            ("asked", asked(state, char, true)),
            ("command", text(command)),
            ("data", measured_data(event).ok_or_else(|| failed("event", "not an object"))?),
            ("ground", CValue::Arr(ground.to_vec())),
            ("params", CValue::Obj(self.params.clone())),
            ("program", text(env!("CARGO_PKG_VERSION"))),
            ("stage", text(&stage.to_string())),
        ]);
        let bytes = to_canonical_bytes(&all).map_err(|e| failed("inputs", &e))?;
        Ok(Digest::from_bytes(fid_canon::digest_bytes(&bytes).0))
    }

    /// The check whose result a call means that names `run` and `char`: that of the stage which it names by ID or
    /// label, else that of the active stage. Without an active stage of this run it is the only one. No result of
    /// another piece is taken by chance.
    fn found(&self, run: &str, char: &str) -> Result<Found, BusError> {
        let mut all = find_checks(self.view, run, char)?;
        if all.is_empty() {
            return Err(refuse("result_not_found", &format!("run {run} has no result for {char}")));
        }
        let label = |stage: &str| match results::stage_label(self.view, stage) {
            CValue::Str(label) => Some(label),
            _ => None,
        };
        let name = |stage: &str| label(stage).map_or_else(|| stage.to_owned(), |l| format!("{l} ({stage})"));
        let names = all.iter().map(|f| name(&f.stage)).collect::<Vec<_>>().join(", ");
        let stages = StageListing::read(&BusView(self.view), self.namespace);
        let stages = stages.map_err(|e| fid_project_cmd::tree::to_bus_error(&e))?;
        let active = stages.active_stage.to_string();
        let named = self.params.contains_key("stage").then(|| self.str("stage")).transpose()?;
        let of_run = stages.stages.iter().any(|s| s.id() == stages.active_stage && s.run().to_string() == run);
        let wanted = match named {
            Some("active") => active,
            Some(stage) => {
                let mut found = all.iter().filter(|f| f.stage == stage || label(&f.stage).as_deref() == Some(stage));
                match (found.next(), found.next()) {
                    (Some(one), None) => one.stage.clone(),
                    _ => stage.to_owned(),
                }
            }
            None if of_run || all.iter().any(|f| f.stage == active) => active,
            None if all.len() == 1 => all.first().map(|f| f.stage.clone()).unwrap_or_default(),
            None => {
                let m = format!("run {run} has a result for {char} of each of these stages, name one: {names}");
                return Err(refuse("stage_missing", &m));
            }
        };
        let at = all.iter().position(|f| f.stage == wanted).ok_or_else(|| {
            let m = format!("run {run} has no result for {char} in stage {}", name(&wanted));
            refuse(
                "result_not_found",
                &format!("{m}. Name the stage to read another one; there are results of {names}"),
            )
        })?;
        Ok(all.swap_remove(at))
    }

    /// Runs a journaled check again on the state it ran on. It has to give the event it gave then.
    fn again(&self, found: &Found) -> Result<(CValue, Evidence, record::ResultRecord), BusError> {
        let Found { at, command, entry, .. } = found;
        let (at, entry) = (*at, *entry);
        let missing = || failed("a check", "lost");
        let (_, event) = self.view.project_events().get(at).ok_or_else(missing)?;
        let (recorded, context) = unwrap(event.body())?;
        let part = |k: &str| if let CValue::Obj(o) = context { o.get(k) } else { None };
        let (Some(CValue::Obj(params)), Some(CValue::Str(stage))) = (part("params"), part("stage")) else {
            return Err(failed("event", "no parameters"));
        };
        let stage = Uuid::parse(stage).map_err(|e| failed("event", &e))?;
        let principal = text_of(recorded, "principal").and_then(parse_principal).ok_or_else(missing)?;
        let state = State::until(self.view, at)?;
        let done = Check { view: self.view, state: &state, stage, principal, command }.run(params).map_err(|e| {
            let m = "the stored check cannot be repeated, so its result cannot be read or decided on";
            let next = "Run the check again, or measure the part again in a new run";
            refuse("result_not_reproduced", &format!("{m}: {e}. {next}"))
        })?;
        if one_layer(&parsed(&done.event)?).0 != one_layer(recorded).0 {
            let m = "the elements or the program changed since; the check no longer gives the recorded result";
            return Err(refuse("result_not_reproduced", m));
        }
        // A result names its stage since each piece has its own; one that was stored before does not, and stays
        // as it is.
        let stored = part("record");
        let staged = matches!(stored, Some(CValue::Obj(o)) if o.contains_key("stage"));
        let record = (done.record)(entry)?;
        Ok((done.result, done.evidence, if staged { of_stage(record, &found.stage)? } else { record }))
    }

    fn get_result(&self) -> Reply {
        let (run, char) = (self.str("run")?, self.str("char")?);
        let found = self.found(run, char)?;
        let (_, _, record) = self.again(&found)?;
        let mut params = BTreeMap::from([("char".to_owned(), text(char)), ("run".to_owned(), text(run))]);
        params.extend(record.stage().map(|s| ("stage".to_owned(), text(s.as_str()))));
        let params = to_canonical_bytes(&CValue::Obj(params)).map_err(|e| failed("params", &e))?;
        let mut store = ResultStore::new();
        store.commit(self.principal, record).map_err(|e| refuse(e.code(), &e))?;
        let bytes =
            record::invoke_mcp(&store, self.principal, GET_RESULT_MCP, &params).map_err(|e| refuse(e.code(), &e))?;
        // What the check stored about what its result rests on. The first checks did not store it.
        let mut result = parsed(&bytes)?;
        let event = self.view.project_events().get(found.at);
        if let (CValue::Obj(o), Some((_, event))) = (&mut result, event) {
            let (_, context) = unwrap(event.body())?;
            let stored = |k: &str| if let CValue::Obj(c) = context { c.get(k).cloned() } else { None };
            o.insert(JUDGED_ON.to_owned(), stored(JUDGED_ON).unwrap_or_else(|| CValue::Arr(Vec::new())));
            o.insert(STATED_BY.to_owned(), stored(STATED_BY).unwrap_or(CValue::Null));
        }
        Ok((Vec::new(), result))
    }

    /// Refuses a result whose characteristic, datums or rules are others since. Only the limits may
    /// have changed: they are what a decision reads, and no value depends on them. Says whether they
    /// have.
    fn unchanged(&self, state: &State, at: usize, stage: &str, id: &CharId) -> Result<bool, BusError> {
        let then = State::until(self.view, at)?;
        let now = |then: &State, limits| {
            let before = asked(then, id, limits);
            let now = for_piece(self.view, stage, &before, asked(state, id, limits));
            (before, now)
        };
        let (before, after) = now(&then, true);
        let limits = before != after;
        let (before, now) = now(&then, false);
        let (CValue::Obj(before), CValue::Obj(now)) = (before, now) else { return Err(failed("inputs", "none")) };
        let other: Vec<&str> =
            now.iter().filter(|(k, v)| before.get(*k) != Some(*v)).map(|(k, _)| k.as_str()).collect();
        if !other.is_empty() {
            let m = format!("the result was made before a change of its {}; evaluate it again", other.join(" and "));
            return Err(refuse("characteristic_changed", &m));
        }
        Ok(limits)
    }

    /// The decision on a stored result, worked out anew ([`DECIDE_COMMAND`]).
    fn decision(&self) -> Result<Decided, BusError> {
        let (run, char) = (self.str("run")?, self.str("char")?);
        let state = State::read(self.view)?;
        let id = CharId::parse(char).ok_or_else(|| refuse("bad_params", "char"))?;
        let stored = state.gdt.get(Branch::Working, &id).ok_or_else(|| refuse("not_found", char))?;
        let (changes, mut notice) = state.history.of(&names_of(&state, &id), self.entries)?;
        let found = self.found(run, char)?;
        // What the characteristic asks for now has to be something that the check answers.
        readable(stored.characteristic(), &found.command)?;
        let changed = self.unchanged(&state, found.at, &found.stage, &id)?;
        if changed {
            notice.push("the tolerance was changed after the check; the decision is made with the new one".to_owned());
        }
        let bound = crate::decisions::rule_in_force(self.view, &char_name(stored.plan().as_str(), id.as_str()))?;
        let named = self.params.contains_key("rule").then(|| self.str("rule")).transpose()?;
        let (rule, rule_from) = match (named, bound) {
            (None, Some((rule, from))) => (rule, from),
            (None, None) => {
                let m = "no decision rule was chosen for this characteristic, its plan or the project; name one in rule, for example dr:guard-band(r=1)@1";
                return Err(refuse("rule_missing", m));
            }
            (Some(named), bound) => {
                let from = "named with the decision".to_owned();
                match bound {
                    Some((rule, given)) if rule != named => notice.push(format!(
                        "the decision was made with {named}, which was named with it; the rule of this characteristic is {rule} ({given})"
                    )),
                    _ => {}
                }
                (named.to_owned(), from)
            }
        };
        let (result, proof, _) = self.again(&found)?;
        let (value, _) = fid_gdt::value_of(&result).ok_or_else(|| failed("result", "no value"))?;
        let bonus = fid_gdt::loc::bonus_of(&result);
        let req = DecideRequest {
            rule: &rule,
            expanded_uncertainty: self.quantity("expanded_uncertainty")?,
            coverage_factor: self.number("coverage_factor")?,
            basis: self.str("basis")?,
            uncertainty_of: match self.params.get("uncertainty_of") {
                None => None,
                Some(_) => Some(self.str("uncertainty_of")?),
            },
            point_error: match self.params.get("point_error") {
                None => None,
                Some(_) => Some(self.quantity("point_error")?),
            },
        };
        let basis = self.params.contains_key("point_error_basis").then(|| self.str("point_error_basis")).transpose()?;
        if basis.is_some_and(|b| b.trim().is_empty() || b.len() > MAX_BASIS_BYTES) {
            return Err(refuse("bad_params", "point_error_basis"));
        }
        let person = self.principal == Principal::Human;
        let mut out =
            decide(stored.characteristic(), value, bonus, person, &req, &proof).map_err(|e| refuse(e.code(), &e))?;
        if let CValue::Obj(o) = &mut out {
            for k in ["char", "interpretation", "label", "run"] {
                o.insert(k.to_owned(), text(text_of(&result, k).unwrap_or_default()));
            }
            o.insert(rules::ACCEPTED_BY.to_owned(), accepted_by(&state));
            o.insert("point_error_basis".to_owned(), basis.map_or(CValue::Null, text));
            o.insert(RULE_FROM.to_owned(), text(&rule_from));
            o.insert("stage".to_owned(), text(&found.stage));
        }
        let piece = results::stage_label(self.view, &found.stage);
        let active = results::stage_label(self.view, &self.stage()?.to_string());
        if let (CValue::Str(this), CValue::Str(active)) = (&piece, &active) {
            if this != active {
                notice.push(format!("this is about the result of {this}; the active stage is {active}"));
            }
        }
        Ok(Decided { answer: out, changes, notice, changed, found, piece })
    }

    fn decide(&self) -> Reply {
        let note = "Nothing was stored. To keep this decision for lists and reports, call check.record_decision with the same values and with point_error_basis.";
        Ok((Vec::new(), self.decision()?.reply(false, note)))
    }

    /// Keeps the decision ([`RECORD_DECISION_COMMAND`]).
    fn record_decision(&self) -> Reply {
        let decided = self.decision()?;
        if decided.changed {
            let m = "the tolerance was changed after the check; run the check again and decide on its result";
            return Err(refuse("result_out_of_date", m));
        }
        if self.params.contains_key("point_error") && !self.params.contains_key("point_error_basis") {
            return Err(refuse("bad_params", "say in point_error_basis where the error of a point comes from"));
        }
        let Found { at, command, entry, .. } = &decided.found;
        let (_, event) = self.view.project_events().get(*at).ok_or_else(|| failed("a check", "lost"))?;
        let Some((record, digest)) = results::stored_record(event.body(), *entry) else {
            let m = "an earlier version of the program made this result; run the check again and decide on its result";
            return Err(refuse("result_of_an_earlier_version", m));
        };
        let body = wire(&decided::event(self.principal, &record, &digest, command, decided.answer.clone()))?;
        let all = results::decisions(self.view)?;
        if all.iter().rev().find(|d| d.result == digest).is_some_and(|d| *d.body() == body) {
            return Ok((Vec::new(), decided.reply(true, "This decision was stored before, and no second one was added. For undo this call is a step of its own.")));
        }
        if self.dry_run {
            return Ok((Vec::new(), decided.reply(false, "Nothing was stored, because this was a dry run.")));
        }
        let note = "Stored. It counts for this result until the check runs again, the characteristic changes or a later decision takes its place.";
        let bytes = to_canonical_bytes(&body).map_err(|e| failed("decision", &e))?;
        Ok((vec![self.journaled(RECORD_DECISION_COMMAND, &bytes, obj([]))?], decided.reply(true, note)))
    }
}

/// `record` as that of the piece in this stage.
fn of_stage(record: record::ResultRecord, stage: &str) -> Result<record::ResultRecord, BusError> {
    record::StageId::parse(stage).and_then(|s| record.of_stage(s)).map_err(|e| failed("record", &e))
}

fn accepted_by(state: &State) -> CValue {
    state.rules_by.as_deref().map_or(CValue::Null, text)
}

fn lines(notice: &[String]) -> CValue {
    CValue::Arr(notice.iter().map(|l| text(l)).collect())
}

/// What a check measured. Each evaluator names it under one of these.
fn measured_data(event: &CValue) -> Option<CValue> {
    let CValue::Obj(event) = event else { return None };
    let of = ["chain", "input_digest", "input_digests", "measurement", "source_digest"];
    let data = event.iter().filter(|(k, _)| of.contains(&k.as_str()));
    Some(CValue::Obj(data.map(|(k, v)| (k.clone(), v.clone())).collect()))
}

/// The record of a check without who made it.
fn apart_from_author(record: &CValue) -> CValue {
    let mut record = one_layer(record).0;
    if let CValue::Obj(o) = &mut record {
        o.remove("principal");
    }
    record
}

/// The labels of the datums that a characteristic refers to, without a material condition.
fn labels_of(char: &fid_gdt::chars::model::Characteristic) -> Vec<String> {
    let labels = requirement::datum_labels(char);
    labels.iter().map(|l| l.split('(').next().unwrap_or(l).to_owned()).collect()
}

/// What the project asks of a characteristic: itself (its limits too if `limits`), the characteristic
/// that gives its size, its datums, its governing spec and the rules.
fn asked(state: &State, id: &CharId, limits: bool) -> CValue {
    let Some(stored) = state.gdt.get(Branch::Working, id) else { return CValue::Null };
    let (char, plan) = (stored.characteristic(), stored.plan().as_str());
    let size = requirement::size_characteristic(char).and_then(|c| state.gdt.get(Branch::Working, &c));
    let datums = labels_of(char).into_iter().map(|label| {
        let datum = state.datums.get(plan).and_then(|m| m.datum(Principal::Human, &label));
        let direction = state.direction(plan, &label).map(|d| CValue::Arr(d.map(CValue::Num).to_vec()));
        let all = [datum.map(|d| d.to_cvalue()), direction].map(|v| v.unwrap_or(CValue::Null));
        (label, CValue::Arr(all.into()))
    });
    let spec = state.gdt.specs.governing_spec(Branch::Working, id).flatten();
    obj([
        ("characteristic", if limits { char.to_value() } else { requirement::without_limits(char) }),
        ("datums", CValue::Obj(datums.collect())),
        ("governing spec", spec.map_or(CValue::Null, |s| s.to_cvalue())),
        ("rules", state.in_use.map_or(CValue::Null, |d| text(d.as_str()))),
        ("size characteristic", size.map_or(CValue::Null, |s| s.characteristic().to_value())),
    ])
}

/// Whether the element `id` was measured in `stage`. One that the project does not hold counts as measured, so that
/// nothing which rests on it passes as unchanged.
fn measured_in(view: &dyn StateView, stage: &str, id: &str) -> bool {
    let entity = Uuid::parse(id).ok().and_then(|id| fid_bus::handler::EntityId::new(&id.to_string()).ok());
    let Some(entity) = entity.and_then(|id| view.entity(&id)) else { return true };
    let member = |v: &CValue, k: &str| if let CValue::Obj(o) = v { o.get(k).cloned() } else { None };
    let slot = member(entity.body, "slots").and_then(|s| member(&s, stage));
    slot.and_then(|s| member(&s, "digest")).is_some_and(|d| d != CValue::Null)
}

/// Whether two definitions of a datum, each with its direction, differ in the measured feature only. The nominal
/// face goes by the name of the feature where nobody gave another.
fn same_but_feature(a: &CValue, b: &CValue) -> bool {
    let rest = |v: &CValue| {
        let CValue::Arr(all) = v else { return v.clone() };
        let [CValue::Obj(datum), direction] = all.as_slice() else { return v.clone() };
        let mut datum = datum.clone();
        if let Some(CValue::Str(feature)) = datum.remove("feature") {
            if datum.get("faces") == Some(&CValue::Arr(vec![text(&nominal_face(&feature))])) {
                datum.remove("faces");
            }
        }
        CValue::Arr(vec![CValue::Obj(datum), direction.clone()])
    };
    rest(a) == rest(b)
}

/// The nominal face of a feature without a CAD model.
fn nominal_face(feature: &str) -> String {
    format!("{feature}:nominal")
}

/// What is asked `now` ([`asked`]), for the piece in `stage` whose check was asked `then`. A datum is measured on
/// every piece anew: a definition that only names the feature of another piece changes nothing for this one.
fn for_piece(view: &dyn StateView, stage: &str, then: &CValue, mut now: CValue) -> CValue {
    let CValue::Obj(before) = then else { return now };
    if let (CValue::Obj(now), Some(CValue::Obj(before))) = (&mut now, before.get("datums")) {
        if let Some(CValue::Obj(datums)) = now.get_mut("datums") {
            for (label, datum) in datums {
                let feature = |v: &CValue| match v {
                    CValue::Arr(all) => all.first().and_then(|d| text_of(d, "feature")).map(str::to_owned),
                    _ => None,
                };
                let elsewhere = feature(datum).is_some_and(|f| !measured_in(view, stage, &f));
                if let Some(own) = before.get(label).filter(|own| elsewhere && same_but_feature(own, datum)) {
                    *datum = own.clone();
                }
            }
        }
    }
    now
}

/// The names under which the history has a characteristic and everything that it refers to.
fn names_of(state: &State, id: &CharId) -> Vec<String> {
    let Some(stored) = state.gdt.get(Branch::Working, id) else { return Vec::new() };
    let (char, plan) = (stored.characteristic(), stored.plan().as_str());
    let mut names = vec![char_name(plan, id.as_str())];
    names.extend(requirement::size_characteristic(char).map(|c| char_name(plan, c.as_str())));
    names.extend(labels_of(char).iter().map(|l| datum_name(plan, l)));
    names
}

const SIDE_MISSING: &str =
    "a cylindrical datum needs `side`: external for a shaft or pin, internal for a bore; the datum is another one";

/// The measured points of the datum features of `labels`, each with its nominal direction.
fn datum_points(
    view: &dyn StateView,
    stage: &Uuid,
    state: &State,
    principal: Principal,
    plan: &str,
    labels: &[&str],
) -> Result<FeaturePoints, BusError> {
    let mut out = FeaturePoints::new();
    let Some(model) = state.datums.get(plan) else { return Ok(out) };
    let mut found = Vec::new();
    for label in labels {
        // The label of a reference can carry a material condition.
        let label = label.split('(').next().unwrap_or(label);
        if let Some(datum) = model.datum(principal, label) {
            let direction = state.direction(plan, label);
            found.push((datum, direction.ok_or_else(|| failed("datums", "a datum without its direction"))?));
        }
    }
    let stated: Vec<[f64; 3]> = found.iter().map(|(_, d)| *d).collect();
    let square = square_nominals(&stated).ok_or_else(|| failed("datums", "a direction without a length"))?;
    for ((datum, _), direction) in found.iter().zip(square) {
        let feature = datum.feature_ref().as_str();
        let element = Element::get(view, stage, feature)?;
        let points = element.points().ok_or_else(|| refuse("datum_feature_not_measured", feature))?;
        let put = match datum.feature_type() {
            FeatureType::Cylinder => {
                let side = datum.side().ok_or_else(|| refuse("side_missing", SIDE_MISSING))?;
                out.insert_cylinder(feature, flat(points), direction, side)
            }
            _ => out.insert(feature, flat(points), direction),
        };
        put.map_err(|e| refuse(e.code(), &e))?;
    }
    Ok(out)
}
