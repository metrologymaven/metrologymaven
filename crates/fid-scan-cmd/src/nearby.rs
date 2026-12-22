//! The measured points in line with a place, whatever later steps made of them (spec node `SCAN.CMP.CPT`,
//! REQ-014, REQ-016).
//!
//! Every measured point within the search radius of the line through the place is attributed, at any
//! height: to the face of the place, with its deviation; to another face of the nominal; or to something
//! behind the opposite face, such as a table. What cannot be attributed is taken for a deviation of the
//! place. A point belongs to another face when its own normal faces as that face does and it is no further
//! from it than the tolerance is wide, or its neighbours are off it by as much. A point without a normal
//! has that of a later version of its cloud. Without any it can only belong to a face further away than
//! the search radius, and only if its neighbours show that.
use super::*;
use fid_geo_frame::{Rigid, Transform, XformError};
use fid_geo_index::PointTree;
use fid_geo_types::PointBuffer;
use fid_scan_cmp::dev::{deviation, DevParams, DevResult};
use fid_scan_cmp::Method;
use std::sync::Arc;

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

/// The measured points in line with a place that are not of another face.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outside {
    /// Those that deviate by more than is allowed.
    pub count: u64,
    /// Those with the largest deviations: element, index and deviation in metres.
    pub worst: Vec<(Uuid, u64, f64)>,
    /// All of them, and those left out by name.
    pub total: u64,
    pub excluded: u64,
    /// Measured points behind the opposite face, which were not judged.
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

/// The points within `radius` of the line through `centre` along `d`, ascending. `span` holds all points.
fn in_line(
    index: &PointTree,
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
        for near in index.radius(points, q, reach).map_err(|e| Error::new(e.code()))? {
            let p = points.point(near.index).ok_or_else(invalid)?;
            let v = [0, 1, 2].map(|k| p[k] - centre[k]);
            let along = dot(v, d);
            if dot(v, v) - along * along <= radius * radius {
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

/// The clouds and meshes that no command made, and the clouds with normals on the way to them, each with
/// the pose that takes its points into the frame of the element asked for.
struct Lineage {
    roots: Vec<(Uuid, Rigid)>,
    normals: Vec<(Uuid, Rigid)>,
}

impl Cloud {
    pub(super) fn normal_at(&self, i: u64) -> Option<V3> {
        match &self.sparse {
            Some(n) => n.vectors.get(i as usize).copied().flatten(),
            None => self.data.attributes().normal_at(i),
        }
    }
    fn has_normals(&self) -> bool {
        self.sparse.is_some() || self.data.attributes().normal.is_some()
    }
}

/// How far another face is looked for, in metres.
const ANYWHERE: f64 = 1e3;
/// How near, in metres, a point of a later version is the same point.
const SAME: f64 = 1e-9;
/// Of so many neighbours of a point this many must agree with it.
const NEIGHBOURS: usize = 6;
const AGREE: usize = 3;

/// The measured points of one root and how they get into the frame of the nominal.
struct Source<'a> {
    project: &'a Project,
    points: &'a PointBuffer,
    index: Arc<PointTree>,
    span: [V3; 2],
    to: Transform,
    back: Transform,
    own: &'a dyn Fn(u64) -> Option<V3>,
    /// Later versions with normals, the latest first, with the way into the frame of the nominal.
    later: &'a [(Uuid, Transform)],
}
impl Source<'_> {
    fn place(&self, i: u64) -> Result<V3> {
        self.to.apply_point(&self.points.point(i).ok_or_else(invalid)?).map_err(turn)
    }
    /// The normal of a point, its own or that of the same point in a later version.
    fn normal(&self, i: u64) -> Result<Option<V3>> {
        if let Some(n) = (self.own)(i) {
            return Ok(Some(self.to.apply_dir(&n).map_err(turn)?));
        }
        let q = self.place(i)?;
        for (id, to) in self.later {
            let cloud = self.project.cloud(*id)?;
            let at = to.inverse().map_err(turn)?.apply_point(&q).map_err(turn)?;
            let index = self.project.index(*id)?;
            let near = index.radius(cloud.data.buffer(), at, SAME).map_err(|e| Error::new(e.code()))?;
            if let Some(n) = near.iter().find_map(|h| cloud.normal_at(h.index)) {
                return Ok(Some(to.apply_dir(&n).map_err(turn)?));
            }
        }
        Ok(None)
    }
}

/// What a measured point in line with a place belongs to.
enum Belongs {
    /// The face of the place, with its deviation in the direction of the value.
    Here(f64),
    /// Another face of the nominal.
    Elsewhere,
    /// Something behind the opposite face, so far from it.
    Behind(f64),
}

struct Look<'a> {
    source: &'a Source<'a>,
    surface: fid_scan_cmp::NominalRef<'a, 'a>,
    probe: &'a Probe,
    /// The part of a deviation along the direction of the place that the value has.
    share: f64,
    /// The largest deviation that is allowed on either side.
    most: f64,
    least: f64,
}
impl Look<'_> {
    fn from(&self, q: V3, facing: Option<V3>, max_distance: f64) -> Result<Option<f64>> {
        let (method, max_angle) = match facing {
            Some(_) => (Method::Normal, self.probe.max_angle),
            None => (Method::Shortest, std::f64::consts::PI),
        };
        let found = deviation(q, facing, self.surface, &DevParams { method, max_distance, max_angle })
            .map_err(|e| Error::with(e.code(), e.to_string()))?;
        Ok(if let DevResult::Valid(d) = found { Some(d) } else { None })
    }
    /// Whether enough neighbours of a point agree with it.
    fn agree(&self, i: u64, with: &dyn Fn(u64, V3) -> Result<bool>) -> Result<bool> {
        let s = self.source;
        let p = s.points.point(i).ok_or_else(invalid)?;
        let near = s.index.knn(s.points, p, NEIGHBOURS + 1).map_err(|e| Error::new(e.code()))?;
        let mut count = 0;
        for h in near.iter().filter(|h| h.index != i).take(NEIGHBOURS) {
            count += usize::from(with(h.index, s.place(h.index)?)?);
        }
        Ok(count >= AGREE)
    }
    /// Whether the point belongs to a face of the nominal by its own normal, or by its neighbours.
    fn elsewhere(&self, i: u64, q: V3, near: bool) -> Result<bool> {
        let radius = self.probe.search_radius;
        let Some(n) = self.source.normal(i)? else {
            let Some(d) = self.from(q, None, radius)?.filter(|d| !near && d.abs() <= self.most) else {
                return Ok(false);
            };
            return self.agree(i, &|j, p| {
                let Some(m) = self.source.normal(j)? else { return Ok(false) };
                Ok(self.from(p, Some(m), radius)?.is_some_and(|e| (e - d).abs() <= self.most))
            });
        };
        // What faces as the place does could be the place itself, moved far.
        let same = dot(n, self.probe.direction) >= self.least;
        let reach = if same { radius } else { ANYWHERE };
        let Some(d) = self.from(q, Some(n), reach)? else { return Ok(false) };
        if d.abs() <= self.most {
            return Ok(true);
        }
        // Then it lies about where the place does, and its neighbours only say that they moved with it.
        let foot = std::array::from_fn(|k| q[k] - d * n[k] - self.probe.position[k]);
        if same && dot(foot, self.probe.direction).abs() <= radius {
            return Ok(false);
        }
        self.agree(i, &|j, p| {
            let Some(m) = self.source.normal(j)?.filter(|m| dot(*m, n) >= self.least) else { return Ok(false) };
            Ok(self.from(p, Some(m), reach)?.is_some_and(|e| (e - d).abs() <= self.most))
        })
    }
    fn behind(&self, q: V3) -> Result<Option<f64>> {
        let back = self.probe.direction.map(|x| 0. - x);
        Ok(self.from(q, Some(back), ANYWHERE)?.filter(|d| *d > 0.))
    }
    fn judge(&self, i: u64) -> Result<Belongs> {
        let q = self.source.place(i)?;
        let offset = std::array::from_fn(|k| q[k] - self.probe.position[k]);
        let height = dot(offset, self.probe.direction);
        let near = height.abs() <= self.probe.search_radius;
        if near {
            if let Some(d) = self.from(q, Some(self.probe.direction), self.probe.search_radius)? {
                return Ok(Belongs::Here(d * self.share));
            }
        }
        if self.elsewhere(i, q, near)? {
            return Ok(Belongs::Elsewhere);
        }
        if !near && height < 0. {
            if let Some(d) = self.behind(q)? {
                if self.agree(i, &|_, p| Ok(self.behind(p)?.is_some()))? {
                    return Ok(Belongs::Behind(d));
                }
            }
        }
        Ok(Belongs::Here(height * self.share))
    }
}

impl Project {
    /// The clouds and meshes that no command made and that `id` was made from, each with the pose that
    /// takes its points into the frame of `id`.
    pub fn measured(&self, id: Uuid) -> Result<Vec<(Uuid, Rigid)>> {
        Ok(self.lineage(id)?.roots)
    }

    fn lineage(&self, id: Uuid) -> Result<Lineage> {
        let mut out = Lineage { roots: Vec::new(), normals: Vec::new() };
        let mut seen = vec![(id, Rigid::IDENTITY)];
        let mut next = 0;
        while let Some(&(at, pose)) = seen.get(next) {
            next += 1;
            let element = self.elements.get(&at);
            if matches!(element, Some(Element::Cloud(c)) if c.has_normals()) {
                out.normals.push((at, pose));
            }
            let holds =
                |e: Option<&Element>| matches!(e, Some(Element::Cloud(_) | Element::Mesh(_) | Element::DerivedMesh(_)));
            let inputs: Vec<Uuid> = self.inputs_of(at).into_iter().filter(|i| holds(self.elements.get(i))).collect();
            if inputs.is_empty() {
                if holds(element) && !out.roots.contains(&(at, pose)) {
                    out.roots.push((at, pose));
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

    /// For every probe the measured points within its search radius of the line along its direction, which
    /// are not of another face of `nominal`, and those of them that deviate by more than allowed (module
    /// documentation). Fails when an exclusion names no measured point.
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
        let Lineage { roots, normals } = self.lineage(actual)?;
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
                let into = |pose: Rigid| Transform::Rigid(placed).compose(&Transform::Rigid(pose)).map_err(turn);
                let to = into(*pose)?;
                let made;
                let own: &dyn Fn(u64) -> Option<V3> = match self.elements.get(root) {
                    Some(Element::Cloud(c)) => &|i| c.normal_at(i),
                    _ => {
                        made = vertex_normals(self.mesh(*root)?.mesh());
                        &|i| made.get(i as usize).copied().flatten()
                    }
                };
                let later: Vec<(Uuid, Transform)> = normals
                    .iter()
                    .filter(|(id, _)| id != root)
                    .map(|(id, pose)| Ok((*id, into(*pose)?)))
                    .collect::<Result<_>>()?;
                let index = match self.elements.get(root) {
                    Some(Element::Cloud(_)) => self.index(*root)?,
                    _ => PointTree::build(points, 1).map_err(|e| Error::new(e.code()))?.into(),
                };
                let back = to.inverse().map_err(turn)?;
                let source = Source { project: self, points, index, span: span(points), to, back, own, later: &later };
                for ((probe, allowed), found) in probes.iter().zip(&mut out) {
                    let look = Look {
                        source: &source,
                        surface,
                        probe,
                        share: dot(probe.direction, allowed.along),
                        most: if allowed.upper.abs() > allowed.lower.abs() { allowed.upper } else { allowed.lower }
                            .abs(),
                        least: fid_num::f::cos(probe.max_angle).map_err(|_| invalid())?,
                    };
                    let centre = source.back.apply_point(&probe.position).map_err(turn)?;
                    let facing = source.back.apply_dir(&probe.direction).map_err(turn)?;
                    let line = in_line(&source.index, points, &source.span, centre, facing, probe.search_radius)?;
                    for (k, i) in line.into_iter().enumerate() {
                        if k.is_multiple_of(64) && self.cancel.is_cancelled() {
                            return Err(Error::new("scan.cloud.cancelled"));
                        }
                        let d = match look.judge(i)? {
                            Belongs::Here(d) => d,
                            Belongs::Elsewhere => continue,
                            Belongs::Behind(d) => {
                                found.far += 1;
                                found.farthest = if d > found.farthest { d } else { found.farthest };
                                continue;
                            }
                        };
                        found.total += 1;
                        if excluded.iter().any(|e| e.element == *root && (e.first..=e.last).contains(&i)) {
                            found.excluded += 1;
                        } else if !(allowed.lower..=allowed.upper).contains(&d) {
                            found.count += 1;
                            let at = found.worst.partition_point(|w| w.2.abs() >= d.abs());
                            found.worst.insert(at, (*root, i, d));
                            found.worst.truncate(NAMED);
                        }
                    }
                }
            }
            Ok(())
        })?;
        Ok(out)
    }
}
