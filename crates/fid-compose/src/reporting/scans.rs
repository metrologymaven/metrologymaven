//! The scan comparisons of a project, as the facts that a report shows of each.

use crate::inspection::align::{Behind, Poses};
use crate::interop::bad;
use fid_bus::error::BusError;
use fid_bus::handler::{HandlerCtx, HandlerError, StateView};
use fid_canon::CValue::{Arr, Obj, Str};
use fid_num::fmt::{format, FormatSpec, FormatterId, Precision, Unit};
use fid_project::{Tree, Uuid};
use fid_scan_cmd::limits::{Band, Counts};
use fid_scan_cmd::Element;
use fid_scan_cmp::DeviationField;
use std::collections::{BTreeMap, BTreeSet};

/// What is known, and what it is.
pub(super) type Facts = Vec<(String, String)>;

/// Millimetres to 0.1 µm. `None` stands for a comparison without a compared point.
pub(super) fn millimetres(metres: Option<f64>) -> Result<String, BusError> {
    metres.map_or_else(|| Ok("none, because no point was compared".to_owned()), length)
}

/// Millimetres to 0.1 µm.
pub(super) fn length(metres: f64) -> Result<String, BusError> {
    let spec = FormatSpec {
        formatter: FormatterId::LENGTH_V1,
        unit: Unit::Mm,
        precision: Precision::Decimals(4),
        limits: None,
    };
    let shown = format(metres, &spec).map_err(|_| bad("a deviation cannot be shown"))?;
    Ok(format!("{} mm", shown.value))
}

/// What keeps a comparison from being good as it is. The worst comes first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Open {
    Deleted,
    Outdated,
    Unfollowed,
    Proposed,
}

impl Open {
    const ALL: [Self; 4] = [Self::Deleted, Self::Outdated, Self::Unfollowed, Self::Proposed];

    /// All that is open about a comparison in the alignment `id`. "identity" stands for none.
    fn of(id: &str, behind: Option<&Behind>) -> Vec<Self> {
        let Some(behind) = behind else {
            return if id == "identity" { vec![] } else { vec![Self::Unfollowed] };
        };
        let found = [
            (behind.deleted, Self::Deleted),
            (!behind.current && !behind.deleted, Self::Outdated),
            (behind.proposed, Self::Proposed),
        ];
        found.into_iter().filter(|(is, _)| *is).map(|(_, open)| open).collect()
    }

    /// The sentence about the comparisons `numbers`.
    fn said(self, numbers: &[usize]) -> String {
        let of = numbers.iter().map(usize::to_string).collect::<Vec<_>>().join(", ");
        match (self, numbers.len() == 1) {
            (Self::Deleted, true) => {
                format!("The alignment of scan comparison {of} was deleted. Do not use the deviations; compare again.")
            }
            (Self::Deleted, false) => format!(
                "The alignments of scan comparisons {of} were deleted. Do not use the deviations; compare again."
            ),
            (Self::Outdated, true) => format!(
                "Scan comparison {of} is outdated: its alignment, or what went into it, has changed since. Do not \
                 use the deviations; compare again."
            ),
            (Self::Outdated, false) => format!(
                "Scan comparisons {of} are outdated: their alignments, or what went into them, have changed since. \
                 Do not use the deviations; compare again."
            ),
            (Self::Unfollowed, true) => format!(
                "This project does not follow what became of the alignment of scan comparison {of}: it can have \
                 changed since."
            ),
            (Self::Unfollowed, false) => format!(
                "This project does not follow what became of the alignments of scan comparisons {of}: they can have \
                 changed since."
            ),
            (Self::Proposed, true) => format!(
                "The alignment of scan comparison {of} is only proposed: an agent or a script made or changed it, \
                 and nobody has adopted it."
            ),
            (Self::Proposed, false) => format!(
                "The alignments of scan comparisons {of} are only proposed: an agent or a script made or changed \
                 them, and nobody has adopted them."
            ),
        }
    }
}

/// The comparisons of a project.
#[derive(Default)]
pub(super) struct Comparisons {
    pub all: Vec<Facts>,
    /// What is open about them, each with the number of the comparison, counted from 1.
    pub open: Vec<(Open, usize)>,
    /// Results that cannot be read; each has a section of its own among `all`.
    pub unread: Vec<String>,
}

impl Comparisons {
    /// What a person must know before looking at the numbers, the worst first.
    pub fn first(&self) -> Vec<String> {
        /// More names say nothing more.
        const NAMES: usize = 5;
        let named: Vec<String> = self.unread.iter().take(NAMES).cloned().collect();
        let more = self.unread.len().saturating_sub(NAMES);
        let more = if more > 0 { format!(" and {more} more") } else { String::new() };
        let missing = match self.unread.len() {
            0 => None,
            1 => Some("1 result of a scan command cannot be read and is not in this report".to_owned()),
            n => Some(format!("{n} results of scan commands cannot be read and are not in this report")),
        };
        let missing = missing.map(|what| format!("{what}: {}{more}.", named.join(", ")));
        let numbers =
            |open: Open| self.open.iter().filter(|(o, _)| *o == open).map(|(_, n)| *n).collect::<Vec<usize>>();
        let found = Open::ALL.into_iter().map(|open| (open, numbers(open)));
        let open = found.filter(|(_, numbers)| !numbers.is_empty()).map(|(open, numbers)| open.said(&numbers));
        missing.into_iter().chain(open).collect()
    }
}

/// A doubt that was recorded with a comparison, in words.
fn doubt(code: &str) -> String {
    match code {
        "coarse_alignment" => "It is only a rough one.".to_owned(),
        "poor_fit" => "The parts fit badly in it.".to_owned(),
        fid_align::OLD_321_ORIGIN => format!("{}.", fid_align::OLD_321_ORIGIN_WORDS),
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
    if behind.deleted {
        said.push_str("DELETED: it is not in the project any more. ");
    } else if !behind.current {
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
    limits: Option<(Band, Counts)>,
) -> Result<Facts, BusError> {
    let stats = field.stats().map_err(|_| bad("the deviations cannot be summed up"))?;
    let from = field.provenance();
    let reference = elements.iter().find(|(_, element)| element.digest() == from.nominal_digest);
    let reference = reference
        .map_or_else(|| "not in the project any more".to_owned(), |(id, element)| name(tree, id, Some(element)));
    let made_from = applied.behind.iter().flat_map(|b| &b.from);
    let made_from: Vec<String> = made_from.map(|id| name(tree, id, elements.get(id))).collect();
    // A smallest, largest or mean value of a part of the points says so itself, also where only that line is read.
    let of = |value: Option<f64>| -> Result<String, BusError> {
        let shown = millimetres(value)?;
        let all = stats.valid + stats.no_match;
        Ok(if value.is_some() && stats.no_match > 0 {
            format!("{shown}, of {} of {all} points; the others have no deviation", stats.valid)
        } else {
            shown
        })
    };
    let mut what = vec![
        ("Scan", name(tree, actual, elements.get(actual))),
        ("Reference", reference),
        ("Points compared", stats.valid.to_string()),
        ("Points without a match", stats.no_match.to_string()),
        ("Points left out", stats.excluded.to_string()),
        ("Smallest deviation", of(stats.min)?),
        ("Largest deviation", of(stats.max)?),
        ("Mean deviation", of(stats.mean)?),
        ("Uncertainty", "not evaluated".to_owned()),
        ("Alignment", alignment(&from.alignment_id, applied.behind.as_ref(), &made_from, &applied.doubts)),
        ("Method", from.algorithm_id.to_string()),
        ("Search distance", millimetres(Some(from.max_distance_m))?),
    ];
    // Without limits nothing is said of any.
    if let Some((band, points)) = limits {
        let after = what.iter().position(|(what, _)| *what == "Uncertainty").unwrap_or(what.len());
        what.splice(after..after, [("Limits", band.stated()), ("Points outside the limits", points.outside_words())]);
    }
    // Said only where it is so, right below the points that they are among.
    let below = what.iter().position(|(what, _)| *what == "Points left out").unwrap_or(what.len());
    what.splice(below..below, unsure(field)?);
    Ok(what.into_iter().map(|(what, is)| (what.to_owned(), is)).collect())
}

/// What a person must know of points without an answer, and of deviations that the reference itself makes uncertain.
fn unsure(field: &DeviationField) -> Result<Vec<(&'static str, String)>, BusError> {
    let mut out = Vec::new();
    let lost = field.not_judged().len();
    if lost > 0 {
        let said = format!(
            "{lost} of the points without a match. No nearest point of the reference was found for them, so no \
             deviation is known there, and they are within no limits."
        );
        out.push(("Points not judged", said));
    }
    let beyond = field.beyond_edge();
    if beyond > 0 {
        let said = format!(
            "{beyond} of the points without a match. They lie beyond the edge of the reference or over a hole in it, \
             where there is nothing to compare with."
        );
        out.push(("Points beyond the edge", said));
    }
    let loose = field.at_loose_edges();
    if let Some(most) = loose.iter().map(|x| x.1).max_by(f64::total_cmp) {
        let said = format!(
            "{}, measured to edges of the reference that lie off their faces. They are uncertain by up to {}.",
            loose.len(),
            millimetres(Some(most))?
        );
        out.push(("Uncertain deviations", said));
    }
    Ok(out)
}

/// What the report of a run says of a scan.
type Remark<'a> = &'a dyn Fn(&Uuid) -> Option<String>;

/// Which results a report shows, and what the report of a run says of the scans in them.
pub(super) struct Wanted<'a> {
    /// `None` for all.
    pub only: Option<&'a BTreeSet<Uuid>>,
    pub remark: Remark<'a>,
    pub of_reference: Remark<'a>,
}

/// Every comparison at the head of `view`, in the order of their IDs, or those among `only`.
pub(super) fn read(
    host: &crate::scan::Host,
    poses: &Poses,
    view: &dyn StateView,
    ctx: &HandlerCtx,
    tree: &Tree,
    Wanted { only, remark, of_reference }: &Wanted<'_>,
    points: &mut super::places::Points,
) -> Result<Comparisons, BusError> {
    let told = |e: HandlerError| match e {
        HandlerError::Refused(e) => e,
        _ => bad("the scans of the project cannot be read"),
    };
    let state = host.snapshot(view, ctx.cancel()).map_err(told)?;
    points.fill(&state.project, *only);
    let elements = &state.project.elements;
    let fields = || {
        let of_run = elements.iter().filter(|(id, _)| only.is_none_or(|only| only.contains(*id)));
        of_run.filter_map(|(id, element)| match element {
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
        let mut said = facts(actual, field, elements, tree, &applied, state.project.within_limits(*id))?;
        // Right below the name of the scan, before any number.
        if let Some(what) = remark(actual) {
            said.insert(said.len().min(1), ("Remark on the scan".to_owned(), what));
        }
        let nominal = field.provenance().nominal_digest;
        let reference = elements.iter().find(|(_, element)| element.digest() == nominal).map(|(id, _)| id);
        if let Some(what) = reference.and_then(of_reference) {
            let at = said.iter().position(|(what, _)| what == "Reference").map_or(said.len(), |at| at + 1);
            said.insert(at, ("Remark on the reference".to_owned(), what));
        }
        out.all.push(said);
        let open = Open::of(&field.provenance().alignment_id, applied.behind.as_ref());
        out.open.extend(open.into_iter().map(|open| (open, out.all.len())));
    }
    // What could not be read is named, so that nobody takes the report for complete.
    for (id, why) in state.unread.iter().filter(|(id, _)| only.is_none_or(|only| only.contains(*id))) {
        // A place by the name that a person gave it.
        let name = state.called.get(id).cloned().unwrap_or_else(|| id.to_string());
        out.unread.push(name.clone());
        out.all.push(vec![("Result".to_owned(), name), ("Not shown".to_owned(), format!("{why}."))]);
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
            deleted: false,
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
    fn what_is_open_is_said_the_worst_first() {
        let of =
            |open: &[(Open, usize)]| Comparisons { all: vec![vec![]; 3], open: open.to_vec(), unread: vec![] }.first();
        assert!(of(&[]).is_empty());
        let one = "Scan comparison 2 is outdated: its alignment, or what went into it, has changed since. Do not use \
                   the deviations; compare again.";
        assert_eq!(of(&[(Open::Outdated, 2)]), [one]);
        let all = of(&[
            (Open::Proposed, 1),
            (Open::Unfollowed, 2),
            (Open::Outdated, 1),
            (Open::Deleted, 3),
            (Open::Proposed, 3),
            (Open::Outdated, 3),
        ]);
        let starts = [
            "The alignment of scan comparison 3 was deleted.",
            "Scan comparisons 1, 3 are outdated: their",
            "This project does not follow what became of the alignment of scan comparison 2: it can",
            "The alignments of scan comparisons 1, 3 are only proposed: an agent",
        ];
        assert_eq!(all.len(), starts.len());
        assert!(all.iter().zip(starts).all(|(said, start)| said.starts_with(start)), "{all:?}");
    }

    #[test]
    fn everything_that_is_open_about_an_alignment_is_found() {
        let behind = |proposed, current, deleted| Behind {
            kind: "Best fit".to_owned(),
            recalled: None,
            from: vec![],
            proposed,
            current,
            deleted,
        };
        assert_eq!(Open::of("identity", None), []);
        assert_eq!(Open::of(ID, None), [Open::Unfollowed]);
        assert_eq!(Open::of(ID, Some(&behind(false, true, false))), []);
        assert_eq!(Open::of(ID, Some(&behind(true, true, false))), [Open::Proposed]);
        assert_eq!(Open::of(ID, Some(&behind(true, false, false))), [Open::Outdated, Open::Proposed]);
        assert_eq!(Open::of(ID, Some(&behind(true, false, true))), [Open::Deleted, Open::Proposed]);
        let shown = alignment(ID, Some(&behind(false, false, true)), &[], &[]);
        assert!(shown.starts_with("DELETED: ") && !shown.contains("OUTDATED"), "{shown}");
    }
}
