//! What a project has and a report does not show. A person who measured something and does not find it in the
//! report has to be told, by the report and by the program that made it.

use super::about::{count, names};
use super::measured::name;
use fid_construct_cmd::relate::RELATION_TYPES;
use fid_geo_cmd::given::POINT_SET_TYPE;
use fid_project::{Tree, Uuid};
use std::collections::BTreeSet;

/// One thing that the report does not show, with its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum LeftOut {
    /// A distance or an angle whose features have changed since.
    Outdated(String),
    /// One that has no value.
    NoValue(String),
    /// One in a form that this version cannot show.
    Unreadable(String),
    Feature(String),
    PointSet(String),
    Mesh(String),
    /// A scan or a CAD model that no scan comparison used.
    Scan(String),
    Plan(String),
    Other(String),
}

impl LeftOut {
    fn name(&self) -> &str {
        let (Self::Outdated(name)
        | Self::NoValue(name)
        | Self::Unreadable(name)
        | Self::Feature(name)
        | Self::PointSet(name)
        | Self::Mesh(name)
        | Self::Scan(name)
        | Self::Plan(name)
        | Self::Other(name)) = self;
        name
    }

    /// Whether a value is missing, not only what it was made from.
    fn value(&self) -> bool {
        matches!(self, Self::Outdated(_) | Self::NoValue(_) | Self::Unreadable(_))
    }

    /// The sentence about all things of this kind.
    fn said(&self, names: &str, n: usize) -> String {
        let one = n == 1;
        let (what, why) = match self {
            Self::Outdated(_) if one => {
                ("measured value", " because what it was measured from has changed since. Measure it again")
            }
            Self::Outdated(_) => {
                ("measured value", " because what they were measured from has changed since. Measure them again")
            }
            Self::NoValue(_) if one => ("distance or angle", " because it has no value"),
            Self::NoValue(_) => ("distances or angles", " because they have no value"),
            Self::Unreadable(_) if one => ("measured value", " because this version cannot show it"),
            Self::Unreadable(_) => ("measured value", " because this version cannot show them"),
            Self::Feature(_) if one => {
                return format!("The position, direction and size of 1 feature are not in this report: {names}.")
            }
            Self::Feature(_) => {
                return format!("The positions, directions and sizes of {n} features are not in this report: {names}.")
            }
            Self::PointSet(_) => ("point set", ""),
            Self::Mesh(_) if one => ("mesh", ""),
            Self::Mesh(_) => ("meshes", ""),
            Self::Scan(_) if one => ("scan or model", " because it was not compared"),
            Self::Scan(_) => ("scans or models", " because they were not compared"),
            Self::Plan(_) => ("QIF document", ""),
            Self::Other(_) => ("other element", ""),
        };
        let how_many = if what.ends_with('s') { format!("{n} {what}") } else { count(n, what) };
        format!("{how_many} {} not in this report{why}: {names}.", if one { "is" } else { "are" })
    }
}

/// The elements of the stages `live` that no part of a report shows. Distances, angles and imported results are
/// not among them, since `Data` knows which of those it shows, nor are the scans `known`.
pub(super) fn elements(tree: &Tree, live: &BTreeSet<Uuid>, known: &BTreeSet<Uuid>) -> Vec<LeftOut> {
    let kind = |id: &Uuid| {
        let element = tree.element(id)?;
        let mut slots = element.slots().iter();
        if known.contains(id) || !slots.any(|(stage, slot)| live.contains(stage) && slot.digest.is_some()) {
            return None;
        }
        let of: fn(String) -> LeftOut = match element.type_id() {
            // How something is shown, not something that was measured.
            other if RELATION_TYPES.contains(&other) || other.starts_with("view.") => return None,
            "results.transcribed_result" | "results.transcription_record" | "qif.entity" => return None,
            feature if feature.starts_with("feature.") => LeftOut::Feature,
            POINT_SET_TYPE => LeftOut::PointSet,
            crate::scan_mesh::MESH_TYPE => LeftOut::Mesh,
            "qif.document" => LeftOut::Plan,
            _ => LeftOut::Other,
        };
        Some(of(name(tree, id)))
    };
    tree.tree_order().iter().filter_map(kind).collect()
}

/// A line for each kind of `all`, the missing values first. With `values` only those lines.
pub(super) fn lines(all: &[LeftOut], values: bool) -> Vec<String> {
    let mut all: Vec<&LeftOut> = all.iter().filter(|l| l.value() || !values).collect();
    // The names of a kind stay in the order of the project.
    all.sort_by_key(|l| rank(l));
    let kinds = all.chunk_by(|a, b| rank(a) == rank(b));
    kinds
        .filter_map(|of| {
            let names = names(of.iter().map(|l| (Some(l.name()), None)), of.len());
            of.first().map(|first| first.said(&names, of.len()))
        })
        .collect()
}

fn rank(of: &LeftOut) -> usize {
    match of {
        LeftOut::Outdated(_) => 0,
        LeftOut::NoValue(_) => 1,
        LeftOut::Unreadable(_) => 2,
        LeftOut::Feature(_) => 3,
        LeftOut::PointSet(_) => 4,
        LeftOut::Mesh(_) => 5,
        LeftOut::Scan(_) => 6,
        LeftOut::Plan(_) => 7,
        LeftOut::Other(_) => 8,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_left_out_is_counted_and_named() {
        let s = str::to_owned;
        let all = [
            LeftOut::PointSet(s("Top points")),
            LeftOut::Feature(s("Top")),
            LeftOut::Outdated(s("Height")),
            LeftOut::Feature(s("Hole")),
            LeftOut::Outdated(s("Width")),
            LeftOut::NoValue(s("Angle")),
        ];
        let values = [
            "2 measured values are not in this report because what they were measured from has changed since. \
             Measure them again: Height, Width.",
            "1 distance or angle is not in this report because it has no value: Angle.",
        ];
        assert_eq!(lines(&all, true), values);
        let said = lines(&all, false);
        assert_eq!(said[..2], values);
        assert_eq!(
            said[2..],
            [
                "The positions, directions and sizes of 2 features are not in this report: Top, Hole.",
                "1 point set is not in this report: Top points."
            ]
        );
        assert!(lines(&[], false).is_empty());
    }
}
