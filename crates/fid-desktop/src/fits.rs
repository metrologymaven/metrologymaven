//! What the window says about the alignments of the project, and which of them its forms offer. Where they put
//! the parts is in [`fid_compose::Moves`], which pictures and films use too.
use crate::guide::Fitted;
use crate::names::say;
use fid_compose::{beginnings, DisplayFrame, Fit, Made, MappedField, Moves};
use fid_shell::{Args, ElementTree, StepState, UiText};
use fid_uuid::Uuid;
use std::collections::{BTreeMap, BTreeSet};

/// The alignments that say nothing about the step of the fit: those that a later fit of the same scan to the same
/// target replaced, and a rough move, which is no fit yet.
pub(crate) fn replaced(fits: &[Fit], made: &[Made]) -> BTreeSet<String> {
    let from = beginnings(made);
    let start = |id: Option<Uuid>| id.map(|id| from.get(&id).copied().unwrap_or(id));
    let same = |a: &Fit, b: &Fit| start(a.measured) == start(b.measured) && start(a.reference) == start(b.reference);
    let is_fit = |f: &Fit| f.status == "ok" && !f.coarse;
    let is_old = |(i, f): &(usize, &Fit)| match f.status.as_str() {
        "ok" => f.coarse,
        // A rough move that found no place has moved nothing, so an earlier fit still holds.
        _ if f.command.starts_with("align.run_prealign")
            && fits.iter().take(*i).any(|earlier| is_fit(earlier) && same(earlier, f)) =>
        {
            true
        }
        _ => fits.iter().skip(i + 1).any(|later| is_fit(later) && same(later, f)),
    };
    fits.iter().enumerate().filter(is_old).map(|(_, f)| f.id.to_string()).collect()
}

/// Whether a part has to be fitted and compared: it was, or nothing says that it is a target.
fn is_scan(was_measured: bool, targets: [&BTreeSet<Uuid>; 2], id: &Uuid) -> bool {
    was_measured || !targets.iter().any(|all| all.contains(id))
}

/// What keeps the steps of the bar from being done although there is something of each. Every part that was brought in
/// counts, by what it began as: with one alone there is nothing to compare; one that is no target is a scan, which has
/// to be fitted, and compared after its last fit. A scan that was moved roughly after its last fit is not fitted any
/// more, and one that was compared as it lies needs no fit. A report is done when it is in a file, and out of date after
/// a later comparison. `parts` are the elements of the project that have a surface or points, `models` those of them
/// that are CAD models. With the steps come
/// the scans for which the fit and the comparison are still to do.
pub(crate) fn behind(
    frame: &DisplayFrame,
    parts: &[Uuid],
    models: &BTreeSet<Uuid>,
) -> (BTreeMap<String, StepState>, [Vec<Uuid>; 2]) {
    let from = beginnings(&frame.made);
    let start = |id: Uuid| from.get(&id).copied().unwrap_or(id);
    let of = |id: &Uuid| start(*id);
    let roots: BTreeSet<Uuid> = parts.iter().map(of).collect();
    // The last fit of each scan, and what moved it last.
    let mut last: BTreeMap<Uuid, (Option<&Fit>, &Fit)> = BTreeMap::new();
    let mut fits: Vec<&Fit> = frame.fits.iter().filter(|f| f.is_usable()).collect();
    fits.sort_by_key(|f| f.at);
    for fit in fits {
        if let Some(scan) = fit.measured.map(start) {
            let known = last.entry(scan).or_insert((None, fit));
            known.0 = if fit.coarse { known.0 } else { Some(fit) };
            known.1 = fit;
        }
    }
    let compared = || frame.made.iter().filter(|m| m.kind == "scan.field" && m.command.starts_with("compare."));
    let is_of = |m: &Made, scan: &Uuid| m.from.first().map(of).as_ref() == Some(scan);
    let measured: BTreeSet<Uuid> = compared().filter_map(|m| m.from.first().map(of)).collect();
    let targets = frame.fits.iter().filter(|f| f.is_usable()).filter_map(|f| f.reference.as_ref());
    let targets: BTreeSet<Uuid> = targets.chain(compared().filter_map(|m| m.from.get(1))).map(of).collect();
    // A part that was a target only is no scan; without any target nobody knows yet which is which.
    // A CAD model is never one.
    let is_scan = |id: &Uuid| is_scan(last.contains_key(id) || measured.contains(id), [&targets, models], id);
    let scans: Vec<&Uuid> = roots.iter().filter(|id| !targets.is_empty() && is_scan(id)).collect();

    let compare = |scan: &&Uuid| {
        let Some((fitted, fit)) = last.get(*scan) else {
            return (!measured.contains(*scan)).then_some(StepState::Todo);
        };
        (*fitted)?;
        let is_later = |m: &Made| frame.fields.iter().any(|f| f.field == m.element && f.at > fit.at);
        let mut any = false;
        for m in compared().filter(|m| is_of(m, scan)) {
            any = true;
            let applied = m.alignment.as_ref();
            let took_it = applied.is_some_and(|a| a.id == fit.id.to_string());
            if (took_it || is_later(m)) && applied.is_none_or(|a| a.current != Some(false)) {
                return None;
            }
        }
        Some(if any { StepState::Outdated } else { StepState::Todo })
    };
    let not_compared: Vec<Uuid> = scans.iter().filter(|s| compare(s).is_some()).map(|s| **s).collect();
    let compare = scans.iter().filter_map(compare).max();
    let moved = last.values().any(|(fitted, fit)| fitted.is_some() && fit.coarse);
    let needs_fit = |scan: &&&Uuid| match last.get(**scan) {
        Some((fitted, fit)) => fitted.is_some() && fit.coarse,
        None => !measured.contains(**scan),
    };
    let not_fitted: Vec<Uuid> = scans.iter().filter(needs_fit).map(|s| **s).collect();
    let unfitted = scans.iter().any(|scan| !last.contains_key(scan) && !measured.contains(scan));
    let fit = if moved { Some(StepState::Outdated) } else { unfitted.then_some(StepState::Todo) };
    let alone = (roots.len() == 1).then_some(StepState::Todo);
    let newest = frame.fields.iter().map(|f| f.at).max();
    let report = match frame.saved {
        _ if newest.is_none() => Some(StepState::Todo),
        None => Some(StepState::Todo),
        Some(saved) => newest.filter(|at| *at > saved).map(|_| StepState::Outdated),
    };
    let steps = [("import", alone), ("surface", alone), ("fit", fit), ("compare", compare), ("report", report)];
    let steps = steps.into_iter().filter_map(|(step, state)| Some((step.to_string(), state?))).collect();
    (steps, [not_fitted, not_compared])
}

/// The alignments that a form can offer.
pub(crate) fn offered(frame: Option<&DisplayFrame>) -> Vec<Fitted> {
    let fits = frame.iter().flat_map(|f| f.fits.iter()).filter(|f| f.is_usable());
    let id = |id: &Uuid| id.to_string();
    let from = frame.map(|f| beginnings(&f.made)).unwrap_or_default();
    let start = |id: &Uuid| from.get(id).copied().unwrap_or(*id);
    // What was made from a scan lies where the scan does, so a fit of the one is good for the other.
    let moves = frame.map(Moves::of_frame);
    let kin = |id: &Uuid| -> Vec<Uuid> {
        let same = from.iter().filter(|(_, began)| **began == start(id)).map(|(made, _)| *made);
        same.chain([start(id), *id]).collect()
    };
    let shows = |f: &Fit, of: &Uuid| moves.as_ref().is_some_and(|m| m.placed_by(of) == Some(&f.id));
    fits.map(|f| Fitted {
        id: f.id.to_string(),
        coarse: f.coarse,
        poor: f.rms_m.filter(|_| frame.is_some_and(|frame| lies_badly(frame, f))),
        kin: f.measured.iter().flat_map(kin).map(|id| id.to_string()).collect(),
        shows: f.measured.iter().flat_map(kin).filter(|of| shows(f, of)).map(|id| id.to_string()).collect(),
        measured: f.measured.as_ref().map(id),
        reference: f.reference.as_ref().map(id),
    })
    .collect()
}

/// The scan whose points these are: turning the faces of a mesh round moves nothing.
fn unturned(made: &[Made], id: Uuid) -> Uuid {
    let mut id = id;
    // No longer chain than there are elements.
    for _ in made {
        let turned = made.iter().find(|m| m.element == id && m.command.starts_with("mesh.invert_normals"));
        let Some(from) = turned.and_then(|m| m.from.first()) else { break };
        id = *from;
    }
    id
}

/// What the alignment of a comparison says against itself; none where that is not known. That it was made from another
/// scan is no doubt where the other one has the same points, only with its faces turned round.
pub(crate) fn doubts(frame: &DisplayFrame, of: &Made) -> Option<Vec<String>> {
    let applied = of.alignment.as_ref()?;
    let fit = frame.fits.iter().find(|f| f.id.to_string() == applied.id);
    let own = |id: Option<&Uuid>| id.map(|id| unturned(&frame.made, *id));
    let is_same = fit.is_some_and(|f| f.measured.is_some() && own(f.measured.as_ref()) == own(of.from.first()));
    let is_doubt = |w: &&String| !(is_same && w.as_str() == "actual_not_an_input");
    Some(applied.warnings.as_ref()?.iter().filter(is_doubt).cloned().collect())
}

/// Whether a comparison on show is older than a fit of the same scan to the same target: its colours stay where
/// they were computed.
pub(crate) fn is_newer(frame: &DisplayFrame, field: &MappedField, fit: &Fit) -> bool {
    let from = beginnings(&frame.made);
    let start = |id: &Uuid| from.get(id).copied().unwrap_or(*id);
    let against = || frame.made.iter().rfind(|m| m.element == field.field).and_then(|m| m.from.get(1));
    fit.is_usable()
        && fit.at > field.at
        && fit.measured.as_ref().is_some_and(|id| start(id) == start(&field.element))
        && fit.reference.as_ref().zip(against()).is_some_and(|(a, b)| start(a) == start(b))
}

/// Whether the scan of a fit stays where an older comparison has coloured it.
fn is_held(frame: &DisplayFrame, fit: &Fit) -> bool {
    fit.is_usable() && frame.fields.iter().any(|f| Some(f.element) == fit.measured && f.at < fit.at)
}

/// An earlier step of a fit came a little closer than its last one. Nearly every good fit has that, and nobody can
/// do anything about it, so only the details tell it.
pub(crate) const ABOVE_BEST: &str = "converged_above_best";

/// How many triangles or points a body of the picture has.
pub(crate) fn samples(frame: &DisplayFrame, id: &str) -> Option<usize> {
    let is = |of: &Uuid| of.to_string() == id;
    let mesh = frame.scene.meshes.iter().find(|m| is(&m.entity)).map(|m| m.triangles.len());
    mesh.or_else(|| frame.scene.points.iter().find(|(of, _)| is(of)).map(|(_, all)| all.len()))
}

/// How far across a body of the picture is, in metres.
pub(crate) fn across(frame: &DisplayFrame, id: &Uuid) -> Option<f64> {
    let mesh = frame.scene.meshes.iter().find(|m| m.entity == *id);
    let mesh = mesh.into_iter().flat_map(|m| m.vertices.iter().map(|v| v.position));
    let cloud = frame.scene.points.iter().find(|(of, _)| of == id);
    let all = mesh.chain(cloud.into_iter().flat_map(|(_, all)| all.iter().map(|p| p.position)));
    let ball = fid_view::nav::BoundingSphere::from_points(&all.collect::<Vec<_>>());
    ball.map(|ball| 2. * ball.radius_m)
}

/// Whether a fit that did not settle had come as close as a scan of a part comes: a rough move cannot do better.
fn came_close(frame: &DisplayFrame, fit: &Fit) -> bool {
    let size = [fit.reference, fit.measured].into_iter().flatten().find_map(|id| across(frame, &id));
    fit.rms_m.zip(size).is_some_and(|(rms, size)| rms < CLOSE * size)
}
/// Whether a fit left so much between the two that they may be different parts. The command that fits says that of
/// a rough move only.
fn lies_badly(frame: &DisplayFrame, fit: &Fit) -> bool {
    let size = || [fit.reference, fit.measured].into_iter().flatten().find_map(|id| across(frame, &id));
    fit.poor_fit || fit.rms_m.is_some_and(|rms| size().is_some_and(|size| rms > FAR * size))
}
/// The root mean square of the distances, as a part of the size of the target, that no usual scan of the part has.
const FAR: f64 = 0.01;
/// The root mean square of the distances, as a part of the size of the target, below which two parts lie on each other.
const CLOSE: f64 = 0.002;

/// Whether the same two were much closer in an earlier attempt than after this one.
fn was_closer(fits: &[Fit], made: &[Made], fit: &Fit) -> bool {
    let from = beginnings(made);
    let start = |id: Option<Uuid>| id.map(|id| from.get(&id).copied().unwrap_or(id));
    let same = |f: &&Fit| start(f.measured) == start(fit.measured) && f.reference == fit.reference && f.at < fit.at;
    let earlier = fits.iter().filter(same).filter_map(|f| f.rms_m).fold(f64::INFINITY, f64::min);
    fit.rms_m.is_some_and(|rms| earlier < 0.5 * rms)
}

/// What came of a fit, as the message that says it.
fn verdict(frame: &DisplayFrame, fit: &Fit) -> &'static str {
    match (fit.is_usable(), fit.coarse, lies_badly(frame, fit)) {
        (usable, ..) if fit.measured.is_none() || fit.reference.is_none() => {
            if usable {
                "desktop.fit.no_parts"
            } else {
                "desktop.fit.no_parts_failed"
            }
        }
        (false, ..) if fit.status == "ambiguous" => "desktop.fit.ambiguous",
        (false, ..) if fit.status == "not_converged" && came_close(frame, fit) => "desktop.fit.not_settled_close",
        (false, ..) if fit.status == "not_converged" && was_closer(&frame.fits, &frame.made, fit) => {
            "desktop.fit.not_settled_worse"
        }
        (false, ..) if fit.status == "not_converged" && fit.rms_m.is_some() => {
            // Where an earlier one has put the scan already, the same advice would lead in a circle.
            let from = beginnings(&frame.made);
            let start = |id: Option<Uuid>| id.map(|id| from.get(&id).copied().unwrap_or(id));
            let same = |f: &&Fit| start(f.measured) == start(fit.measured) && f.reference == fit.reference;
            let earlier = frame.fits.iter().filter(same).any(|f| f.at < fit.at && f.is_usable());
            // A place on another target is no better beginning than the file.
            let is_begun = frame.fits.iter().filter(same).any(|f| Some(f.id) == fit.parent);
            match (fit.parent.filter(|_| is_begun), earlier && fit.parent.is_none()) {
                (Some(_), _) => "desktop.fit.not_settled_again",
                (None, true) => "desktop.fit.not_settled_from_file",
                (None, false) => "desktop.fit.not_settled",
            }
        }
        (false, ..) => "desktop.fit.not_usable",
        (_, true, _) if was_closer(&frame.fits, &frame.made, fit) => "desktop.fit.coarse_worse",
        (_, true, _) => "desktop.fit.coarse",
        (_, _, true) => "desktop.fit.poor",
        _ => "desktop.fit.done",
    }
}

/// The command that goes on from there, where there is one: what the message calls the next step.
pub(crate) fn next(frame: &DisplayFrame, fit: &Fit) -> Option<&'static str> {
    match verdict(frame, fit) {
        "desktop.fit.not_settled" | "desktop.fit.not_usable" | "desktop.fit.poor" => Some("align.run_prealign@1"),
        "desktop.fit.not_settled_worse" | "desktop.fit.coarse_worse" => Some("journal.undo@1"),
        "desktop.fit.not_settled_from_file" | "desktop.fit.coarse" => Some("align.run_bestfit@1"),
        "desktop.fit.not_settled_again" | "desktop.fit.done" | "desktop.fit.no_parts" => Some("compare.surface_cad@1"),
        _ => None,
    }
}

/// What a fit came to, in a sentence: what stands on what now, and how far off it is.
pub(crate) fn told(frame: &DisplayFrame, fit: &Fit, tree: &ElementTree, text: &dyn UiText) -> String {
    let name = |id: Option<Uuid>| id.and_then(|id| crate::names::path(tree, &id.to_string()));
    let (scan, target) = (name(fit.measured), name(fit.reference));
    let mm = |m: Option<f64>| m.map(|m| format!("{:.3}", m * 1000.));
    let id = verdict(frame, fit);
    let args = Args::new()
        .with_text("scan", scan.unwrap_or_default())
        .with_text("target", target.unwrap_or_default())
        .with_text("usual", mm(fit.rms_m).unwrap_or_else(|| "?".into()))
        .with_text("most", mm(fit.max_abs_m).unwrap_or_else(|| "?".into()));
    let part = |id: &str| say(text, id, &args);
    if !fit.is_usable() || id == "desktop.fit.no_parts" {
        return part(id);
    }
    // What is said of the fit itself stays, also where the picture does not follow it.
    let next = match (fit.coarse, lies_badly(frame, fit)) {
        (true, _) if was_closer(&frame.fits, &frame.made, fit) => "desktop.fit.next_undo",
        (true, _) => "desktop.fit.next_fit",
        (_, true) => "desktop.fit.next_check",
        _ => "desktop.fit.next_compare",
    };
    let mut said = if is_held(frame, fit) {
        vec![part("desktop.fit.saved"), part("desktop.fit.older_picture"), part(next)]
    } else if Moves::of_frame(frame).is_circle(&fit.id) {
        vec![part("desktop.fit.saved"), part("desktop.fit.not_in_picture")]
    } else {
        vec![part(id)]
    };
    // All that the fit says against itself, beside its numbers. The words above have these two.
    let told = |w: &&String| !matches!(w.as_str(), "coarse_alignment" | "poor_fit" | ABOVE_BEST);
    let doubts: BTreeSet<String> =
        fit.warnings.iter().filter(told).map(|w| say(text, crate::names::doubt(w), &Args::new())).collect();
    if !doubts.is_empty() {
        let doubts = doubts.into_iter().collect::<Vec<_>>().join("; ");
        said.push(say(text, "desktop.fit.doubts", &Args::new().with_text("doubts", doubts)));
    }
    said.join(". ")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A second CAD model beside the one that was compared with is not waited for.
    #[test]
    fn a_model_is_no_scan() {
        let [target, model, scan] = [1, 2, 3].map(Uuid::from_u128);
        let (targets, models) = (BTreeSet::from([target]), BTreeSet::from([target, model]));
        let counts = |was_measured, id| is_scan(was_measured, [&targets, &models], id);
        assert_eq!([&target, &model, &scan].map(|id| counts(false, id)), [false, false, true]);
        assert!(counts(true, &target));
    }

    #[test]
    fn a_rough_move_is_measured_against_what_was_there_before() {
        let fit = |at: usize, scan: u128, rms_m: f64| Fit {
            id: Uuid::from_u128(100 + at as u128),
            command: String::new(),
            measured: Some(Uuid::from_u128(scan)),
            reference: Some(Uuid::from_u128(9)),
            parent: None,
            status: "ok".into(),
            active: false,
            pose: None,
            rms_m: Some(rms_m),
            max_abs_m: None,
            coarse: true,
            poor_fit: false,
            warnings: Vec::new(),
            at,
        };
        let fits = [fit(1, 1, 2.1e-5), fit(2, 1, 2.4e-3), fit(3, 2, 2.4e-3), fit(4, 1, 2.2e-5)];
        assert_eq!(fits.each_ref().map(|f| was_closer(&fits, &[], f)), [false, true, false, false]);
    }
}
