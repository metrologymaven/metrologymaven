//! The results of the project as one snapshot for the statistics.
//!
//! **The results** are the transcribed ones: value, unit, limits and verdict as another program gave
//! them. The value is the source's decimal text read once into binary64, so `25.020` stays 25.02 and
//! no unit is converted.
//!
//! **A piece** is what one part label of a run names. A series that counts its readings has one piece
//! for each count, and a file that names no part is about one piece: that of its stage, if the stage
//! has a serial number, or one of its own.
//!
//! **The order** of the pieces is that of the rows in the files, and of the files as they were
//! imported. An import keeps no time of measurement, so no result has a run time.
//!
//! **What is left out.** Nothing of a live stage: a value that cannot be used is excluded with its
//! reason when the data set is read.

use fid_bus::error::BusError;
use fid_bus::handler::StateView;
use fid_canon::CValue;
use fid_chart_series::Unit;
use fid_io_reg::env::import::ImportEvent;
use fid_project::{Tree, Uuid};
use fid_stats_cmd::dataset::{Candidate, Column, Reading, Snapshot, StatedLimits};
use fid_types::text::is_forbidden_char;
use std::collections::{BTreeMap, BTreeSet};

use crate::decisions::{plans, TRANSCRIBED};
use crate::interop::payload;
use crate::uncertainty::{failed, invalid};

/// The imports that bring results.
pub(crate) const IMPORTS: [&str; 2] = ["import.results_aqdef@1", "import.results_csv@1"];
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

fn number(v: &CValue, path: &[&str]) -> Option<f64> {
    text(v, path).map(|t| t.trim().parse().unwrap_or(f64::NAN))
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

/// The unit as the charts and the report write it, with its quantity. Any other unit is kept as the
/// source wrote it, and only values in the same one are put together.
fn unit(source: Option<&str>) -> (String, String) {
    let source = source.map(str::trim).unwrap_or_default();
    match Unit::from_symbol(source) {
        Some(unit) => (fid_chart_series::Quantity::of(unit).as_str().to_ascii_lowercase(), source.to_owned()),
        None if source.is_empty() => ("none".to_owned(), String::new()),
        None => ("other".to_owned(), name(source)),
    }
}

/// One value of a source, with everything that it says itself. Where it belongs comes from the caller.
struct Row {
    value: Option<f64>,
    kind: String,
    unit: String,
    outcome: String,
    unjudged: bool,
    limits: StatedLimits,
}

fn row(body: &CValue) -> Option<Row> {
    let (kind, unit) = unit(text(body, &["value", "unit"]));
    Some(Row {
        // Digits without end are no number that anybody measured.
        value: number(body, &["value", "text"]).filter(|v| v.is_finite()),
        kind,
        unit,
        outcome: text(body, &["decision", "outcome"])?.to_owned(),
        unjudged: matches!(text(body, &["decision", "reason"]), Some("no_source_status" | "status_unrecognized")),
        limits: (number(body, &["as_reported", "lower_limit"]), number(body, &["as_reported", "upper_limit"])),
    })
}

impl Row {
    fn candidate(self, characteristic: &str, record: &str, project: &str, piece: &str) -> Candidate {
        let reading = Reading::new(record, project, piece, self.value.unwrap_or_default(), &self.kind, &self.unit);
        let mut c = Candidate::new(characteristic, reading);
        c.value = self.value;
        c.outcome = self.outcome;
        c.unjudged = self.unjudged;
        c.limits = self.limits;
        c.order_key = None;
        c
    }
}

/// The columns of these candidates. The unit of a characteristic is the first one given for it, and a
/// value in another one is excluded for that.
fn columns(candidates: &mut [Candidate]) -> BTreeMap<String, Column> {
    let mut columns = BTreeMap::<String, Column>::new();
    for c in candidates.iter() {
        let column =
            columns.entry(c.characteristic.clone()).or_insert_with(|| Column::new(&c.characteristic, &c.kind, &c.unit));
        if column.unit.is_empty() && !c.unit.is_empty() {
            column.kind.clone_from(&c.kind);
            column.unit.clone_from(&c.unit);
        }
    }
    for c in candidates {
        if let Some(column) = columns.get(&c.characteristic) {
            // One value of another quantity is wrong by itself and spoils no other characteristic.
            c.kind.clone_from(&column.kind);
        }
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
        let mut sequence = BTreeMap::<(usize, String), i64>::new();
        for (place, position, id, stage, digest) in elements {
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
            let piece = match (&part, text(body, &["source_occurrence"])) {
                (part, Some(n)) => format!("{run}:{}#{n}@{file}", part.as_deref().unwrap_or_default()),
                (Some(part), None) => format!("{run}:{part}"),
                (None, None) => format!("{run}:@{file}"),
            };
            if let Some(part) = text(body, &["part"]) {
                out.pieces.entry(part.to_owned()).or_default().insert(piece.clone());
            }
            let next = i64::try_from(sequence.len()).map_err(failed)? + 1;
            let turn = *sequence.entry((place.0, piece.clone())).or_insert(next);
            let mut c = row.candidate(&characteristic, &id.to_string(), project, &piece);
            c.run = run;
            c.stage = Some(stage.to_string());
            c.stage_label = record.map(|s| name(s.label().as_untrusted_str()));
            c.stage_position = Some(position);
            c.part_sequence = Some(turn);
            out.characteristics.entry(local).or_default().insert(characteristic);
            out.snapshot.project.records.push(c);
        }
        out.snapshot.project.columns = columns(&mut out.snapshot.project.records);
        Ok(out)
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
        assert_eq!((r.value, r.limits), (Some(25.02), (Some(24.98), Some(25.02))));
        assert_eq!((r.kind.as_str(), r.unit.as_str(), r.unjudged), ("length", "mm", true));
        assert_eq!(row(&body("1e999")).unwrap().value, None);
    }
}
