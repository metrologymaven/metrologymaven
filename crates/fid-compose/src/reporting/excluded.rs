//! The results that somebody chose to leave out of the reports (`fid_report::excl`, node `RPT.MODEL.EXCL`): which ones
//! they are at a head, the three commands about them, and what a report says of them.
//!
//! A report takes the results in [`Choice::ids`] out of its data and gets back here what has to be said of them:
//! [`Choice::sentences`] before its results, [`Choice::counts`] and [`Choice::table`] as tables, which are all that CSV
//! and XLSX have. Both come after the template, so none can take them away.

use super::data::{result_in, Imported, Place};
use super::{entry_time, text};
use crate::interop::{bad, fields, payload, Fields, Reply, TreeSnapshot};
use crate::ProjectParts;
use fid_bus::error::{BusError, Detail, InternalReason, PreconditionReason};
use fid_bus::handler::{
    Event, EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, HandlerSet, StateView, ValidParams,
};
use fid_canon::CValue::{self, Arr, Bool, Null, Str};
use fid_project::{Tree, Uuid};
use fid_report::excl::{self, Actor, Excluded, Named, EXCLUDE, INCLUDE, LIST, MAX_RESULTS, NO_REASON};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use unicode_normalization::UnicodeNormalization;

/// The only kind so far: a result from the file of another program.
const KIND: &str = "imported_result";
const TYPE: &str = "results.transcribed_result";
/// Most results that a refusal lists for a name that fits several.
const LISTED: usize = 10;

/// A value of a result in one stage that is there.
pub(super) struct Shown {
    pub stage: Uuid,
    pub label: String,
    pub value: Imported,
}

pub(super) struct LeftOut {
    pub what: Excluded<Digest>,
    pub at: Option<String>,
    /// Empty if the result is gone.
    pub shown: Vec<Shown>,
}

/// What is left out at a head.
pub(super) struct Choice {
    pub all: Vec<LeftOut>,
    /// How many results the project has, these among them.
    results: usize,
    several_stages: bool,
}

/// The values of `element` in the stages that are there, or none of a result whose own ID is another than `own`.
fn values(tree: &Tree, view: &dyn StateView, id: &Uuid, own: Option<&str>) -> Result<Vec<Shown>, BusError> {
    let Some(element) = tree.element(id).filter(|e| e.type_id() == TYPE) else { return Ok(vec![]) };
    let live = tree.live_stages();
    let mut shown = Vec::new();
    for (stage, slot) in element.slots().iter().filter(|(stage, _)| live.contains(stage)) {
        let Some(digest) = slot.digest else { continue };
        let result = fields(payload(view, &digest)?)?;
        if own.is_some_and(|own| text(result, "id").ok() != Some(own)) {
            continue;
        }
        let label = tree.stage(stage).map_or("Default stage", |s| s.label().as_untrusted_str()).to_owned();
        shown.push(Shown { stage: *stage, label, value: result_in(result, *stage)? });
    }
    Ok(shown)
}

/// The results of the project, by the elements that hold them.
fn results(tree: &Tree) -> impl Iterator<Item = (&Uuid, &str)> {
    let live: BTreeSet<Uuid> = tree.live_stages().iter().copied().collect();
    tree.tree_order().iter().filter_map(move |id| {
        let element = tree.element(id).filter(|e| e.type_id() == TYPE)?;
        let there = element.slots().iter().any(|(stage, slot)| slot.digest.is_some() && live.contains(stage));
        there.then(|| (id, element.name().as_untrusted_str()))
    })
}

fn chosen(view: &dyn StateView) -> Result<Vec<Excluded<Digest>>, BusError> {
    let events = view
        .project_events()
        .iter()
        .map(|(entry, event)| (Digest::from_bytes(entry.0), event.type_id().as_str(), event.body()));
    excl::fold(events).map_err(|e| BusError::Internal(InternalReason::InvariantViolated, Detail::new(&e.to_string())))
}

/// The results that no report shows at the head of `view`, for whoever tells how many of them it writes.
pub(crate) fn ids(view: &dyn StateView, tree: &Tree) -> Result<BTreeSet<Uuid>, BusError> {
    let mut ids = BTreeSet::new();
    for one in chosen(view)? {
        if !values(tree, view, &one.named.id, Some(&one.named.own))?.is_empty() {
            ids.insert(one.named.id);
        }
    }
    Ok(ids)
}

pub(super) fn read(
    view: &dyn StateView,
    tree: &Tree,
    scan: Option<&Arc<crate::scan::Host>>,
) -> Result<Choice, BusError> {
    let mut times: BTreeMap<Digest, Option<String>> = BTreeMap::new();
    let mut all = Vec::new();
    for what in chosen(view)? {
        let at = match times.get(&what.entry) {
            Some(at) => at.clone(),
            None => {
                let at = scan.map(|host| entry_time(host.store(), &what.entry)).transpose()?.flatten();
                times.insert(what.entry, at.clone());
                at
            }
        };
        let shown = values(tree, view, &what.named.id, Some(&what.named.own))?;
        all.push(LeftOut { what, at, shown });
    }
    Ok(Choice { all, results: results(tree).count(), several_stages: tree.live_stages().len() > 1 })
}

impl LeftOut {
    fn has(&self, place: impl Fn(Place) -> bool) -> bool {
        self.shown.iter().any(|shown| place(shown.value.place))
    }

    fn outside(&self) -> bool {
        self.has(|place| matches!(place, Place::Above | Place::Below))
    }

    fn not_compared(&self) -> bool {
        !self.outside() && self.has(|place| place != Place::Inside)
    }

    fn to_value(&self) -> CValue {
        let words: BTreeSet<&str> = self.shown.iter().map(|s| s.value.place.words()).collect();
        let outcome = words.into_iter().collect::<Vec<_>>().join("; ");
        let shown = |text: String| if self.shown.is_empty() { Null } else { Str(text) };
        super::obj([
            ("at", self.at.clone().map_or(Null, Str)),
            ("by", Str(self.what.by.words())),
            ("gone", Bool(self.shown.is_empty())),
            ("id", Str(self.what.named.id.to_string())),
            ("kind", Str(KIND.to_owned())),
            ("name", Str(self.what.named.name.clone())),
            ("outcome", shown(outcome)),
            ("reason", self.what.reason.clone().map_or(Null, Str)),
            ("stages", Arr(self.shown.iter().map(|s| Str(s.label.clone())).collect())),
        ])
    }
}

/// `1 result`, `3 results`.
fn how_many(n: usize) -> String {
    if n == 1 {
        "1 result".to_owned()
    } else {
        format!("{n} results")
    }
}

impl Choice {
    /// Those that the project still has.
    fn there(&self) -> impl Iterator<Item = &LeftOut> {
        self.all.iter().filter(|one| !one.shown.is_empty())
    }

    pub(super) fn ids(&self) -> BTreeSet<Uuid> {
        self.there().map(|one| one.what.named.id).collect()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.there().next().is_none()
    }

    /// Whether `stage`, or any stage, has a value that is left out.
    pub(super) fn in_stage(&self, stage: Option<&Uuid>) -> usize {
        self.there().filter(|one| stage.is_none_or(|id| one.shown.iter().any(|s| s.stage == *id))).count()
    }

    fn numbers(&self) -> (usize, usize, usize) {
        let count = |test: fn(&LeftOut) -> bool| self.there().filter(|one| test(one)).count();
        (count(|_| true), count(LeftOut::outside), count(LeftOut::not_compared))
    }

    /// What a reader has to know before any result. `shown` is how many values the report shows, `run` the stage of the
    /// run that it is about.
    pub(super) fn sentences(&self, shown: usize, run: Option<&Uuid>) -> Vec<String> {
        let (n, outside, not_compared) = self.numbers();
        if n == 0 {
            return vec![];
        }
        let is = if n == 1 { "is" } else { "are" };
        let mut line = if n == self.results {
            match n {
                1 => "The only result of this project is left out of this report".to_owned(),
                n => format!("All {n} results of this project are left out of this report"),
            }
        } else {
            format!("{} of this project {is} not in this report", how_many(n))
        };
        let limits = |k: usize| if k == 1 { "its limits" } else { "their limits" };
        let mut parts = Vec::new();
        if outside > 0 {
            parts.push(format!("{outside} of them outside {}", limits(outside)));
        }
        if not_compared > 0 {
            parts.push(format!("{not_compared} of them not compared with limits"));
        }
        if n == 1 {
            // Of one there is no `1 of them`.
            line.push_str(match (outside, not_compared) {
                (0, 0) => "",
                (0, _) => ". It is not compared with limits",
                _ => ". It is outside its limits",
            });
        } else if !parts.is_empty() {
            line = format!("{line}, {}", parts.join(" and "));
        }
        let mut lines = vec![format!("{line}. They are named at the end.")];
        if n == 1 {
            lines = vec![format!("{line}. It is named at the end.")];
        }
        let own = run.map_or(0, |stage| self.in_stage(Some(stage)));
        if own > 0 && shown == 0 {
            lines.push(match own {
                1 => "The only result of this run is left out of this report.".to_owned(),
                own => format!("All {own} results of this run are left out of this report."),
            });
        }
        lines
    }

    /// The numbers of the first sentence as a table.
    pub(super) fn counts(&self) -> ([&'static str; 3], Vec<usize>) {
        let (n, outside, not_compared) = self.numbers();
        (
            ["Results left out of this report", "Outside their limits", "Not compared with limits"],
            vec![n, outside, not_compared],
        )
    }

    /// Every one of them: name, stage where the project has several, value, limits, outcome, reason, actor and time.
    pub(super) fn table(&self, time: impl Fn(&str) -> String) -> (Vec<&'static str>, Vec<Row>) {
        let mut header = vec!["Result"];
        header.extend(self.several_stages.then_some("Stage"));
        header.extend(["Value", "Limits", "Compared with the limits", "Reason", "Left out by", "Time"]);
        let mut rows = Vec::new();
        for one in self.there() {
            for shown in &one.shown {
                let value = &shown.value;
                rows.push(Row {
                    name: value.name.clone(),
                    stage: self.several_stages.then(|| shown.label.clone()),
                    value: value.value.clone(),
                    limits: if value.limits.is_empty() { "none".to_owned() } else { value.limits.clone() },
                    outcome: value.place.words(),
                    reason: one.what.reason.clone().unwrap_or_else(|| NO_REASON.to_owned()),
                    by: one.what.by.words(),
                    at: one.at.as_deref().map_or_else(|| "not known".to_owned(), &time),
                });
            }
        }
        (header, rows)
    }
}

/// A row of [`Choice::table`].
pub(super) struct Row {
    pub name: String,
    pub stage: Option<String>,
    pub value: String,
    pub limits: String,
    pub outcome: &'static str,
    pub reason: String,
    pub by: String,
    pub at: String,
}

struct Commands {
    id: String,
    tree: Option<TreeSnapshot>,
    scan: Option<Arc<crate::scan::Host>>,
}

fn refuse(what: &str) -> BusError {
    BusError::Precondition(PreconditionReason::False, Detail::new(what))
}

/// The results that `args` names, each once and in its order.
fn named(
    args: &Fields,
    tree: &Tree,
    view: &dyn StateView,
    choice: &Choice,
    include: bool,
) -> Result<Vec<Uuid>, BusError> {
    let Some(Arr(given)) = args.get("results") else { return Err(bad("results")) };
    if given.len() > MAX_RESULTS {
        return Err(bad(format!("report.too_many_results: {} results are named; at most {MAX_RESULTS}", given.len())));
    }
    let out: BTreeMap<Uuid, &LeftOut> = choice.all.iter().map(|one| (one.what.named.id, one)).collect();
    let mut by_name: BTreeMap<&str, Vec<Uuid>> = BTreeMap::new();
    let mut known = BTreeSet::new();
    for (id, name) in results(tree) {
        by_name.entry(name).or_default().push(*id);
        known.insert(*id);
    }
    if include {
        // One that is gone keeps the name that it had.
        for one in choice.all.iter().filter(|one| one.shown.is_empty()) {
            by_name.entry(&one.what.named.name).or_default().push(one.what.named.id);
        }
    }
    let (mut ids, mut unknown, mut wrong) = (Vec::new(), Vec::new(), Vec::new());
    for one in given {
        let Str(one) = one else { return Err(bad("results")) };
        let id = match Uuid::parse(one.trim()) {
            Ok(id) => id,
            Err(_) => {
                let name: String = one.trim().nfc().collect();
                let fits = by_name.get(name.as_str()).cloned().unwrap_or_default();
                match fits[..] {
                    [id] => id,
                    [] => {
                        unknown.push(one.as_str());
                        continue;
                    }
                    _ => return Err(refuse(&several(one, &fits, tree, view)?)),
                }
            }
        };
        let left_out = out.get(&id);
        if !known.contains(&id) && !(include && left_out.is_some()) {
            unknown.push(one.as_str());
        } else if left_out.is_some() != include {
            wrong.push(one.as_str());
        } else if !ids.contains(&id) {
            ids.push(id);
        }
    }
    let list = |names: &[&str]| {
        let shown: Vec<String> = names.iter().take(LISTED).map(|name| format!("{name:?}")).collect();
        match names.len().saturating_sub(LISTED) {
            0 => shown.join(", "),
            more => format!("{} and {more} more", shown.join(", ")),
        }
    };
    if !unknown.is_empty() {
        return Err(refuse(&format!(
            "report.result_unknown: this project has no result {}. `fid project list-elements` shows the names and IDs",
            list(&unknown)
        )));
    }
    if !wrong.is_empty() {
        let (code, what) = if include {
            ("report.not_excluded", "in the reports, because nobody left it out")
        } else {
            ("report.already_excluded", "left out already")
        };
        return Err(refuse(&format!("{code}: {what}: {}", list(&wrong))));
    }
    Ok(ids)
}

/// What tells the results of one name apart.
fn several(name: &str, fits: &[Uuid], tree: &Tree, view: &dyn StateView) -> Result<String, BusError> {
    let mut lines = Vec::new();
    for id in fits.iter().take(LISTED) {
        let mut shown = Vec::new();
        for one in values(tree, view, id, None)? {
            let part = one.value.part.map(|part| format!(", part {part}")).unwrap_or_default();
            let at = one.value.measured.map(|at| format!(", measured {at}")).unwrap_or_default();
            shown.push(format!("{}{part}, {}{at}", one.value.value, one.label));
        }
        lines.push(format!("{id} ({})", shown.join("; ")));
    }
    let more = match fits.len().saturating_sub(LISTED) {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    Ok(format!(
        "report.result_ambiguous: {} results have the name {name:?}. Give the ID of the one that you mean: {}{more}",
        fits.len(),
        lines.join(", ")
    ))
}

fn actor(ctx: &HandlerCtx) -> Actor {
    let of = |r: &fid_bus::principal::PrincipalRef| Actor {
        kind: r.kind.as_str().to_owned(),
        id: r.id.as_str().to_owned(),
        on_behalf_of: None,
    };
    let principal = ctx.principal();
    if let Some(client) = principal.client_id() {
        // The session of an assistant runs in the account of whoever started it.
        let account =
            Actor { kind: excl::ACCOUNT.to_owned(), id: principal.id().as_str().to_owned(), on_behalf_of: None };
        let whom = principal.on_behalf_of().map_or(account, of);
        let kind = principal.kind().as_str().to_owned();
        return Actor { kind, id: client.as_str().to_owned(), on_behalf_of: Some(Box::new(whom)) };
    }
    Actor { on_behalf_of: principal.on_behalf_of().map(|whom| Box::new(of(whom))), ..of(&principal.reference()) }
}

impl Commands {
    fn execute(&self, view: &dyn StateView, ctx: &HandlerCtx, args: &Fields) -> Reply {
        let state = self.tree.as_ref().ok_or_else(|| bad("no project tree"))?(view)?;
        let tree = state.tree();
        let choice = read(view, tree, self.scan.as_ref())?;
        let number = super::number;
        if self.id == LIST {
            let after = match args.get("after") {
                Some(Str(id)) => {
                    let at = choice.all.iter().position(|one| one.what.named.id.to_string() == *id);
                    at.ok_or_else(|| refuse("report.result_unknown: `after` is not on the list"))? + 1
                }
                _ => 0,
            };
            let page = choice.all.get(after..).unwrap_or_default();
            let shown = page.get(..MAX_RESULTS.min(page.len())).unwrap_or_default();
            let last = shown.last().filter(|_| shown.len() < page.len());
            return Ok(HandlerOutcome::with_result(
                vec![],
                Some(super::obj([
                    ("next", last.map_or(Null, |one| Str(one.what.named.id.to_string()))),
                    ("results", Arr(shown.iter().map(LeftOut::to_value).collect())),
                    ("total", number(choice.all.len())),
                ])),
            ));
        }
        let include = self.id == INCLUDE;
        let ids = named(args, tree, view, &choice, include)?;
        let by = actor(ctx);
        if include {
            let name = |id: &Uuid| {
                let one = choice.all.iter().find(|one| one.what.named.id == *id);
                one.map(|one| one.what.named.name.clone()).unwrap_or_default()
            };
            let back = ids.iter().map(|id| super::obj([("id", Str(id.to_string())), ("name", Str(name(id)))]));
            let result = super::obj([
                ("included", Arr(back.collect())),
                ("total", number(choice.all.len().saturating_sub(ids.len()))),
            ]);
            let event = Event::new(EventType::new(INCLUDE)?, excl::include_body(&ids, &by));
            return Ok(HandlerOutcome::with_result(vec![event], Some(result)));
        }
        let reason = match args.get("reason") {
            Some(Str(text)) => excl::reason(Some(text)).map_err(bad)?,
            _ => None,
        };
        let (mut events, mut excluded) = (Vec::new(), Vec::new());
        for id in &ids {
            let shown = values(tree, view, id, None)?;
            let element = tree.element(id).ok_or_else(|| bad("results"))?;
            let digest = element.slots().values().find_map(|slot| slot.digest).ok_or_else(|| bad("results"))?;
            let own = text(fields(payload(view, &digest)?)?, "id")?.to_owned();
            let named = Named { id: *id, own, name: element.name().as_untrusted_str().to_owned() };
            events.push(named.clone());
            let what =
                Excluded { named, reason: reason.clone(), by: by.clone(), entry: Digest::from_bytes(view.head().0) };
            excluded.push(LeftOut { what, at: None, shown }.to_value());
        }
        let result =
            super::obj([("excluded", Arr(excluded)), ("total", number(choice.all.len().saturating_add(ids.len())))]);
        let event = Event::new(EventType::new(EXCLUDE)?, excl::exclude_body(&events, reason.as_deref(), &by));
        Ok(HandlerOutcome::with_result(vec![event], Some(result)))
    }
}

impl Handler for Commands {
    fn run(&self, _: &dyn StateView, _: &ValidParams, _: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        Err(HandlerError::Refused(bad("the choice of results requires the extended bus")))
    }

    fn run_extended(
        &self,
        view: &dyn StateView,
        params: &ValidParams,
        ctx: &HandlerCtx,
        _: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        self.execute(view, ctx, fields(params.value())?).map_err(HandlerError::Refused)
    }
}

pub(crate) fn register(set: &mut HandlerSet, parts: &ProjectParts) -> Result<(), BusError> {
    let defs = excl::command_defs()
        .map_err(|e| BusError::Internal(InternalReason::InvariantViolated, Detail::new(&e.to_string())))?;
    for def in defs {
        let id = format!("{}@{}", def.id, def.major);
        set.register(def, Box::new(Commands { id, tree: parts.tree.clone(), scan: parts.scan.clone() }))?;
    }
    Ok(())
}
