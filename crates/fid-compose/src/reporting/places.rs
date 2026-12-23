//! The comparison points on scans (SCAN.CMP.CPT REQ-024), as the table that a report shows of them.

use super::about::{cell, number, strong};
use super::data::Place;
use super::left_out::{LeftOut, Why};
use super::omit::{Omissions, Shown};
use super::scans::millimetres;
use fid_bus::error::BusError;
use fid_canon::CValue;
use fid_project::Uuid;
use fid_scan_cmd::{PointResult, Project};
use std::collections::{BTreeMap, BTreeSet};

/// The head of the table, without the stage.
const HEADER: [&str; 6] = [
    "Place",
    "Value",
    "Limits",
    "Compared with the limits",
    "What was measured there",
    "What speaks against the value",
];
/// What has to be read with the table.
pub(super) const NOTE: &str =
    "A scan samples a surface, so no place is decided. The comparison with the limits leaves \
                               out the uncertainty.";
/// Most places that are named in one line.
const NAMED: usize = 5;

/// The latest results of the points, and which of them lie in an alignment that has changed since.
#[derive(Default)]
pub(super) struct Points {
    results: Vec<(Uuid, PointResult)>,
    /// The numbers of the places without a name, which count all of the project.
    numbers: BTreeMap<Uuid, usize>,
    /// In which stage the scan of each was measured, if the project has several.
    pub stages: Option<BTreeMap<Uuid, String>>,
    pub states: BTreeMap<Uuid, &'static str>,
}

/// A number for each place that nobody named, in the order in which they were made, as their IDs have it. It is not one
/// that a name has already.
fn numbers<'a>(all: impl Iterator<Item = (Uuid, Option<&'a str>)> + Clone) -> BTreeMap<Uuid, usize> {
    let names: BTreeSet<&str> = all.clone().filter_map(|(_, name)| name).collect();
    let free = (1..).filter(|n| !names.contains(unnamed(*n).as_str()));
    let without: BTreeSet<Uuid> = all.filter(|(_, name)| name.is_none()).map(|(id, _)| id).collect();
    without.into_iter().zip(free).collect()
}

fn unnamed(number: usize) -> String {
    format!("place {number}")
}

fn compared(of: &PointResult) -> Option<Place> {
    let value = of.value?;
    Some(if value < of.judged.lower {
        Place::Below
    } else if value > of.judged.upper {
        Place::Above
    } else {
        Place::Inside
    })
}

impl Points {
    /// Takes over what `project` has, or those among `only`.
    pub fn fill(&mut self, project: &Project, only: Option<&BTreeSet<Uuid>>) {
        let all: Vec<(Uuid, PointResult)> = project.point_results().collect();
        self.numbers = numbers(all.iter().map(|(id, of)| (*id, of.name.as_deref())));
        self.results = all.into_iter().filter(|(id, _)| only.is_none_or(|only| only.contains(id))).collect();
    }

    /// The name that a person gave the place, or else its number.
    fn name(&self, id: &Uuid, of: &PointResult) -> String {
        of.name.clone().unwrap_or_else(|| self.numbers.get(id).map_or_else(|| format!("place {id}"), |n| unnamed(*n)))
    }

    pub fn header(&self) -> Vec<&'static str> {
        let mut header = HEADER.to_vec();
        if self.stages.is_some() {
            header.insert(1, super::about::STAGE);
        }
        header
    }

    pub fn is_empty(&self) -> bool {
        self.results.is_empty()
    }

    /// The places that the report has.
    pub fn ids(&self) -> BTreeSet<Uuid> {
        self.results.iter().map(|(id, _)| *id).collect()
    }

    /// The places as results of the report.
    pub fn shown(&self) -> Vec<Shown> {
        let outside = |of| matches!(compared(of), Some(Place::Above | Place::Below));
        let bad = |of| outside(of).then(|| "outside its limits".to_owned());
        self.results
            .iter()
            .map(|(id, of)| Shown { id: *id, name: self.name(id, of), also: None, bad: bad(of) })
            .collect()
    }

    /// Takes out the places that somebody left out.
    pub fn omit(&mut self, omitted: &Omissions) -> Vec<Shown> {
        let mut out = self.shown();
        out.retain(|one| omitted.has(&one.id));
        self.results.retain(|(id, _)| !omitted.has(id));
        out
    }

    /// Takes out a place whose scan was measured in the removed `stage`.
    pub fn leave_out(&mut self, id: &Uuid, stage: Option<String>) -> Option<LeftOut> {
        let (id, of) = self.results.remove(self.results.iter().position(|(other, _)| other == id)?);
        let bad = matches!(compared(&of), Some(Place::Above | Place::Below)).then(|| "outside its limits".to_owned());
        Some(LeftOut { stage, bad, ..LeftOut::new(Why::Removed, self.name(&id, &of)) })
    }

    fn against(&self, id: &Uuid, of: &PointResult) -> String {
        let outdated = self.states.get(id).filter(|state| **state != "current");
        let outdated = outdated.map(|_| "the alignment has changed since, so evaluate the place again".to_owned());
        let all = outdated
            .into_iter()
            .chain(of.judged.told.reasons().map(|(_, means, _)| means.to_owned()))
            .chain(of.note.clone());
        let all: Vec<String> = all.collect();
        if all.is_empty() {
            "nothing was found".to_owned()
        } else {
            all.join("; ")
        }
    }

    pub fn rows(&self) -> Result<Vec<Vec<CValue>>, BusError> {
        let row = |(id, of): &(Uuid, PointResult)| {
            let place = compared(of);
            let bold = |cell| if place == Some(Place::Inside) { cell } else { strong(cell) };
            let at = of.position.map(|x| format!("{:.3}", x * 1e3 + 0.)).join(", ");
            let value = match of.value {
                Some(value) => millimetres(Some(value))?,
                None => "no value".to_owned(),
            };
            let limits = [of.judged.lower, of.judged.upper].map(|limit| millimetres(Some(limit)));
            let [lower, upper] = limits;
            let mut row = vec![
                bold(cell(&format!("{} at {at} mm", self.name(id, of)))),
                bold(number(&value)),
                cell(&format!("min {}, max {}", lower?, upper?)),
                bold(cell(place.map_or("nothing to compare", Place::words))),
                cell(&of.judged.told.words()),
                cell(&self.against(id, of)),
            ];
            if let Some(stages) = &self.stages {
                row.insert(1, cell(stages.get(id).map_or("", String::as_str)));
            }
            Ok(row)
        };
        self.results.iter().map(row).collect()
    }

    /// What a person should know first: the places that are outside their limits and those without a value.
    pub fn first(&self) -> Vec<String> {
        let all = self.results.len();
        let line = |what: [&str; 2], is: &dyn Fn(&PointResult) -> bool| {
            let found: Vec<String> =
                self.results.iter().filter(|(_, r)| is(r)).map(|(id, r)| self.name(id, r)).collect();
            let more = found.len().checked_sub(NAMED).filter(|n| *n > 0).map(|n| format!(" and {n} more"));
            let named = found.get(..NAMED).unwrap_or(&found).join(", ");
            let verb = if found.len() == 1 { what[0] } else { what[1] };
            let places = if all == 1 { "place" } else { "places" };
            let line =
                format!("{} of {all} {places} on a scan {verb}: {named}{}.", found.len(), more.unwrap_or_default());
            (!found.is_empty()).then_some(line)
        };
        let outside = line(["is outside its limits", "are outside their limits"], &|r| {
            matches!(compared(r), Some(Place::Above | Place::Below))
        });
        let missing = line(["has no value", "have no value"], &|r| r.value.is_none());
        outside.into_iter().chain(missing).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_without_a_name_have_a_number_of_their_own() {
        let id = |n: u128| Uuid::from_u128(n);
        let all = [(id(9), None), (id(3), None), (id(4), Some("place 2")), (id(5), None), (id(6), Some("Foot"))];
        assert_eq!(numbers(all.into_iter()), BTreeMap::from([(id(3), 1), (id(5), 3), (id(9), 4)]));
    }
}
