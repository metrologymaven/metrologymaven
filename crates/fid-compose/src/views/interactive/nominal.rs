//! The lines of the nominal shape on a compared surface: where its roundings begin and end
//! (REQ-VIZ.RENDER.SHADE.MESH-010). They stand where the comparison put the nominal: with the alignment,
//! the surface and the shape that the comparison had, and not at all when one of them is another now.
use super::*;
use crate::scan::Snapshot;
use fid_geo_frame::{Rigid, Transform};
use fid_render::shade::transition::transitions;
use fid_scan_cmp::Method;
use fid_types::Digest;
use fid_view::draw::{sub, unit, NominalLine, NominalLines, Point};

/// The command that compares two scans: neither of them is nominal.
const SCAN_TO_SCAN: &str = "compare.surface_actual@1";
/// The alignment of a comparison without one.
const IDENTITY: &str = "identity";
/// Shapes whose lines are kept.
const KEPT: usize = 16;

type Lines = Arc<Vec<NominalLine>>;

/// The lines of the shapes that were drawn before, by the digest of the shape and in its own frame, the
/// newest last. Finding them takes longer than drawing.
#[derive(Default)]
pub(super) struct Found {
    lines: Mutex<Vec<(Digest, Lines)>>,
    /// Whether a shape is an open surface.
    open: Mutex<Vec<(Digest, bool)>>,
}

/// The lines of a shape, or the shape to find them in.
enum Source {
    Known(Lines),
    In(Box<fid_geo_types::Mesh>),
}

/// The nominal shape of a comparison that colours an element.
pub(super) struct Nominal {
    pub element: Uuid,
    pub field: Uuid,
    digest: Digest,
    lines: Source,
    /// From its frame to the one of the element.
    back: Transform,
    /// Of twenty samples nineteen lie at most so far from it.
    usual_m: f64,
}

impl Found {
    /// The nominal shapes of a snapshot whose lines can be drawn.
    pub fn of(&self, snapshot: &Snapshot, fields: &[MappedField]) -> Vec<Nominal> {
        fields.iter().filter_map(|f| self.behind(snapshot, f)).collect()
    }

    fn behind(&self, snapshot: &Snapshot, f: &MappedField) -> Option<Nominal> {
        let project = &snapshot.project;
        let Element::Field { field, .. } = project.elements.get(&f.field)? else { return None };
        // A cloud has no surface for lines to lie on.
        if !matches!(project.elements.get(&f.element)?, Element::Mesh(_) | Element::DerivedMesh(_)) {
            return None;
        }
        let entry = project.journal.iter().rfind(|e| e.outputs.iter().any(|(out, _)| *out == f.field))?;
        let made_with = field.provenance();
        // Where only a part was compared, lines on the rest would say otherwise.
        if entry.command.to_string() == SCAN_TO_SCAN
            || made_with.nominal_selection.is_some()
            || made_with.actual_selection.is_some()
        {
            return None;
        }
        // What the journal knew last of an element, against what this comparison had.
        let is_same = |id: &Uuid, then: &Digest| {
            let last = project.journal.iter().rev().find_map(|e| {
                e.outputs.iter().rev().chain(&e.inputs).find(|(other, _)| other == id).map(|(_, digest)| digest)
            });
            last == Some(then)
        };
        // What a command made from a scan, such as a surface or a smoothed mesh, is no nominal shape.
        let is_made = |id: &Uuid| {
            let made = |e: &fid_scan_cmd::JournalEntry| e.outputs.iter().any(|(out, _)| out == id);
            project.journal.iter().any(|e| made(e) && !e.command.to_string().starts_with("import."))
        };
        let (_, actual) = entry.inputs.iter().find(|(id, _)| *id == f.element)?;
        let nominal = |(id, digest): &&(Uuid, Digest)| *id != f.element && *digest == made_with.nominal_digest;
        let (id, digest) = entry.inputs.iter().find(nominal)?;
        let Element::Mesh(mesh) = project.elements.get(id)? else { return None };
        if is_made(id) || !is_same(id, digest) || !is_same(&f.element, actual) {
            return None;
        }
        let mut off: Vec<f64> = field.values().iter().filter(|v| v.is_finite()).map(|v| v.abs()).collect();
        let nineteen = off.len().checked_sub(1)? * 19 / 20;
        let usual_m = *off.select_nth_unstable_by(nineteen, f64::total_cmp).1;
        Some(Nominal {
            element: f.element,
            field: f.field,
            digest: *digest,
            lines: self.known(digest).map_or_else(|| Source::In(mesh.clone()), Source::Known),
            back: to_measured(snapshot, &made_with.alignment_id, &made_with.alignment_digest)?,
            usual_m,
        })
    }

    /// Whether the distances of a comparison have no sign at the edge of what was compared with: the shortest
    /// distance to an open surface is the only one without.
    pub fn has_unsigned_edge(&self, snapshot: &Snapshot, f: &MappedField) -> bool {
        let project = &snapshot.project;
        let Some(Element::Field { field, .. }) = project.elements.get(&f.field) else { return false };
        let made_with = field.provenance();
        let entry = project.journal.iter().rfind(|e| e.outputs.iter().any(|(out, _)| *out == f.field));
        // Against another scan the direction of its triangles gives the sign, at the edge too.
        if made_with.method != Method::Shortest || entry.is_none_or(|e| e.command.to_string() == SCAN_TO_SCAN) {
            return false;
        }
        // Some of the faces of a closed body are open too.
        if made_with.nominal_selection.is_some() {
            return true;
        }
        let digest = made_with.nominal_digest;
        let known = || self.open.lock().ok()?.iter().find(|(d, _)| *d == digest).map(|(_, open)| *open);
        if let Some(open) = known() {
            return open;
        }
        let inputs = entry.iter().flat_map(|e| &e.inputs).filter(|(id, d)| *id != f.element && *d == digest);
        let shape = inputs.filter_map(|(id, _)| project.elements.get(id)).next();
        let open = match shape {
            Some(Element::Mesh(mesh)) => is_open(mesh),
            Some(Element::DerivedMesh(mesh)) => is_open(mesh.mesh()),
            Some(Element::Cad { body, .. }) => body.shells().iter().any(|s| !s.closed()),
            _ => return false,
        };
        if let Ok(mut all) = self.open.lock() {
            if all.len() >= KEPT {
                all.remove(0);
            }
            all.push((digest, open));
        }
        open
    }

    fn known(&self, digest: &Digest) -> Option<Lines> {
        self.lines.lock().ok()?.iter().find(|(d, _)| d == digest).map(|(_, lines)| Arc::clone(lines))
    }

    /// The lines of a nominal shape on what was compared with it; none when it has none.
    pub fn lines(&self, of: &Nominal, ctx: &HandlerCtx) -> Result<Option<NominalLines>, HandlerError> {
        let lines = match &of.lines {
            Source::Known(lines) => Arc::clone(lines),
            Source::In(mesh) => {
                let lines = Arc::new(lines_of(mesh, ctx)?);
                if let Ok(mut all) = self.lines.lock() {
                    if all.len() >= KEPT {
                        all.remove(0);
                    }
                    all.push((of.digest, Arc::clone(&lines)));
                }
                lines
            }
        };
        let place = |line: &NominalLine| {
            let [a, b] = &line.ends;
            let tip = std::array::from_fn(|k| a[k] + line.normal[k]);
            let [a, b, tip] = [a, b, &tip].map(|p| of.back.apply_point(p).ok());
            Some(NominalLine { ends: [a?, b?], normal: unit(sub(tip?, a?)) })
        };
        let Some(segments) = lines.iter().map(place).collect::<Option<Vec<_>>>() else { return Ok(None) };
        let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
        for p in segments.iter().flat_map(|s| s.ends) {
            lo = std::array::from_fn(|k| lo[k].min(p[k]));
            hi = std::array::from_fn(|k| hi[k].max(p[k]));
        }
        let size = hi.iter().zip(lo).map(|(h, l)| h - l).fold(0., f64::max);
        // The surface lies off its nominal by the deviation, and more along a slanting view.
        let within_m = (3. * of.usual_m).min(0.02 * size);
        Ok((!segments.is_empty()).then_some(NominalLines { entity: of.element, segments, within_m }))
    }
}

/// From the frame of the nominal back to what was measured; none when the alignment of the comparison is
/// not in the project as it was then.
fn to_measured(snapshot: &Snapshot, id: &str, digest: &Digest) -> Option<Transform> {
    to_nominal(snapshot, id, digest)?.inverse().ok()
}

/// Where a comparison put what was measured.
pub(super) fn placed(snapshot: &Snapshot, made_with: &fid_scan_cmp::FieldProvenance) -> Option<Transform> {
    to_nominal(snapshot, &made_with.alignment_id, &made_with.alignment_digest)
}

fn to_nominal(snapshot: &Snapshot, id: &str, digest: &Digest) -> Option<Transform> {
    if id == IDENTITY {
        return Some(Transform::Rigid(Rigid::IDENTITY));
    }
    let alignment = snapshot.project.elements.get(&Uuid::parse(id).ok()?)?;
    let Element::Alignment { pose, .. } = alignment else { return None };
    (alignment.digest() == *digest).then_some(Transform::Rigid(*pose))
}

/// Whether an edge of the mesh belongs to one triangle only. By the numbers of the vertices, as the comparison
/// has it.
fn is_open(mesh: &fid_geo_types::Mesh) -> bool {
    let mut uses = std::collections::HashMap::<_, u32>::new();
    for [a, b, c] in mesh.triangles() {
        for (a, b) in [(a, b), (b, c), (c, a)] {
            *uses.entry((a.min(b), a.max(b))).or_default() += 1;
        }
    }
    uses.values().any(|n| *n == 1)
}

fn lines_of(mesh: &fid_geo_types::Mesh, ctx: &HandlerCtx) -> Result<Vec<NominalLine>, HandlerError> {
    let points: Option<Vec<Point>> = (0..mesh.vertex_count()).map(|i| mesh.vertex(i)).collect();
    let narrow = |[a, b, c]: [u64; 3]| Some([u32::try_from(a).ok()?, u32::try_from(b).ok()?, u32::try_from(c).ok()?]);
    let triangles: Option<Vec<_>> = mesh.triangles().map(narrow).collect();
    let (Some(points), Some(triangles)) = (points, triangles) else { return Ok(Vec::new()) };
    transitions(&points, &triangles, &|| ctx.cancel().is_cancelled()).ok_or(HandlerError::Cancelled)
}
