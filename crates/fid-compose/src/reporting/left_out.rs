//! What a project has and a report does not show. A person who measured something and does not find it in the
//! report has to be told, by the report and by the program that made it.

use super::about::{count, listed, MAX_NAMES};
use super::measured::name;
use super::run::OfRun;
use super::scans::Comparisons;
use fid_construct_cmd::relate::RELATION_TYPES;
use fid_geo_cmd::given::POINT_SET_TYPE;
use fid_project::{Tree, Uuid};
use std::collections::BTreeSet;

/// Most names of a kind in the list of everything that is missing. Of values that need a look every one is named.
const MAX_ALL: usize = 200;

/// Why something is missing. The order is that of the lines: missing values first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Why {
    /// A distance or an angle whose features have changed since.
    Outdated,
    /// One that has no value.
    NoValue,
    /// One in a form that this version cannot show.
    Unreadable,
    /// A value of a stage that was removed from the project.
    Removed,
    /// A scan comparison of such a stage.
    RemovedComparison,
    /// Something else that was measured on a scan, such as a wall thickness, by what it is.
    ScanResult,
    Feature,
    PointSet,
    Mesh,
    /// A scan or a CAD model that no scan comparison of the report used.
    Scan,
    /// What was made from a scan and holds no result of its own, such as a label, by what it is.
    ScanDetail,
    Plan,
    Other,
}

/// One thing that the report does not show, with its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LeftOut {
    pub why: Why,
    pub name: String,
    /// The stage in which it was measured, if the project has several.
    pub stage: Option<String>,
    /// Why a person should look at the value first, such as `outside its limits`.
    pub bad: Option<String>,
}

impl LeftOut {
    pub(super) fn new(why: Why, name: String) -> LeftOut {
        LeftOut { why, name, stage: None, bad: None }
    }

    /// What stands behind its name.
    fn note(&self) -> Option<String> {
        match (&self.bad, &self.stage) {
            (Some(bad), Some(stage)) => Some(format!("{bad} in {stage}")),
            (one, other) => one.clone().or_else(|| other.clone()),
        }
    }
}

impl Why {
    /// Whether a value is missing, not only what it was made from.
    fn value(self) -> bool {
        self <= Why::ScanResult
    }

    /// What stands after the number of things with the same name.
    fn several(self) -> &'static str {
        match self {
            Why::ScanResult | Why::ScanDetail => "of this kind",
            _ if self.value() => "values",
            _ => "of this name",
        }
    }

    /// The sentence about all `n` things of this kind.
    fn said(self, names: &str, n: usize) -> String {
        let one = n == 1;
        let (what, why) = match self {
            Why::Outdated if one => {
                ("measured value", " because what it was measured from has changed since. Measure it again")
            }
            Why::Outdated => {
                ("measured value", " because what they were measured from has changed since. Measure them again")
            }
            Why::NoValue if one => ("distance or angle", " because it has no value"),
            Why::NoValue => ("distances or angles", " because they have no value"),
            Why::Unreadable if one => ("measured value", " because this version cannot show it"),
            Why::Unreadable => ("measured value", " because this version cannot show them"),
            Why::Removed if one => ("value", " because its stage was removed"),
            Why::Removed => ("value", " because their stages were removed"),
            Why::RemovedComparison if one => ("scan comparison", " because its stage was removed"),
            Why::RemovedComparison => ("scan comparison", " because their stages were removed"),
            Why::ScanResult => ("other scan result", ""),
            Why::Feature if one => {
                return format!("The position, direction and size of 1 feature are not in this report: {names}.")
            }
            Why::Feature => {
                return format!("The positions, directions and sizes of {n} features are not in this report: {names}.")
            }
            Why::PointSet => ("point set", ""),
            Why::Mesh if one => ("mesh", ""),
            Why::Mesh => ("meshes", ""),
            Why::Scan if one => ("scan or model", " because no scan comparison used it"),
            Why::Scan => ("scans or models", " because no scan comparison used them"),
            Why::ScanDetail if one => ("thing made from a scan", ""),
            Why::ScanDetail => ("things made from scans", ""),
            Why::Plan => ("QIF document", ""),
            Why::Other => ("other element", ""),
        };
        let how_many = if what.ends_with('s') { format!("{n} {what}") } else { count(n, what) };
        format!("{how_many} {} not in this report{why}: {names}.", if one { "is" } else { "are" })
            .replace(": \n", ":\n")
    }
}

/// The elements that no part of a report shows. Distances, angles and imported results are
/// not among them, since `Data` knows which of those it shows, nor are the elements that `scans` knows. A report of a run names
/// only what the run has, and shows its features.
pub(super) fn elements(tree: &Tree, scans: &Comparisons, only: Option<&OfRun>) -> Vec<LeftOut> {
    let kind = |id: &Uuid| {
        let element = tree.element(id)?;
        if only.is_some_and(|only| !only.others.contains(id)) {
            return None;
        }
        if scans.elements.contains(id) || !element.slots().values().any(|slot| slot.digest.is_some()) {
            return None;
        }
        let why = match element.type_id() {
            // How something is shown, not something that was measured.
            other if RELATION_TYPES.contains(&other) || other.starts_with("view.") => return None,
            "results.transcribed_result" | "results.transcription_record" | "qif.entity" => return None,
            feature if feature.starts_with("feature.") => Why::Feature,
            POINT_SET_TYPE => Why::PointSet,
            crate::scan_mesh::MESH_TYPE => Why::Mesh,
            fid_io_cad::doc::ELEMENT_TYPE => Why::Scan,
            "qif.document" => Why::Plan,
            _ => Why::Other,
        };
        Some(LeftOut::new(why, scans.names.get(id).cloned().unwrap_or_else(|| name(tree, id))))
    };
    tree.tree_order().iter().filter_map(kind).collect()
}

/// A line for each kind of `all`, the missing values first. With `values` only those lines and the kinds of
/// which something is outside its limits, and only the first names of each. What a person should look at first is always named.
pub(super) fn lines(all: &[LeftOut], values: bool) -> Vec<String> {
    let look: BTreeSet<Why> = all.iter().filter(|l| l.bad.is_some()).map(|l| l.why).collect();
    let mut all: Vec<&LeftOut> = all.iter().filter(|l| l.why.value() || look.contains(&l.why) || !values).collect();
    // The names of a kind stay in the order of the project, those with a reason to look first.
    all.sort_by_key(|l| (l.why, l.bad.is_none()));
    let kinds = all.chunk_by(|a, b| a.why == b.why);
    kinds
        .filter_map(|of| {
            let why = of.first()?.why;
            let bad = of.iter().filter(|l| l.bad.is_some()).count();
            let most = bad.max(if values { MAX_NAMES } else { MAX_ALL });
            // Several of them with numbers in their notes cannot be read in one sentence.
            let (long, short): (Vec<&LeftOut>, Vec<&LeftOut>) =
                of.iter().partition(|l| l.bad.as_ref().is_some_and(|bad| bad.contains(": ")));
            if long.len() > 1 {
                let mut items: Vec<String> = long.iter().map(|l| (l.name.as_str(), l.note())).map(item).collect();
                if !short.is_empty() {
                    let rows = short.iter().map(|l| (Some(l.name.as_str()), l.note()));
                    items.push(listed(rows, short.len(), why.several(), most));
                }
                return Some(why.said(&format!("\n- {}", items.join("\n- ")), of.len()));
            }
            let names = listed(of.iter().map(|l| (Some(l.name.as_str()), l.note())), of.len(), why.several(), most);
            Some(why.said(&names, of.len()))
        })
        .collect()
}

fn item((name, note): (&str, Option<String>)) -> String {
    format!("{name}, {}", note.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn several_results_with_numbers_have_a_line_each() {
        let of = |bad: Option<&str>| LeftOut {
            bad: bad.map(str::to_owned),
            ..LeftOut::new(Why::ScanResult, "statistics of a wall thickness".to_owned())
        };
        let mut all = vec![of(Some("outside its limits: 4 points are below 1.0 mm")), of(None)];
        let one =
            "2 other scan results are not in this report: statistics of a wall thickness (2 of this kind, outside \
                   its limits: 4 points are below 1.0 mm).";
        assert_eq!(lines(&all, true), [one]);
        all.push(of(Some("outside its limits: 1 point is above 3.0 mm")));
        let list = "3 other scan results are not in this report:\n\
                    - statistics of a wall thickness, outside its limits: 4 points are below 1.0 mm\n\
                    - statistics of a wall thickness, outside its limits: 1 point is above 3.0 mm\n\
                    - statistics of a wall thickness.";
        assert_eq!(lines(&all, true), [list]);
    }

    #[test]
    fn everything_left_out_is_counted_and_named() {
        let of = |why, name: &str, stage: Option<&str>| LeftOut {
            stage: stage.map(str::to_owned),
            ..LeftOut::new(why, name.to_owned())
        };
        let all = [
            of(Why::PointSet, "Top points", None),
            of(Why::Feature, "Top", None),
            of(Why::Outdated, "Height", None),
            of(Why::Feature, "Hole", None),
            of(Why::Feature, "Hole", None),
            of(Why::Outdated, "Width", Some("Op 20")),
            of(Why::NoValue, "Angle", None),
            of(Why::Removed, "Bore", Some("Op 30")),
        ];
        let values = [
            "2 measured values are not in this report because what they were measured from has changed since. \
             Measure them again: Height, Width (Op 20).",
            "1 distance or angle is not in this report because it has no value: Angle.",
            "1 value is not in this report because its stage was removed: Bore (Op 30).",
        ];
        assert_eq!(lines(&all, true), values);
        let said = lines(&all, false);
        assert_eq!(said[..3], values);
        assert_eq!(
            said[3..],
            [
                "The positions, directions and sizes of 3 features are not in this report: Top, Hole (2 of this name).",
                "1 point set is not in this report: Top points."
            ]
        );
        assert!(lines(&[], false).is_empty());
    }

    /// A kind that holds no value is on the first page too when one of it is outside its limits.
    #[test]
    fn what_is_outside_is_on_the_first_page_whatever_it_is() {
        let mut all: Vec<LeftOut> = (1..=7).map(|n| LeftOut::new(Why::ScanDetail, format!("label {n}"))).collect();
        assert!(lines(&all, true).is_empty());
        all[6].bad = Some("outside its limits".to_owned());
        let first = "7 things made from scans are not in this report: label 7 (outside its limits), label 1, label 2, \
                     label 3, label 4 and 2 more.";
        assert_eq!(lines(&all, true), [first]);
    }

    /// On the first page five names are enough, unless a value needs a look. The list under "Not in this report" has
    /// all of them.
    #[test]
    fn a_value_that_needs_a_look_is_always_named() {
        let mut all: Vec<LeftOut> = (1..=30).map(|n| LeftOut::new(Why::Removed, format!("C{n}"))).collect();
        all[28].bad = Some("outside its limits".to_owned());
        (all[29].bad, all[29].stage) = (Some("file says NOK".to_owned()), Some("Op 20".to_owned()));
        let first = lines(&all, true).join("\n");
        let names = "C29 (outside its limits), C30 (file says NOK in Op 20), C1, C2, C3 and 25 more.";
        assert!(first.ends_with(names), "{first}");
        let list = lines(&all, false).join("\n");
        assert!(list.contains("C1, C2, C3, C4") && list.ends_with("C27, C28."), "{list}");
        // More of them than a line has otherwise.
        all.iter_mut().for_each(|l| l.bad = Some("outside its limits".to_owned()));
        let first = lines(&all, true).join("\n");
        assert!(first.ends_with("C29 (outside its limits), C30 (outside its limits in Op 20)."), "{first}");
        // What has the same name has the note of each.
        let same = |stage: &str, bad: bool| LeftOut {
            stage: Some(stage.to_owned()),
            bad: bad.then(|| "outside its limits".to_owned()),
            ..LeftOut::new(Why::Removed, "Height".to_owned())
        };
        let mut all: Vec<_> = (1..=7).map(|n| same(&format!("Op {n}"), n == 7)).collect();
        let first = lines(&all, true).join("\n");
        assert!(
            first.contains("Height (7 values, outside its limits in Op 7, Op 1, Op 2, Op 3, Op 4, 2 more)"),
            "{first}"
        );
        all.iter_mut().for_each(|l| l.bad = Some("outside its limits".to_owned()));
        assert!(!lines(&all, true).join("\n").contains("more"));
    }
}
