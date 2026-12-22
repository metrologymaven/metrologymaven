//! The alignments of the project in the window: a scan stands where the last one, or the one of the
//! comparison on show, has put it (REQ-VIZ.SHELL.DOCK.WINDOW-026). Only the picture moves; the project keeps
//! every point where it was measured.
use crate::guide::Fitted;
use crate::names::say;
use fid_compose::{DisplayFrame, Fit, Made, MappedField};
use fid_geo_frame::Transform;
use fid_shell::{Args, ElementTree, UiText};
use fid_uuid::Uuid;
use fid_view::draw::{sub, unit, Point, Scene};
use std::collections::BTreeMap;

/// Whether a comparison would take it.
pub(crate) fn is_usable(fit: &Fit) -> bool {
    fit.status == "ok" && matches!(fit.pose, Some(Transform::Rigid(_)))
}

/// The alignments that a form can offer.
pub(crate) fn offered(frame: Option<&DisplayFrame>) -> Vec<Fitted> {
    let fits = frame.iter().flat_map(|f| f.fits.iter()).filter(|f| is_usable(f));
    let id = |id: &Uuid| id.to_string();
    fits.map(|f| Fitted {
        id: f.id.to_string(),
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

/// Where each scan is moved to: a coloured one as it was compared, any other by its newest usable
/// alignment. What was made from a scan goes with it.
#[derive(PartialEq)]
pub(crate) struct Moves {
    of: BTreeMap<Uuid, Transform>,
    from: BTreeMap<Uuid, Uuid>,
}

impl Moves {
    pub fn of(frame: &DisplayFrame) -> Self {
        let from = beginnings(&frame.made);
        let start = |id: &Uuid| from.get(id).copied().unwrap_or(*id);
        let mut of = BTreeMap::new();
        for fit in frame.fits.iter().filter(|f| is_usable(f)) {
            if let (Some(measured), Some(pose)) = (&fit.measured, fit.pose) {
                of.insert(start(measured), pose);
            }
        }
        // Colours belong to the place in which they were computed.
        for field in frame.fields.iter() {
            match field.placed {
                Some(pose) => of.insert(start(&field.element), pose),
                None => of.remove(&start(&field.element)),
            };
        }
        Self { of, from }
    }

    fn pose(&self, id: &Uuid) -> Option<&Transform> {
        self.of.get(self.from.get(id).unwrap_or(id))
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
