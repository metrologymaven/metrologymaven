//! What was measured around a place (spec node `SCAN.CMP.CPT`, REQ-014 and REQ-020, D-130).
//!
//! Every measured point within the search radius of the line through the place is looked at, at any height,
//! and counted once: a point of the face of the place, within or outside its limits; a point of another face;
//! a point beside or behind the part; or one that nobody can attribute.
//!
//! # What can be claimed
//!
//! A point counts as one of the face only when it was measured above or below that face and faces as it
//! does. Where such a point lies within the limits the part is within them. So around a place that is out of
//! them there is none, as far as the part is out: the largest circle on the face without one, its middle
//! anywhere on the face up to its edge, is at least as large as any defect that no point shows. This is
//! [`Around::could_miss`]. It needs no assumption about noise, about the other faces or about what a defect
//! looks like, only that the pose is right and that the normals of a file face out of the material.
use super::*;
use fid_geo_frame::{Rigid, Transform, XformError};
use fid_geo_index::PointTree;
use fid_geo_types::PointBuffer;
use fid_scan_cmp::dev::{deviation, deviation_vector, DevParams, DevResult};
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

/// The measured points in line with a place.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Around {
    /// Points of the face of the place within its limits and outside them.
    pub within: u64,
    pub outside: u64,
    /// The smallest, the middle and the largest deviation of both in metres; `None` when there is none.
    pub deviations: Option<[f64; 3]>,
    /// Those outside with the largest deviations: element, index and deviation in metres.
    pub worst: Vec<(Uuid, u64, f64)>,
    /// Points that belong to no face for certain, the first of them with their distances from the nominal in
    /// metres, and the largest of these distances.
    pub unclear: u64,
    pub unclear_points: Vec<(Uuid, u64, f64)>,
    pub unclear_farthest: f64,
    /// Points beside or behind the part, such as those of a table, and their largest distance from it.
    pub behind: u64,
    pub behind_farthest: f64,
    /// Points of other faces.
    pub elsewhere: u64,
    /// Points of a scan whose registration to the others did not settle or is too uncertain for the limits.
    pub unplaced: u64,
    /// Points of this face that were left out by name, those of them outside the limits, and the worst.
    pub left_out: u64,
    pub left_out_outside: u64,
    pub left_out_worst: f64,
    /// A defect that is smaller than this could be there without a point that shows it: the largest circle on
    /// the face without a point within the limits, as a diameter in metres. `None` when there is no such point.
    pub could_miss: Option<f64>,
    /// No point of the face was measured right at the place.
    pub nothing_here: bool,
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
/// The middle length of the edges of up to [`SAMPLE`] triangles.
fn middle_edge(mesh: &fid_geo_types::Mesh) -> Result<f64> {
    let mut out = Vec::new();
    for t in (0..mesh.triangle_count()).step_by(step_of(mesh.triangle_count())) {
        let [a, b, c] = mesh.triangle(t).ok_or_else(invalid)?.map(|v| mesh.vertex(v).unwrap_or_default());
        for (a, b) in [(a, b), (b, c), (c, a)] {
            let d = [0, 1, 2].map(|k| b[k] - a[k]);
            out.push(fid_num::f::sqrt(dot(d, d)).map_err(|_| invalid())?);
        }
    }
    Ok(middle(out))
}
/// The one in the middle; zero of none.
fn middle(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v.get(v.len() / 2).copied().unwrap_or(0.)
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
    /// With the registrations that placed them.
    roots: Vec<(Uuid, Rigid, Vec<PairFit>)>,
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

/// How far a point is looked for from the nominal, in metres.
const ANYWHERE: f64 = 1e3;
/// How near, in metres, a point of a later version is the same point.
const SAME: f64 = 1e-9;
/// Most points from which the spacing is taken.
const SAMPLE: usize = 200;
/// How far beside the place its nearest point may be, in spacings of the points [unverified: provisional].
const HERE: f64 = 2.5;
/// How much nearer another surface must be for a point to be of that one [unverified: provisional].
const NEARER: f64 = 1.2;
/// Steps to the nominal above or below a spot, and when they are done, in metres.
const STEPS: usize = 12;
const DONE: f64 = 1e-9;
/// The step, in metres, over which the slope of the nominal is taken.
const RISE: f64 = 1e-5;
/// Cells from the middle of the disc to its rim in which a circle is looked for.
const FINE: i64 = 48;
/// Cells of the same disc in which points are kept.
const COARSE: f64 = 12.;

/// The measured points of one root and how they get into the frame of the nominal.
struct Source<'a> {
    project: &'a Project,
    points: &'a PointBuffer,
    index: Arc<PointTree>,
    span: [V3; 2],
    to: Transform,
    back: Transform,
    own: &'a dyn Fn(u64) -> Option<V3>,
    /// The middle length of the edges of a mesh, whose vertices are its points.
    edge: Option<f64>,
    /// Later versions with normals, the latest first, with the way into the frame of the nominal and whether
    /// the program guessed the sides of its normals.
    later: &'a [(Uuid, Transform, bool)],
}
impl Source<'_> {
    /// The middle distance of some points from their nearest one; zero for none.
    fn spacing<I: TryInto<u64>>(&self, rows: impl Iterator<Item = I>) -> Result<f64> {
        // The vertices of a mesh lie less evenly than its triangles are large.
        if let Some(edge) = self.edge {
            return Ok(edge);
        }
        let mut apart = Vec::new();
        for i in rows.filter_map(|i| i.try_into().ok()) {
            let at = self.points.point(i).ok_or_else(invalid)?;
            let near = self.index.knn(self.points, at, 2).map_err(|e| Error::new(e.code()))?;
            if let Some(h) = near.iter().find(|h| h.index != i) {
                apart.push(fid_num::f::sqrt(h.dist2).map_err(|_| invalid())?);
            }
        }
        Ok(middle(apart))
    }
    fn place(&self, i: u64) -> Result<V3> {
        self.to.apply_point(&self.points.point(i).ok_or_else(invalid)?).map_err(turn)
    }
    /// The normal of a point, its own or that of the same point in a later version.
    /// Says as well whether the program guessed its side.
    fn normal(&self, i: u64) -> Result<Option<(V3, bool)>> {
        if let Some(n) = (self.own)(i) {
            // The normals of a file and the triangles of a mesh were measured.
            return Ok(Some((self.to.apply_dir(&n).map_err(turn)?, false)));
        }
        let q = self.place(i)?;
        for (id, to, guessed) in self.later {
            let cloud = self.project.cloud(*id)?;
            let at = to.inverse().map_err(turn)?.apply_point(&q).map_err(turn)?;
            let index = self.project.index(*id)?;
            let near = index.radius(cloud.data.buffer(), at, SAME).map_err(|e| Error::new(e.code()))?;
            if let Some(n) = near.iter().find_map(|h| cloud.normal_at(h.index)) {
                return Ok(Some((to.apply_dir(&n).map_err(turn)?, *guessed)));
            }
        }
        Ok(None)
    }
}

/// Where the nominal of a place is, straight above or below a spot beside it.
#[derive(Clone, Copy)]
enum Foot {
    /// So high along the direction of the place; the cosine of the angle between the two directions.
    On(f64, f64),
    /// The face is not there.
    Off,
    /// It could not be found. For what could be missed it counts as there.
    Unknown,
}

/// Which way a measured point faces.
#[derive(Clone, Copy, PartialEq)]
enum Facing {
    /// As the place does; this was measured.
    Same,
    /// Another way.
    Other,
    /// Along the direction of the place, and nobody measured which way.
    Either,
}

/// The nominal around a place.
struct Site<'a> {
    surface: fid_scan_cmp::NominalRef<'a, 'a>,
    probe: &'a Probe,
    /// Two directions across that of the place.
    across: [V3; 2],
    /// The least cosine of two directions that count as the same.
    least: f64,
}
impl<'a> Site<'a> {
    fn new(surface: fid_scan_cmp::NominalRef<'a, 'a>, probe: &'a Probe) -> Result<Site<'a>> {
        let least = fid_num::f::cos(probe.max_angle).map_err(|_| invalid())?;
        Ok(Site { surface, probe, across: across(probe.direction)?, least })
    }
    /// The signed distance of `q` from the nearest surface, positive outside the material.
    fn distance(&self, q: V3) -> Result<Option<f64>> {
        let near = DevParams { method: Method::Shortest, max_distance: ANYWHERE, max_angle: std::f64::consts::PI };
        let found = deviation(q, None, self.surface, &near).map_err(|e| Error::with(e.code(), e.to_string()))?;
        Ok(if let DevResult::Valid(d) = found { Some(d) } else { None })
    }
    /// Whether a point that faces another way lies by a face that does so too, as one of the opposite side.
    fn faces_away(&self, at: V3, normal: Option<(V3, bool)>) -> Result<bool> {
        let Some((n, false)) = normal else { return Ok(false) };
        let near = DevParams {
            method: Method::Normal,
            max_distance: self.probe.search_radius,
            max_angle: self.probe.max_angle,
        };
        let found = deviation(at, Some(n), self.surface, &near).map_err(|e| Error::with(e.code(), e.to_string()))?;
        Ok(matches!(found, DevResult::Valid(_)))
    }
    /// The place `beside` the line at the height `up`.
    fn place(&self, beside: [f64; 2], up: f64) -> V3 {
        let ([a, b], d) = (self.across, self.probe.direction);
        std::array::from_fn(|k| self.probe.position[k] + ((beside[0] * a[k] + beside[1] * b[k]) + up * d[k]))
    }
    /// The face of the place above or below a spot: the nominal that is met from the height of the place, step by
    /// step along its direction. The nearest surface alone would be that of a step beside the spot.
    fn foot(&self, beside: [f64; 2]) -> Result<Foot> {
        let (d, reach) = (self.probe.direction, self.probe.search_radius);
        let near = DevParams { method: Method::Normal, max_distance: reach, max_angle: self.probe.max_angle };
        let mut up = 0.;
        for step in 0..STEPS {
            let found = deviation_vector(self.place(beside, up), d, self.surface, &near)
                .map_err(|e| Error::with(e.code(), e.to_string()))?;
            let Ok(v) = found else { return Ok(if step == 0 { Foot::Off } else { Foot::Unknown }) };
            let v = dot(v, d);
            up += v;
            if up.abs() > reach {
                return Ok(Foot::Off);
            }
            if v.abs() <= DONE {
                let rise = self.distance(self.place(beside, up + RISE))?;
                let slope = rise.map(|r| r / RISE).filter(|c| *c > 0.);
                return Ok(slope.map_or(Foot::Unknown, |c| Foot::On(up, if c < 1. { c } else { 1. })));
            }
        }
        Ok(Foot::Unknown)
    }
    fn facing(&self, normal: Option<(V3, bool)>) -> Facing {
        match normal.map(|(n, guessed)| (dot(n, self.probe.direction), guessed)) {
            Some((c, false)) if c >= self.least => Facing::Same,
            Some((c, true)) if c.abs() >= self.least => Facing::Either,
            Some(_) => Facing::Other,
            None => Facing::Either,
        }
    }
    /// What a measured point belongs to. `near` is the most that a point of another face may be off it, `sure`
    /// how far a point that faces as the place does is one of its face whatever lies nearer.
    fn of(&self, at: V3, normal: Option<(V3, bool)>, [near, sure]: [f64; 2]) -> Result<([f64; 2], Of)> {
        let offset = std::array::from_fn(|k| at[k] - self.probe.position[k]);
        let height = dot(offset, self.probe.direction);
        let beside = self.across.map(|a| dot(offset, a));
        let Some(distance) = self.distance(at)? else { return Ok((beside, Of::Nothing(f64::INFINITY))) };
        let facing = self.facing(normal);
        let foot = if facing == Facing::Other && distance.abs() <= near { Foot::Off } else { self.foot(beside)? };
        if let Foot::On(up, slope) = foot {
            let d = (height - up) * slope;
            // Without a measured side it must not be nearer to another face, nor when it is far from this one: the
            // normal of a point on a wall can be off.
            let nearest = d.abs() <= NEARER * distance.abs() + 1e-7;
            let sure = facing == Facing::Same && d.abs() <= sure;
            if d.abs() <= self.probe.search_radius && facing != Facing::Other && (sure || nearest) {
                return Ok((beside, Of::Face(d)));
            }
        }
        let below = if let Foot::On(up, _) = foot { height < up } else { true };
        Ok((
            beside,
            if distance.abs() <= near || (facing == Facing::Other && self.faces_away(at, normal)?) {
                Of::Another
            } else if distance > 0. && below {
                Of::Behind(distance)
            } else {
                Of::Nothing(distance.abs())
            },
        ))
    }

    /// The largest circle on the face without one of `judged`, as a diameter: from every spot of the face
    /// within the search radius the distance to the nearest of them. The spots are the cells of a grid, and a
    /// distance changes by no more than one moves, so the grid is on the safe side.
    fn could_miss(&self, judged: &[[f64; 2]]) -> Result<Option<f64>> {
        if judged.is_empty() {
            return Ok(None);
        }
        let radius = self.probe.search_radius;
        let cell = radius / FINE as f64;
        let half = std::f64::consts::FRAC_1_SQRT_2 * cell;
        let points = Cells::new(judged, radius / COARSE);
        let mut spots = Vec::new();
        for (i, j) in (0 - FINE..=FINE).flat_map(|i| (0 - FINE..=FINE).map(move |j| (i, j))) {
            let (x, y) = (i as f64 * cell, j as f64 * cell);
            if x * x + y * y <= (radius + half) * (radius + half) {
                spots.push((points.nearest([x, y])?, i, j));
            }
        }
        spots.sort_by(|a, b| b.0.total_cmp(&a.0).then((a.1, a.2).cmp(&(b.1, b.2))));
        // The corners of the cells, and which of them were looked at.
        let mut known: BTreeMap<(i64, i64), bool> = BTreeMap::new();
        let mut lies = |i: i64, j: i64| -> Result<bool> {
            if let Some(is) = known.get(&(i, j)) {
                return Ok(*is);
            }
            let is = !matches!(self.foot([0.5 * i as f64 * cell, 0.5 * j as f64 * cell])?, Foot::Off);
            known.insert((i, j), is);
            Ok(is)
        };
        for (far, i, j) in spots {
            let mut there = false;
            for (a, b) in [(0, 0), (-1, -1), (1, -1), (-1, 1), (1, 1)] {
                there = there || lies(2 * i + a, 2 * j + b)?;
            }
            if there {
                return Ok(Some(2. * (far + half)));
            }
        }
        Ok(None)
    }
}
/// What a point belongs to.
enum Of {
    /// The face of the place, with its deviation.
    Face(f64),
    Another,
    /// Something beside or behind the part, so far from it.
    Behind(f64),
    /// Nobody can say, with its distance from the nominal.
    Nothing(f64),
}

/// Two unit vectors across `d` and across each other.
fn across(d: V3) -> Result<[V3; 2]> {
    // Away from the axis nearest to `d`.
    let [x, y, z] = d.map(f64::abs);
    let e: V3 = if x <= y && x <= z {
        [1., 0., 0.]
    } else if y <= z {
        [0., 1., 0.]
    } else {
        [0., 0., 1.]
    };
    let cross = |a: V3, b: V3| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let a = cross(d, e);
    let len = fid_num::f::sqrt(dot(a, a)).map_err(|_| invalid())?;
    if len < 0.5 {
        return Err(invalid());
    }
    let a = a.map(|v| v / len);
    Ok([a, cross(d, a)])
}

/// Points by square cells beside the line, to find the nearest one.
struct Cells {
    size: f64,
    cells: BTreeMap<[i64; 2], Vec<[f64; 2]>>,
    low: [i64; 2],
    high: [i64; 2],
}
impl Cells {
    fn new(points: &[[f64; 2]], size: f64) -> Cells {
        let mut out = Cells { size, cells: BTreeMap::new(), low: [i64::MAX; 2], high: [i64::MIN; 2] };
        for p in points {
            let c = out.of(*p);
            for k in 0..2 {
                out.low[k] = out.low[k].min(c[k]);
                out.high[k] = out.high[k].max(c[k]);
            }
            out.cells.entry(c).or_default().push(*p);
        }
        out
    }
    fn of(&self, b: [f64; 2]) -> [i64; 2] {
        b.map(|x| (x / self.size).floor() as i64)
    }
    fn nearest(&self, b: [f64; 2]) -> Result<f64> {
        let [i, j] = self.of(b);
        // No cell with a point is further away than this.
        let last = (i - self.low[0]).max(self.high[0] - i).max(j - self.low[1]).max(self.high[1] - j);
        let mut best = f64::INFINITY;
        for ring in 0..=last {
            // Every point of this ring of cells is at least so far away.
            let least = (ring - 1) as f64 * self.size;
            if ring > 0 && least * least > best {
                break;
            }
            for a in 0 - ring..=ring {
                let step = if a.abs() == ring { 1 } else { 2 * ring };
                let mut b_at = 0 - ring;
                while b_at <= ring {
                    for q in self.cells.get(&[i + a, j + b_at]).into_iter().flatten() {
                        let (x, y) = (q[0] - b[0], q[1] - b[1]);
                        let d = x * x + y * y;
                        best = if d < best { d } else { best };
                    }
                    b_at += step;
                }
            }
        }
        fid_num::f::sqrt(best).map_err(|_| invalid())
    }
}

impl Project {
    /// Whether the program guessed the sides of the normals of a cloud, or they have none. A person who
    /// gave the place of the scanner, and a file, say it.
    fn side_guessed(&self, id: Uuid) -> bool {
        let mut at = vec![id];
        let mut next = 0;
        while let Some(&id) = at.get(next) {
            next += 1;
            let entry = self.entry_of(id);
            match entry.map(|e| (e.command.name().to_owned(), &e.params)) {
                Some((name, _)) if name == "cloud.estimate_normals" => return true,
                Some((name, CValue::Obj(p))) if name == "cloud.orient_normals" => {
                    if p.get("mode") == Some(&text("propagate")) {
                        return true;
                    }
                }
                _ => at.extend(self.inputs_of(id).into_iter().filter(|i| !at.contains(i)).collect::<Vec<_>>()),
            }
        }
        false
    }

    /// The clouds and meshes that no command made and that `id` was made from, each with the pose that
    /// takes its points into the frame of `id`.
    pub fn measured(&self, id: Uuid) -> Result<Vec<(Uuid, Rigid)>> {
        Ok(self.lineage(id)?.roots.into_iter().map(|(id, pose, _)| (id, pose)).collect())
    }

    fn lineage(&self, id: Uuid) -> Result<Lineage> {
        let mut out = Lineage { roots: Vec::new(), normals: Vec::new() };
        let mut seen = vec![(id, Rigid::IDENTITY, Vec::new())];
        let mut next = 0;
        while let Some((at, pose, fits)) = seen.get(next).cloned() {
            next += 1;
            let element = self.elements.get(&at);
            if matches!(element, Some(Element::Cloud(c)) if c.has_normals()) {
                out.normals.push((at, pose));
            }
            let holds =
                |e: Option<&Element>| matches!(e, Some(Element::Cloud(_) | Element::Mesh(_) | Element::DerivedMesh(_)));
            let inputs: Vec<Uuid> = self.inputs_of(at).into_iter().filter(|i| holds(self.elements.get(i))).collect();
            if inputs.is_empty() {
                if holds(element) && !out.roots.iter().any(|r| r.0 == at && r.1 == pose) {
                    out.roots.push((at, pose, fits));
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
                    None => (i, pose, fits.clone()),
                    Some(r) if self.elements.get(&i).is_some_and(|e| e.digest() == r.source_digest) => {
                        let both = Transform::Rigid(pose).compose(&Transform::Rigid(r.marker.pose())).map_err(turn)?;
                        let Transform::Rigid(both) = both else { return Err(invalid()) };
                        // The scan that stayed where it was is not placed by it.
                        let moved = r.marker.pose() != Rigid::IDENTITY;
                        let own = if moved { r.fits() } else { Vec::new() };
                        (i, both, fits.iter().cloned().chain(own).collect())
                    }
                    Some(_) => continue,
                };
                if !seen.iter().any(|s| s.0 == step.0 && s.1 == step.1) {
                    seen.push(step);
                }
            }
        }
        Ok(out)
    }

    /// What was measured around every probe (module documentation). Fails when an exclusion names no measured
    /// point.
    pub fn around(
        &self,
        actual: Uuid,
        alignment: Option<Uuid>,
        nominal: Uuid,
        probes: &[(Probe, Allowed)],
        excluded: &[Excluded],
    ) -> Result<Vec<Around>> {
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
            if e.first > e.last || e.last >= points || !roots.iter().any(|(id, ..)| *id == e.element) {
                return Err(Error::with("scan.cmp.unknown_exclusion", format!("{}:{}-{}", e.element, e.first, e.last)));
            }
        }
        let mut all: Vec<Seen> = probes.iter().map(|_| Seen::default()).collect();
        compare::run_target(self, nominal, None, false, compare::MIN_NORMALS, |surface| {
            for (root, pose, fits) in &roots {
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
                let later: Vec<(Uuid, Transform, bool)> = normals
                    .iter()
                    .filter(|(id, _)| id != root)
                    .map(|(id, pose)| Ok((*id, into(*pose)?, self.side_guessed(*id))))
                    .collect::<Result<_>>()?;
                let index = match self.elements.get(root) {
                    Some(Element::Cloud(_)) => self.index(*root)?,
                    _ => PointTree::build(points, 1).map_err(|e| Error::new(e.code()))?.into(),
                };
                let back = to.inverse().map_err(turn)?;
                let edge = match self.elements.get(root) {
                    Some(Element::Cloud(_)) => None,
                    _ => Some(middle_edge(self.mesh(*root)?.mesh())?),
                };
                let span = span(points);
                let left_out = |i: u64| excluded.iter().any(|e| e.element == *root && (e.first..=e.last).contains(&i));
                let source = Source { project: self, points, index, span, to, back, own, later: &later, edge };
                let slack = Allowed::slack(fits);
                let usual = source.spacing((0..points.len()).step_by(step_of(points.len())))?;
                for ((probe, allowed), seen) in probes.iter().zip(&mut all) {
                    let site = Site::new(surface, probe)?;
                    // A little more than is told, so that no circle seems to be empty at the rim.
                    let reach = probe.search_radius + 4. * usual;
                    let centre = source.back.apply_point(&probe.position).map_err(turn)?;
                    let facing = source.back.apply_dir(&probe.direction).map_err(turn)?;
                    let line = in_line(&source.index, points, &source.span, centre, facing, reach)?;
                    let mut face = Vec::new();
                    for (k, i) in line.into_iter().enumerate() {
                        if k.is_multiple_of(64) && self.cancel.is_cancelled() {
                            return Err(Error::new("scan.cloud.cancelled"));
                        }
                        let Some(slack) = slack else {
                            seen.told.unplaced += u64::from(site.holds(source.place(i)?));
                            continue;
                        };
                        let (beside, of) = site.of(source.place(i)?, source.normal(i)?, allowed.near())?;
                        let id = (*root, i);
                        let judge = Judge { share: site.share(allowed), allowed, slack, radius: probe.search_radius };
                        if seen.take(&judge, beside, of, id, left_out(i)) {
                            face.push(i);
                        }
                    }
                    if !face.is_empty() {
                        let step = step_of(face.len() as u64);
                        let spacing = source.spacing(face.into_iter().step_by(step))?;
                        seen.spacing = if spacing < seen.spacing { spacing } else { seen.spacing };
                    }
                }
            }
            // All scans together show where the face was measured.
            let done = |((probe, _), seen): (&(Probe, Allowed), Seen)| {
                if self.cancel.is_cancelled() {
                    return Err(Error::new("scan.cloud.cancelled"));
                }
                seen.done(&Site::new(surface, probe)?)
            };
            probes.iter().zip(all).map(done).collect()
        })
    }
}

fn step_of(n: u64) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX).div_ceil(SAMPLE).max(1)
}

impl Allowed {
    /// How far registrations may have a scan off, by their own word; `None` when one did not settle or cannot say.
    /// Of a global one nothing is known, which speaks against the place as a whole.
    fn slack(fits: &[PairFit]) -> Option<f64> {
        fits.iter().try_fold(0., |sum, f| match f.pose_uncertainty {
            _ if f.warnings.contains(&"not_converged") => None,
            Some(u) => Some(sum + u),
            None if f.warnings.iter().all(|w| *w == "pose_not_known") => Some(sum),
            None => None,
        })
    }
    /// How far a point of another face may be off it and still be told as one of it: nothing is claimed of it.
    /// And how far off its own face one may be before that is looked at.
    fn near(&self) -> [f64; 2] {
        let (a, b) = (self.lower.abs(), self.upper.abs());
        if a > b {
            [a, b]
        } else {
            [b, a]
        }
    }
}
impl Site<'_> {
    /// Whether a point is within the search radius of the line through the place.
    fn holds(&self, at: V3) -> bool {
        let offset: V3 = std::array::from_fn(|k| at[k] - self.probe.position[k]);
        let [u, v] = self.across.map(|a| dot(offset, a));
        u * u + v * v <= self.probe.search_radius * self.probe.search_radius
    }
    /// The part of a deviation along the direction of the place that the value has.
    fn share(&self, allowed: &Allowed) -> f64 {
        dot(self.probe.direction, allowed.along)
    }
}

/// By what a point is judged.
struct Judge<'a> {
    share: f64,
    allowed: &'a Allowed,
    /// How far the registration of its scan may have it off, in metres.
    slack: f64,
    radius: f64,
}

/// What was found around a place so far.
struct Seen {
    told: Around,
    deviations: Vec<f64>,
    /// The spots with a point within the limits, and those with any point of the face.
    within: Vec<[f64; 2]>,
    face: Vec<[f64; 2]>,
    /// The smallest distance between the points of the face in one scan.
    spacing: f64,
}
impl Default for Seen {
    fn default() -> Self {
        let (deviations, within, face) = (Vec::new(), Vec::new(), Vec::new());
        Seen { told: Around::default(), deviations, within, face, spacing: f64::INFINITY }
    }
}
impl Seen {
    /// Counts a point; whether it is one of the face that was not left out.
    fn take(&mut self, by: &Judge<'_>, beside: [f64; 2], of: Of, (root, index): (Uuid, u64), left_out: bool) -> bool {
        let (lower, upper) = (by.allowed.lower, by.allowed.upper);
        let inside = beside[0] * beside[0] + beside[1] * beside[1] <= by.radius * by.radius;
        let t = &mut self.told;
        let farther = |a: f64, b: f64| if b > a { b } else { a };
        match of {
            Of::Face(d) => {
                let d = d * by.share + 0.;
                let good = (lower..=upper).contains(&d);
                if left_out {
                    t.left_out += u64::from(inside);
                    if inside && !good {
                        t.left_out_outside += 1;
                        t.left_out_worst = if d.abs() > t.left_out_worst.abs() { d } else { t.left_out_worst };
                    }
                    return false;
                }
                // Wherever the registration may have it, it is on one side of the limits.
                let sure = if good {
                    d >= lower + by.slack && d <= upper - by.slack
                } else {
                    d < lower - by.slack || d > upper + by.slack
                };
                if !sure {
                    t.unplaced += u64::from(inside);
                    return false;
                }
                self.face.push(beside);
                if good {
                    self.within.push(beside);
                }
                if inside {
                    self.deviations.push(d);
                    if good {
                        t.within += 1;
                    } else {
                        t.outside += 1;
                        name(&mut t.worst, (root, index, d));
                    }
                }
                return true;
            }
            _ if !inside => {}
            Of::Another => t.elsewhere += 1,
            Of::Behind(d) => {
                t.behind += 1;
                t.behind_farthest = farther(t.behind_farthest, d);
            }
            Of::Nothing(d) if !left_out => {
                t.unclear += 1;
                t.unclear_farthest = farther(t.unclear_farthest, d);
                name(&mut t.unclear_points, (root, index, d));
            }
            Of::Nothing(_) => t.left_out += 1,
        }
        false
    }

    fn done(self, site: &Site<'_>) -> Result<Around> {
        let mut told = self.told;
        let mut d = self.deviations;
        d.sort_by(f64::total_cmp);
        if let (Some(first), Some(half), Some(last)) = (d.first(), d.get(d.len() / 2), d.last()) {
            told.deviations = Some([*first, *half, *last]);
        }
        let nearest = Cells::new(&self.face, site.probe.search_radius / COARSE);
        told.nothing_here = self.face.is_empty() || nearest.nearest([0.; 2])? > HERE * self.spacing;
        told.could_miss = site.could_miss(&self.within)?;
        Ok(told)
    }
}
/// Keeps the first few with the largest distances.
fn name(all: &mut Vec<(Uuid, u64, f64)>, one: (Uuid, u64, f64)) {
    let at = all.partition_point(|w| w.2.abs() >= one.2.abs());
    if at < NAMED {
        all.insert(at, one);
        all.truncate(NAMED);
    }
}
