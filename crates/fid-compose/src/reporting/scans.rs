//! The scan comparisons of a project, as the facts that a report shows of each.

use crate::interop::bad;
use fid_bus::error::BusError;
use fid_bus::handler::{CancelToken, HandlerError, StateView};
use fid_num::fmt::{format, FormatSpec, FormatterId, Precision, Unit};
use fid_project::{Tree, Uuid};
use fid_scan_cmd::Element;
use fid_scan_cmp::DeviationField;
use std::collections::BTreeMap;

/// What is known, and what it is.
pub(super) type Facts = Vec<(String, String)>;

/// Millimetres to 0.1 µm. `None` stands for a comparison without a compared point.
pub(super) fn millimetres(metres: Option<f64>) -> Result<String, BusError> {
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

/// What a comparison says about the alignment that it used. "identity" stands for none.
fn alignment(id: &str) -> String {
    match id {
        "identity" => "None. The scan was compared in the coordinates that it came in.".to_owned(),
        id => format!("{id}. This report did not check how good this alignment is."),
    }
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
        // None of these is the scan or the reference of a comparison.
        Some(
            Element::Field { .. }
            | Element::Alignment { .. }
            | Element::Section(_)
            | Element::SectionComparison { .. }
            | Element::Slice(_)
            | Element::Thickness { .. }
            | Element::Record(_)
            | Element::Region(_),
        ) => "element without a name",
        None => "not in the project any more",
    };
    let id = id.to_string();
    format!("{what} ({})", id.split('-').next().unwrap_or(&id))
}

fn facts(
    actual: &Uuid,
    field: &DeviationField,
    elements: &BTreeMap<Uuid, Element>,
    tree: &Tree,
) -> Result<Facts, BusError> {
    let stats = field.stats().map_err(|_| bad("the deviations cannot be summed up"))?;
    let from = field.provenance();
    let reference = elements.iter().find(|(_, element)| element.digest() == from.nominal_digest);
    let reference = reference
        .map_or_else(|| "not in the project any more".to_owned(), |(id, element)| name(tree, id, Some(element)));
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
        ("Alignment", alignment(&from.alignment_id)),
        ("Method", from.algorithm_id.to_string()),
        ("Search distance", millimetres(Some(from.max_distance_m))?),
    ];
    Ok(what.into_iter().map(|(what, is)| (what.to_owned(), is)).collect())
}

/// Every comparison at the head of `view`, in the order of their IDs.
pub(super) fn read(
    host: &crate::scan::Host,
    view: &dyn StateView,
    tree: &Tree,
    stop: &CancelToken,
    points: &mut super::places::Points,
) -> Result<Vec<Facts>, BusError> {
    let state = host.snapshot(view, stop).map_err(|e| match e {
        HandlerError::Refused(e) => e,
        _ => bad("the scans of the project cannot be read"),
    })?;
    points.fill(&state.project);
    let elements = &state.project.elements;
    let fields = elements.values().filter_map(|element| match element {
        Element::Field { actual, field } => Some(facts(actual, field, elements, tree)),
        _ => None,
    });
    // What could not be read is named, so that nobody takes the report for complete.
    let unread = state
        .unread
        .iter()
        .map(|(id, why)| Ok(vec![("Result".to_owned(), id.to_string()), ("Not shown".to_owned(), format!("{why}."))]));
    fields.chain(unread).collect()
}

#[cfg(test)]
mod tests {
    /// An alignment that nobody checked is named, and the report says that it was not checked.
    #[test]
    fn a_comparison_names_its_alignment_and_that_nobody_checked_it() {
        let id = "019a9a9b-0004-7001-8000-000000000001";
        let shown = super::alignment(id);
        assert!(shown.starts_with(id), "{shown}");
        assert!(shown.ends_with("This report did not check how good this alignment is."), "{shown}");
        assert!(super::alignment("identity").starts_with("None. "));
    }
}
