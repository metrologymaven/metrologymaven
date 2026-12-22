//! The scan comparisons of a project, as the facts that a report shows of each.

use crate::inspection::align::{Behind, Poses};
use crate::interop::bad;
use fid_bus::error::BusError;
use fid_bus::handler::{HandlerCtx, HandlerError, StateView};
use fid_canon::CValue::{Arr, Obj, Str};
use fid_num::fmt::{format, FormatSpec, FormatterId, Precision, Unit};
use fid_project::{Tree, Uuid};
use fid_scan_cmd::Element;
use fid_scan_cmp::DeviationField;
use std::collections::BTreeMap;

/// What is known, and what it is.
pub(super) type Facts = Vec<(String, String)>;

/// Millimetres to 0.1 µm. `None` stands for a comparison without a compared point.
fn millimetres(metres: Option<f64>) -> Result<String, BusError> {
    let Some(metres) = metres else { return Ok("none, because no point was compared".to_owned()) };
    let spec = FormatSpec {
        formatter: FormatterId::LENGTH_V1,
        unit: Unit::Mm,
        precision: Precision::Decimals(4),
        limits: None,
    };
    let shown = format(metres, &spec).map_err(|_| bad("a deviation cannot be shown"))?;
    Ok(format!("{} mm", shown.value))
}

/// The comparisons of a project.
#[derive(Default)]
pub(super) struct Comparisons {
    pub all: Vec<Facts>,
    /// Which of them were made in an alignment that has changed since, counted from 1.
    pub outdated: Vec<usize>,
}

impl Comparisons {
    /// What a person must know before looking at the numbers.
    pub fn first(&self) -> Option<String> {
        let numbers = self.outdated.iter().map(usize::to_string).collect::<Vec<_>>().join(", ");
        let what = match self.outdated.len() {
            0 => return None,
            1 => format!("Scan comparison {numbers} is outdated: its alignment, or what went into it, has"),
            _ => format!("Scan comparisons {numbers} are outdated: their alignments, or what went into them, have"),
        };
        Some(format!("{what} changed since. Do not use the deviations; compare again."))
    }
}

/// A doubt that was recorded with a comparison, in words.
fn doubt(code: &str) -> String {
    match code {
        "coarse_alignment" => "It is only a rough one.".to_owned(),
        "poor_fit" => "The parts fit badly in it.".to_owned(),
        "actual_not_an_input" => "It was made from another scan.".to_owned(),
        "alignment_without_inputs" => {
            "It was made from numbers only, so nothing shows that it belongs to this scan.".to_owned()
        }
        other => format!("The project recorded a doubt about it that this version does not know: {other}."),
    }
}

/// What a comparison says about the alignment `id` that it used, with the names of what that was made from and
/// the doubts recorded with the comparison. "identity" stands for none.
fn alignment(id: &str, behind: Option<&Behind>, from: &[String], doubts: &[String]) -> String {
    /// More names say nothing more.
    const NAMES: usize = 3;
    if id == "identity" {
        return "None. The scan was compared in the coordinates that it came in.".to_owned();
    }
    let Some(behind) = behind else {
        return format!(
            "{id}. This project does not follow what became of this alignment: it can have changed since, and this \
             report did not check how good it is."
        );
    };
    let mut said = String::new();
    if !behind.current {
        said.push_str("OUTDATED: it, or what went into it, has changed since this comparison. ");
    }
    said.push_str(&behind.kind);
    if !from.is_empty() {
        let more = from.len().checked_sub(NAMES).filter(|n| *n > 0).map(|n| format!("{n} more"));
        let names: Vec<String> = from.iter().take(NAMES).cloned().chain(more).collect();
        said.push_str(&format!(", made from {}", names.join(", ")));
    }
    if let Some(name) = &behind.recalled {
        said.push_str(&format!(", by the saved method \"{name}\""));
    }
    said.push_str(&format!(" ({id})."));
    if behind.proposed {
        said.push_str(" Only proposed: an agent or a script made or changed it, and nobody has adopted it.");
    }
    for code in doubts {
        said.push(' ');
        said.push_str(&doubt(code));
    }
    said.push_str(" This report did not check how good this alignment is.");
    said
}

/// The name that a person gave the element. What was calculated has none: then what it is, with the start of
/// its ID to tell it from others.
fn name(tree: &Tree, id: &Uuid, element: Option<&Element>) -> String {
    let named = tree.element(id).map(|e| e.name().as_untrusted_str().trim()).filter(|name| !name.is_empty());
    if let Some(name) = named {
        return name.to_owned();
    }
    let what = match element {
        Some(Element::Cloud(_)) => "points calculated in this project",
        Some(Element::Mesh(_) | Element::DerivedMesh(_)) => "mesh calculated in this project",
        Some(Element::Cad { .. }) => "CAD model without a name",
        Some(Element::Field { .. } | Element::Alignment { .. }) => "element without a name",
        None if tree.element(id).is_some() => "element without a name",
        None => "not in the project any more",
    };
    let id = id.to_string();
    format!("{what} ({})", id.split('-').next().unwrap_or(&id))
}

/// What the project knows about the alignment of a comparison.
#[derive(Default)]
struct Applied {
    behind: Option<Behind>,
    doubts: Vec<String>,
}

fn facts(
    actual: &Uuid,
    field: &DeviationField,
    elements: &BTreeMap<Uuid, Element>,
    tree: &Tree,
    applied: &Applied,
) -> Result<Facts, BusError> {
    let stats = field.stats().map_err(|_| bad("the deviations cannot be summed up"))?;
    let from = field.provenance();
    let reference = elements.iter().find(|(_, element)| element.digest() == from.nominal_digest);
    let reference = reference
        .map_or_else(|| "not in the project any more".to_owned(), |(id, element)| name(tree, id, Some(element)));
    let made_from = applied.behind.iter().flat_map(|b| &b.from);
    let made_from: Vec<String> = made_from.map(|id| name(tree, id, elements.get(id))).collect();
    let what = [
        ("Scan", name(tree, actual, elements.get(actual))),
        ("Reference", reference),
        ("Points compared", stats.valid.to_string()),
        ("Points without a match", stats.no_match.to_string()),
        ("Points left out", stats.excluded.to_string()),
        ("Smallest deviation", millimetres(stats.min)?),
        ("Largest deviation", millimetres(stats.max)?),
        ("Mean deviation", millimetres(stats.mean)?),
        ("Uncertainty", "not evaluated".to_owned()),
        ("Alignment", alignment(&from.alignment_id, applied.behind.as_ref(), &made_from, &applied.doubts)),
        ("Method", from.algorithm_id.to_string()),
        ("Search distance", millimetres(Some(from.max_distance_m))?),
    ];
    Ok(what.into_iter().map(|(what, is)| (what.to_owned(), is)).collect())
}

/// Every comparison at the head of `view`, in the order of their IDs.
pub(super) fn read(
    host: &crate::scan::Host,
    poses: &Poses,
    view: &dyn StateView,
    ctx: &HandlerCtx,
    tree: &Tree,
) -> Result<Comparisons, BusError> {
    let told = |e: HandlerError| match e {
        HandlerError::Refused(e) => e,
        _ => bad("the scans of the project cannot be read"),
    };
    let state = host.snapshot(view, ctx.cancel()).map_err(told)?;
    let elements = &state.project.elements;
    let fields = || {
        elements.iter().filter_map(|(id, element)| match element {
            Element::Field { actual, field } => Some((id, actual, field)),
            _ => None,
        })
    };
    let records = crate::scan::alignment_records(view);
    // The alignments are read only if a comparison used one.
    let mut behind = match fields().any(|(id, ..)| records.contains_key(id)) {
        true => poses.behind(view, ctx).map_err(told)?,
        false => BTreeMap::new(),
    };
    let mut out = Comparisons::default();
    for (id, actual, field) in fields() {
        let doubts = match records.get(id) {
            Some(Obj(record)) => record.get("warnings").and_then(|w| if let Arr(w) = w { Some(w) } else { None }),
            _ => None,
        };
        let doubts = doubts.into_iter().flatten().filter_map(|w| if let Str(w) = w { Some(w.clone()) } else { None });
        let applied = Applied { behind: behind.remove(id), doubts: doubts.collect() };
        out.all.push(facts(actual, field, elements, tree, &applied)?);
        if applied.behind.is_some_and(|b| !b.current) {
            out.outdated.push(out.all.len());
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "019a9a9b-0004-7001-8000-000000000001";

    /// An alignment that nobody checked is named, and the report says that it was not checked.
    #[test]
    fn a_comparison_names_its_alignment_and_that_nobody_checked_it() {
        let shown = alignment(ID, None, &[], &[]);
        assert!(shown.starts_with(ID) && shown.contains("can have changed since"), "{shown}");
        assert!(shown.ends_with("this report did not check how good it is."), "{shown}");
        assert!(alignment("identity", None, &[], &[]).starts_with("None. "));

        let behind = |current, proposed| Behind {
            kind: "Best fit".to_owned(),
            recalled: Some("fixture 7".to_owned()),
            from: vec![],
            proposed,
            current,
        };
        let from = ["scan", "a", "b", "c", "d"].map(str::to_owned);
        assert_eq!(
            alignment(ID, Some(&behind(true, false)), &from, &[]),
            format!(
                "Best fit, made from scan, a, b, 2 more, by the saved method \"fixture 7\" ({ID}). This report did \
                 not check how good this alignment is."
            )
        );
        let codes = ["coarse_alignment", "poor_fit", "actual_not_an_input", "alignment_without_inputs", "new_doubt"];
        let shown = alignment(ID, Some(&behind(false, true)), &from[..1], &codes.map(str::to_owned));
        assert!(shown.starts_with("OUTDATED: "), "{shown}");
        for said in ["Only proposed", "a rough one", "fit badly", "another scan", "numbers only", "know: new_doubt"] {
            assert!(shown.contains(said), "{said}: {shown}");
        }
    }

    #[test]
    fn outdated_comparisons_are_counted() {
        let of = |outdated: &[usize]| Comparisons { all: vec![vec![]; 3], outdated: outdated.to_vec() }.first();
        assert_eq!(of(&[]), None);
        let one = "Scan comparison 2 is outdated: its alignment, or what went into it, has changed since. Do not use \
                   the deviations; compare again.";
        assert_eq!(of(&[2]).as_deref(), Some(one));
        let two = of(&[1, 3]).unwrap_or_default();
        assert!(two.starts_with("Scan comparisons 1, 3 are outdated: their alignments, or what"), "{two}");
    }
}
