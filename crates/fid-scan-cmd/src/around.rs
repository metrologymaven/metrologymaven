//! What was measured around a place (spec node `SCAN.CMP.CPT`, REQ-014 and REQ-020, D-130).
//!
//! Every measured point within the search radius of the line through the place is looked at, at any height,
//! and counted once: a point of the face of the place, within or outside its limits; a point of another face;
//! a point beside or behind the part; or one that nobody can attribute.
//!
//! # What can be claimed
//!
//! A measured point lies on the real surface, up to the noise. The nominal point nearest to it is its foot. The
//! real surface is no further from the foot than the measured point is, so where that distance is within the
//! limits, the part is within them at the foot. Turned round: a spot of the face where the part is out of the
//! limits is the foot of no point within them. The largest ball around any spot of the face without such a foot is
//! therefore at least as large as any defect that no point shows, whatever its form and wherever it lies within
//! the search radius. This is [`Around::could_miss`].
//!
//! # Where it is claimed
//!
//! The size is given only where every condition of [`Site::region`] was checked; everywhere else the statement
//! says why it cannot be told ([`Around::untold`]). What is left are assumptions that no program can check, and
//! D-130 lists them: the scan lies in the right place, the normals of a file face out of the material, what was
//! measured is the part and not something that lies on it, and the points of a mesh were measured.
use super::*;
use fid_geo_frame::{Rigid, Transform, XformError};
use fid_geo_index::PointTree;
use fid_geo_types::PointBuffer;
use fid_scan_cmp::dev::place::{crossing, nearest, Crossing};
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

/// What a value is allowed to be.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Allowed {
    pub lower: f64,
    pub upper: f64,
    /// The axis that the value is measured along, a unit vector in the frame of the nominal; `None` for the normal of
    /// the surface. At a place that looks along an axis the two still differ: the face around it turns away.
    pub along: Option<V3>,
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
    /// Points for which the search for the nearest point of the nominal had no answer.
    pub no_answer: u64,
    /// Points of this face that were left out by name, those of them outside the limits, and the worst.
    pub left_out: u64,
    pub left_out_outside: u64,
    pub left_out_worst: f64,
    /// A defect that is narrower than this could be there without a point that shows it: the largest ball around
    /// a spot of the face without a point within the limits, as a diameter in metres. `None` when there is no such
    /// point.
    pub could_miss: Option<f64>,
    /// Whether [`Around::could_miss`] was worked out at all ([`Project::sizes`]).
    pub sized: bool,
    /// No point of the face that can be judged was measured right at the place, or one that cannot be judged was: a
    /// value there may come from it.
    pub nothing_here: bool,
    /// The thickness of the part at the place in metres where the limits reach through it.
    pub thin: Option<f64>,
    /// Why [`Around::could_miss`] is not given, by the codes of [`UNTOLD`]; empty where it is.
    pub untold: Vec<String>,
    /// Some of the points are corners of a mesh that was imported.
    pub from_mesh: bool,
}
/// Every reason why the size of a defect that could be missed is not told, with its words after "because".
pub const UNTOLD: [(&str, &str); 8] = [
    ("nominal_not_closed", "the nominal is no closed body, so it does not say how thick the part is"),
    ("not_along_the_normal", "the limits are not along the normal of the surface"),
    ("angle_too_wide", "the largest angle to the surface is wider than 60 degrees"),
    ("part_too_thin", "the part is not thicker here than the limits reach and the noise of the scan allows"),
    (
        "placed_by_registration",
        "a scan here was placed by a registration, and of its error only a lower bound is known",
    ),
    ("noise_too_large", "the points scatter too much for these limits"),
    ("face_not_followed", "the program could not follow the face everywhere around the place"),
    ("no_point_within_limits", "no measured point of this face is within the limits"),
];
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
/// How far beside the face of the place a point that faces as it does may be, as a part of how far it is above or
/// below that face, and still be one of the wall beside it [unverified: provisional].
const BESIDE: f64 = 0.1;
/// How far beside a place a point whose normal has a guessed side may give its value, in spacings [unverified:
/// provisional].
const GUESSED: f64 = 1.5;
/// How many times the noise what is behind the part must be further from a point than its face is, for the
/// point to be one of the face [unverified: provisional].
const CLEAR: f64 = 6.;
/// The least cosine of the normal of a back to the opposite of the direction of the place.
const BACK: f64 = 0.1;
/// The widest angle to a face for which a size is told, as its cosine: 60 degrees.
const WIDEST: f64 = 0.499_999;
/// How near, in metres, two crossings of a line are the same.
const TOGETHER: f64 = 2e-6;
/// Cells from the middle of the disc to its rim, and how often one is divided, in the search for the largest
/// ball. Spots of the face in a strip narrower than half a cell can be passed over.
const ACROSS: i64 = 12;
const HALVED: u32 = 4;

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
    /// The noise of some points in metres: the standard deviation that the middle difference between neighbours
    /// across the nominal comes from. Zero for none.
    fn noise(&self, rows: impl Iterator<Item = u64>, surface: fid_scan_cmp::NominalRef<'_, '_>) -> Result<f64> {
        let mut apart = Vec::new();
        for i in rows {
            let at = self.points.point(i).ok_or_else(invalid)?;
            // Several neighbours: the nearest one alone is nearest because it scatters the same way.
            let near = self.index.knn(self.points, at, 5).map_err(|e| Error::new(e.code()))?;
            let at = self.place(i)?;
            let n = match nearest(at, surface, ANYWHERE) {
                Err(e) if e.of_the_point().is_some() => continue,
                n => n.map_err(cmp)?.and_then(|n| n.normal),
            };
            let Some(n) = n else { continue };
            for h in near.iter().filter(|h| h.index != i) {
                let other = self.place(h.index)?;
                apart.push(dot([0, 1, 2].map(|k| at[k] - other[k]), n).abs());
            }
        }
        // Half of all differences of two values with a standard deviation of 1 are below 0.954.
        Ok(middle(apart) / 0.954)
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
    /// How far above or below the place the face can be within the search radius: it is nowhere steeper than the
    /// largest angle.
    reach: f64,
}
impl<'a> Site<'a> {
    fn new(surface: fid_scan_cmp::NominalRef<'a, 'a>, probe: &'a Probe) -> Result<Site<'a>> {
        let least = fid_num::f::cos(probe.max_angle).map_err(|_| invalid())?;
        // 45 degrees rise as far as they go, and a flank that is nearly upright is not followed for ever.
        let steep = fid_num::f::sqrt((1. - least * least).max(0.)).map_err(|_| invalid())? / least.max(0.1);
        let reach = 1.05 * probe.search_radius * steep.max(1.);
        Ok(Site { surface, probe, across: across(probe.direction)?, least, reach })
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
    /// How far a point is beside the line and above the place.
    fn seen(&self, at: V3) -> ([f64; 2], f64) {
        let offset = std::array::from_fn(|k| at[k] - self.probe.position[k]);
        (self.across.map(|a| dot(offset, a)), dot(offset, self.probe.direction))
    }
    /// The face of the place beside the line: where the nominal is met from the height of the place, up or down,
    /// by a surface that faces as the place does, no further than `reach`.
    fn face(&self, beside: [f64; 2], reach: f64) -> Result<Crossing> {
        crossing(self.place(beside, 0.), self.probe.direction, self.surface, [0. - reach, reach], self.least)
            .map_err(cmp)
    }
    /// Whether a point of the nominal is one of that face and not one behind it.
    /// `None` where the search has no answer.
    fn is_face(&self, foot: V3, normal: V3) -> Result<Option<bool>> {
        let (beside, up) = self.seen(foot);
        if dot(normal, self.probe.direction) < self.least || up.abs() > self.reach {
            return Ok(Some(false));
        }
        Ok(match self.face(beside, up.abs() - TOGETHER)? {
            Crossing::Nothing => Some(true),
            Crossing::At(t) => Some((t - up).abs() <= TOGETHER),
            Crossing::Unknown => None,
        })
    }
    /// The next face behind a point of the face, no further than `reach`.
    fn behind(&self, at: V3, reach: f64) -> Result<Crossing> {
        let back = self.probe.direction.map(|x| 0. - x);
        let from = 2. * TOGETHER;
        // Only a surface that faces the other way is the back of the part, not a side wall that the line grazes.
        crossing(at, back, self.surface, [from, reach], BACK).map_err(cmp)
    }
    /// How thick the part is behind a point of the face, where it is thinner than `reach`.
    fn thickness(&self, at: V3, reach: f64) -> Result<Option<f64>> {
        Ok(if let Crossing::At(t) = self.behind(at, reach)? { Some(t) } else { None })
    }
    fn facing(&self, normal: Option<(V3, bool)>) -> Facing {
        match normal.map(|(n, guessed)| (dot(n, self.probe.direction), guessed)) {
            Some((c, false)) if c >= self.least => Facing::Same,
            Some((c, true)) if c.abs() >= self.least => Facing::Either,
            Some(_) => Facing::Other,
            None => Facing::Either,
        }
    }
    /// Whether a point that lies `d` from the face may be one of what is behind the part, for all that the noise
    /// says.
    fn may_be_behind(&self, foot: V3, d: f64, noise: f64) -> Result<bool> {
        let most = CLEAR * noise + 2. * if d < 0. { 0. - d } else { 0. };
        // Where the search has no answer, it may be one.
        Ok(!matches!(self.behind(foot, most)?, Crossing::Nothing))
    }
    /// What a measured point belongs to: the face of the place only when its nearest nominal point is one of that
    /// face. With the place that it counts for. `near` is the most that a point of another face may be off it.
    fn of(&self, at: V3, normal: Option<(V3, bool)>, near: f64) -> Result<(V3, Of)> {
        let n = match nearest(at, self.surface, ANYWHERE) {
            Ok(Some(n)) => n,
            Ok(None) => return Ok((at, Of::Nothing(f64::INFINITY))),
            Err(e) if e.of_the_point().is_some() => return Ok((at, Of::NoAnswer)),
            Err(e) => return Err(cmp(e)),
        };
        let facing = self.facing(normal);
        let (d, off) = (n.distance, n.distance.abs());
        if facing != Facing::Other && off <= self.reach {
            if let Some(out) = n.normal {
                match self.is_face(n.foot, out)? {
                    Some(true) => return Ok((n.foot, Of::Face(d, out))),
                    Some(false) => {}
                    // It may be one of the face, and outside the limits: never one of another face.
                    None => return Ok((at, Of::NoAnswer)),
                }
            }
        }
        let (beside, height) = self.seen(at);
        if off <= near {
            // One that faces as the place does, but lies well above or below it beside a wall, is of neither.
            let astray = facing == Facing::Same
                && match self.face(beside, self.reach)? {
                    Crossing::At(t) => (height - t).abs() > near && off > BESIDE * (height - t).abs(),
                    Crossing::Nothing => false,
                    Crossing::Unknown => return Ok((at, Of::NoAnswer)),
                };
            return Ok((at, if astray { Of::Nothing(off) } else { Of::Another }));
        }
        if facing == Facing::Other && self.faces_away(at, normal)? {
            return Ok((at, Of::Another));
        }
        let below = match self.face(beside, self.reach)? {
            Crossing::At(t) => height < t,
            Crossing::Nothing => true,
            Crossing::Unknown => return Ok((at, Of::NoAnswer)),
        };
        Ok((at, if d > 0. && below { Of::Behind(d) } else { Of::Nothing(off) }))
    }

    /// The largest ball around a spot of the face within the search radius without one of `feet`, as a diameter.
    /// The spots are the corners of cells, whose distance to the nearest foot is known to change by no more than
    /// one moves on the face, and only cells that can still hold the largest are divided. The answer is what no
    /// spot of any cell can exceed. Says as well whether the face could not be found somewhere, and whether the
    /// part is somewhere thinner than `through`.
    fn could_miss(&self, feet: &[V3], through: f64) -> Result<(Option<f64>, bool, bool)> {
        if feet.is_empty() {
            return Ok((None, false, false));
        }
        let (mut lost, mut thin) = (false, false);
        let radius = self.probe.search_radius;
        let feet = PointBuffer::from_points(feet);
        let tree = PointTree::build(&feet, 1).map_err(|e| Error::new(e.code()))?;
        let half = 1i64 << HALVED;
        // The unit of the grid is half of a side of the smallest cell.
        let unit = radius / (ACROSS * 2 * half) as f64;
        let mut known: BTreeMap<[i64; 2], Option<f64>> = BTreeMap::new();
        let mut free = |at: [i64; 2]| -> Result<Option<f64>> {
            if let Some(v) = known.get(&at) {
                return Ok(*v);
            }
            let beside = at.map(|i| i as f64 * unit);
            let up = match self.face(beside, self.reach)? {
                Crossing::At(t) => Some(t),
                Crossing::Nothing => None,
                Crossing::Unknown => {
                    lost = true;
                    None
                }
            };
            let v = match up {
                None => None,
                Some(t) => {
                    match self.behind(self.place(beside, t), through)? {
                        Crossing::At(_) => thin = true,
                        Crossing::Nothing => {}
                        // Nobody knows how thick it is there.
                        Crossing::Unknown => lost = true,
                    }
                    let near = tree.knn(&feet, self.place(beside, t), 1).map_err(|e| Error::new(e.code()))?;
                    near.first().map(|n| fid_num::f::sqrt(n.dist2)).transpose().map_err(|_| invalid())?
                }
            };
            known.insert(at, v);
            Ok(v)
        };
        // The middles of the cells; a side is twice `half` units.
        let mut half = half;
        let mut cells: Vec<[i64; 2]> = Vec::new();
        for i in (0 - ACROSS..ACROSS).map(|i| (2 * i + 1) * half) {
            cells.extend((0 - ACROSS..ACROSS).map(|j| [i, (2 * j + 1) * half]));
        }
        let mut best = None;
        loop {
            let mut kept: Vec<([i64; 2], f64)> = Vec::new();
            // No spot of a cell is further from the nearest of its nine than this, on the steepest face there is.
            let margin = std::f64::consts::FRAC_1_SQRT_2 * half as f64 * unit / self.least.max(0.01);
            for [i, j] in cells {
                let least = |k: i64| (k.abs() - half).max(0) as f64 * unit;
                if least(i) * least(i) + least(j) * least(j) > radius * radius {
                    continue;
                }
                let mut top = None;
                for at in (-1..=1).flat_map(|a| (-1..=1).map(move |b| [i + a * half, j + b * half])) {
                    let Some(v) = free(at)? else { continue };
                    top = larger(top, v);
                    let [x, y] = at.map(|k| k as f64 * unit);
                    if x * x + y * y <= radius * radius {
                        best = larger(best, v);
                    }
                }
                if let Some(v) = top {
                    kept.push(([i, j], v + margin));
                }
            }
            kept.retain(|(_, v)| best.is_none_or(|b| *v > b));
            half /= 2;
            if half == 0 {
                let most = kept.into_iter().fold(best, |most, (_, v)| larger(most, v));
                return Ok((most.map(|v| 2. * v), lost, thin));
            }
            let four = |[i, j]: [i64; 2]| {
                [[i - half, j - half], [i - half, j + half], [i + half, j - half], [i + half, j + half]]
            };
            cells = kept.into_iter().flat_map(|(c, _)| four(c)).collect();
        }
    }
}
fn larger(a: Option<f64>, b: f64) -> Option<f64> {
    Some(a.filter(|a| *a > b).unwrap_or(b))
}
fn cmp(e: fid_scan_cmp::DevError) -> Error {
    Error::with(e.code(), e.to_string())
}
/// What a point belongs to.
enum Of {
    /// The face of the place, with its deviation and its normal there.
    Face(f64, V3),
    Another,
    /// Something beside or behind the part, so far from it.
    Behind(f64),
    /// Nobody can say, with its distance from the nominal.
    Nothing(f64),
    /// The search for the nearest point of the nominal had no answer.
    NoAnswer,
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

    /// What [`Project::read_probes`] finds, but in a cloud whose normals have a guessed side and without that
    /// side: a turned normal has the right line all the same. Only a point of the face of the place counts
    /// (REQ-014), the one nearest to the line, and no further beside it than [`GUESSED`] spacings. The vector goes
    /// from the place along its direction to the plane of that point. `None` where nobody guessed.
    pub fn read_guessed(
        &self,
        actual: Uuid,
        alignment: Option<Uuid>,
        nominal: Uuid,
        probes: &[(Probe, Allowed)],
    ) -> Result<Vec<Option<V3>>> {
        let none = || probes.iter().map(|_| None).collect();
        let Some(Element::Cloud(cloud)) = self.elements.get(&actual) else { return Ok(none()) };
        if !self.side_guessed(actual) || !cloud.has_normals() {
            return Ok(none());
        }
        let to = Transform::Rigid(match alignment.map(|id| self.elements.get(&id)) {
            None => Rigid::IDENTITY,
            Some(Some(Element::Alignment { pose, .. })) => *pose,
            Some(_) => return Err(invalid()),
        });
        let back = to.inverse().map_err(turn)?;
        let points = cloud.data.buffer();
        let own = |i: u64| cloud.normal_at(i);
        let source = Source {
            project: self,
            points,
            index: self.index(actual)?,
            span: span(points),
            to,
            back,
            own: &own,
            edge: None,
            later: &[],
        };
        let spacing = source.spacing((0..points.len()).step_by(step_of(points.len())))?;
        let most = GUESSED * spacing;
        compare::run_target(self, nominal, None, false, compare::MIN_NORMALS, |surface| {
            let read = |(probe, allowed): &(Probe, Allowed)| {
                let site = Site::new(surface, probe)?;
                let centre = source.back.apply_point(&probe.position).map_err(turn)?;
                let facing = source.back.apply_dir(&probe.direction).map_err(turn)?;
                let mut best: Option<(f64, f64)> = None;
                for i in in_line(&source.index, points, &source.span, centre, facing, most)? {
                    let at = source.place(i)?;
                    let Some(n) = cloud.normal_at(i) else { continue };
                    let n = source.to.apply_dir(&n).map_err(turn)?;
                    let across = dot(n, probe.direction);
                    if across.abs() < site.least
                        || !matches!(site.of(at, Some((n, true)), allowed.near())?.1, Of::Face(..))
                    {
                        continue;
                    }
                    let ([u, v], _) = site.seen(at);
                    let beside = u * u + v * v;
                    let offset = [0, 1, 2].map(|k| at[k] - probe.position[k]);
                    if best.is_none_or(|b| beside < b.0) {
                        best = Some((beside, dot(offset, n) / across));
                    }
                }
                Ok(best.map(|(_, up)| probe.direction.map(|x| up * x)))
            };
            probes.iter().map(read).collect()
        })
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
        let closed = match self.elements.get(&nominal) {
            Some(Element::Cad { body, .. }) => !body.shells().is_empty() && body.shells().iter().all(|s| s.closed()),
            Some(_) => {
                let mesh = self.mesh(nominal)?;
                let facts = mesh.mesh().facts();
                facts.closed && facts.oriented
            }
            None => false,
        };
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
                let anywhere = source.noise((0..points.len()).step_by(step_of(points.len())), surface)?;
                let usual = source.spacing((0..points.len()).step_by(step_of(points.len())))?;
                for ((probe, allowed), seen) in probes.iter().zip(&mut all) {
                    let site = Site::new(surface, probe)?;
                    // A little more than is told, so that no circle seems to be empty at the rim.
                    let reach = probe.search_radius + 4. * usual;
                    let centre = source.back.apply_point(&probe.position).map_err(turn)?;
                    let facing = source.back.apply_dir(&probe.direction).map_err(turn)?;
                    let line = in_line(&source.index, points, &source.span, centre, facing, reach)?;
                    let mut found = Vec::new();
                    for (k, i) in line.into_iter().enumerate() {
                        if k.is_multiple_of(64) && self.cancel.is_cancelled() {
                            return Err(Error::new("scan.cloud.cancelled"));
                        }
                        if slack.is_none() {
                            let at = source.place(i)?;
                            seen.told.unplaced += u64::from(site.holds(at));
                            seen.doubt(&site, at, usual);
                            continue;
                        }
                        found.push((i, site.of(source.place(i)?, source.normal(i)?, allowed.near())?));
                    }
                    let Some(slack) = slack else { continue };
                    let every = step_of(found.len() as u64);
                    let noise = source.noise(found.iter().step_by(every).map(|f| f.0), surface)?;
                    let noise = if noise > anywhere { noise } else { anywhere };
                    seen.noise = if noise > seen.noise { noise } else { seen.noise };
                    seen.told.from_mesh |= edge.is_some();
                    let mut face = Vec::new();
                    for (i, (foot, of)) in found {
                        let of = match of {
                            Of::Face(d, _) if site.may_be_behind(foot, d, noise)? => Of::Nothing(d.abs()),
                            of => of,
                        };
                        if matches!(of, Of::NoAnswer) && !left_out(i) {
                            seen.lost(&site, foot, usual);
                        }
                        let id = (*root, i);
                        let share = if let Of::Face(_, n) = of { Site::share(allowed, n) } else { 1. };
                        let placed = !fits.is_empty();
                        let judge = Judge { share, allowed, slack, inside: site.holds(foot), placed };
                        if seen.take(&judge, foot, of, id, left_out(i)) {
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
            let done = |((probe, allowed), seen): (&(Probe, Allowed), Seen)| {
                if self.cancel.is_cancelled() {
                    return Err(Error::new("scan.cloud.cancelled"));
                }
                seen.done(&Site::new(surface, probe)?, allowed, self.sizes.then_some(closed))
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
        fits.iter().try_fold(0., |sum, f| match f.pose_uncertainty_at_least {
            _ if f.warnings.contains(&"not_converged") => None,
            Some(u) => Some(sum + u),
            None if f.warnings.iter().all(|w| *w == "pose_not_known") => Some(sum),
            None => None,
        })
    }
    /// How far a point of another face may be off it and still be told as one of it: nothing is claimed of it.
    fn near(&self) -> f64 {
        let (a, b) = (self.lower.abs(), self.upper.abs());
        if a > b {
            a
        } else {
            b
        }
    }
}
impl Site<'_> {
    /// Whether a point is within the search radius of the line through the place.
    fn holds(&self, at: V3) -> bool {
        let ([u, v], _) = self.seen(at);
        u * u + v * v <= self.probe.search_radius * self.probe.search_radius
    }
    /// The part of the deviation of a point that the limits are for, where the face has the normal `n`: all of it
    /// along the normal, else its component along the axis that is measured.
    fn share(allowed: &Allowed, n: V3) -> f64 {
        allowed.along.map_or(1., |axis| dot(n, axis))
    }

    /// Why the size of a defect that could be missed cannot be told here. This is the one place that decides where
    /// the claim of the module documentation holds; it is empty only when every condition holds.
    fn region(&self, allowed: &Allowed, from: &Basis) -> Vec<String> {
        let wide = allowed.upper - allowed.lower;
        let not = [
            ("nominal_not_closed", !from.closed),
            ("not_along_the_normal", allowed.along.is_some()),
            ("angle_too_wide", self.least < WIDEST),
            ("placed_by_registration", from.placed),
            ("noise_too_large", CLEAR * from.noise > wide),
            ("face_not_followed", from.lost),
            ("part_too_thin", from.thin),
            ("no_point_within_limits", from.none),
        ];
        not.into_iter().filter(|(_, is)| *is).map(|(code, _)| code.to_owned()).collect()
    }
}

/// What [`Site::region`] looks at.
struct Basis {
    /// The nominal is a closed body.
    closed: bool,
    /// The largest noise of the scans, in metres.
    noise: f64,
    /// Somewhere around the place the face could not be found by the search along a line.
    lost: bool,
    /// Somewhere around the place the part is not thicker than the lower limit and the noise reach.
    thin: bool,
    /// There is no point within the limits.
    none: bool,
    /// Points within the limits come from a scan that a registration placed.
    placed: bool,
}

/// By what a point is judged.
struct Judge<'a> {
    share: f64,
    allowed: &'a Allowed,
    /// How far the registration of its scan may have it off, in metres.
    slack: f64,
    /// Whether the place it counts for is within the search radius.
    inside: bool,
    /// Whether a registration placed its scan.
    placed: bool,
}

/// What was found around a place so far.
struct Seen {
    told: Around,
    deviations: Vec<f64>,
    /// The feet of the points within the limits, and those of all points of the face.
    within: Vec<V3>,
    face: Vec<V3>,
    /// The feet of points that lie on one side of a limit only if their scan is placed well.
    unsure: Vec<V3>,
    /// A point of a scan that is not judged at all lies right at the place.
    doubtful: bool,
    /// How far, squared, points without an answer near the place are beside its line, with the spacing of their scan.
    lost: Vec<(f64, f64)>,
    /// The smallest distance between the points of the face in one scan.
    spacing: f64,
    /// The largest noise of the scans.
    noise: f64,
    /// A point within the limits comes from a scan that a registration placed.
    placed: bool,
}
impl Default for Seen {
    fn default() -> Self {
        Seen {
            told: Around::default(),
            deviations: Vec::new(),
            within: Vec::new(),
            face: Vec::new(),
            unsure: Vec::new(),
            doubtful: false,
            lost: Vec::new(),
            spacing: f64::INFINITY,
            noise: 0.,
            placed: false,
        }
    }
}
impl Seen {
    /// Notes a point of a scan that is not judged.
    fn doubt(&mut self, site: &Site<'_>, at: V3, spacing: f64) {
        let ([u, v], up) = site.seen(at);
        let here = HERE * spacing;
        self.doubtful |= u * u + v * v <= here * here && up.abs() <= site.probe.search_radius;
    }
    /// Notes a point without an answer, at any height, as on the bottom of a deep hole ([`Seen::hidden`]).
    fn lost(&mut self, site: &Site<'_>, at: V3, spacing: f64) {
        let ([u, v], _) = site.seen(at);
        self.lost.push((u * u + v * v, spacing));
    }
    /// Whether a point without an answer takes the value away, because the value would be read from the points
    /// beside it: it is within one spacing of the line through the place, or no point of the face is nearer. A scan can
    /// be denser elsewhere, so the spacing is that of the face around the place where that is larger.
    fn hidden(&self, site: &Site<'_>) -> bool {
        let beside = |q: &V3| {
            let ([u, v], _) = site.seen(*q);
            u * u + v * v
        };
        let nearest = self.face.iter().map(beside).fold(f64::INFINITY, |a, b| if b < a { b } else { a });
        let around = if self.spacing.is_finite() { self.spacing } else { 0. };
        self.lost.iter().any(|(b, spacing)| {
            let here = HERE * if around > *spacing { around } else { *spacing };
            *b < spacing * spacing || (*b <= nearest && *b <= here * here)
        })
    }
    /// Counts a point; whether it is one of the face that was not left out.
    fn take(&mut self, by: &Judge<'_>, foot: V3, of: Of, (root, index): (Uuid, u64), left_out: bool) -> bool {
        let (lower, upper) = (by.allowed.lower, by.allowed.upper);
        let inside = by.inside;
        let t = &mut self.told;
        let farther = |a: f64, b: f64| if b > a { b } else { a };
        match of {
            Of::Face(d, _) => {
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
                    self.unsure.push(foot);
                    return false;
                }
                self.face.push(foot);
                if good {
                    self.placed |= by.placed;
                    self.within.push(foot);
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
            Of::NoAnswer if !left_out => t.no_answer += 1,
            Of::Nothing(_) | Of::NoAnswer => t.left_out += 1,
        }
        false
    }

    fn done(self, site: &Site<'_>, allowed: &Allowed, closed: Option<bool>) -> Result<Around> {
        let hidden = self.hidden(site);
        let mut told = self.told;
        let mut d = self.deviations;
        d.sort_by(f64::total_cmp);
        if let (Some(first), Some(half), Some(last)) = (d.first(), d.get(d.len() / 2), d.last()) {
            told.deviations = Some([*first, *half, *last]);
        }
        let here = HERE * self.spacing;
        let off = |q: &V3| {
            let v = [0, 1, 2].map(|k| q[k] - site.probe.position[k]);
            dot(v, v)
        };
        let near = |all: &[V3]| all.iter().any(|q| off(q) <= here * here);
        told.nothing_here = self.doubtful || hidden || near(&self.unsure) || !near(&self.face);
        let reach = 0. - allowed.lower - TOGETHER;
        told.thin = if reach > 0. { site.thickness(site.probe.position, reach)? } else { None };
        // Whether the nominal is closed matters only for the size.
        let Some(closed) = closed else { return Ok(told) };
        told.sized = true;
        let through = CLEAR * self.noise + if allowed.lower < 0. { 0. - allowed.lower } else { 0. };
        let (size, lost, thin) = site.could_miss(&self.within, through.max(TOGETHER))?;
        let from = Basis { closed, noise: self.noise, lost, thin, none: size.is_none(), placed: self.placed };
        told.untold = site.region(allowed, &from);
        told.could_miss = size.filter(|_| told.untold.is_empty());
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
