//! The results of a project as a table (`gdt.list_results@1`) and as rows of the catalog
//! (`RPT.CATALOG.STORE.INDEX`).
//!
//! A check commits its result in its own journal entry, under the name of its command: the bus takes
//! no event that a command does not declare, and `GDT.CHAR.RECORD` leaves the commit to the command
//! that evaluates. The context of that entry holds the finished record ([`list::uncommitted`]), the ID
//! of the result, and where it belongs ([`Placement`]). Both readers here take the record from there,
//! so there is one form of a result and none of its fields is worked out again.

use super::history::times;
use super::state::{is_check, piece_of, unwrap, who_did, State};
use super::{accepted_by, asked, failed, for_piece, lines, names_of, obj, refuse, text, text_of, Call, Reply};
use fid_bus::error::BusError;
use fid_bus::handler::StateView;
use fid_canon::CValue;
use fid_catalog::{
    CatalogEntryRow, CatalogText, DecisionOutcome, EntryStatus, EntryValue, EvaluationBasis, EvidenceLabels,
    Interpretation, RecordStatus, UecClass,
};
use fid_gdt::chars::dprof::store::parse_principal;
use fid_gdt::chars::dprof::{Branch, CharId};
use fid_gdt::chars::record::decided::{decide_row, Decision, RECORD_DECISION_COMMAND};
use fid_gdt::chars::record::list::{self, NOT_KNOWN};
use fid_gdt::decide::{self, Tolerance};
use fid_gdt::evidence::{JUDGED_ON, STATED_BY};
use fid_gdt::rules::ACCEPTED_BY;
use fid_inbox::EntrySource;
use fid_num::kdec::Decimal;
use fid_project::{Container, ContainerKind, Hierarchy, Uuid};
use fid_project_cmd::BusView;
use fid_run::play::results::Checked;
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};

const TRANSCRIBED: &str = "results.transcribed_result";
/// The member with the name of a stage.
pub(super) const STAGE_LABEL: &str = "stage_label";

/// The name of the stage with this ID. The implicit stage of a project has none.
pub(super) fn stage_label(view: &dyn StateView, stage: &str) -> CValue {
    let bus = BusView(view);
    let found = Uuid::parse(stage).ok().and_then(|id| fid_project::ContainerView::entity(&bus, &id));
    let label = found.filter(|(kind, _)| *kind == fid_project::STAGE_KIND).and_then(|(_, body)| text_of(body, "label"));
    label.map_or(CValue::Null, text)
}

/// Where a result belongs.
pub(super) struct Placement {
    pub stage: Uuid,
    plan: Uuid,
    /// The part and its revision. They are known only when the stage that the measured elements are in
    /// belongs to the run. Before a project has such a stage, nobody has said what its elements were
    /// measured on, and the part of the plan would be a guess.
    part: Option<(Uuid, Uuid)>,
}

impl Placement {
    pub fn new(view: &dyn StateView, run: &fid_project::Run, stage: Uuid, of_run: bool) -> Result<Placement, BusError> {
        let mut part = None;
        if of_run {
            let bus = BusView(view);
            let found = Hierarchy::new(&bus).expect(&run.revision, ContainerKind::Revision, "revision");
            let Ok(Container::Revision(revision)) = found else { return Err(failed("run", "no revision")) };
            part = Some((revision.part, run.revision));
        }
        Ok(Placement { stage, plan: run.plan, part })
    }

    /// Whether the stage is one of the run, and so one of its pieces.
    pub fn of_run(&self) -> bool {
        self.part.is_some()
    }

    /// The part as people read it.
    pub fn part(&self) -> String {
        self.part.map_or_else(|| NOT_KNOWN.to_owned(), |(part, _)| part.to_string())
    }

    /// The context of the journal entry of a check: `members`, and where its result belongs.
    pub fn context<const N: usize>(&self, members: [(&str, CValue); N]) -> CValue {
        let known = |x: Option<Uuid>| x.map_or(CValue::Null, |x| text(&x.to_string()));
        let place = obj([
            ("part", known(self.part.map(|p| p.0))),
            ("plan", text(&self.plan.to_string())),
            ("revision", known(self.part.map(|p| p.1))),
            ("stage", text(&self.stage.to_string())),
        ]);
        placed(place, members)
    }
}

fn at<'a>(v: &'a CValue, path: &[&str]) -> Option<&'a CValue> {
    path.iter().try_fold(v, |v, k| if let CValue::Obj(o) = v { o.get(*k) } else { None })
}

fn str_at<'a>(v: &'a CValue, path: &[&str]) -> Option<&'a str> {
    match at(v, path)? {
        CValue::Str(s) => Some(s),
        _ => None,
    }
}

/// The text at `path`, or `None` where it is null. A member that is missing is a fault.
fn optional<'a>(v: &'a CValue, path: &[&str]) -> Option<Option<&'a str>> {
    match at(v, path)? {
        CValue::Null => Some(None),
        CValue::Str(s) => Some(Some(s)),
        _ => None,
    }
}

/// The ID of the result that the check in this journal entry replaces. Before each piece had results of its
/// own it could be that of another piece, which counts all the same.
pub(crate) fn replaced(body: &CValue) -> Option<&str> {
    str_at(unwrap(body).ok()?.1, &["replaces"])
}

/// Whether the entry of a check holds its record. The first checks did not write it; they are read
/// with `gdt.get_result@1` only.
pub(crate) fn has_record(body: &CValue) -> bool {
    unwrap(body).is_ok_and(|(_, context)| at(context, &["record"]).is_some())
}

/// The record in the entry of a check and its digest, or `None` for one of the first checks.
pub(super) fn stored_record(body: &CValue, entry: Digest) -> Option<(CValue, Digest)> {
    list::committed(at(unwrap(body).ok()?.1, &["record"])?, entry)
}

/// Whether an event is a recorded decision.
pub(crate) fn is_decision(kind: &str) -> bool {
    kind == RECORD_DECISION_COMMAND
}

/// The digest of the result that the decision in this entry is about.
pub(crate) fn decided_on(body: &CValue, entry: Digest) -> Option<Digest> {
    Some(decision(body, entry)?.result)
}

fn decision(body: &CValue, entry: Digest) -> Option<Decision> {
    let (record, context) = unwrap(body).ok()?;
    let by = text_of(record, "principal").and_then(parse_principal)?;
    Decision::read(record, entry, &who_did(context, by))
}

/// The decisions of the project in the order they were made.
pub(super) fn decisions(view: &dyn StateView) -> Result<Vec<Decision>, BusError> {
    let mut out = Vec::new();
    for (hash, event) in view.project_events() {
        if is_decision(event.type_id().as_str()) {
            let decision = decision(event.body(), Digest::from_bytes(hash.0));
            out.push(decision.ok_or_else(|| failed("event", "a decision that cannot be read"))?);
        }
    }
    Ok(out)
}

/// The catalog row of the check in one journal entry and the digest of its record, or `None` if the
/// entry is not sound.
///
/// The catalog holds no value without an uncertainty statement (`UNC.UEC.CLASS`), so the row of such a
/// result has none. The list has it. A part that is not known is `unknown`, as for imported results.
pub(crate) fn catalog_row(
    project_id: Uuid,
    body: &CValue,
    entry: Digest,
    seq: u64,
    utc: &str,
) -> Option<(CatalogEntryRow, Digest)> {
    let (_, context) = unwrap(body).ok()?;
    let (record, digest) = list::committed(at(context, &["record"])?, entry)?;
    let get = |v, path: &[&str]| str_at(v, path).map(CatalogText::new);
    let maybe = |v, path: &[&str]| Some(optional(v, path)?.map(CatalogText::new));
    let flag = |k: &str| match at(&record, &["uncertainty", k])? {
        CValue::Bool(b) => Some(*b),
        _ => None,
    };
    let uec_class = UecClass::parse(str_at(&record, &["uncertainty", "class"])?)?;
    let value = if uec_class == UecClass::Uec0 {
        None
    } else {
        let (si, unit) = list::value_of(&record)?;
        let CValue::Obj(shown) = decide::readable(si, unit) else { return None };
        let (unit, CValue::Num(x)) = shown.first_key_value()? else { return None };
        let unit = if unit == "number" { "1" } else { unit };
        Some(EntryValue { literal: CatalogText::new(&x.to_string()), unit: CatalogText::new(unit), si })
    };
    let row = CatalogEntryRow {
        project_id,
        record_id: get(context, &["id"])?,
        part: maybe(context, &["part"])?.unwrap_or_else(|| CatalogText::new("unknown")),
        revision: maybe(context, &["revision"])?,
        plan: get(context, &["plan"])?,
        run: get(&record, &["run"])?,
        stage: get(context, &["stage"])?,
        characteristic: get(&record, &["characteristic"])?,
        timestamp: CatalogText::new(utc),
        value,
        decision_outcome: DecisionOutcome::parse(str_at(&record, &["decision", "outcome"])?)?,
        rule_id: maybe(&record, &["decision", "rule"])?,
        evaluation_basis: EvaluationBasis::parse(str_at(&record, &["evaluation_basis"])?)?,
        uec_class,
        labels: EvidenceLabels {
            claimed: flag("claimed")?,
            declared_input: flag("declared_input")?,
            uncharacterized_input: flag("uncharacterized_input")?,
        },
        interpretation: Interpretation::parse(str_at(&record, &["interpretation"])?)?,
        record_status: RecordStatus::Active,
        journal_seq: seq,
        journal_entry_hash: entry,
        entry_status: EntryStatus::Ok,
    };
    Some((row, digest))
}

/// Which results count no longer, as the catalog reads it.
#[derive(Default)]
struct Ended {
    voided: BTreeSet<String>,
    superseded: BTreeSet<String>,
}

impl Ended {
    fn read(view: &dyn StateView) -> Ended {
        let mut out = Ended::default();
        for (_, event) in view.project_events() {
            let body = event.body();
            match event.type_id().as_str() {
                "RecordVoided" => out.voided.extend(text_of(body, "record_id").map(str::to_owned)),
                "RecordSuperseded" => {
                    let ids = ["old", "record_id", "target"].iter().filter_map(|k| text_of(body, k));
                    out.superseded.extend(ids.map(str::to_owned));
                }
                _ => {}
            }
        }
        out
    }

    fn status(&self, id: &str, digest: &Digest) -> &'static str {
        if self.superseded.contains(id) || self.superseded.contains(digest.as_str()) {
            "superseded"
        } else if self.voided.contains(id) {
            "voided"
        } else {
            "active"
        }
    }
}

/// One result of the project.
#[derive(Debug, Clone)]
pub struct ProjectResult {
    /// The ID of the result.
    pub id: String,
    /// The plan and the run it belongs to. A result from a file has no plan here.
    pub plan: Option<String>,
    pub run: Option<String>,
    /// The stage that the measured elements are in, and its name. Each stage is a piece with results of its own.
    pub stage: String,
    pub stage_label: Option<String>,
    /// The whole stored document: a ResultRecord as `gdt.get_result@1` gives it, or a transcription.
    pub record: CValue,
    /// Its digest.
    pub digest: Digest,
    /// The journal entry that has it. For an imported result, which came with others, its digest.
    pub(crate) entry: Digest,
    /// Who stated that all points of the check are from one setup: `person`, `script`, `agent`, or nobody.
    pub one_setup_stated_by: Option<String>,
    /// Who accepted the evaluation rules for the project, in words. That is no review of the rules.
    pub rules_accepted_by: Option<String>,
    /// What a material condition added to the tolerance, in metres. `limits` does not have it.
    pub bonus: Option<f64>,
    /// The nominal value and the limits of the characteristic as it was when the check ran, in the SI
    /// unit that they name. The numbers of a file stay text, in `row`.
    pub nominal: Option<(Decimal, &'static str)>,
    pub limits: Option<Tolerance>,
    /// Whether something that the result depends on was changed after the check: the characteristic
    /// (its tolerance too), its datums or the rules.
    pub changed: bool,
    /// `active`, `voided` or `superseded`.
    pub status: &'static str,
    /// Every recorded decision on this characteristic for this piece in this run, on whichever result, in the
    /// order they were made.
    pub decisions: Vec<Decision>,
    /// The place in `decisions` of the one that counts for this result. Without one nothing is decided.
    pub in_force: Option<usize>,
    /// The row of `gdt.list_results@1`, which says all of this in the units that people read.
    pub row: CValue,
}

impl ProjectResult {
    fn end(&mut self, status: &'static str) {
        self.status = status;
        self.row = placed(std::mem::replace(&mut self.row, CValue::Null), [("status", text(status))]);
        list::mark(&mut self.row);
    }

    /// Names the result for the next page: the ID and the stage, because one import can be in several.
    fn token(&self) -> String {
        format!("{}.{}", self.id, self.stage)
    }
}

/// The results of a project and what a person should look at first.
#[derive(Debug, Clone, Default)]
pub struct ProjectResults {
    pub rows: Vec<ProjectResult>,
    pub notice: Vec<String>,
    /// How many results are not in `rows`: checks of an earlier version, which stored no record.
    pub left_out: usize,
}

/// Every result of the project in the order they were made, imported ones last. This is the one place
/// that reads them: `gdt.list_results@1` gives these rows, and a report takes its numbers from here and
/// works out none of its own. Without `tree` there are no imported ones. `entries` is the journal, for
/// who changed a characteristic and when.
pub fn project_results(
    view: &dyn StateView,
    tree: Option<&crate::TreeSnapshot>,
    entries: &dyn EntrySource,
) -> Result<ProjectResults, BusError> {
    let mut all = checked(view, entries)?;
    if let Some(tree) = tree {
        all.rows.extend(imported(view, tree)?);
    }
    Ok(all)
}

/// The checks of the program run with the stage `stage` that count, for `program.show_results@1`.
pub(crate) fn checks_of(
    view: &dyn StateView,
    entries: &dyn EntrySource,
    stage: &Uuid,
) -> Result<Vec<Checked>, BusError> {
    let stage = stage.to_string();
    let own = checked(view, entries)?.rows.into_iter().filter(|r| r.stage == stage && r.status == "active");
    let one = |r: ProjectResult| {
        let get = |k: &str| super::text_of(&r.row, k).map(str::to_owned);
        Checked {
            characteristic: get("characteristic").unwrap_or_default(),
            name: get("label"),
            kind: get("kind"),
            value: get("value"),
            unit: get("unit"),
            lower_limit: get("lower"),
            upper_limit: get("upper"),
            uncertainty: get("uncertainty"),
            coverage_factor: get("coverage_factor"),
            decision: get("decision").unwrap_or_else(|| "NOT_EVALUATED".to_owned()),
            holds_if: get("holds_if"),
            verdict: get("verdict").unwrap_or_default(),
            reason: get("reason"),
            provisional: matches!(&r.row, CValue::Obj(o) if o.get("provisional") == Some(&CValue::Bool(true))),
        }
    };
    Ok(own.map(one).collect())
}

/// The one result with the ID `id` ([`project_results`]), or `result_not_found`. An import that is in
/// several stages is one result in each, and then the ID alone does not say which: `result_ambiguous`.
pub fn project_result(
    view: &dyn StateView,
    tree: Option<&crate::TreeSnapshot>,
    entries: &dyn EntrySource,
    id: &str,
) -> Result<ProjectResult, BusError> {
    one_of(project_results(view, tree, entries)?.rows, id)
}

fn one_of(rows: Vec<ProjectResult>, id: &str) -> Result<ProjectResult, BusError> {
    let mut found = rows.into_iter().filter(|r| r.id == id);
    match (found.next(), found.next()) {
        (Some(one), None) => Ok(one),
        (None, _) => Err(refuse("result_not_found", id)),
        _ => Err(refuse("result_ambiguous", &format!("{id} is in several stages of the project"))),
    }
}

/// `row` with the members that only the project knows.
fn placed<const N: usize>(mut row: CValue, members: [(&str, CValue); N]) -> CValue {
    if let CValue::Obj(o) = &mut row {
        o.extend(members.into_iter().map(|(k, v)| (k.to_owned(), v)));
    }
    row
}

impl Call<'_> {
    pub(super) fn list_results(&self) -> Reply {
        let limit = match self.params.get("limit") {
            None => list::DEFAULT_LIMIT,
            Some(CValue::Num(x)) if x.fract() == 0.0 && (1.0..=list::MAX_LIMIT as f64).contains(x) => *x as usize,
            Some(CValue::U64(x)) if (1..=list::MAX_LIMIT as u64).contains(x) => *x as usize,
            Some(_) => return Err(refuse("bad_params", "limit")),
        };
        let run = self.params.contains_key("run").then(|| self.str("run")).transpose()?;
        if let Some(run) = run {
            let id = Uuid::parse(run).map_err(|_| refuse("run_not_found", run))?;
            let view = BusView(self.view);
            if Hierarchy::new(&view).expect(&id, ContainerKind::Run, "run").is_err() {
                return Err(refuse("run_not_found", run));
            }
        }
        let ProjectResults { mut rows, notice, left_out } = project_results(self.view, self.tree, self.entries)?;
        if self.params.contains_key("id") {
            rows = vec![one_of(rows, self.str("id")?)?];
        }
        rows.retain(|r| run.is_none() || r.run.as_deref() == run);
        let total = rows.len();
        let mut from = 0;
        if self.params.contains_key("page_token") {
            let token = self.str("page_token")?;
            let last = rows.iter().position(|r| r.token() == token);
            from = last.ok_or_else(|| refuse("bad_page_token", "no result of this list has this token"))? + 1;
        }
        let page = rows.get(from..).unwrap_or_default();
        let more = page.len() > limit;
        let page = page.get(..limit).unwrap_or(page);
        let next = page.last().filter(|_| more).map_or(CValue::Null, |r| text(&r.token()));
        let results = page.iter().map(|r| r.row.clone()).collect();
        let result = obj([
            ("complete", CValue::Bool(page.len() == total && left_out == 0)),
            ("left_out", CValue::Num(left_out as f64)),
            ("next_page_token", next),
            ("notice", lines(&notice)),
            ("results", CValue::Arr(results)),
            ("results_total", CValue::Num(total as f64)),
        ]);
        Ok((Vec::new(), result))
    }
}

/// The results of the checks. Of several for the same characteristic, run and piece the last one counts.
fn checked(view: &dyn StateView, entries: &dyn EntrySource) -> Result<ProjectResults, BusError> {
    let ended = Ended::read(view);
    let mut state = State::start(view)?;
    let mut found: Vec<(ProjectResult, CharId, CValue)> = Vec::new();
    let mut last = BTreeMap::new();
    let mut unlisted = 0_usize;
    for (hash, event) in view.project_events() {
        let (kind, entry) = (event.type_id().as_str(), Digest::from_bytes(hash.0));
        if is_check(kind) {
            let (_, context) = unwrap(event.body())?;
            let piece = piece_of(event.body())?;
            let before = last.insert(piece.clone(), found.len());
            if let Some((old, ..)) = before.and_then(|i| found.get_mut(i)) {
                old.end("superseded");
            }
            if has_record(event.body()) {
                // The state here is the one that the check ran on.
                let (result, char) = checked_row(&state, kind, context, entry, &ended)
                    .ok_or_else(|| failed("event", "a check without its result"))?;
                let then = asked(&state, &char, true);
                found.push((result, char, then));
            } else {
                last.remove(&piece);
                unlisted += 1;
            }
        }
        state.take(event, entry)?;
    }
    let mut notice = state.history.joined();
    let changed = |r: &ProjectResult, char: &CharId, then: &CValue| {
        for_piece(view, &r.stage, then, asked(&state, char, true)) != *then
    };
    let old = found.iter().filter(|(r, char, then)| r.status == "active" && changed(r, char, then)).count();
    if old > 0 {
        let which = if old == 1 { "one result was".to_owned() } else { format!("{old} results were") };
        notice.push(format!("{which} made with an old value; the check has to run again"));
    }
    if unlisted > 0 {
        notice.push(format!(
            "{unlisted} results of an earlier version are not in this list; their checks have to run again"
        ));
    }
    let names: BTreeSet<String> = found.iter().flat_map(|(_, char, _)| names_of(&state, char)).collect();
    let names: Vec<String> = names.into_iter().collect();
    notice.extend(state.history.of(&names, entries)?.1);
    let unreleased = unreleased(entries)?;
    let decisions = decisions(view)?;
    let written = times(decisions.iter().map(|d| d.entry).collect(), entries)?;
    // A decision names the result that it is about, and that is of one piece.
    let stages: BTreeMap<Digest, String> = found.iter().map(|(r, ..)| (r.digest, r.stage.clone())).collect();
    let mut rows = Vec::with_capacity(found.len());
    for (mut result, char, then) in found {
        result.changed = changed(&result, &char, &then);
        let changes = state.history.of(&names_of(&state, &char), entries)?.0;
        let members = [("changes", changes), ("outdated", CValue::Bool(result.changed))];
        result.row = placed(result.row, members);
        let own = |d: &&Decision| {
            result.run.as_deref() == Some(d.run.as_str())
                && d.char == char.as_str()
                && stages.get(&d.result).is_none_or(|s| *s == result.stage)
        };
        result.decisions = decisions.iter().filter(own).cloned().collect();
        let label = stage_label(view, &result.stage);
        result.stage_label = if let CValue::Str(s) = &label { Some(s.clone()) } else { None };
        result.row = placed(result.row, [(STAGE_LABEL, label)]);
        result.in_force = decide_row(&mut result.row, &result.digest, &result.decisions, &written);
        let decision = result.in_force.and_then(|i| result.decisions.get(i)).map(|d| d.entry);
        let early = [Some(result.entry), decision].into_iter().flatten().any(|e| unreleased.contains(&e));
        result.row = placed(result.row, [("kernel_unreleased", CValue::Bool(early))]);
        list::mark(&mut result.row);
        rows.push(result);
    }
    Ok(ProjectResults { rows, notice, left_out: unlisted })
}

/// The entries that a program without a released kernel wrote.
fn unreleased(entries: &dyn EntrySource) -> Result<BTreeSet<Digest>, BusError> {
    let mut out = BTreeSet::new();
    entries.visit(&mut |entry| {
        if !entry.header().manifests.kernel_attestation().is_attested() {
            out.insert(Digest::from_bytes(entry.header().hash.0));
        }
        Ok(())
    })?;
    Ok(out)
}

/// The results that were read from files, in the order of the project tree. One in a removed stage is a
/// result no more.
fn imported(view: &dyn StateView, tree: &crate::TreeSnapshot) -> Result<Vec<ProjectResult>, BusError> {
    let state = tree(view)?;
    let tree = state.tree();
    let default = tree.default_stage_id();
    let live: BTreeSet<Uuid> = tree.live_stages().into_iter().chain([default]).collect();
    let ended = Ended::read(view);
    let mut rows = Vec::new();
    for id in tree.tree_order() {
        let Some(element) = tree.element(id).filter(|e| e.type_id() == TRANSCRIBED) else { continue };
        for (stage, slot) in element.slots() {
            let Some(digest) = slot.digest.filter(|_| live.contains(stage)) else { continue };
            let body = crate::interop::payload(view, &digest)?;
            let char = text_of(body, "characteristic").ok_or_else(|| failed("a transcribed result", "no name"))?;
            // Nobody said which run the implicit stage is of.
            let run = tree.stage(stage).filter(|_| *stage != default).map(|s| s.run().to_string());
            let (id, stage) = (id.to_string(), stage.to_string());
            let status = ended.status(&id, &digest);
            let label = stage_label(view, &stage);
            let mut row = placed(
                list::imported_row(body, digest),
                [
                    ("changes", CValue::Arr(Vec::new())),
                    ("char", text(char)),
                    ("characteristic", text(char)),
                    ("command", CValue::Null),
                    ("id", text(&id)),
                    (JUDGED_ON, CValue::Arr(Vec::new())),
                    // Another program calculated it, and which one is in its own record.
                    ("kernel_unreleased", CValue::Bool(false)),
                    (STATED_BY, CValue::Null),
                    ("outdated", CValue::Bool(false)),
                    ("part", text(text_of(body, "part").filter(|p| !p.is_empty()).unwrap_or(NOT_KNOWN))),
                    ("plan", CValue::Null),
                    (ACCEPTED_BY, CValue::Null),
                    ("run", run.as_deref().map_or(CValue::Null, text)),
                    ("stage", text(&stage)),
                    (STAGE_LABEL, label.clone()),
                    ("status", text(status)),
                ],
            );
            list::mark(&mut row);
            rows.push(ProjectResult {
                id,
                entry: digest,
                plan: None,
                run,
                stage,
                stage_label: if let CValue::Str(s) = label { Some(s) } else { None },
                record: body.clone(),
                digest,
                one_setup_stated_by: None,
                rules_accepted_by: None,
                bonus: None,
                nominal: None,
                limits: None,
                changed: false,
                status,
                decisions: Vec::new(),
                in_force: None,
                row,
            });
        }
    }
    Ok(rows)
}

fn checked_row(
    state: &State,
    kind: &str,
    context: &CValue,
    entry: Digest,
    ended: &Ended,
) -> Option<(ProjectResult, CharId)> {
    let (record, digest) = list::committed(at(context, &["record"])?, entry)?;
    let own = |k: &str| text_of(context, k).map(str::to_owned);
    let (id, stage, plan) = (own("id")?, own("stage")?, own("plan")?);
    let (run, char) = (text_of(&record, "run")?.to_owned(), text_of(&record, "characteristic")?.to_owned());
    let bonus = match at(context, &["bonus"])? {
        CValue::Null => None,
        CValue::F64Bits(x) => Some(*x),
        CValue::Str(s) => Some(f64::from_bits(u64::from_str_radix(s.strip_prefix("0x")?, 16).ok()?)),
        _ => return None,
    };
    let of = CharId::parse(&char)?;
    let stored = state.gdt.get(Branch::Working, &of)?.characteristic();
    let status = ended.status(&id, &digest);
    let row = placed(
        list::checked_row(&record, digest, stored, bonus),
        [
            ("char", text(&char)),
            ("characteristic", text(&format!("{plan}/{char}"))),
            ("command", text(kind)),
            ("id", text(&id)),
            (JUDGED_ON, at(context, &[JUDGED_ON]).cloned().unwrap_or_else(|| CValue::Arr(Vec::new()))),
            (STATED_BY, at(context, &[STATED_BY]).cloned().unwrap_or(CValue::Null)),
            ("part", text(optional(context, &["part"])?.unwrap_or(NOT_KNOWN))),
            ("plan", text(&plan)),
            (ACCEPTED_BY, accepted_by(state)),
            ("run", text(&run)),
            ("stage", text(&stage)),
            ("status", text(status)),
        ],
    );
    let result = ProjectResult {
        id,
        plan: Some(plan),
        run: Some(run),
        stage,
        stage_label: None,
        record,
        digest,
        entry,
        one_setup_stated_by: own(STATED_BY),
        rules_accepted_by: state.rules_by.clone(),
        bonus,
        nominal: decide::nominal(stored),
        limits: decide::limits(stored).ok(),
        changed: false,
        status,
        decisions: Vec::new(),
        in_force: None,
        row,
    };
    Some((result, of))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use fid_catalog::index::{catch_up, Change, JournalEntry, JournalView, Sources};
    use fid_catalog::{Catalog, CatalogError};

    fn fixture(name: &str) -> CValue {
        let path = format!("{}/../../fixtures/gdt/record/expected/{name}.json", env!("CARGO_MANIFEST_DIR"));
        let mut v = fid_canon::parse(&std::fs::read(path).unwrap()).unwrap();
        let CValue::Obj(o) = &mut v else { panic!() };
        o.remove("journal_entry").unwrap();
        v
    }

    fn event(record: CValue, id: u128, part: CValue) -> CValue {
        let context = obj([
            ("bonus", CValue::Null),
            ("id", text(&Uuid::from_u128(id).to_string())),
            ("params", obj([])),
            ("part", part.clone()),
            ("plan", text("plan-1")),
            ("record", record),
            ("revision", part),
            ("stage", text("stage-1")),
        ]);
        obj([("context", context), ("event", obj([]))])
    }

    fn hash(seq: u64) -> Digest {
        Digest::from_bytes([u8::try_from(seq).unwrap(); 32])
    }

    const PROJECT: u128 = 74;

    /// Two checks, then the first is superseded by the digest of its record, then the second is voided
    /// by its ID.
    struct Log(u64);
    impl JournalView for Log {
        fn project_id(&self) -> Uuid {
            Uuid::from_u128(PROJECT)
        }
        fn head(&self) -> u64 {
            self.0
        }
        fn hash_at(&self, position: u64) -> Option<Digest> {
            Some(hash(position))
        }
        fn read(&self, position: u64) -> Result<JournalEntry, CatalogError> {
            let row = |seq: u64, name: &str| {
                let body = event(fixture(name), u128::from(seq), CValue::Null);
                catalog_row(self.project_id(), &body, hash(seq), seq, "2026-12-22T10:00:00Z").unwrap()
            };
            let commit = |(row, digest): (CatalogEntryRow, Digest)| {
                let record = row.record_id.clone();
                Change::Batch(vec![Change::Commit(Box::new(row)), Change::Output { record, digest }])
            };
            let change = match position {
                1 => commit(row(1, "no_rule_bound")),
                2 => commit(row(2, "flatness_conforms")),
                3 => Change::SupersedeDigest(row(1, "no_rule_bound").1),
                _ => Change::Void(row(2, "flatness_conforms").0.record_id),
            };
            Ok(JournalEntry { hash: hash(position), change })
        }
    }
    impl Sources for Log {
        fn open_approved(&self, _: &str) -> Option<Box<dyn JournalView + '_>> {
            Some(Box::new(Log(self.0)))
        }
    }

    #[test]
    fn a_catalogued_check_can_be_superseded_and_voided() {
        let mut catalog = Catalog::scratch().unwrap();
        let project = Uuid::from_u128(PROJECT);
        catalog.reconcile_projects(&[(project, CatalogText::new("root://work/p"))].into()).unwrap();
        let status = |catalog: &Catalog, id: u128| {
            let id = CatalogText::new(&Uuid::from_u128(id).to_string());
            catalog.entry(&project, &id).unwrap().unwrap().record_status
        };
        catch_up(&mut catalog, &Log(2)).unwrap();
        assert_eq!((status(&catalog, 1), status(&catalog, 2)), (RecordStatus::Active, RecordStatus::Active));
        catch_up(&mut catalog, &Log(4)).unwrap();
        assert_eq!((status(&catalog, 1), status(&catalog, 2)), (RecordStatus::Superseded, RecordStatus::Voided));
    }

    /// A record with an uncertainty and a decision keeps them, and one that is not whole gives no row.
    #[test]
    fn a_row_has_what_the_record_says() {
        let project = Uuid::from_u128(PROJECT);
        let of = |body: &CValue| catalog_row(project, body, hash(1), 1, "2026-12-22T10:00:00Z");
        let whole = event(fixture("flatness_conforms"), 1, text("part-9"));
        let (row, digest) = of(&whole).unwrap();
        assert_eq!(row.decision_outcome, DecisionOutcome::Conforms);
        assert_eq!(row.rule_id, Some(CatalogText::new("dr:simple-acceptance@1")));
        assert_eq!((row.uec_class, row.interpretation), (UecClass::Uec2, Interpretation::Provisional));
        assert_eq!(row.part, CatalogText::new("part-9"));
        assert!(row.value.is_some_and(|v| v.unit == CatalogText::new("mm") && v.si > 0.0));
        // The digest is that of the record with the hash of its entry.
        let CValue::Obj(mut record) = fixture("flatness_conforms") else { panic!() };
        record.insert("journal_entry".to_owned(), text(hash(1).as_str()));
        let bytes = fid_canon::to_canonical_bytes(&CValue::Obj(record)).unwrap();
        assert_eq!(digest, Digest::from_bytes(fid_canon::digest_bytes(&bytes).0));

        for missing in ["decision", "interpretation", "evaluation_basis", "uncertainty", "run", "value"] {
            let CValue::Obj(mut record) = fixture("flatness_conforms") else { panic!() };
            record.remove(missing).unwrap();
            assert!(of(&event(CValue::Obj(record), 1, CValue::Null)).is_none(), "{missing}");
        }
        // A record that already names an entry was not written by a check.
        let CValue::Obj(mut record) = fixture("flatness_conforms") else { panic!() };
        record.insert("journal_entry".to_owned(), text(hash(2).as_str()));
        assert!(of(&event(CValue::Obj(record), 1, CValue::Null)).is_none());
    }
}
