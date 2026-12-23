//! The results of the project as one snapshot for the statistics.
//!
//! **The results** are the transcribed ones: value, unit, limits and verdict as another program gave
//! them. The value is the source's decimal text read once into binary64, so `25.020` stays 25.02 and
//! no unit is converted.
//!
//! **A piece** is what one part label of a run names. A file that names no part is about one piece:
//! that of its stage, if the stage has a serial number, or one of its own. A file that counts its
//! readings (a DFQ series) does not say whether they are of several pieces or of one. Where such a
//! file has more than one for a characteristic, the user has to say it in the data set.
//!
//! **The order** of the pieces is that of the rows in the files, and of the files as they were
//! imported. A time of measurement that a file states is the run time of its result. No other time ever
//! takes its place, and every answer that depends on the order says what it rests on.
//!
//! **What is left out.** Nothing of a live stage: a value that cannot be used is excluded with its
//! reason when the data set is read, and only what is no measurement is excluded without the user.

use fid_bus::error::BusError;
use fid_bus::handler::StateView;
use fid_canon::CValue;
use fid_catalog::{EntryStatus, RecordStatus};
use fid_chart_series::Unit;
use fid_io_reg::env::import::ImportEvent;
use fid_io_res::csv::units::is_known_unit;
use fid_io_res::trans::model::MeasuredAt;
use fid_project::{Tree, Uuid};
use fid_stats_cmd::dataset::{
    Candidate, CatalogSnapshot, CatalogStatus, Column, FilesLeftOut, Limit, Reading, Snapshot, Source, StatedLimits,
};
use fid_types::text::is_forbidden_char;
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};

use crate::decisions::{plans, TRANSCRIBED};
use crate::inspection::results::Selected;
use crate::interop::payload;
use crate::uncertainty::{failed, invalid};

/// The imports that bring results.
pub(crate) const IMPORTS: [&str; 3] = ["import.results_aqdef@1", "import.results_csv@1", "import.results_dmis@1"];
/// Most bytes of a name taken from a source. With what goes before it, it stays below the bound of a
/// definition. A longer one goes by its digest.
const MAX_NAME: usize = 160;

type Fields = BTreeMap<String, CValue>;
/// The whole names that a short one stands for.
type Names = BTreeMap<String, BTreeSet<String>>;

#[derive(Default)]
pub(super) struct Project {
    pub(super) snapshot: Snapshot,
    characteristics: Names,
    pieces: Names,
    stages: Names,
}

fn text<'a>(v: &'a CValue, path: &[&str]) -> Option<&'a str> {
    let found = path.iter().try_fold(v, |v, key| match v {
        CValue::Obj(o) => o.get(*key),
        _ => None,
    });
    match found {
        Some(CValue::Str(s)) => Some(s),
        _ => None,
    }
}

/// A name from a source, as it can stand in an ID. Text that hides or reorders what is read, or that
/// has no end, goes by its digest, and so does text that looks like one.
fn name(source: &str) -> String {
    let plain = !source.trim().is_empty()
        && source.len() <= MAX_NAME
        && !source.starts_with("sha256:")
        && !source.chars().any(is_forbidden_char);
    if plain {
        source.to_owned()
    } else {
        fid_canon::digest_bytes(source.as_bytes()).to_string()
    }
}

/// [`name`] within a piece ID, in which a slash, a colon, a hash and an at sign have a meaning.
fn part_name(source: &str) -> String {
    let mut out = String::new();
    for c in source.chars() {
        match c {
            '%' => out.push_str("%25"),
            '/' => out.push_str("%2F"),
            ':' => out.push_str("%3A"),
            '#' => out.push_str("%23"),
            '@' => out.push_str("%40"),
            c => out.push(c),
        }
    }
    let named = name(&out);
    if named == out {
        out
    } else {
        named.replace(':', "%3A")
    }
}

/// The unit as the charts and the report write it, with its quantity. Any other known unit is kept as the
/// source wrote it, and only values in the same one are put together.
fn unit(source: Option<&str>) -> (String, String) {
    let source = source.map(str::trim).unwrap_or_default();
    match Unit::from_symbol(source) {
        Some(unit) => (fid_chart_series::Quantity::of(unit).as_str().to_ascii_lowercase(), source.to_owned()),
        // A value in a unit that nobody knows is used no more than one without a unit.
        None if source.is_empty() || !is_known_unit(source) => ("none".to_owned(), String::new()),
        None => ("other".to_owned(), name(source)),
    }
}

/// One value of a source, with everything that it says itself. Where it belongs comes from the caller.
struct Row {
    value: Option<f64>,
    unreadable: bool,
    kind: String,
    unit: String,
    outcome: String,
    contradicted: bool,
    not_comparable: bool,
    unit_given: bool,
    limits: StatedLimits,
    nominal: Option<Limit>,
    time: Option<MeasuredAt>,
    unread_time: bool,
    rows_left_out: (u32, u32),
}

/// How many readings the import left out right before and right behind a result.
fn left_out(body: &CValue) -> (u32, u32) {
    let counts = match body {
        CValue::Obj(o) => o.get("rows_left_out"),
        _ => None,
    };
    let count = |key: &str| match counts {
        Some(CValue::Obj(o)) => o.get(key).and_then(count).unwrap_or(0),
        _ => 0,
    };
    (count("before"), count("after"))
}

fn limits(body: &CValue) -> StatedLimits {
    let given = ["lower_limit", "upper_limit"].map(|key| text(body, &["as_reported", key]));
    let [lower, upper] = given.map(|t| t.and_then(Limit::parse));
    let unreadable = (given[0].is_some() && lower.is_none()) || (given[1].is_some() && upper.is_none());
    StatedLimits { lower, upper, unreadable }
}

/// The number that a source states, and whether it states one that cannot be used. Digits without end
/// are no number that anybody measured.
fn finite(source: Option<&str>) -> (Option<f64>, bool) {
    let source = source.map(str::trim).unwrap_or_default();
    let value = source.parse().ok().filter(|v: &f64| v.is_finite());
    (value, value.is_none() && !source.is_empty())
}

fn row(body: &CValue) -> Option<Row> {
    let at = text(body, &["as_reported", "measured_at", "text"]);
    let time = at.and_then(MeasuredAt::parse);
    let reported = Fields::get(
        match body {
            CValue::Obj(o) => o,
            _ => return None,
        },
        "as_reported",
    );
    let unplaced = matches!(reported, Some(CValue::Obj(r)) if r.contains_key("time_unplaced"));
    let (value, unreadable) = finite(text(body, &["value", "text"]));
    let (kind, unit) = unit(text(body, &["value", "unit"]));
    Some(Row {
        value,
        unreadable,
        kind,
        unit,
        outcome: text(body, &["decision", "outcome"])?.to_owned(),
        contradicted: text(body, &["decision", "reason"]) == Some("pass_outside_limit"),
        not_comparable: fid_io_res::trans::model::compare::stored_mismatch(body).is_some(),
        unit_given: matches!(body, CValue::Obj(o) if o.get("unit_given") == Some(&CValue::Bool(true))),
        limits: limits(body),
        rows_left_out: left_out(body),
        nominal: text(body, &["as_reported", "nominal"]).and_then(Limit::parse),
        unread_time: (at.is_some() && time.is_none()) || unplaced,
        time,
    })
}

impl Row {
    fn candidate(self, characteristic: &str, record: &str, project: &str, piece: &str) -> Candidate {
        let reading = Reading::new(record, project, piece, self.value.unwrap_or_default(), &self.kind, &self.unit);
        let mut c = Candidate::new(characteristic, reading);
        c.value = self.value;
        c.unreadable = self.unreadable;
        c.outcome = self.outcome;
        c.stated = true;
        c.contradicted = self.contradicted;
        c.not_comparable = self.not_comparable;
        c.unit_given = self.unit_given;
        c.rows_left_out = self.rows_left_out;
        c.limits = self.limits;
        c.nominal = self.nominal;
        c.run_time = self.time.map(|t| t.ms);
        c.unread_time = self.unread_time;
        c.local_time = self.time.is_some_and(|t| t.offset.is_none());
        c.order_key = None;
        c
    }
}

/// A value of a file that counts its readings: what is the piece if they are repeats, and if they are
/// pieces of their own.
struct Counted {
    candidate: usize,
    one: String,
    own: String,
}

/// A series of one reading is no series. Of several, nothing says what they are.
fn series(candidates: &mut [Candidate], counted: Vec<Counted>) {
    let mut readings = BTreeMap::<(String, String), Vec<Counted>>::new();
    for c in counted {
        if let Some(candidate) = candidates.get(c.candidate) {
            readings.entry((candidate.characteristic.clone(), c.one.clone())).or_default().push(c);
        }
    }
    for several in readings.into_values().filter(|r| r.len() > 1) {
        for c in several {
            if let Some(candidate) = candidates.get_mut(c.candidate) {
                candidate.repeat_of = Some((candidate.piece.0.clone(), c.one));
                candidate.piece.1 = c.own;
            }
        }
    }
}

/// The columns of these candidates. No model gives a unit, so each data set takes the one of its values.
/// The first one is what a characteristic goes by where a data set has none.
fn columns(candidates: &[Candidate]) -> BTreeMap<String, Column> {
    let mut columns = BTreeMap::<String, Column>::new();
    for c in candidates {
        let column =
            columns.entry(c.characteristic.clone()).or_insert_with(|| Column::new(&c.characteristic, &c.kind, &c.unit));
        if column.unit.is_empty() && !c.unit.is_empty() {
            column.kind.clone_from(&c.kind);
            column.unit.clone_from(&c.unit);
        }
        column.unit_from_rows = true;
    }
    columns
}

/// The place of each imported element: its import, and its row there.
fn import_order(view: &dyn StateView) -> Result<BTreeMap<Uuid, (usize, usize)>, BusError> {
    let mut order = BTreeMap::new();
    for (at, (_, event)) in view.project_events().iter().enumerate() {
        if !IMPORTS.contains(&event.type_id().as_str()) {
            continue;
        }
        let CValue::Obj(body) = event.body() else { return Err(failed("an import without a record")) };
        let record: &CValue = Fields::get(body, "record").ok_or_else(|| failed("an import without a record"))?;
        for (row, id) in ImportEvent::from_value(record).map_err(failed)?.entities.iter().enumerate() {
            order.insert(*id, (at, row));
        }
    }
    Ok(order)
}

/// The member of an import that names the files a person left out beside it.
pub(crate) const FILES_LEFT_OUT: &str = "files_left_out";

/// What stands for the place of a file that was left out, where an entry has no room for its name.
pub(crate) fn mark_of(place: &str) -> String {
    let digest = Digest::from_bytes(fid_canon::digest_bytes(place.as_bytes()).0);
    digest.hex().get(..12).unwrap_or_default().to_owned()
}

/// The place of a file that came again with other readings, and these. The content counts under any name.
pub(crate) fn mark_of_change(place: &str, content: &Digest) -> String {
    mark_of(place) + &mark_of(content.as_str())
}

/// The mark of the content behind that of the place.
fn change_in(mark: &str) -> Option<(&str, &str)> {
    mark.split_at_checked(12).filter(|(_, content)| !content.is_empty())
}

/// The files that were left out at the imports into each of these stages and have not come in since under the same
/// name, by their marks, and how many more there are of which nothing was kept. A file that was deleted since is
/// missing all the same.
pub(crate) fn files_missing(
    view: &dyn StateView,
    wanted: &dyn Fn(&Uuid) -> bool,
) -> Result<BTreeMap<Uuid, (BTreeSet<String>, u32)>, BusError> {
    let broken = || failed("an import without a record");
    let mut out: BTreeMap<Uuid, (BTreeSet<String>, u32)> = BTreeMap::new();
    // What was seen last at each place: the stages that lack it and, of a file that came again with other readings,
    // their content.
    let mut seen: BTreeMap<String, (BTreeSet<Uuid>, Option<String>)> = BTreeMap::new();
    let (mut places, mut contents) = (BTreeSet::new(), BTreeSet::new());
    for (_, event) in view.project_events() {
        if !IMPORTS.contains(&event.type_id().as_str()) {
            continue;
        }
        let body = event.body();
        let stage = text(body, &["record", "stage"]).and_then(|s| Uuid::parse(s).ok()).ok_or_else(broken)?;
        if !wanted(&stage) {
            continue;
        }
        let source = text(body, &["record", "source"]).ok_or_else(broken)?;
        let content = text(body, &["record", "provenance", "sha256"]).and_then(|d| Digest::parse(d).ok());
        let place = mark_of(source);
        // What came in from this place later stands for what was seen there before.
        seen.remove(&place);
        places.insert(place);
        contents.insert(mark_of(content.ok_or_else(broken)?.as_str()));
        let CValue::Obj(fields) = body else { return Err(broken()) };
        let Some(CValue::Obj(left)) = fields.get(FILES_LEFT_OUT) else { continue };
        let Some(CValue::Arr(files)) = left.get("files") else { return Err(broken()) };
        let mut marks: BTreeSet<String> = files.iter().filter_map(|file| text(file, &["file"])).map(mark_of).collect();
        if let Some(CValue::Arr(more)) = left.get("more") {
            marks.extend(
                more.iter().filter_map(|mark| if let CValue::Str(mark) = mark { Some(mark.clone()) } else { None }),
            );
        }
        let count = left.get("count").and_then(count).ok_or_else(broken)?;
        // The command is repeated for a large folder, and has the same files each time.
        let (_, unnamed) = out.entry(stage).or_default();
        *unnamed = (*unnamed).max(count.saturating_sub(u32::try_from(marks.len()).unwrap_or(u32::MAX)));
        for mark in marks {
            if let Some((place, content)) = change_in(&mark) {
                let (stages, last) = seen.entry(place.to_owned()).or_default();
                stages.insert(stage);
                *last = Some(content.to_owned());
            } else if !places.contains(&mark) {
                // One that is in and cannot be read any more says nothing of other readings.
                seen.entry(mark).or_default().0.insert(stage);
            }
        }
    }
    for (place, (stages, content)) in seen {
        if content.as_ref().is_none_or(|content| !contents.contains(content)) {
            let mark = place + &content.unwrap_or_default();
            for stage in stages {
                out.entry(stage).or_default().0.insert(mark.clone());
            }
        }
    }
    Ok(out)
}

/// The type of the record of an import of results.
const RECORD: &str = "results.transcription_record";

/// A characteristic of which an import left out every row.
struct Gone {
    import: usize,
    position: i64,
    stage: Uuid,
    characteristic: String,
    rows: u32,
}

/// Those of the live stages, in the order of the imports.
fn rows_gone(
    tree: &Tree,
    view: &dyn StateView,
    order: &BTreeMap<Uuid, (usize, usize)>,
    positions: &BTreeMap<Uuid, i64>,
) -> Result<Vec<Gone>, BusError> {
    let mut out = Vec::new();
    for id in tree.tree_order() {
        let Some(element) = tree.element(id).filter(|e| e.type_id() == RECORD) else { continue };
        for (stage, slot) in element.slots() {
            let (Some(digest), Some(position)) = (slot.digest, positions.get(stage)) else { continue };
            let CValue::Obj(record) = payload(view, &digest)? else { return Err(failed("a stored record is not one")) };
            let Some(CValue::Arr(gone)) = record.get("characteristics_left_out") else { continue };
            let (import, _) = *order.get(id).ok_or_else(|| failed("a record without its import"))?;
            for one in gone {
                let characteristic =
                    text(one, &["characteristic"]).ok_or_else(|| failed("a stored record is not one"))?;
                let rows = match one {
                    CValue::Obj(o) => o.get("rows").and_then(count),
                    _ => None,
                };
                let rows = rows.ok_or_else(|| failed("a stored record is not one"))?;
                let characteristic = characteristic.to_owned();
                out.push(Gone { import, position: *position, stage: *stage, characteristic, rows });
            }
        }
    }
    out.sort_by(|a, b| (a.import, a.position, &a.characteristic).cmp(&(b.import, b.position, &b.characteristic)));
    Ok(out)
}

/// A count as it is made, and as it is read back.
fn count(value: &CValue) -> Option<u32> {
    match value {
        CValue::U64(n) => Some(u32::try_from(*n).unwrap_or(u32::MAX)),
        CValue::Str(n) => n.parse().ok(),
        _ => None,
    }
}

fn one_of(names: &Names, id: &str, what: &str) -> Result<String, BusError> {
    let Some(found) = names.get(id) else { return Ok(id.to_owned()) };
    match (found.first(), found.len()) {
        (Some(only), 1) => Ok(only.clone()),
        _ => {
            let some: Vec<_> = found.iter().take(5).map(String::as_str).collect();
            let more = if found.len() > some.len() { ", ..." } else { "" };
            Err(invalid(format!("this {what} is not the only one of its name; choose from {}{more}", some.join(", "))))
        }
    }
}

impl Project {
    pub(super) fn read(
        tree: &Tree,
        view: &dyn StateView,
        project: &str,
        stopped: &dyn Fn() -> bool,
    ) -> Result<Project, BusError> {
        let mut out = Project::default();
        out.snapshot.project.heads.insert(project.to_owned(), fid_types::Digest::from_bytes(view.head().0));
        let plans = plans(tree, view)?;
        let live = tree.live_stages();
        let positions: BTreeMap<Uuid, i64> = live.iter().copied().zip(0..).collect();
        for stage in &live {
            let run = tree.stage(stage).map_or(*stage, fid_project::Stage::run).to_string();
            out.snapshot.runs.insert(run);
            out.snapshot.stages.insert(stage.to_string());
            if let Some(record) = tree.stage(stage) {
                let label = record.label().as_untrusted_str().to_owned();
                out.stages.entry(label).or_default().insert(stage.to_string());
            }
        }
        let order = import_order(view)?;
        let mut elements = Vec::new();
        for id in tree.tree_order() {
            let Some(element) = tree.element(id).filter(|e| e.type_id() == TRANSCRIBED) else { continue };
            for (stage, slot) in element.slots() {
                // The data of a removed stage stays in the project, but it is no result any more.
                if let (Some(digest), Some(position)) = (slot.digest, positions.get(stage)) {
                    let place = order.get(id).ok_or_else(|| failed("a result without its import"))?;
                    elements.push((*place, *position, *id, *stage, digest));
                }
            }
        }
        elements.sort_unstable();
        let mut gone = rows_gone(tree, view, &order, &positions)?.into_iter().peekable();
        let mut missing = Vec::new();
        let mut note = |records: &[Candidate], until: usize| -> Result<(), BusError> {
            while let Some(one) = gone.next_if(|g| g.import < until) {
                let plan = plans.get(&one.stage).ok_or_else(|| failed("a stage without its plan"))?;
                let run = tree.stage(&one.stage).map_or(one.stage, fid_project::Stage::run).to_string();
                let nothing = Reading::new("", project, &run, 0.0, "none", "");
                let mut c = Candidate::new(&format!("{plan}/{}", name(&one.characteristic)), nothing);
                c.value = None;
                c.stated = true;
                c.run = run;
                c.stage = Some(one.stage.to_string());
                c.stage_position = Some(one.position);
                // Before whatever comes next.
                c.part_sequence = Some(i64::try_from(records.len()).map_err(failed)? + 1);
                c.rows_left_out = (one.rows, 0);
                missing.push(c);
            }
            Ok(())
        };
        let mut counted = Vec::new();
        for (place, position, id, stage, digest) in elements {
            note(&out.snapshot.project.records, place.0)?;
            if stopped() {
                return Err(failed("cancelled"));
            }
            let body = payload(view, &digest)?;
            let broken = || failed("a stored result is not one");
            let row = row(body).ok_or_else(broken)?;
            let local = name(text(body, &["characteristic"]).ok_or_else(broken)?);
            let plan = plans.get(&stage).ok_or_else(broken)?;
            let characteristic = format!("{plan}/{local}");
            let record = tree.stage(&stage);
            let run = record.map_or(stage, fid_project::Stage::run).to_string();
            let file = text(body, &["record", "id"]).ok_or_else(broken)?;
            let part = text(body, &["part"])
                .or_else(|| record.and_then(|s| s.serial()).map(|s| s.as_untrusted_str()))
                .map(part_name);
            // The same file in two stages is about two pieces: a stage holds one.
            let alone = || format!("{run}:@{file}@{stage}");
            let piece = part.as_ref().map_or_else(alone, |part| format!("{run}:{part}"));
            let own = text(body, &["source_occurrence"])
                .map(|n| format!("{run}:{}#{n}@{file}", part.as_deref().unwrap_or_default()));
            if let Some(part) = text(body, &["part"]) {
                out.pieces.entry(part.to_owned()).or_default().insert(piece.clone());
            }
            let turn = i64::try_from(out.snapshot.project.records.len()).map_err(failed)? + 1;
            if let Some(own) = own {
                counted.push(Counted { candidate: out.snapshot.project.records.len(), one: piece.clone(), own });
            }
            let mut c = row.candidate(&characteristic, &id.to_string(), project, &piece);
            c.run = run;
            c.stage = Some(stage.to_string());
            c.stage_label = record.map(|s| name(s.label().as_untrusted_str()));
            c.stage_position = Some(position);
            c.part_sequence = Some(turn);
            out.characteristics.entry(local).or_default().insert(characteristic);
            out.snapshot.project.records.push(c);
        }
        note(&out.snapshot.project.records, usize::MAX)?;
        out.snapshot.project.missing = missing;
        for (stage, (marks, unnamed)) in files_missing(view, &|stage| positions.contains_key(stage))? {
            let run = tree.stage(&stage).map_or(stage, fid_project::Stage::run).to_string();
            let left = FilesLeftOut { run, stage: stage.to_string(), marks, unnamed };
            out.snapshot.project.files_left_out.push(left);
        }
        series(&mut out.snapshot.project.records, counted);
        out.snapshot.project.columns = columns(&out.snapshot.project.records);
        Ok(out)
    }

    /// Add what a saved query selected from the catalog of the user. The projects in it have plans of
    /// their own, so a characteristic goes by its ID alone, and the query says which ones belong
    /// together. The names of parts are from here on those of the query.
    pub(super) fn select(&mut self, query: &str, selected: Selected) -> Result<(), BusError> {
        let mut source = Source {
            heads: selected.heads.into_iter().map(|(project, head)| (project.to_string(), head)).collect(),
            ..Source::default()
        };
        self.pieces.clear();
        let mut counted = Vec::new();
        for entry in selected.entries {
            let result = entry.document.as_ref().and_then(|d| match d {
                CValue::Obj(o) => o.get("result"),
                _ => None,
            });
            let given =
                |key: &str| text(&entry.value, &[key]).ok_or_else(|| failed("a catalog entry without its data"));
            let row = match result {
                Some(result) => row(result).ok_or_else(|| failed("a stored result is not one"))?,
                None => {
                    let (kind, unit) = unit(text(&entry.value, &["value", "unit"]));
                    let (value, unreadable) = finite(text(&entry.value, &["value", "literal"]));
                    let outcome = given("decision_outcome")?.to_owned();
                    Row {
                        value,
                        unreadable,
                        kind,
                        unit,
                        outcome,
                        contradicted: false,
                        not_comparable: false,
                        unit_given: false,
                        rows_left_out: (0, 0),
                        limits: StatedLimits::default(),
                        nominal: None,
                        time: None,
                        unread_time: false,
                    }
                }
            };
            let project = given("project_id")?.to_owned();
            let (file, stage) = (given("run")?, given("stage")?);
            let part = match result {
                Some(result) => text(result, &["part"]),
                None => Some(given("part")?),
            };
            let piece = part.map_or_else(|| format!("{stage}:@{file}"), |part| format!("{stage}:{}", part_name(part)));
            let own = result
                .and_then(|r| text(r, &["source_occurrence"]))
                .map(|n| format!("{stage}:{}#{n}@{file}", part.map(part_name).unwrap_or_default()));
            if let Some(part) = part {
                self.pieces.entry(part.to_owned()).or_default().insert(format!("{project}/{piece}"));
            }
            let turn = i64::try_from(source.records.len()).map_err(failed)? + 1;
            if let Some(own) = own {
                counted.push(Counted { candidate: source.records.len(), one: piece.clone(), own });
            }
            // The record ID of a transcription is that of its element in its own project.
            let mut c = row.candidate(&name(given("characteristic")?), given("record_id")?, &project, &piece);
            c.stated = result.is_some();
            c.run = stage.to_owned();
            c.voided = entry.record != RecordStatus::Active;
            c.catalog_status = Some(match entry.status {
                EntryStatus::Ok => CatalogStatus::Current,
                EntryStatus::Stale => CatalogStatus::Stale,
                _ => CatalogStatus::Unavailable,
            });
            c.part_sequence = Some(turn);
            source.records.push(c);
        }
        series(&mut source.records, counted);
        source.columns = columns(&source.records);
        self.snapshot.catalogs.insert(query.to_owned(), CatalogSnapshot { id: selected.id, source });
        Ok(())
    }

    pub(super) fn characteristic(&self, id: &str) -> Result<String, BusError> {
        if self.snapshot.project.columns.contains_key(id) {
            return Ok(id.to_owned());
        }
        one_of(&self.characteristics, id, "characteristic")
    }

    pub(super) fn piece(&self, id: &str) -> Result<String, BusError> {
        one_of(&self.pieces, id, "part")
    }

    pub(super) fn stage(&self, id: &str) -> Result<String, BusError> {
        if self.snapshot.stages.contains(id) {
            return Ok(id.to_owned());
        }
        one_of(&self.stages, id, "stage")
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn two_names_never_become_one() {
        let hidden = "bore\u{202e}";
        assert_eq!(name("Bohrung 1/2 \u{d8}"), "Bohrung 1/2 \u{d8}");
        assert!(name(hidden).starts_with("sha256:"));
        assert_ne!(name(&name(hidden)), name(hidden));
        assert_eq!(part_name("P1/2"), "P1%2F2");
        assert_ne!(part_name("P1%2F2"), part_name("P1/2"));
        let long = "x".repeat(4096);
        assert!(part_name(&long).len() < 80 && !part_name(&long).contains(['/', ':', '#', '@']));
    }

    #[test]
    fn values_keep_the_decimals_of_the_source() {
        let body = |value: &str| {
            fid_canon::parse(
                format!(
                    r#"{{"value":{{"text":"{value}","unit":"mm"}},"decision":{{"outcome":"NOT_DECIDABLE","reason":"no_source_status"}},"as_reported":{{"lower_limit":"24.980","upper_limit":"25.020"}}}}"#
                )
                .as_bytes(),
            )
            .unwrap()
        };
        let r = row(&body("25.020")).unwrap();
        assert_eq!(r.value, Some(25.02));
        assert_eq!((r.limits.lower, r.limits.upper), (Limit::parse("24.98"), Limit::parse("+2502.0e-2")));
        assert_eq!((r.kind.as_str(), r.unit.as_str(), r.contradicted), ("length", "mm", false));
        assert_ne!(Limit::parse("25.02"), Limit::parse("25.0200000000000000001"));
        assert_eq!(Limit::parse("-0.0"), Limit::parse("0"));
        assert_eq!(row(&body("1e999")).unwrap().value, None);
        // An earlier version stored it as any other value.
        assert!(!r.not_comparable && row(&body("0.020")).unwrap().not_comparable);
    }
}
