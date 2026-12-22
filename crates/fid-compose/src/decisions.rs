//! Declared uncertainties and decision rules on the bus: the commands of `fid_unc::uec` and
//! `fid-dec` over the results of the open project.
//!
//! **The results** are the transcribed ones, read from a file of another program: value, limits and
//! unit as that program gave them. They carry no dialect, so no rule is assumed for them. A
//! characteristic named instead of a result means its one result in the active stage. Results that
//! this program evaluates (`GDT`) are not stored in a project yet.
//!
//! **The characteristics** are those of the results and those of the imported QIF plans, so a rule
//! can be bound and an uncertainty declared before anything is measured.
//!
//! **The state** is rebuilt for each call from the committed events at the head the call runs
//! against, as in [`crate::uncertainty`].

use fid_bus::error::BusError;
use fid_bus::handler::{
    Event, EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet, StateView, ValidParams,
};
use fid_canon::{to_canonical_bytes, CValue};
use fid_dec::resolve::RuleBook;
use fid_dec::{DecCtx, DecError, DecEvent, DecJournal, Rules};
use fid_kunc::{Uec0Reason, UncertaintyStatement};
use fid_project::{uuid_v7, ObservationSource as _, SystemSource};
use fid_registry::{Catalogue, CommandDef};
use fid_replay::ReplayOutcome;
use fid_unc::model_bind::{self, BindCtx, BindError, BindingEvent, ModelBindJournal, ModelBindings};
use fid_unc::results::{to_si, Basis, Characteristic, Quantity, ResultFacts, Results, ResultsError, Si};
use fid_unc::uec::{Declarations, DeclareEvent, DeclareJournal, UecCtx, UecError, DECLARE_UNCERTAINTY};
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};

use crate::sources::ProjectParts;
use crate::uncertainty::{branch, differs, failed, invalid, not_now, policy, stored_models, unknown, Documents};
use crate::TreeSnapshot;

const TRANSCRIBED: &str = "results.transcribed_result";

// ------------------------------------------------------------------ the results of the project

fn catalogue() -> Result<&'static Catalogue, BusError> {
    static BUILT: OnceLock<Result<Catalogue, String>> = OnceLock::new();
    let built = BUILT.get_or_init(|| fid_registry_build::workspace_catalogue().map_err(|e| e.to_string()));
    built.as_ref().map_err(failed)
}

fn member<'a>(v: &'a CValue, path: &[&str]) -> Option<&'a CValue> {
    path.iter().try_fold(v, |v, k| match v {
        CValue::Obj(o) => o.get(*k),
        _ => None,
    })
}

fn text<'a>(v: &'a CValue, path: &[&str]) -> Option<&'a str> {
    match member(v, path) {
        Some(CValue::Str(s)) => Some(s),
        _ => None,
    }
}

/// One stored transcription, not read further before a call asks for it.
struct Row<'a> {
    id: &'a str,
    characteristic: &'a str,
    body: &'a CValue,
    /// Whether it is a result of the active stage.
    active: bool,
}

/// The transcribed results at the head of one call.
struct Transcribed<'a> {
    rows: Vec<Row<'a>>,
    /// The rows of each characteristic, in tree order.
    by_characteristic: BTreeMap<&'a str, Vec<usize>>,
    /// A result ID is that of a file, a characteristic and a part, so the same file imported into two
    /// stages gives two results with one ID.
    by_id: BTreeMap<&'a str, Vec<usize>>,
    catalogue: &'a Catalogue,
    /// The characteristics of the plans. A plan is a large document, so it is read when a call asks
    /// for more than the results tell.
    planned: OnceCell<Result<BTreeMap<String, Option<Quantity>>, String>>,
    tree: &'a fid_project::Tree,
    view: &'a dyn StateView,
    ctx: &'a HandlerCtx,
}

impl<'a> Transcribed<'a> {
    fn read(
        tree: &'a fid_project::Tree,
        view: &'a dyn StateView,
        ctx: &'a HandlerCtx,
    ) -> Result<Transcribed<'a>, BusError> {
        let mut out = Transcribed {
            rows: Vec::new(),
            by_characteristic: BTreeMap::new(),
            by_id: BTreeMap::new(),
            catalogue: catalogue()?,
            planned: OnceCell::new(),
            tree,
            view,
            ctx,
        };
        let active = tree.active_stage();
        for id in tree.tree_order() {
            let Some(element) = tree.element(id).filter(|e| e.type_id() == TRANSCRIBED) else { continue };
            for (stage, slot) in element.slots() {
                let Some(digest) = slot.digest else { continue };
                let body = crate::interop::payload(view, &digest)?;
                let (Some(id), Some(characteristic)) = (text(body, &["id"]), text(body, &["characteristic"])) else {
                    return Err(failed("a transcribed result has no ID or characteristic"));
                };
                out.by_characteristic.entry(characteristic).or_default().push(out.rows.len());
                out.by_id.entry(id).or_default().push(out.rows.len());
                out.rows.push(Row { id, characteristic, body, active: *stage == active });
            }
        }
        Ok(out)
    }

    fn planned(&self) -> Result<&BTreeMap<String, Option<Quantity>>, ResultsError> {
        let read = || {
            let plans = crate::interop::records::planned(self.tree, self.view).map_err(|e| e.reason().to_owned())?;
            Ok(plans.into_iter().map(|(id, kinds)| (id, quantity_of(&kinds))).collect())
        };
        self.planned.get_or_init(read).as_ref().map_err(|e| ResultsError::Host(format!("QIF plan: {e}")))
    }

    fn quantity(&self, row: &Row<'_>) -> Option<Quantity> {
        text(row.body, &["value", "unit"]).and_then(|u| Quantity::of_unit(u, self.catalogue))
    }

    fn number(&self, row: &Row<'_>, path: &[&str]) -> Result<Option<Si>, ResultsError> {
        let Some(value) = text(row.body, path) else { return Ok(None) };
        let unit = text(row.body, &["value", "unit"]).ok_or(ResultsError::UnitUnknown)?;
        let quantity = self.quantity(row).ok_or(ResultsError::UnitUnknown)?;
        to_si(value.trim(), unit, quantity, self.catalogue).map(Some)
    }

    fn facts(&self, row: &Row<'_>) -> Result<ResultFacts, ResultsError> {
        let broken = |e: &str| ResultsError::Host(format!("stored statement: {e}"));
        let statement = match member(row.body, &["uncertainty"]) {
            None | Some(CValue::Null) => None,
            Some(v) => {
                let bytes = to_canonical_bytes(v).map_err(|e| broken(&e.to_string()))?;
                Some(UncertaintyStatement::parse_canonical(&bytes).map_err(|e| broken(e.code()))?)
            }
        };
        let limits = self
            .number(row, &["as_reported", "lower_limit"])
            .and_then(|lower| Ok((lower, self.number(row, &["as_reported", "upper_limit"])?)));
        Ok(ResultFacts {
            id: row.id.to_owned(),
            characteristic: self.characteristic(row.characteristic)?,
            value: self.number(row, &["value", "text"]).and_then(|v| v.ok_or(ResultsError::NotANumber)),
            quantity: self.quantity(row),
            limits,
            statement,
            missing: Uec0Reason::UMissing,
            basis: Basis::Transcribed { status: text(row.body, &["as_reported", "status"]).map(str::to_owned) },
        })
    }
}

/// The quantity of a planned characteristic, where its QIF type leaves no doubt. All others, and an
/// ID with types that disagree, have none.
fn quantity_of(kinds: &BTreeSet<String>) -> Option<Quantity> {
    const LENGTHS: [&str; 14] = [
        "Chord",
        "CurveLength",
        "Depth",
        "Diameter",
        "DistanceBetween",
        "DistanceFrom",
        "Height",
        "Length",
        "LinearCoordinate",
        "Radius",
        "SphericalDiameter",
        "SphericalRadius",
        "Thickness",
        "Width",
    ];
    // Angularity is not one: its tolerance zone has a width.
    const ANGLES: [&str; 4] = ["Angle", "AngleBetween", "AngleFrom", "AngularCoordinate"];
    let one = |kind: &String| {
        let kind = kind.strip_suffix("CharacteristicItemType")?;
        let length = LENGTHS.contains(&kind).then_some(Quantity::Length);
        length.or(ANGLES.contains(&kind).then_some(Quantity::Angle))
    };
    let first = kinds.first().and_then(one);
    first.filter(|q| kinds.iter().all(|k| one(k) == Some(*q)))
}

impl Results for Transcribed<'_> {
    fn characteristics(&self) -> Result<Vec<String>, ResultsError> {
        let mut all: BTreeSet<String> = self.planned()?.keys().cloned().collect();
        all.extend(self.by_characteristic.keys().map(|k| (*k).to_owned()));
        Ok(all.into_iter().collect())
    }

    fn characteristic(&self, id: &str) -> Result<Characteristic, ResultsError> {
        // Every long call comes through here once for each characteristic. The adapter turns the
        // refusal into that of the bus.
        if self.ctx.cancel().is_cancelled() {
            return Err(ResultsError::Host("cancelled".to_owned()));
        }
        let Some(rows) = self.by_characteristic.get(id) else {
            let quantity = *self.planned()?.get(id).ok_or(ResultsError::CharNotFound)?;
            return Ok(Characteristic { id: id.to_owned(), quantity, dialect: None, results: Vec::new() });
        };
        let rows: Vec<&Row<'_>> = rows.iter().filter_map(|i| self.rows.get(*i)).collect();
        // Only what all its results agree on is a fact of the characteristic.
        let quantity = rows.first().and_then(|r| self.quantity(r));
        let quantity = quantity.filter(|q| rows.iter().all(|r| self.quantity(r) == Some(*q)));
        Ok(Characteristic {
            id: id.to_owned(),
            quantity,
            dialect: None,
            // Each ID once, in the order of the tree.
            results: rows
                .iter()
                .filter(|r| {
                    self.by_id
                        .get(r.id)
                        .and_then(|i| i.first())
                        .and_then(|i| self.rows.get(*i))
                        .is_some_and(|f| std::ptr::eq(f, **r))
                })
                .map(|r| r.id.to_owned())
                .collect(),
        })
    }

    fn result(&self, id: &str) -> Result<ResultFacts, ResultsError> {
        let rows = match self.by_id.get(id) {
            Some(only) if only.len() == 1 => {
                let row = only.first().and_then(|i| self.rows.get(*i)).ok_or(ResultsError::ResultNotFound)?;
                return self.facts(row);
            }
            // Two results with one ID: that of the active stage, or none.
            Some(several) => several,
            None => self.by_characteristic.get(id).ok_or(ResultsError::ResultNotFound)?,
        };
        let mut active = rows.iter().filter_map(|i| self.rows.get(*i)).filter(|r| r.active);
        match (active.next(), active.next()) {
            (Some(row), None) => self.facts(row),
            (Some(_), Some(_)) => Err(ResultsError::ResultAmbiguous),
            (None, _) if self.by_id.contains_key(id) => Err(ResultsError::ResultAmbiguous),
            (None, _) => Err(ResultsError::ResultNotFound),
        }
    }

    fn is_transcribed(&self, _: &str) -> Result<bool, ResultsError> {
        Ok(true)
    }
}

// ------------------------------------------------------------------ errors

fn project_error(e: &ResultsError) -> BusError {
    match e {
        ResultsError::CharNotFound | ResultsError::ResultNotFound => unknown(e),
        ResultsError::ResultAmbiguous => invalid(e),
        ResultsError::NotANumber | ResultsError::UnitUnknown | ResultsError::UnitNotExact => not_now(e),
        ResultsError::Host(_) => failed(e),
    }
}

fn uec_error(e: &UecError) -> BusError {
    match e {
        UecError::Project(p) => project_error(p),
        UecError::PolicyRefused { reason } => policy(reason, e),
        UecError::BadParams { .. }
        | UecError::InvalidNumber { .. }
        | UecError::UnitMismatch
        | UecError::SourceTooLong
        | UecError::TopOutOfRange => invalid(e),
        UecError::Journal(_) | UecError::BadEvent(_) | UecError::Internal(_) => failed(e),
    }
}

fn dec_error(e: &DecError) -> BusError {
    match e {
        DecError::Project(p) => project_error(p),
        DecError::PolicyRefused { reason } => policy(reason, e),
        DecError::PrincipalNotHuman => policy("human_only", e),
        DecError::BadParams { .. } | DecError::Rule(_) | DecError::ReasonRequired => invalid(e),
        DecError::BindingNotFound => unknown(e),
        DecError::ResultsExist { .. }
        | DecError::RuleUnchanged
        | DecError::NotAProposal
        | DecError::TooManyResults
        | DecError::NotEvaluable { .. } => not_now(e),
        DecError::Journal(_) | DecError::BadEvent(_) | DecError::Internal(_) => failed(e),
    }
}

// ------------------------------------------------------------------ the committed state

/// The canonical bytes of each committed event whose type `wanted` takes.
fn committed(view: &dyn StateView, wanted: fn(&str) -> bool) -> Result<Vec<Vec<u8>>, BusError> {
    let events = view.project_events().iter().filter(|(_, e)| wanted(e.type_id().as_str()));
    events.map(|(_, e)| to_canonical_bytes(e.body()).map_err(failed)).collect()
}

fn declarations(view: &dyn StateView) -> Result<Declarations, BusError> {
    // Each statement is built again from the values as they were declared.
    let events = committed(view, |kind| kind == DECLARE_UNCERTAINTY)?;
    match fid_unc::uec::replay(&Declarations::default(), catalogue()?, &events) {
        (ReplayOutcome::Identical, out) => Ok(out),
        _ => Err(failed("a stored declaration does not follow from its own values")),
    }
}

fn rules(view: &dyn StateView) -> Result<Rules, BusError> {
    let mut out = Rules::default();
    let writes = |k: &str| {
        [fid_dec::BIND_RULE, fid_dec::CHANGE_RULE, fid_dec::ADOPT_RULE, fid_dec::SET_DEFAULT_RULE].contains(&k)
    };
    for bytes in committed(view, writes)? {
        let event = DecEvent::from_canonical_bytes(&bytes).map_err(failed)?;
        out.restore(&event).map_err(failed)?;
    }
    Ok(out)
}

/// The events of one call. The bus appends them after the handler, whole or not at all.
#[derive(Default)]
struct Pending(Vec<(&'static str, CValue)>);

impl DeclareJournal for Pending {
    fn commit(&mut self, event: &DeclareEvent) -> Result<(), String> {
        self.0.push((DECLARE_UNCERTAINTY, event.to_value().map_err(|e| e.to_string())?));
        Ok(())
    }
}

impl ModelBindJournal for Pending {
    fn commit(&mut self, event: &BindingEvent) -> Result<(), String> {
        self.0.push((event.command(), event.to_value()));
        Ok(())
    }
}

impl DecJournal for Pending {
    fn commit(&mut self, event: &DecEvent) -> Result<(), String> {
        self.0.push((event.command(), event.to_value()));
        Ok(())
    }
}

// ------------------------------------------------------------------ handlers

/// Runs one call on the results and returns its result; its events are in the journal.
type Run = fn(&Call<'_>, &CValue, &mut Pending) -> Result<CValue, BusError>;

struct Call<'a> {
    id: &'a str,
    view: &'a dyn StateView,
    ctx: &'a HandlerCtx,
    branch: &'a str,
    results: &'a dyn Results,
    inputs: &'a crate::uncertainty::Inputs,
}

struct Adapter {
    id: String,
    writes: bool,
    tree: Option<TreeSnapshot>,
    inspection: Arc<crate::inspection::Inputs>,
    working: String,
    run: Run,
}

impl Adapter {
    fn answer(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
        dry_run: bool,
    ) -> Result<(Vec<Event>, CValue), HandlerError> {
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let tree = self.tree.as_ref().ok_or_else(|| not_now("no project tree"))?(view)?;
        let results = Transcribed::read(tree.tree(), view, ctx)?;
        let call = Call {
            id: &self.id,
            view,
            ctx,
            branch: if self.writes { branch(ctx, &self.working, dry_run)? } else { &self.working },
            results: &results,
            inputs: &self.inspection.uncertainty,
        };
        let mut journal = Pending::default();
        let result = (self.run)(&call, params.value(), &mut journal);
        if ctx.cancel().is_cancelled() {
            return Err(HandlerError::Cancelled);
        }
        let result = result?;
        let events = journal.0.into_iter().map(|(kind, body)| Ok(Event::new(EventType::new(kind)?, body)));
        Ok((events.collect::<Result<_, BusError>>()?, result))
    }
}

impl Handler for Adapter {
    fn run(&self, view: &dyn StateView, params: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        self.answer(view, params, ctx, false).map(|(events, _)| events)
    }

    fn run_with_result(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        self.answer(view, params, ctx, false).map(|(events, result)| (events, Some(result)))
    }

    fn run_extended(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
        caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        let (events, result) = self.answer(view, params, ctx, caps.dry_run())?;
        Ok(HandlerOutcome::with_result(events, Some(result)))
    }
}

fn uncertainty(call: &Call<'_>, params: &CValue, journal: &mut Pending) -> Result<CValue, BusError> {
    let mut ctx = UecCtx {
        principal: call.ctx.principal(),
        branch: call.branch,
        results: call.results,
        catalogue: catalogue()?,
        declarations: &mut declarations(call.view)?,
        journal,
    };
    fid_unc::uec::dispatch(&mut ctx, call.id, params).map_err(|e| uec_error(&e))
}

fn bind_error(e: &BindError) -> BusError {
    match e {
        BindError::Project(p) => project_error(p),
        BindError::PolicyRefused { reason } => policy(reason, e),
        BindError::PrincipalNotHuman => policy("human_only", e),
        BindError::ModelNotValid(_) => unknown(e),
        BindError::DigestMismatch => differs(e),
        BindError::BadParams { .. }
        | BindError::InputUnmapped { .. }
        | BindError::InputUnknown { .. }
        | BindError::QuantityMismatch { .. }
        | BindError::OutputUnclear { .. } => invalid(e),
        BindError::BindingUnchanged | BindError::NotAProposal => not_now(e),
        BindError::Journal(_) | BindError::BadEvent(_) | BindError::Internal(_) => failed(e),
    }
}

fn new_id() -> Result<String, String> {
    let (ms, bits) = SystemSource.draw_v7().map_err(|e| e.to_string())?;
    uuid_v7(ms, &bits).map(|id| id.to_string()).map_err(|e| e.to_string())
}

/// `unc.bind_model@1` and `unc.adopt_model@1`.
fn binding(call: &Call<'_>, params: &CValue, journal: &mut Pending) -> Result<CValue, BusError> {
    let blobs = Documents::default();
    // A model is never removed or replaced, so those at the head hold for every earlier binding.
    let models = stored_models(call.view, &blobs)?;
    let mut bindings = ModelBindings::default();
    for bytes in committed(call.view, |k| [model_bind::BIND_MODEL, model_bind::ADOPT_MODEL].contains(&k))? {
        if call.ctx.cancel().is_cancelled() {
            // The adapter answers with the refusal of the bus.
            return Err(failed("cancelled"));
        }
        let event = BindingEvent::from_canonical_bytes(&bytes).map_err(failed)?;
        bindings.restore(&event, &models, &blobs).map_err(failed)?;
    }
    let mut ctx = BindCtx {
        principal: call.ctx.principal(),
        branch: call.branch,
        results: call.results,
        models: &models,
        blobs: &blobs,
        bindings: &mut bindings,
        new_id: &mut new_id,
        journal,
    };
    model_bind::dispatch(&mut ctx, call.id, params).map_err(|e| bind_error(&e))
}

fn decision(call: &Call<'_>, params: &CValue, journal: &mut Pending) -> Result<CValue, BusError> {
    // The ID is in the event, so a replay does not draw it again.
    let mut new_id = new_id;
    let mut ctx = DecCtx {
        principal: call.ctx.principal(),
        branch: call.branch,
        results: call.results,
        declarations: &declarations(call.view)?,
        book: &RuleBook::new(call.inputs.customer_rules.clone()).map_err(|e| dec_error(&e))?,
        rules: &mut rules(call.view)?,
        new_id: &mut new_id,
        journal,
    };
    fid_dec::dispatch(&mut ctx, call.id, params).map_err(|e| dec_error(&e))
}

fn wire(set: &mut HandlerSet, parts: &ProjectParts, defs: Vec<CommandDef>, run: Run) -> Result<(), BusError> {
    for def in defs {
        let adapter = Adapter {
            id: format!("{}@{}", def.id, def.major),
            writes: !def.effects.is_empty(),
            tree: parts.tree.clone(),
            inspection: Arc::clone(&parts.free.inspection),
            working: parts.branch.clone(),
            run,
        };
        set.register(def, Box::new(adapter))?;
    }
    Ok(())
}

/// The three commands of `fid_unc::uec` and the two of `fid_unc::model_bind`.
pub(crate) fn uncertainties(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    wire(set, parts, model_bind::command_defs(), binding)?;
    wire(set, parts, fid_unc::uec::command_defs(), uncertainty)
}

/// `fid-dec`: the seven decision commands.
pub(crate) fn register(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    wire(set, parts, fid_dec::command_defs(), decision)
}
