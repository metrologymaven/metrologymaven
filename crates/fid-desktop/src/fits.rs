//! The alignments of the project in the window: a scan stands where the last one, or the one of the
//! comparison on show, has put it (REQ-VIZ.SHELL.DOCK.WINDOW-026). Only the picture moves; the project keeps
//! every point where it was measured.
use crate::guide::Fitted;
use crate::names::say;
use fid_compose::{DisplayFrame, Fit, Made, MappedField};
use fid_geo_frame::{Rigid, Transform};
use fid_shell::{Args, ElementTree, UiText};
use fid_uuid::Uuid;
use fid_view::draw::{sub, unit, Point, Scene};
use std::collections::{BTreeMap, BTreeSet};

/// Whether a comparison would take it.
pub(crate) fn is_usable(fit: &Fit) -> bool {
    fit.status == "ok" && matches!(fit.pose, Some(Transform::Rigid(_)))
}

/// The alignments that a form can offer.
pub(crate) fn offered(frame: Option<&DisplayFrame>) -> Vec<Fitted> {
    let fits = frame.iter().flat_map(|f| f.fits.iter()).filter(|f| is_usable(f));
    let id = |id: &Uuid| id.to_string();
    let from = frame.map(|f| beginnings(&f.made)).unwrap_or_default();
    let start = |id: &Uuid| from.get(id).copied().unwrap_or(*id);
    // What was made from a scan lies where the scan does, so a fit of the one is good for the other.
    let kin = |id: &Uuid| {
        let same = from.iter().filter(|(_, began)| **began == start(id)).map(|(made, _)| *made);
        same.chain([start(id), *id]).map(|id| id.to_string()).collect()
    };
    fits.map(|f| Fitted {
        id: f.id.to_string(),
        kin: f.measured.as_ref().map(kin).unwrap_or_default(),
        measured: f.measured.as_ref().map(id),
        reference: f.reference.as_ref().map(id),
    })
    .collect()
}

/// The element that each made element began with.
fn beginnings(made: &[Made]) -> BTreeMap<Uuid, Uuid> {
    let mut out = BTreeMap::new();
    for m in made.iter().filter(|m| m.kind != "scan.field" && m.kind != "scan.alignment") {
        if let Some(from) = m.from.first() {
            let start = out.get(from).copied().unwrap_or(*from);
            out.insert(m.element, start);
        }
    }
    out
}

/// What stands in one place: a coloured element for itself, because its colours belong to the place in which they
/// were computed, or everything else that was made from one element.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Body {
    Coloured(Uuid),
    From(Uuid),
}

/// Where each scan is moved to: a coloured one as it was compared, any other by its newest usable alignment.
/// Each stands where it was put on what it was put onto, wherever that stands itself.
#[derive(PartialEq)]
pub(crate) struct Moves {
    of: BTreeMap<Body, Transform>,
    from: BTreeMap<Uuid, Uuid>,
    coloured: BTreeSet<Uuid>,
}

impl Moves {
    pub fn of(frame: &DisplayFrame) -> Self {
        let coloured = frame.fields.iter().map(|f| f.element).collect();
        let mut out = Self { of: BTreeMap::new(), from: beginnings(&frame.made), coloured };
        // What each body was put onto and how, the comparisons on show first and the newest of each first. None
        // for one whose place is not known any more.
        let mut onto: BTreeMap<Body, Option<(Body, Transform)>> = BTreeMap::new();
        let mut put = |body: Body, onto_: Option<(Body, Transform)>| {
            if onto.contains_key(&body) {
                return;
            }
            // Two that were put onto each other: the newer one says which of them stands still.
            let mut at = onto_.map(|(target, _)| target);
            while let Some(target) = at {
                if target == body {
                    return;
                }
                at = onto.get(&target).copied().flatten().map(|(next, _)| next);
            }
            onto.insert(body, onto_);
        };
        for field in frame.fields.iter().rev() {
            let against = frame.made.iter().rfind(|m| m.element == field.field).and_then(|m| m.from.get(1));
            let place = against.zip(field.placed).map(|(target, pose)| (out.body(target), pose));
            put(Body::Coloured(field.element), place);
            put(Body::From(out.start(&field.element)), place);
        }
        for fit in frame.fits.iter().rev().filter(|f| is_usable(f)) {
            if let (Some(measured), Some(target), Some(pose)) = (&fit.measured, &fit.reference, fit.pose) {
                put(Body::From(out.start(measured)), Some((out.body(target), pose)));
            }
        }
        let bodies: Vec<Body> = onto.keys().copied().collect();
        for body in bodies {
            let (mut at, mut whole) = (body, Transform::Rigid(Rigid::IDENTITY));
            while let Some((target, pose)) = onto.get(&at).copied().flatten() {
                let Ok(next) = pose.compose(&whole) else { break };
                (at, whole) = (target, next);
            }
            if whole != Transform::Rigid(Rigid::IDENTITY) {
                out.of.insert(body, whole);
            }
        }
        out
    }

    fn start(&self, id: &Uuid) -> Uuid {
        self.from.get(id).copied().unwrap_or(*id)
    }
    fn body(&self, id: &Uuid) -> Body {
        if self.coloured.contains(id) {
            Body::Coloured(*id)
        } else {
            Body::From(self.start(id))
        }
    }
    fn pose(&self, id: &Uuid) -> Option<&Transform> {
        self.of.get(&self.body(id))
    }

    /// Moves what a scene shows. A point that cannot be moved stays where it is.
    pub fn apply(&self, scene: &mut Scene) {
        if self.of.is_empty() {
            return;
        }
        for mesh in &mut scene.meshes {
            if let Some(pose) = self.pose(&mesh.entity) {
                for v in &mut mesh.vertices {
                    let normal = turn(pose, v.position, v.normal);
                    (v.position, v.normal) = (place(pose, v.position), normal);
                }
            }
        }
        for (id, points) in &mut scene.points {
            if let Some(pose) = self.pose(id) {
                points.iter_mut().for_each(|p| p.position = place(pose, p.position));
            }
        }
        for lines in &mut scene.lines {
            if let Some(pose) = self.pose(&lines.entity) {
                for line in &mut lines.segments {
                    line.normal = turn(pose, line.ends[0], line.normal);
                    line.ends = line.ends.map(|p| place(pose, p));
                }
            }
        }
    }

    /// The places of a field's extremes in the same picture.
    pub fn apply_to(&self, field: &mut MappedField) {
        let Some(pose) = self.pose(&field.element) else { return };
        for e in &mut field.extremes {
            e.facing = e.facing.map(|f| turn(pose, e.at, f));
            e.at = place(pose, e.at);
        }
    }
}

fn place(pose: &Transform, p: Point) -> Point {
    pose.apply_point(&p).unwrap_or(p)
}
fn turn(pose: &Transform, at: Point, normal: Point) -> Point {
    let tip = std::array::from_fn(|k| at[k] + normal[k]);
    unit(sub(place(pose, tip), place(pose, at)))
}

/// What a fit came to, in a sentence: what stands on what now, and how far off it is.
pub(crate) fn told(fit: &Fit, tree: &ElementTree, text: &dyn UiText) -> String {
    let name = |id: Option<Uuid>| id.and_then(|id| crate::names::path(tree, &id.to_string()));
    let (scan, target) = (name(fit.measured), name(fit.reference));
    let mm = |m: Option<f64>| m.map(|m| format!("{:.3}", m * 1000.));
    let id = match (is_usable(fit), fit.coarse, fit.poor_fit) {
        (usable, ..) if fit.measured.is_none() || fit.reference.is_none() => {
            if usable {
                "desktop.fit.no_parts"
            } else {
                "desktop.fit.no_parts_failed"
            }
        }
        (false, ..) if fit.status == "ambiguous" => "desktop.fit.ambiguous",
        (false, ..) => "desktop.fit.not_usable",
        (_, true, _) => "desktop.fit.coarse",
        (_, _, true) => "desktop.fit.poor",
        _ => "desktop.fit.done",
    };
    let args = Args::new()
        .with_text("scan", scan.unwrap_or_default())
        .with_text("target", target.unwrap_or_default())
        .with_text("usual", mm(fit.rms_m).unwrap_or_else(|| "?".into()))
        .with_text("most", mm(fit.max_abs_m).unwrap_or_else(|| "?".into()));
    say(text, id, &args)
}
