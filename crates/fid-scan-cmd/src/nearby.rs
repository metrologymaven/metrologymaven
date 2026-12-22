//! The measured points beside a place, whatever later steps made of them (spec node `SCAN.CMP.CPT`,
//! REQ-014).
use super::*;
use fid_geo_frame::{Rigid, Transform, XformError};
use fid_geo_index::PointIndex;
use fid_geo_types::PointBuffer;
use fid_scan_cmp::dev::{deviation, DevParams, DevResult, NoMatchReason};
use fid_scan_cmp::Method;

type V3 = [f64; 3];

/// Points of an element that its user left out, first and last index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Excluded {
    pub element: Uuid,
    pub first: u64,
    pub last: u64,
}

/// What a value is allowed to be, along `along`, a unit vector in the frame of the nominal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Allowed {
    pub lower: f64,
    pub upper: f64,
    pub along: V3,
}

/// Measured points beside a place that deviate from the nominal by more than is allowed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outside {
    pub count: u64,
    /// Those with the largest deviations: element, index and deviation in metres.
    pub worst: Vec<(Uuid, u64, f64)>,
    /// Points left out by name.
    pub excluded: u64,
    /// Measured points that face the same way in line with the place, within the search radius beside that
    /// line, but further than the search radius from the nominal. They were not judged.
    pub far: u64,
    /// The largest distance of them from the nominal in metres.
    pub farthest: f64,
}
/// Most points named for one place.
const NAMED: usize = 10;

fn invalid() -> Error {
    Error::new("scan.cmp.invalid_parameter")
}
fn dot(a: V3, b: V3) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}
/// The normals of the triangles at every vertex, weighted with their areas.
fn vertex_normals(mesh: &fid_geo_types::Mesh) -> Vec<Option<V3>> {
    let mut sums = vec![[0.; 3]; mesh.vertex_count() as usize];
    for t in mesh.triangles() {
        let [a, b, c] = t.map(|v| mesh.vertex(v).unwrap_or_default());
        let (u, v) = ([0, 1, 2].map(|k| b[k] - a[k]), [0, 1, 2].map(|k| c[k] - a[k]));
        let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        for v in t {
            if let Some(s) = sums.get_mut(v as usize) {
                *s = [0, 1, 2].map(|k| s[k] + n[k]);
            }
        }
    }
    let unit = |s: V3| {
        let len = fid_num::f::sqrt(dot(s, s)).ok().filter(|l| *l > 0.)?;
        Some(s.map(|x| x / len))
    };
    sums.into_iter().map(unit).collect()
}
/// The largest distance from the nominal that is looked for, in metres.
const FAR: f64 = 1e3;

/// The least and largest coordinates; the least are the larger ones when there is no point.
fn span(points: &PointBuffer) -> [V3; 2] {
    let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for p in (0..points.len()).filter_map(|i| points.point(i)) {
        for k in 0..3 {
            low[k] = if p[k] < low[k] { p[k] } else { low[k] };
            high[k] = if p[k] > high[k] { p[k] } else { high[k] };
        }
    }
    [low, high]
}

/// The points within `radius` of the line through `centre` along `d`, but further than that from
/// `centre` along it, ascending. `span` holds all points.
fn in_line(
    index: &PointIndex<'_>,
    points: &PointBuffer,
    span: &[V3; 2],
    centre: V3,
    d: V3,
    radius: f64,
) -> Result<Vec<u64>> {
    let reach = fid_num::f::sqrt(2.).map_err(|_| invalid())? * radius;
    // The part of the line that comes within `radius` of the box.
    let (mut from, mut to) = (f64::NEG_INFINITY, f64::INFINITY);
    for k in 0..3 {
        let (low, high) = (span[0][k] - reach - centre[k], span[1][k] + reach - centre[k]);
        if d[k].abs() < 1e-12 {
            if low > 0. || high < 0. {
                return Ok(Vec::new());
            }
            continue;
        }
        let (a, b) = (low / d[k], high / d[k]);
        let (a, b) = if a < b { (a, b) } else { (b, a) };
        from = if a > from { a } else { from };
        to = if b < to { b } else { to };
    }
    let mut out = Vec::new();
    // Balls of radius `reach` every `2 radius` hold the cylinder.
    let mut at = from;
    while at <= to {
        let q = [0, 1, 2].map(|k| centre[k] + at * d[k]);
        for near in index.radius(q, reach).map_err(|e| Error::new(e.code()))? {
            let p = points.point(near.index).ok_or_else(invalid)?;
            let v = [0, 1, 2].map(|k| p[k] - centre[k]);
            let along = dot(v, d);
            if along.abs() > radius && dot(v, v) - along * along <= radius * radius {
                out.push(near.index);
            }
        }
        at += 2. * radius;
    }
    out.sort_unstable();
    out.dedup();
    Ok(out)
}
fn turn(_: XformError) -> Error {
    invalid()
}

impl Project {
    /// The clouds and meshes that no command made and that `id` was made from, each with the pose that
    /// takes its points into the frame of `id`.
    pub fn measured(&self, id: Uuid) -> Result<Vec<(Uuid, Rigid)>> {
        let mut out: Vec<(Uuid, Rigid)> = Vec::new();
        let mut seen = vec![(id, Rigid::IDENTITY)];
        let mut next = 0;
        while let Some(&(at, pose)) = seen.get(next) {
            next += 1;
            let element = self.elements.get(&at);
            let holds =
                |e: Option<&Element>| matches!(e, Some(Element::Cloud(_) | Element::Mesh(_) | Element::DerivedMesh(_)));
            let inputs: Vec<Uuid> = self.inputs_of(at).into_iter().filter(|i| holds(self.elements.get(i))).collect();
            if inputs.is_empty() {
                if holds(element) && !out.contains(&(at, pose)) {
                    out.push((at, pose));
                }
                continue;
            }
            // A registered scan is a version of one of the inputs, moved.
            let registration = match element {
                Some(Element::Cloud(c)) if self.is_registered(at) => c.registration.as_ref(),
                _ => None,
            };
            for i in inputs {
                let step = match registration {
                    None => (i, pose),
                    Some(r) if self.elements.get(&i).is_some_and(|e| e.digest() == r.source_digest) => {
                        let both = Transform::Rigid(pose).compose(&Transform::Rigid(r.marker.pose())).map_err(turn)?;
                        let Transform::Rigid(both) = both else { return Err(invalid()) };
                        (i, both)
                    }
                    Some(_) => continue,
                };
                if !seen.contains(&step) {
                    seen.push(step);
                }
            }
        }
        Ok(out)
    }

    /// For every probe the measured points within its search radius that face its direction and
    /// deviate from `nominal` by more than allowed. Fails when an exclusion names no measured point.
    pub fn outside(
        &self,
        actual: Uuid,
        alignment: Option<Uuid>,
        nominal: Uuid,
        probes: &[(Probe, Allowed)],
        excluded: &[Excluded],
    ) -> Result<Vec<Outside>> {
        let placed = match alignment.map(|id| self.elements.get(&id)) {
            None => Rigid::IDENTITY,
            Some(Some(Element::Alignment { pose, .. })) => *pose,
            Some(_) => return Err(invalid()),
        };
        let roots = self.measured(actual)?;
        for e in excluded {
            let points = match self.elements.get(&e.element) {
                Some(Element::Cloud(c)) => c.data.len(),
                Some(Element::Mesh(m)) => m.vertex_count(),
                _ => 0,
            };
            if e.first > e.last || e.last >= points || !roots.iter().any(|(id, _)| *id == e.element) {
                return Err(Error::with("scan.cmp.unknown_exclusion", format!("{}:{}-{}", e.element, e.first, e.last)));
            }
        }
        let mut out = vec![Outside::default(); probes.len()];
        compare::run_target(self, nominal, None, false, compare::MIN_NORMALS, |surface| {
            for (root, pose) in &roots {
                let vertices;
                let points: &PointBuffer = match self.elements.get(root) {
                    Some(Element::Cloud(c)) => c.data.buffer(),
                    Some(Element::Mesh(m)) => m.vertices(),
                    _ => {
                        vertices = self.mesh(*root)?.mesh().vertices().clone();
                        &vertices
                    }
                };
                let to = Transform::Rigid(placed).compose(&Transform::Rigid(*pose)).map_err(turn)?;
                let back = to.inverse().map_err(turn)?;
                let made;
                let normal_at: &dyn Fn(u64) -> Option<V3> = match self.elements.get(root) {
                    Some(Element::Cloud(c)) => &|i| match &c.sparse {
                        Some(n) => n.vectors.get(i as usize).copied().flatten(),
                        None => c.data.attributes().normal_at(i),
                    },
                    _ => {
                        made = vertex_normals(self.mesh(*root)?.mesh());
                        &|i| made.get(i as usize).copied().flatten()
                    }
                };
                let index = PointIndex::build(points, 1).map_err(|e| Error::new(e.code()))?;
                let span = span(points);
                for ((probe, allowed), found) in probes.iter().zip(&mut out) {
                    if self.cancel.is_cancelled() {
                        return Err(Error::new("scan.cloud.cancelled"));
                    }
                    let centre = back.apply_point(&probe.position).map_err(turn)?;
                    let share = dot(probe.direction, allowed.along);
                    let facing = back.apply_dir(&probe.direction).map_err(turn)?;
                    let least = fid_num::f::cos(probe.max_angle).map_err(|_| invalid())?;
                    let params = DevParams {
                        method: Method::Normal,
                        max_distance: probe.search_radius,
                        max_angle: probe.max_angle,
                    };
                    for near in index.radius(centre, probe.search_radius).map_err(|e| Error::new(e.code()))? {
                        let q = points.point(near.index).ok_or_else(invalid)?;
                        let q = to.apply_point(&q).map_err(turn)?;
                        let value = deviation(q, Some(probe.direction), surface, &params)
                            .map_err(|e| Error::with(e.code(), e.to_string()))?;
                        let d = match value {
                            DevResult::Valid(d) => d,
                            // The nearest nominal faces another way. If the measured surface faces this
                            // way all the same, it is that of this side, moved past the middle of a wall.
                            DevResult::NoMatch(NoMatchReason::Angle) => {
                                if normal_at(near.index).is_none_or(|n| dot(n, facing) < least) {
                                    continue;
                                }
                                let offset = std::array::from_fn(|k| q[k] - probe.position[k]);
                                dot(offset, probe.direction)
                            }
                            _ => continue,
                        };
                        let d = d * share;
                        if (allowed.lower..=allowed.upper).contains(&d) {
                            continue;
                        }
                        let named = |e: &&Excluded| e.element == *root && (e.first..=e.last).contains(&near.index);
                        if excluded.iter().any(|e| named(&e)) {
                            found.excluded += 1;
                            continue;
                        }
                        found.count += 1;
                        let at = found.worst.partition_point(|w| w.2.abs() >= d.abs());
                        found.worst.insert(at, (*root, near.index, d));
                        found.worst.truncate(NAMED);
                    }
                    for i in in_line(&index, points, &span, centre, facing, probe.search_radius)? {
                        if normal_at(i).is_some_and(|n| dot(n, facing) < least) {
                            continue;
                        }
                        let q = to.apply_point(&points.point(i).ok_or_else(invalid)?).map_err(turn)?;
                        let nearest =
                            DevParams { method: Method::Shortest, max_distance: FAR, max_angle: std::f64::consts::PI };
                        let value =
                            deviation(q, None, surface, &nearest).map_err(|e| Error::with(e.code(), e.to_string()))?;
                        let DevResult::Valid(d) = value else { continue };
                        if d.abs() > probe.search_radius {
                            found.far += 1;
                            found.farthest = if d.abs() > found.farthest { d.abs() } else { found.farthest };
                        }
                    }
                }
            }
            Ok(())
        })?;
        Ok(out)
    }
}
