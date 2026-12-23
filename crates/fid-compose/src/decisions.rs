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
//! **Which plan.** A characteristic ID is local to its plan, so everything here goes by
//! `<plan>/<id>`: the plan of the run whose stage holds the result or the QIF document. The implicit
//! stage of a project without runs is a plan of its own, under the ID of that stage. A call may leave
//! the plan out for a characteristic that only the plan of the active stage has. Otherwise it is
//! refused with the IDs to choose from: with two, neither is picked, and with one elsewhere, a call
//! meant for the part that is measured next would change another one. Results have their plan before their ID for the same
//! reason: one file can be imported for two parts. Removed stages are not looked at.
//!
//! **The state** is rebuilt for each call from the committed events at the head the call runs
//! against, as in [`crate::uncertainty`].

use fid_bus::error::BusError;
use fid_bus::handler::{
    EntityId, Event, EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet, StateView,
    ValidParams,
};
use fid_canon::{to_canonical_bytes, CValue};
use fid_dec::resolve::RuleBook;
use fid_dec::{DecCtx, DecError, DecEvent, DecJournal, Rules};
use fid_kunc::{Uec0Reason, UncertaintyStatement};
use fid_project::{uuid_v7, Container, ObservationSource as _, Uuid};
use fid_registry::{Catalogue, CommandDef};
use fid_replay::ReplayOutcome;
use fid_types::Digest;
use fid_unc::inputs::InputsError;
use fid_unc::model_bind::{self, BindCtx, BindError, BindingEvent, ModelBindJournal, ModelBindings};
use fid_unc::model_store::ModelStore;
use fid_unc::propagate::{self, Attached, CommitEvent, CommitJournal, PropagateCtx, PropagateError, PROPAGATE_COMMIT};
use fid_unc::results::{
    split_plan, to_si, Basis, Characteristic, Quantity, Removed, ResultFacts, Results, ResultsError, Si,
};
use fid_unc::uec::{Declarations, DeclareEvent, DeclareJournal, UecCtx, UecError, DECLARE_UNCERTAINTY};
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};

use crate::sources::ProjectParts;
use crate::uncertainty::{
    branch, differs, failed, invalid, not_now, policy, store_error, stored_models, unknown, Documents,
};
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
    element: Uuid,
    plan: Uuid,
    stage: Uuid,
    id: &'a str,
    characteristic: &'a str,
    body: &'a CValue,
    /// Digest of the body.
    digest: Digest,
    /// Whether it is a result of the active stage.
    active: bool,
}

/// The rows of each ID, by plan. Rows are in tree order.
type Index<'a> = BTreeMap<&'a str, BTreeMap<Uuid, Vec<usize>>>;
/// The characteristics of the plans, by ID and plan, with their quantity.
type Quantities = BTreeMap<String, BTreeMap<Uuid, Option<Quantity>>>;

struct Planned {
    quantities: Quantities,
    /// The IDs that several documents of the implicit stage have.
    twice: BTreeSet<String>,
}

/// The transcribed results at the head of one call.
struct Transcribed<'a> {
    rows: Vec<Row<'a>>,
    /// The results in stages that were removed.
    removed: Vec<Row<'a>>,
    by_characteristic: Index<'a>,
    /// A result ID is that of a file, a characteristic and a part label, so the same file imported into
    /// two stages gives two results with one ID.
    by_id: Index<'a>,
    /// The plan of each live stage.
    plans: BTreeMap<Uuid, Uuid>,
    catalogue: &'a Catalogue,
    /// A QIF plan is a large document, so it is read when a call needs it.
    planned: OnceCell<Result<Planned, String>>,
    /// The uncertainties that were calculated here and attached.
    attached: Attached,
    tree: &'a fid_project::Tree,
    view: &'a dyn StateView,
    ctx: &'a HandlerCtx,
}

/// The plan of each live stage: that of its run. The implicit stage of a project stays a plan of its
/// own, under its own ID, also after a run took it over: what is in it was measured before anybody said
/// for which part, and the plan of that run may be for another one.
fn plans(tree: &fid_project::Tree, view: &dyn StateView) -> Result<BTreeMap<Uuid, Uuid>, BusError> {
    tree.live_stages().into_iter().map(|stage| Ok((stage, plan(tree, view, stage)?))).collect()
}

/// The plan of one stage, also of a removed one.
fn plan(tree: &fid_project::Tree, view: &dyn StateView, stage: Uuid) -> Result<Uuid, BusError> {
    let default = tree.default_stage_id();
    let Some(record) = tree.stage(&stage).filter(|_| stage != default) else { return Ok(default) };
    let id = EntityId::new(&record.run().to_string()).map_err(|_| failed("bad run ID"))?;
    match view.entity(&id) {
        Some(run) => match Container::from_value(run.body).map_err(failed)? {
            Container::Run(run) => Ok(run.plan),
            _ => Err(failed("a stage has no run")),
        },
        // The stage of a program run in a project without containers names that run
        // (decision D-099): nobody has said for which plan it measures.
        None if record.label().as_untrusted_str() == format!("run/{}", record.run()) => Ok(default),
        None => Err(failed("a stage has no run")),
    }
}

/// The plan of a live stage, as in the `<plan>/<id>` of its characteristics.
pub(crate) fn plan_of(tree: &fid_project::Tree, view: &dyn StateView, stage: Uuid) -> Result<Option<Uuid>, BusError> {
    Ok(plans(tree, view)?.get(&stage).copied())
}

impl<'a> Transcribed<'a> {
    fn read(
        tree: &'a fid_project::Tree,
        view: &'a dyn StateView,
        ctx: &'a HandlerCtx,
        namespace: Uuid,
    ) -> Result<Transcribed<'a>, BusError> {
        let mut out = Transcribed {
            rows: Vec::new(),
            removed: Vec::new(),
            by_characteristic: BTreeMap::new(),
            by_id: BTreeMap::new(),
            plans: plans(tree, view)?,
            catalogue: catalogue()?,
            planned: OnceCell::new(),
            attached: attached(view)?,
            tree,
            view,
            ctx,
        };
        let active = tree.active_stage();
        // In a program run only its own results are there: an ID never finds one of the recorded part.
        let own = crate::run_stage::own_run(view, namespace)?.map(|run| run.stage);
        for id in tree.tree_order() {
            let Some(element) = tree.element(id).filter(|e| e.type_id() == TRANSCRIBED) else { continue };
            let id_of = element.id();
            for (stage, slot) in element.slots().iter().filter(|(stage, _)| own.is_none_or(|own| own == **stage)) {
                let Some(digest) = slot.digest else { continue };
                // The data of a removed stage stays in the project, but it is no result any more.
                let live = out.plans.get(stage).copied();
                let plan = match live {
                    Some(plan) => plan,
                    None => plan(tree, view, *stage)?,
                };
                let body = crate::interop::payload(view, &digest)?;
                let (Some(id), Some(characteristic)) = (text(body, &["id"]), text(body, &["characteristic"])) else {
                    return Err(failed("a transcribed result has no ID or characteristic"));
                };
                let row = Row {
                    element: id_of,
                    plan,
                    stage: *stage,
                    id,
                    characteristic,
                    body,
                    digest,
                    active: *stage == active,
                };
                if live.is_none() {
                    out.removed.push(row);
                    continue;
                }
                let at = out.rows.len();
                out.by_characteristic.entry(characteristic).or_default().entry(plan).or_default().push(at);
                out.by_id.entry(id).or_default().entry(plan).or_default().push(at);
                out.rows.push(row);
            }
        }
        Ok(out)
    }

    fn planned(&self) -> Result<&Planned, ResultsError> {
        let read = || {
            let documents =
                crate::interop::records::planned(self.tree, self.view, &|| self.ctx.cancel().is_cancelled())
                    .map_err(|e| e.reason().to_owned())?;
            let mut kinds = BTreeMap::<String, BTreeMap<Uuid, BTreeSet<String>>>::new();
            let (mut once, mut twice) = (BTreeSet::new(), BTreeSet::new());
            for (_, stage, items) in documents {
                let Some(plan) = self.plans.get(&stage) else { continue };
                if *plan == self.tree.default_stage_id() {
                    // A document can name a characteristic more than once.
                    let ids: BTreeSet<&String> = items.iter().map(|(id, _)| id).collect();
                    for id in ids {
                        if !once.insert(id.clone()) {
                            twice.insert(id.clone());
                        }
                    }
                }
                for (id, kind) in items {
                    kinds.entry(id).or_default().entry(*plan).or_default().insert(kind);
                }
            }
            let quantities =
                |k: BTreeMap<Uuid, BTreeSet<String>>| k.iter().map(|(p, k)| (*p, quantity_of(k))).collect();
            Ok(Planned { quantities: kinds.into_iter().map(|(id, k)| (id, quantities(k))).collect(), twice })
        };
        self.planned.get_or_init(read).as_ref().map_err(|e| ResultsError::Host(format!("QIF plan: {e}")))
    }

    /// The plan and the ID within it that `id` names among `known`, or `None`. An ID with its plan is
    /// taken at its word; one without must be in one plan only.
    fn place<'i>(
        &self,
        id: &'i str,
        known: impl Fn(&str) -> Vec<Uuid>,
    ) -> Result<Option<(Uuid, &'i str)>, ResultsError> {
        if let Some((plan, local)) = split_plan(id) {
            let plan = Uuid::parse(plan).ok().filter(|p| known(local).contains(p));
            if let Some(plan) = plan {
                return Ok(Some((plan, local)));
            }
        }
        match known(id).as_slice() {
            [] => Ok(None),
            [one] => Ok(Some((*one, id))),
            several => Err(ResultsError::InSeveralPlans { places: several.iter().map(|p| wide(p, id)).collect() }),
        }
    }

    /// [`Transcribed::place`] of a characteristic, with results or only planned.
    fn place_characteristic<'i>(&self, id: &'i str) -> Result<Option<(Uuid, &'i str)>, ResultsError> {
        let found = self.find_characteristic(id)?;
        let active = self.plans.get(&self.tree.active_stage());
        match found {
            Some((plan, local)) if local == id && active != Some(&plan) => {
                Err(ResultsError::InOtherPlan { place: wide(&plan, id) })
            }
            found => Ok(found),
        }
    }

    fn find_characteristic<'i>(&self, id: &'i str) -> Result<Option<(Uuid, &'i str)>, ResultsError> {
        let measured = |id: &str| -> BTreeSet<Uuid> {
            self.by_characteristic.get(id).map(|p| p.keys().copied().collect()).unwrap_or_default()
        };
        if let Some((plan, local)) = split_plan(id) {
            // An ID with its plan, and with results: no document has anything to add.
            if let Some(plan) = Uuid::parse(plan).ok().filter(|p| measured(local).contains(p)) {
                return Ok(Some((plan, local)));
            }
        }
        let one_plan = self.plans.values().collect::<BTreeSet<_>>().len() == 1;
        if one_plan {
            // Whatever has a result is in the one plan there is; the documents need not be read.
            if let Some(found) = self.place(id, |id| measured(id).into_iter().collect())? {
                return Ok(Some(found));
            }
        }
        let planned = &self.planned()?.quantities;
        self.place(id, |id| {
            let mut all = measured(id);
            all.extend(planned.get(id).into_iter().flat_map(BTreeMap::keys));
            all.into_iter().collect()
        })
    }

    fn rows_at(&self, index: &Index<'_>, (plan, id): (Uuid, &str)) -> Vec<&Row<'a>> {
        let rows = index.get(id).and_then(|p| p.get(&plan));
        rows.into_iter().flatten().filter_map(|i| self.rows.get(*i)).collect()
    }

    /// The rows with this ID in every plan, also those of removed stages.
    fn rows_of<'s>(&'s self, id: &'s str) -> impl Iterator<Item = &'s Row<'a>> {
        let live = self.by_id.get(id).into_iter().flat_map(|p| p.values()).flatten().filter_map(|i| self.rows.get(*i));
        live.chain(self.removed.iter().filter(move |r| r.id == id))
    }

    /// Whether a result of this stage is stored with this digest.
    fn is_stored(&self, stage: Uuid, id: &str, digest: &Digest) -> bool {
        let place = split_plan(id).and_then(|(plan, local)| Some((Uuid::parse(plan).ok()?, local)));
        place.is_some_and(|(plan, id)| {
            self.rows_of(id).any(|r| r.plan == plan && r.stage == stage && r.digest == *digest)
        })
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

    /// The statement of a result: the one that was attached to it here, else the one that came with it. With it all
    /// others there were, the oldest first.
    fn statements_of(
        &self,
        row: &Row<'_>,
    ) -> Result<(Option<UncertaintyStatement>, Vec<UncertaintyStatement>), ResultsError> {
        let is_stored = |id: &str, digest: &Digest| self.is_stored(row.stage, id, digest);
        let (id, measurement) = (wide(&row.plan, row.id), row.stage.to_string());
        let mut earlier = self.attached_elsewhere(row)?;
        match self.attached.of(&id, &measurement, &is_stored) {
            Err(why) => Err(ResultsError::Host(format!("the uncertainty attached to {}: {why}", row.id))),
            Ok(Some(attached)) => {
                // One of the file that cannot be read is no reason to withhold what is in force.
                earlier.extend(self.statement(row).ok().flatten());
                let history = self.attached.history(&id, &measurement, &is_stored);
                earlier.extend(history.into_iter().filter(|s| s != attached));
                Ok((Some(attached.clone()), earlier))
            }
            Ok(None) => Ok((self.statement(row)?, earlier)),
        }
    }

    /// What was attached to the same measurement in another stage: the same file, imported there again (D-118). A stage
    /// that was removed counts, because its data stays in the project.
    fn attached_elsewhere(&self, row: &Row<'_>) -> Result<Vec<UncertaintyStatement>, ResultsError> {
        let measured = Self::measured(row)?;
        let mut out = Vec::new();
        for other in self.rows_of(row.id).filter(|r| r.stage != row.stage) {
            if Self::measured(other)? != measured {
                continue;
            }
            let is_stored = |id: &str, digest: &Digest| self.is_stored(other.stage, id, digest);
            out.extend(self.attached.history(&wide(&other.plan, other.id), &other.stage.to_string(), &is_stored));
        }
        Ok(out)
    }

    /// The statement that came with a result.
    fn statement(&self, row: &Row<'_>) -> Result<Option<UncertaintyStatement>, ResultsError> {
        let broken = |e: &str| ResultsError::Host(format!("stored statement: {e}"));
        match member(row.body, &["uncertainty"]) {
            None | Some(CValue::Null) => Ok(None),
            Some(v) => {
                let bytes = to_canonical_bytes(v).map_err(|e| broken(&e.to_string()))?;
                UncertaintyStatement::parse_canonical(&bytes).map(Some).map_err(|e| broken(&e.to_string()))
            }
        }
    }

    /// The label a file gives the part. In the implicit stage nobody has said for which part a file is, so
    /// there the file counts as well.
    fn part(&self, row: &Row<'_>) -> String {
        let label = text(row.body, &["part"]).unwrap_or_default();
        if row.plan != self.tree.default_stage_id() {
            return label.to_owned();
        }
        // A result without a file is alone.
        let file = text(row.body, &["record", "digest"]).unwrap_or(row.digest.as_str());
        format!("{file}/{label}")
    }

    /// The digest of what was measured, without who imported it, when and with which map. The ID of a result holds
    /// the digest of the file, the characteristic and the part. The limits are not in it: with others there is another
    /// decision, but no other measurement.
    fn measured(row: &Row<'_>) -> Result<Digest, ResultsError> {
        let value = member(row.body, &["value"]).cloned().unwrap_or(CValue::Null);
        let of = CValue::Obj(BTreeMap::from([
            ("result".to_owned(), CValue::Str(row.id.to_owned())),
            ("value".to_owned(), value),
        ]));
        let bytes = to_canonical_bytes(&of).map_err(|e| ResultsError::Host(e.to_string()))?;
        Ok(fid_project::value_digest(&bytes))
    }

    /// [`Results::digests`] of the rows with the ID and the measurement of `row`. Changes of a rule before that
    /// digest was recorded named what was stored, so that is in it as well.
    fn known_as(&self, row: &Row<'_>) -> Result<Vec<Digest>, ResultsError> {
        let measured = Self::measured(row)?;
        let mut out = vec![measured];
        for other in self.rows_at(&self.by_id, (row.plan, row.id)) {
            if Self::measured(other)? == measured {
                out.push(other.digest);
            }
        }
        Ok(out)
    }

    fn facts(&self, row: &Row<'_>) -> Result<ResultFacts, ResultsError> {
        let (statement, earlier) = self.statements_of(row)?;
        let limits = self
            .number(row, &["as_reported", "lower_limit"])
            .and_then(|lower| Ok((lower, self.number(row, &["as_reported", "upper_limit"])?)));
        Ok(ResultFacts {
            nominal: self.number(row, &["as_reported", "nominal"]).ok().flatten(),
            id: wide(&row.plan, row.id),
            digest: row.digest,
            known_as: self.known_as(row)?,
            part: self.part(row),
            measurement: row.stage.to_string(),
            characteristic: self.characteristic(&wide(&row.plan, row.characteristic))?,
            value: self.number(row, &["value", "text"]).and_then(|v| v.ok_or(ResultsError::NotANumber)),
            quantity: self.quantity(row),
            limits,
            statement,
            earlier,
            uncertainty_reported: text(row.body, &["as_reported", "uncertainty"]).is_some_and(|u| !u.trim().is_empty()),
            missing: Uec0Reason::UMissing,
            basis: Basis::Transcribed { status: text(row.body, &["as_reported", "status"]).map(str::to_owned) },
        })
    }
}

/// The statement with this digest. One that cannot be read is no reason to withhold another. If none is found,
/// it could be that one, so the answer is then its error.
fn find_statement(
    all: impl Iterator<Item = Result<Option<UncertaintyStatement>, ResultsError>>,
    digest: &Digest,
) -> Result<Option<UncertaintyStatement>, ResultsError> {
    let mut unreadable = None;
    for statement in all {
        match statement {
            Ok(Some(statement)) if statement.digest() == *digest => return Ok(Some(statement)),
            Ok(_) => {}
            Err(e) => unreadable = unreadable.or(Some(e)),
        }
    }
    unreadable.map_or(Ok(None), Err)
}

/// The project-wide ID.
fn wide(plan: &Uuid, id: &str) -> String {
    format!("{plan}/{id}")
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
        let mut all = BTreeSet::new();
        for (id, plans) in &self.planned()?.quantities {
            all.extend(plans.keys().map(|p| wide(p, id)));
        }
        for (id, plans) in &self.by_characteristic {
            all.extend(plans.keys().map(|p| wide(p, id)));
        }
        Ok(all.into_iter().collect())
    }

    fn plans(&self) -> Result<Vec<String>, ResultsError> {
        // An implicit stage without data gives way to the first real one, and with it whatever was chosen
        // for its plan.
        let empty = self.tree.adoptable_default();
        let plans: BTreeSet<_> = self.plans.values().filter(|p| Some(**p) != empty).collect();
        Ok(plans.into_iter().map(Uuid::to_string).collect())
    }

    fn characteristic(&self, id: &str) -> Result<Characteristic, ResultsError> {
        // Every long call comes through here once for each characteristic. The adapter turns the
        // refusal into that of the bus.
        if self.ctx.cancel().is_cancelled() {
            return Err(ResultsError::Host("cancelled".to_owned()));
        }
        let place = self.place_characteristic(id)?.ok_or(ResultsError::CharNotFound)?;
        let rows = self.rows_at(&self.by_characteristic, place);
        let quantity = match rows.first() {
            // Only what all its results agree on is a fact of the characteristic.
            Some(first) => self.quantity(first).filter(|q| rows.iter().all(|r| self.quantity(r) == Some(*q))),
            None => self.planned()?.quantities.get(place.1).and_then(|p| p.get(&place.0)).copied().flatten(),
        };
        // Each ID once, in the order of the tree.
        let mut seen = BTreeSet::new();
        let results = rows.iter().filter(|r| seen.insert(r.id)).map(|r| wide(&r.plan, r.id)).collect();
        // In the implicit stage nobody has said for which part a file is. In a plan, several files are
        // several measurements of one part.
        let part_unclear = place.0 == self.tree.default_stage_id() && {
            let files: BTreeSet<_> = rows.iter().map(|r| text(r.body, &["record", "digest"])).collect();
            files.len() > 1 || self.planned()?.twice.contains(place.1)
        };
        // Every file of a plan is for the same part, so all have to give the same limits. A file without a
        // limit that another one has would let a part pass that the other fails. One that cannot be read
        // is not known to be the same.
        let mut limits_differ = false;
        for side in ["lower_limit", "upper_limit"] {
            let mut first = None;
            for row in &rows {
                let limit = self.number(row, &["as_reported", side]).map(|l| l.map(|l| l.decimal));
                limits_differ |= rows.len() > 1 && limit.is_err();
                limits_differ |= limit.is_ok_and(|limit| *first.get_or_insert(limit) != limit);
            }
        }
        Ok(Characteristic {
            id: wide(&place.0, place.1),
            quantity,
            dialect: None,
            results,
            part_unclear,
            limits_differ,
        })
    }

    fn result(&self, id: &str) -> Result<ResultFacts, ResultsError> {
        let results =
            |id: &str| -> Vec<Uuid> { self.by_id.get(id).map(|p| p.keys().copied().collect()).unwrap_or_default() };
        let named = self.place(id, results)?;
        let rows = match named {
            Some(place) => self.rows_at(&self.by_id, place),
            None => {
                let place = self.place_characteristic(id)?.ok_or(ResultsError::ResultNotFound)?;
                self.rows_at(&self.by_characteristic, place)
            }
        };
        if let (Some(_), [only]) = (named, rows.as_slice()) {
            return self.facts(only);
        }
        // A characteristic, or one result ID in several stages: that of the active stage, or none.
        let mut active = rows.iter().filter(|r| r.active);
        match (active.next(), active.next()) {
            (Some(row), None) => self.facts(row),
            (Some(_), Some(_)) => Err(ResultsError::ResultAmbiguous),
            (None, _) if named.is_some() => Err(ResultsError::ResultAmbiguous),
            (None, _) => Err(ResultsError::ResultNotFound),
        }
    }

    fn result_beside(&self, characteristic: &str, other: &ResultFacts) -> Result<ResultFacts, ResultsError> {
        let place = self.find_characteristic(characteristic)?.ok_or(ResultsError::ResultNotFound)?;
        let rows = self.rows_at(&self.by_characteristic, place);
        let mut same = rows.iter().filter(|r| r.stage.to_string() == other.measurement);
        match (same.next(), same.next()) {
            (Some(row), None) => self.facts(row),
            (Some(_), Some(_)) => Err(ResultsError::ResultAmbiguous),
            (None, _) => Err(ResultsError::ResultNotFound),
        }
    }

    fn stored_statement(&self, digest: &Digest) -> Result<Option<UncertaintyStatement>, ResultsError> {
        match self.attached.by_digest(digest) {
            Some(attached) => Ok(Some(attached.clone())),
            None => find_statement(self.rows.iter().map(|row| self.statement(row)), digest),
        }
    }

    fn removed(&self) -> Result<Vec<Removed>, ResultsError> {
        let of = |row: &Row<'_>| {
            Ok(Removed {
                characteristic: wide(&row.plan, row.characteristic),
                id: wide(&row.plan, row.id),
                known_as: vec![Self::measured(row)?, row.digest],
            })
        };
        self.removed.iter().map(of).collect()
    }

    fn same_value_from(&self, result: &ResultFacts) -> Result<Vec<Digest>, ResultsError> {
        let own = self.rows.iter().find(|r| r.digest == result.digest && wide(&r.plan, r.id) == result.id);
        let own = own.ok_or(ResultsError::ResultNotFound)?;
        let of = |r: &Row<'_>| (member(r.body, &["value"]).cloned(), text(r.body, &["part"]).map(str::to_owned));
        let mut files = BTreeSet::new();
        for row in self.rows_at(&self.by_characteristic, (own.plan, own.characteristic)) {
            if row.id != own.id && of(row) == of(own) {
                let broken = || ResultsError::Host("a transcribed result without its import record".to_owned());
                let record = text(row.body, &["record", "digest"]).and_then(|d| Digest::parse(d).ok());
                let record = crate::interop::payload(self.view, &record.ok_or_else(broken)?);
                let record = record.map_err(|_| broken())?;
                files.insert(text(record, &["file_sha256"]).and_then(|d| Digest::parse(d).ok()).ok_or_else(broken)?);
            }
        }
        Ok(files.into_iter().collect())
    }

    fn is_transcribed(&self, _: &str) -> Result<bool, ResultsError> {
        Ok(true)
    }

    fn digests(&self, id: &str) -> Result<Vec<Digest>, ResultsError> {
        let place = split_plan(id).and_then(|(plan, local)| Some((Uuid::parse(plan).ok()?, local)));
        let rows = self.rows_at(&self.by_id, place.ok_or(ResultsError::ResultNotFound)?);
        let mut out = Vec::new();
        for row in rows {
            out.extend([row.digest, Self::measured(row)?]);
        }
        Ok(out)
    }
}

// ------------------------------------------------------------------ errors

fn project_error(e: &ResultsError) -> BusError {
    match e {
        ResultsError::CharNotFound | ResultsError::ResultNotFound => unknown(e),
        ResultsError::ResultAmbiguous | ResultsError::InSeveralPlans { .. } | ResultsError::InOtherPlan { .. } => {
            invalid(e)
        }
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
        UecError::StatementNotFound => unknown(e),
        UecError::Journal(_) | UecError::BadEvent(_) | UecError::Internal(_) => failed(e),
    }
}

fn dec_error(e: &DecError) -> BusError {
    match e {
        DecError::Project(p) => project_error(p),
        DecError::PolicyRefused { reason } => policy(reason, e),
        DecError::BadParams { .. } | DecError::Rule(_) | DecError::ReasonRequired => invalid(e),
        DecError::BindingNotFound | DecError::PlanNotFound => unknown(e),
        DecError::ResultsExist { .. }
        | DecError::RuleUnchanged
        | DecError::NotAProposal
        | DecError::TooManyResults
        | DecError::NotEvaluable { .. }
        | DecError::Mismatch { .. } => not_now(e),
        DecError::Journal(_) | DecError::BadEvent(_) | DecError::Internal(_) => failed(e),
    }
}

/// Every characteristic with a rule, a model or a declared uncertainty of its own that nothing but
/// `ids` still gives a meaning: no other result of its plan has it, and no other QIF plan names it. The
/// plan, the characteristic and one of `ids` that has it.
pub(crate) fn bound_by_one(
    tree: &fid_project::Tree,
    view: &dyn StateView,
    ctx: &HandlerCtx,
    namespace: Uuid,
    ids: &BTreeSet<Uuid>,
) -> Result<Vec<(Uuid, String, Uuid)>, BusError> {
    if !ids.iter().any(|id| tree.element(id).is_some_and(|e| [TRANSCRIBED, "qif.document"].contains(&e.type_id()))) {
        return Ok(Vec::new());
    }
    let mut bound = BTreeSet::new();
    for (_, event) in view.project_events() {
        let binds = [fid_dec::BIND_RULE, fid_dec::CHANGE_RULE, model_bind::BIND_MODEL, DECLARE_UNCERTAINTY];
        if !binds.contains(&event.type_id().as_str()) {
            continue;
        }
        let rows = match member(event.body(), &["bindings"]) {
            Some(CValue::Arr(rows)) => rows.as_slice(),
            _ => &[],
        };
        let all = rows.iter().chain(member(event.body(), &["declared"]));
        bound.extend(all.filter_map(|v| text(v, &["characteristic"])).filter_map(split_plan));
    }
    let results = Transcribed::read(tree, view, ctx, namespace)?;
    let mut have: BTreeMap<(Uuid, &str), BTreeSet<Uuid>> = BTreeMap::new();
    for row in &results.rows {
        have.entry((row.plan, row.characteristic)).or_default().insert(row.element);
    }
    let documents = crate::interop::records::planned(tree, view, &|| ctx.cancel().is_cancelled())?;
    for (document, stage, items) in &documents {
        for (id, _) in items {
            if let Some(plan) = results.plans.get(stage) {
                have.entry((*plan, id)).or_default().insert(*document);
            }
        }
    }
    let mut out = Vec::new();
    for (plan, characteristic) in bound {
        let Ok(plan) = Uuid::parse(plan) else { continue };
        let Some(elements) = have.get(&(plan, characteristic)) else { continue };
        if let Some(one) = elements.first().filter(|_| elements.is_subset(ids)) {
            out.push((plan, characteristic.to_string(), *one));
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------ the committed state

/// Whether an event names a characteristic without its plan, or binds a rule to a plan it does not
/// name. Development versions wrote such events. The ID could mean a characteristic of any part, and
/// passing over the event would loosen a rule without a word. Only the members that hold such an ID are
/// looked at: the inputs of a model can have any name.
fn without_plan(body: &CValue) -> bool {
    let rows = |k: &str| match member(body, &[k]) {
        Some(CValue::Arr(rows)) => rows.as_slice(),
        _ => &[],
    };
    let bare = |v: &CValue| text(v, &["characteristic"]).is_some_and(|id| split_plan(id).is_none());
    let nowhere = |v: &CValue| text(v, &["characteristic"]).or(text(v, &["plan"])).is_none();
    member(body, &["declared"]).is_some_and(bare)
        || rows("bindings").iter().any(|r| bare(r) || nowhere(r))
        || rows("marks").iter().any(bare)
}

/// The canonical bytes of each committed event whose type `wanted` takes.
fn committed(view: &dyn StateView, wanted: fn(&str) -> bool) -> Result<Vec<Vec<u8>>, BusError> {
    let events = view.project_events().iter().filter(|(_, e)| wanted(e.type_id().as_str()));
    events
        .map(|(_, e)| {
            if without_plan(e.body()) {
                return Err(not_now(format!(
                    "written_by_a_development_version: the project has a {} that does not say for which plan it is, \
                     and what it means cannot be told any more; start a new project and declare or bind again",
                    e.type_id().as_str()
                )));
            }
            to_canonical_bytes(e.body()).map_err(failed)
        })
        .collect()
}

/// The transcribed results that somebody gave an uncertainty in this project, one declared for the characteristic or a
/// calculated one attached to the result.
pub(crate) struct Uncertain {
    plans: BTreeMap<Uuid, Uuid>,
    /// With their plan.
    characteristics: BTreeSet<String>,
    /// With their plan, and the stage.
    results: BTreeSet<(String, String)>,
}

impl Uncertain {
    pub(crate) fn read(tree: &fid_project::Tree, view: &dyn StateView) -> Result<Uncertain, BusError> {
        let mut out =
            Uncertain { plans: plans(tree, view)?, characteristics: BTreeSet::new(), results: BTreeSet::new() };
        for (_, event) in view.project_events() {
            let of = |path: &[&str]| text(event.body(), path).map(str::to_owned);
            match event.type_id().as_str() {
                DECLARE_UNCERTAINTY => out.characteristics.extend(of(&["declared", "characteristic"])),
                PROPAGATE_COMMIT => out.results.extend(of(&["result"]).zip(of(&["measurement"]))),
                _ => {}
            }
        }
        Ok(out)
    }

    /// Whether the result `id` of `characteristic` in `stage` is one of them.
    pub(crate) fn has(&self, stage: &Uuid, characteristic: &str, id: &str) -> bool {
        self.plans.get(stage).is_some_and(|plan| {
            self.characteristics.contains(&wide(plan, characteristic))
                || self.results.contains(&(wide(plan, id), stage.to_string()))
        })
    }
}

fn declarations(view: &dyn StateView) -> Result<Declarations, BusError> {
    // Each statement is built again from the values as they were declared.
    let events = committed(view, |kind| kind == DECLARE_UNCERTAINTY)?;
    match fid_unc::uec::replay(&Declarations::default(), catalogue()?, &events) {
        (ReplayOutcome::Identical, out) => Ok(out),
        _ => Err(failed(
            "a stored uncertainty does not follow from its own values: it is damaged, or a development version of the \
             program wrote it in a form that no release has; the project is left as it is",
        )),
    }
}

fn attached(view: &dyn StateView) -> Result<Attached, BusError> {
    let mut out = Attached::default();
    for bytes in committed(view, |kind| kind == PROPAGATE_COMMIT)? {
        let event = match CommitEvent::from_canonical_bytes(&bytes) {
            Ok(event) => event,
            // Only its own result has to do without.
            Err(why) => {
                let body = fid_canon::parse_with_limits(&bytes, bytes.len(), fid_canon::MAX_DEPTH).map_err(failed)?;
                let (Some(result), Some(of)) = (text(&body, &["result"]), text(&body, &["measurement"])) else {
                    return Err(propagate_error(&why));
                };
                out.restore_unreadable(result, of, why.to_string());
                continue;
            }
        };
        // The kernel of this build is known, so its number without the mark was changed by somebody.
        if crate::unreleased::lacks_its_mark(&event.statement) {
            let why = "this unreleased program calculated it, and its mark is missing".to_owned();
            out.restore_unreadable(&event.result, &event.measurement, why);
            continue;
        }
        out.restore(event);
    }
    Ok(out)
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

impl CommitJournal for Pending {
    fn commit(&mut self, event: &CommitEvent) -> Result<(), String> {
        self.0.push((PROPAGATE_COMMIT, event.to_value().map_err(|e| e.to_string())?));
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
    namespace: Uuid,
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
        let results = Transcribed::read(tree.tree(), view, ctx, self.namespace)?;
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
        BindError::ModelNotValid(_) => unknown(e),
        BindError::DigestMismatch => differs(e),
        BindError::BadParams { .. }
        | BindError::InputUnmapped { .. }
        | BindError::InputUnknown { .. }
        | BindError::ValueUsedTwice { .. }
        | BindError::OneSidedMapped { .. }
        | BindError::QuantityMismatch { .. }
        | BindError::OnePlaceOnly { .. }
        | BindError::OutputUnclear { .. } => invalid(e),
        BindError::BindingUnchanged | BindError::NotAProposal => not_now(e),
        BindError::Journal(_) | BindError::BadEvent(_) | BindError::Internal(_) => failed(e),
    }
}

fn new_id() -> Result<String, String> {
    let (ms, bits) = crate::observe::ids().draw_v7().map_err(|e| e.to_string())?;
    uuid_v7(ms, &bits).map(|id| id.to_string()).map_err(|e| e.to_string())
}

/// The model bindings at the head of the call. `models` are the models there and `blobs` their bytes: a
/// model is never removed or replaced, so they hold for every earlier binding.
fn bindings(call: &Call<'_>, models: &ModelStore, blobs: &Documents) -> Result<ModelBindings, BusError> {
    let mut bindings = ModelBindings::default();
    for bytes in committed(call.view, |k| [model_bind::BIND_MODEL, model_bind::ADOPT_MODEL].contains(&k))? {
        if call.ctx.cancel().is_cancelled() {
            // The adapter answers with the refusal of the bus.
            return Err(failed("cancelled"));
        }
        let event = BindingEvent::from_canonical_bytes(&bytes).map_err(failed)?;
        bindings.restore(&event, models, blobs).map_err(failed)?;
    }
    Ok(bindings)
}

/// `unc.bind_model@1` and `unc.adopt_model@1`.
fn binding(call: &Call<'_>, params: &CValue, journal: &mut Pending) -> Result<CValue, BusError> {
    let blobs = Documents::default();
    let models = stored_models(call.view, &blobs)?;
    let mut ctx = BindCtx {
        principal: call.ctx.principal(),
        branch: call.branch,
        results: call.results,
        models: &models,
        blobs: &blobs,
        bindings: &mut bindings(call, &models, &blobs)?,
        new_id: &mut new_id,
        journal,
    };
    model_bind::dispatch(&mut ctx, call.id, params).map_err(|e| bind_error(&e))
}

fn propagate_error(e: &PropagateError) -> BusError {
    match e {
        PropagateError::Project(p) => project_error(p),
        PropagateError::Store(s) => store_error(s),
        PropagateError::Output(b) => bind_error(b),
        PropagateError::Inputs(InputsError::Uncertainty(u)) => uec_error(u),
        PropagateError::Inputs(InputsError::Result { error, .. }) => match project_error(error) {
            // The result of the call is there; one that the model needs is not.
            BusError::NotFound(..) | BusError::Validation(..) => not_now(e),
            other => other,
        },
        PropagateError::PolicyRefused { reason } => policy(reason, e),
        PropagateError::BadParams { .. } => invalid(e),
        PropagateError::ModelMissing { .. }
        | PropagateError::Inputs(_)
        | PropagateError::UnitDiffers { .. }
        | PropagateError::Estimates(_)
        | PropagateError::Engine(_)
        | PropagateError::TrialFailures { .. }
        | PropagateError::NotConverged { .. }
        | PropagateError::NoTrials { .. }
        | PropagateError::Statement(_)
        | PropagateError::AlreadyAttached => not_now(e),
        PropagateError::StaleStatement { .. } => differs(e),
        // The adapter answers a cancelled call with the refusal of the bus.
        PropagateError::Cancelled
        | PropagateError::Journal(_)
        | PropagateError::BadEvent(_)
        | PropagateError::Internal(_) => failed(e),
    }
}

/// The commands of `fid_unc::propagate`.
fn propagation(call: &Call<'_>, params: &CValue, journal: &mut Pending) -> Result<CValue, BusError> {
    let blobs = Documents::default();
    let models = stored_models(call.view, &blobs)?;
    let (kernel, release_manifest) = call.inputs.model_kernel();
    let mut ctx = PropagateCtx {
        principal: call.ctx.principal(),
        results: call.results,
        declarations: &declarations(call.view)?,
        models: &models,
        blobs: &blobs,
        bindings: &bindings(call, &models, &blobs)?,
        kernel,
        release_manifest,
        cancelled: &|| call.ctx.cancel().is_cancelled(),
        branch: call.branch,
        journal,
    };
    propagate::dispatch(&mut ctx, call.id, params).map_err(|e| propagate_error(&e))
}

fn decision(call: &Call<'_>, params: &CValue, journal: &mut Pending) -> Result<CValue, BusError> {
    // The ID is in the event, so a replay does not draw it again.
    let mut new_id = new_id;
    let blobs = Documents::default();
    let models = stored_models(call.view, &blobs)?;
    let bindings = bindings(call, &models, &blobs)?;
    let mut ctx = DecCtx {
        model_connected: &|characteristic, model, binding| bindings.connects(&models, characteristic, model, binding),
        was_place: &|characteristic| bindings.was_place(characteristic),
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
            namespace: parts.namespace,
            run,
        };
        set.register(def, Box::new(adapter))?;
    }
    Ok(())
}

/// The three commands of `fid_unc::uec`, the two of `fid_unc::model_bind` and the six of `fid_unc::propagate`.
pub(crate) fn uncertainties(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    wire(set, parts, model_bind::command_defs(), binding)?;
    wire(set, parts, propagate::command_defs(), propagation)?;
    wire(set, parts, fid_unc::uec::command_defs(), uncertainty)
}

/// `fid-dec`: the seven decision commands.
pub(crate) fn register(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    wire(set, parts, fid_dec::command_defs(), decision)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::{find_statement, without_plan, ResultsError, UncertaintyStatement};

    /// Development versions wrote events without a plan. Passing over one would loosen a rule silently, so
    /// every command that needs them says what is wrong.
    #[test]
    fn events_without_a_plan_are_not_passed_over() {
        let v = |t: &str| fid_canon::parse(t.as_bytes()).unwrap();
        let id = "0190a1b2-c3d4-7e5f-8a6b-1c2d3e4f5a6b";
        for old in [
            r#"{"bindings":[{"binding":"b","characteristic":"C01"}],"command":"decide.bind_rule@1"}"#,
            r#"{"bindings":[{"binding":"b"}],"command":"decide.bind_rule@1"}"#,
            r#"{"command":"unc.declare_uncertainty@1","declared":{"characteristic":"C01"}}"#,
            r#"{"marks":[{"characteristic":"C01","old_rule":null,"result":"r"}]}"#,
        ] {
            assert!(without_plan(&v(old)), "{old}");
        }
        for new in [
            format!(r#"{{"bindings":[{{"binding":"b","characteristic":"{id}/C01"}}]}}"#),
            format!(r#"{{"bindings":[{{"binding":"b","plan":"{id}"}}]}}"#),
            r#"{"binding":"b","by":"me","command":"decide.adopt_rule@1"}"#.to_owned(),
            // The inputs of a model can have any name.
            format!(
                r#"{{"bindings":[{{"binding":"b","characteristic":"{id}/C01"}}],"map":{{"binding":"model","characteristic":"value"}}}}"#
            ),
        ] {
            assert!(!without_plan(&v(&new)), "{new}");
        }
    }

    /// A statement that cannot be read hides no other one, and what is not found next to it is not said to be
    /// missing.
    #[test]
    fn a_damaged_statement_does_not_hide_another() {
        let stored = |name: &str| {
            let file = format!("{}/../../fixtures/unc/stmt/valid/{name}", env!("CARGO_MANIFEST_DIR"));
            UncertaintyStatement::parse_canonical(std::fs::read(file).unwrap().trim_ascii_end()).unwrap()
        };
        let (one, two) = (stored("uec1_declared.json"), stored("uec2_lpu.json"));
        let damaged = || Err(ResultsError::Host("damaged".to_owned()));
        for all in [vec![damaged(), Ok(None), Ok(Some(two.clone()))], vec![Ok(Some(two.clone())), damaged()]] {
            assert_eq!(find_statement(all.clone().into_iter(), &two.digest()), Ok(Some(two.clone())));
            assert_eq!(find_statement(all.into_iter(), &one.digest()), damaged());
        }
        assert_eq!(find_statement([Ok(Some(two))].into_iter(), &one.digest()), Ok(None));
    }
}
