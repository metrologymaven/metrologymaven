//! GD&T and dimensional checks on the bus (`GDT.*`, D-071).
//!
//! `fid-gdt` holds the commands, over stores that its caller fills. This module is that caller: it
//! makes the GD&T state of the project from its journal ([`state`]), puts the point sets and
//! features that a call names into the stores ([`elements`], [`check`]) and journals the record the
//! command gives. Nothing here computes a GD&T value.

mod check;
mod elements;
mod state;

use crate::sources::ProjectParts;
use check::{readable, Check};
use elements::{flat, Element};
use fid_bus::error::{BusError, Detail, InternalReason, PreconditionReason, ValidationReason};
use fid_bus::handler::{
    Event, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet, StateView, ValidParams,
};
use fid_canon::{to_canonical_bytes, CValue};
use fid_gdt::chars::cmds::{self, CreateEnv, PlanIndex};
use fid_gdt::chars::dprof::store::parse_principal;
use fid_gdt::chars::dprof::{Branch, CharId, ProfileRef};
use fid_gdt::chars::qpid::QpidAssigner;
use fid_gdt::chars::record::{self, ResultStore, GET_RESULT_COMMAND, GET_RESULT_MCP};
use fid_gdt::chars::spec::{plan, PlanId, SetRequest, SET_COMMAND};
use fid_gdt::decide::{decide, DecideRequest, DECIDE_COMMAND};
use fid_gdt::drf::build::{self, BuildInputs, FeaturePoints, BUILD_COMMAND, GET_COMMAND};
use fid_gdt::drf::datum::{self, active_label_pattern, FeatureType, DEFINE_COMMAND};
use fid_gdt::evidence::{Evidence, JUDGED_ON, STATED_BY};
use fid_gdt::requirement;
use fid_gdt::resolve::{self, CharacteristicRef, CHAR_SCHEMA, GET_DMT_ROW_COMMAND, RESOLVE_CHAIN_COMMAND};
use fid_gdt::rules::{self, RuleSet};
use fid_gps::drf::nominal::square_nominals;
use fid_io_reg::Principal;
use fid_project::{Container, ContainerKind, Hierarchy, IdIndex, StageListing, Uuid};
use fid_project_cmd::{BusView, SharedSource};
use state::{find_check, journaled, unwrap, State};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

pub(crate) use state::EVENTS;

/// The commands of `fid-gdt` that the project has no input for yet.
pub(crate) const UNWIRED: [&str; 2] = ["check.eval_minmax@1", "gdt.export_rule_status@1"];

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

/// A refusal by a command of `fid-gdt`: a fault of the call, or of the state of the project. The
/// message starts with the stable code.
fn refuse(code: &str, e: &(impl fmt::Display + ?Sized)) -> BusError {
    let message = e.to_string();
    let detail = if message.starts_with(code) { message } else { format!("{code}: {message}") };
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
fn without_plan(
    view: &dyn StateView,
    principal: Principal,
    params: &BTreeMap<String, CValue>,
) -> Result<Option<CValue>, BusError> {
    let Some(CValue::Str(given)) = params.get("char") else { return Ok(None) };
    let Some((plan, char)) = given.split_once('/') else { return Ok(None) };
    let state = State::read(view)?;
    let id = CharId::parse(char).ok_or_else(|| refuse("bad_params", "char"))?;
    let stored = state.gdt.get(Branch::for_principal(principal), &id).ok_or_else(|| refuse("not_found", given))?;
    if stored.plan().as_str() != plan {
        let m = format!("characteristic {char} is of plan {}, not of plan {plan}", stored.plan().as_str());
        return Err(refuse("characteristic_of_another_plan", &m));
    }
    Ok(Some(text(char)))
}

/// One call on the state of the project.
struct Call<'a> {
    view: &'a dyn StateView,
    params: BTreeMap<String, CValue>,
    principal: Principal,
    dry_run: bool,
    namespace: Uuid,
    ids: &'a SharedSource,
}

type Reply = Result<(Vec<Event>, CValue), BusError>;

/// The handler of every command of `fid-gdt`.
struct Adapter {
    command: String,
    namespace: Uuid,
    ids: SharedSource,
}

impl Adapter {
    fn reply(
        &self,
        view: &dyn StateView,
        p: &CValue,
        c: &HandlerCtx,
        dry_run: bool,
    ) -> Result<HandlerOutcome, HandlerError> {
        if c.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let CValue::Obj(params) = p else { return Err(refuse("bad_params", "params is not an object").into()) };
        let mut params = params.clone();
        let principal = parse_principal(c.principal().kind().as_str())
            .ok_or_else(|| refuse("bad_principal", c.principal().kind().as_str()))?;
        if let Some(char) = without_plan(view, principal, &params)? {
            params.insert("char".to_owned(), char);
        }
        let call = Call { view, params, principal, dry_run, namespace: self.namespace, ids: &self.ids };
        let (events, result) = call.run(&self.command)?;
        Ok(HandlerOutcome::with_result(events, Some(wire(&result)?)))
    }
}

impl Handler for Adapter {
    fn run(&self, view: &dyn StateView, p: &ValidParams, c: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.reply(view, p.value(), c, false).map(|o| o.events)
    }
    fn run_with_result(
        &self,
        view: &dyn StateView,
        p: &ValidParams,
        c: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        self.reply(view, p.value(), c, false).map(|o| (o.events, o.result))
    }
    fn run_extended(
        &self,
        view: &dyn StateView,
        p: &ValidParams,
        c: &HandlerCtx,
        caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        self.reply(view, p.value(), c, caps.dry_run())
    }
}

/// `fid-gdt`: every command whose input a project has.
pub(crate) fn register(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    for def in fid_gdt::command_defs().map_err(|e| failed("definitions", &e))? {
        let command = format!("{}@{}", def.id, def.major);
        if UNWIRED.contains(&command.as_str()) {
            continue;
        }
        let ids = Arc::clone(&parts.ids);
        set.register(def, Box::new(Adapter { command, namespace: parts.namespace, ids }))?;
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
            cmds::CREATE_COMMAND => self.create(),
            cmds::EDIT_COMMAND => self.edit(),
            RESOLVE_CHAIN_COMMAND => self.resolve(),
            GET_DMT_ROW_COMMAND => self.dmt_row(),
            DEFINE_COMMAND => self.define_datum(),
            BUILD_COMMAND => self.build_drf(),
            GET_COMMAND => self.get_drf(),
            GET_RESULT_COMMAND => self.get_result(),
            DECIDE_COMMAND => self.decide(),
            _ => self.check(command),
        }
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

    fn show_rules(&self) -> Reply {
        let state = State::read(self.view)?;
        let shipped = RuleSet::shipped().map_err(|e| failed("rules", &e))?;
        Ok((Vec::new(), shipped.to_value(state.in_use)))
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
            ("table_digest", text(set.table().digest().as_str())),
        ]);
        let bytes = to_canonical_bytes(&event).map_err(|e| failed("event", &e))?;
        Ok((vec![journaled(rules::ADOPT_COMMAND, &bytes, obj([]))?], result))
    }

    /// `gdt.set_governing_spec@1`, and `gdt.set_plan_spec@1` when `of_plan`.
    fn set_spec(&self, of_plan: bool) -> Reply {
        let mut state = State::read(self.view)?;
        state.need_rules()?;
        // The digest of a profile is for programs. A person may leave it out: the project holds one
        // profile of each version.
        let given = self.str("defaults_profile")?;
        let full = match ProfileRef::parse(given) {
            Some(_) => given.to_owned(),
            None => {
                let mut held = state.gdt.dprof.profiles();
                let found = held.find(|p| {
                    p.selectable_on(Branch::for_principal(self.principal))
                        && p.doc().profile().id().to_string() == given
                });
                found.map_or_else(|| given.to_owned(), |p| p.reference().to_string())
            }
        };
        let standards: Vec<&str> = match self.params.get("standards") {
            Some(CValue::Arr(a)) => {
                a.iter().filter_map(|s| if let CValue::Str(s) = s { Some(s.as_str()) } else { None }).collect()
            }
            _ => return Err(refuse("bad_params", "standards must be a list")),
        };
        let (key, command) = if of_plan { ("plan", plan::SET_PLAN_COMMAND) } else { ("char", SET_COMMAND) };
        let id = self.str(key)?;
        let req =
            SetRequest { char: id, dialect: self.str("dialect")?, standards: &standards, defaults_profile: &full };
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
            (key, text(id)),
        ]);
        Ok((vec![journaled(command, &event, obj([]))?], result))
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
        Ok((vec![journaled(cmds::CREATE_COMMAND, &event, obj([]))?], done.to_value()))
    }

    fn edit(&self) -> Reply {
        let mut state = State::read(self.view)?;
        let refused = |e: cmds::CharError| refuse(e.code(), &e);
        let params = CValue::Obj(self.params.clone());
        let done = state.gdt.execute_edit(self.principal, &params, self.dry_run).map_err(refused)?;
        let event = done.planned().canonical_bytes().map_err(refused)?;
        Ok((vec![journaled(cmds::EDIT_COMMAND, &event, obj([]))?], done.to_value()))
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
        params.entry("faces".to_owned()).or_insert_with(|| CValue::Arr(vec![text(&format!("{feature}:nominal"))]));
        let params = CValue::Obj(params);
        let (feature, feature_type, faces) =
            state::feature_type_of(&params).ok_or_else(|| refuse("bad_params", "feature, feature_type and faces"))?;
        if feature_type == "cylinder" && !self.params.contains_key("side") {
            return Err(refuse("side_missing", SIDE_MISSING));
        }
        if Element::get(self.view, &self.stage()?, feature)?.points().is_none() {
            let m = format!("{feature} was built, not measured; a datum feature needs measured points");
            return Err(refuse("datum_feature_not_measured", &m));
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
        let context = obj([("direction", CValue::Arr(direction.map(CValue::Num).to_vec()))]);
        Ok((vec![journaled(DEFINE_COMMAND, &event, context)?], result))
    }

    fn build_drf(&self) -> Reply {
        let mut state = State::read(self.view)?;
        state.need_rules()?;
        let char = CharId::parse(self.str("char")?).ok_or_else(|| refuse("bad_params", "char"))?;
        let branch = Branch::for_principal(self.principal);
        let stored = state.gdt.get(branch, &char).ok_or_else(|| refuse("not_found", char.as_str()))?;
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
        Ok((vec![journaled(BUILD_COMMAND, &event, obj([]))?], result))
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
    fn stage_of(&self, state: &State, run: &str, char: &str) -> Result<Uuid, BusError> {
        let view = BusView(self.view);
        let id = Uuid::parse(run).map_err(|_| refuse("run_not_found", run))?;
        let Ok(Container::Run(found)) = Hierarchy::new(&view).expect(&id, ContainerKind::Run, "run") else {
            return Err(refuse("run_not_found", run));
        };
        let stored = CharId::parse(char).and_then(|c| state.gdt.get(Branch::for_principal(self.principal), &c));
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
            _ => Ok(active),
        }
    }

    fn check(&self, command: &str) -> Reply {
        let state = State::read(self.view)?;
        state.need_rules()?;
        let run = self.str("run")?;
        let stage = self.stage_of(&state, run, self.str("char")?)?;
        let done =
            Check { view: self.view, state: &state, stage, principal: self.principal, command }.run(&self.params)?;
        let mut result = fid_gdt::with_measured(done.result);
        if let CValue::Obj(o) = &mut result {
            o.insert("dry_run".to_owned(), CValue::Bool(self.dry_run));
        }
        // What the result rests on is stored with it, and not only shown.
        let shown = |k: &str| if let CValue::Obj(o) = &result { o.get(k).cloned() } else { None };
        let context = obj([
            (JUDGED_ON, shown(JUDGED_ON).unwrap_or(CValue::Null)),
            (STATED_BY, shown(STATED_BY).unwrap_or(CValue::Null)),
            ("params", CValue::Obj(self.params.clone())),
            ("stage", text(&stage.to_string())),
        ]);
        Ok((vec![journaled(command, &done.event, context)?], result))
    }

    /// Runs a journaled check again on the state it ran on. It has to give the event it gave then.
    fn again(&self, run: &str, char: &str) -> Result<(CValue, Evidence, record::ResultRecord), BusError> {
        let missing = || refuse("result_not_found", &format!("run {run} has no result for {char}"));
        let (at, command, entry) = find_check(self.view, self.principal, run, char)?.ok_or_else(missing)?;
        let (_, event) = self.view.project_events().get(at).ok_or_else(missing)?;
        let (recorded, context) = unwrap(event.body())?;
        let part = |k: &str| if let CValue::Obj(o) = context { o.get(k) } else { None };
        let (Some(CValue::Obj(params)), Some(CValue::Str(stage))) = (part("params"), part("stage")) else {
            return Err(failed("event", "no parameters"));
        };
        let stage = Uuid::parse(stage).map_err(|e| failed("event", &e))?;
        let principal = text_of(recorded, "principal").and_then(parse_principal).ok_or_else(missing)?;
        let state = State::until(self.view, at)?;
        let done = Check { view: self.view, state: &state, stage, principal, command: &command }.run(params)?;
        if parsed(&done.event)? != *recorded {
            let m = "the elements or the program changed since; the check no longer gives the recorded result";
            return Err(refuse("result_not_reproduced", m));
        }
        Ok((done.result, done.evidence, (done.record)(entry)?))
    }

    fn get_result(&self) -> Reply {
        if self.params.contains_key("stage") {
            return Err(refuse("result_not_found", "the results of this project are of whole runs"));
        }
        let (run, char) = (self.str("run")?, self.str("char")?);
        let (_, _, record) = self.again(run, char)?;
        let mut store = ResultStore::new();
        store.commit(self.principal, record).map_err(|e| refuse(e.code(), &e))?;
        let bytes = record::invoke_mcp(&store, self.principal, GET_RESULT_MCP, &self.raw()?)
            .map_err(|e| refuse(e.code(), &e))?;
        // What the check stored about what its result rests on. The first checks did not store it.
        let mut result = parsed(&bytes)?;
        let at = find_check(self.view, self.principal, run, char)?.map(|(at, ..)| at);
        let event = at.and_then(|at| self.view.project_events().get(at));
        if let (CValue::Obj(o), Some((_, event))) = (&mut result, event) {
            let (_, context) = unwrap(event.body())?;
            let stored = |k: &str| if let CValue::Obj(c) = context { c.get(k).cloned() } else { None };
            o.insert(JUDGED_ON.to_owned(), stored(JUDGED_ON).unwrap_or_else(|| CValue::Arr(Vec::new())));
            o.insert(STATED_BY.to_owned(), stored(STATED_BY).unwrap_or(CValue::Null));
        }
        Ok((Vec::new(), result))
    }

    /// Refuses a result of a characteristic that asks for something else since. Only its limits may
    /// have changed: they are what a decision reads, and no value depends on them.
    fn unchanged(&self, state: &State, run: &str, char: &str, id: &CharId) -> Result<(), BusError> {
        let Some((at, ..)) = find_check(self.view, self.principal, run, char)? else { return Ok(()) };
        let then = State::until(self.view, at)?;
        let branch = Branch::for_principal(self.principal);
        let asked = |s: &State| {
            let char = s.gdt.get(branch, id)?.characteristic();
            let size = requirement::size_characteristic(char).and_then(|c| s.gdt.get(branch, &c));
            Some((requirement::without_limits(char), size.map(|s| s.characteristic().clone())))
        };
        if asked(&then) == asked(state) {
            return Ok(());
        }
        Err(refuse("characteristic_changed", "it was edited after the check; evaluate it again in another run"))
    }

    fn decide(&self) -> Reply {
        let (run, char) = (self.str("run")?, self.str("char")?);
        let state = State::read(self.view)?;
        let id = CharId::parse(char).ok_or_else(|| refuse("bad_params", "char"))?;
        let stored =
            state.gdt.get(Branch::for_principal(self.principal), &id).ok_or_else(|| refuse("not_found", char))?;
        // What the characteristic asks for now has to be something that the check answers.
        if let Some((_, command, _)) = find_check(self.view, self.principal, run, char)? {
            readable(stored.characteristic(), &command)?;
        }
        self.unchanged(&state, run, char, &id)?;
        let (result, proof, _) = self.again(run, char)?;
        let (value, _) = fid_gdt::value_of(&result).ok_or_else(|| failed("result", "no value"))?;
        let bonus = fid_gdt::loc::bonus_of(&result);
        let req = DecideRequest {
            rule: self.str("rule")?,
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
        let person = self.principal == Principal::Human;
        let mut out =
            decide(stored.characteristic(), value, bonus, person, &req, &proof).map_err(|e| refuse(e.code(), &e))?;
        if let CValue::Obj(o) = &mut out {
            for k in ["char", "interpretation", "label", "run"] {
                o.insert(k.to_owned(), text(text_of(&result, k).unwrap_or_default()));
            }
        }
        Ok((Vec::new(), out))
    }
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
            let direction = state.direction(principal, plan, label);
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
