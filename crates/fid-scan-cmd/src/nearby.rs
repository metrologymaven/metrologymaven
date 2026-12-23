//! The measured points in line with a place, whatever later steps made of them (spec node `SCAN.CMP.CPT`,
//! REQ-014, REQ-016, REQ-020 to REQ-022).
//!
//! Every measured point within the search radius of the line through the place is attributed, at any
//! height: to the face of the place, with its deviation; to another face of the nominal; or to something
//! behind the opposite face, such as a table. What cannot be attributed is taken for a deviation of the
//! place.
//!
//! A point belongs to another face when it is as near to it as the noise and the spacing of the points
//! allow (`Sheet::limit`), never as the tolerance does. Where enough of that face was measured, near to it
//! means near to where it was measured, so that a part whose other face is a little off can still be good.
//! What a dent leaves of the face of the place shows as a gap there (`super::cover`), and is far too small
//! to pass for a measured face itself.
use super::*;
use cover::{Cover, GAP};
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
    /// No point of the face of the place was measured right at it.
    pub nothing_here: bool,
    /// Somewhere around the place there is a gap in the points of its face, wider than [`gap_limit`].
    pub gap: bool,
    /// Another face is within reach, and the program only guessed which side the points are on.
    pub side_guessed: bool,
    /// Points of another face right where the face of the place has none and the other one has more than
    /// its share: they can have come from here. Their number and the first of them.
    pub swapped: u64,
    pub swapped_points: Vec<(Uuid, u64)>,
}
impl Outside {
    /// Whether everything that was measured around the place speaks for the value there.
    pub fn proves(&self) -> bool {
        self.count == 0 && !self.nothing_here && !self.gap && !self.side_guessed && self.swapped == 0
    }
}
/// The widest gap between the points of a face that still counts as measured, for a search radius.
pub fn gap_limit(search_radius: f64) -> f64 {
    GAP * search_radius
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
/// Of so many neighbours of a point this many must lie behind the opposite face as well.
const NEIGHBOURS: usize = 6;
const AGREE: usize = 3;
/// How far a point may be from its face, in standard deviations of the noise and in spacings of the
/// points [unverified: provisional, `SCAN.CMP.CPT`].
const DEVIATIONS: f64 = 6.;
const SPACINGS: f64 = 0.05;
/// The part of the disc around a place in which another face must have been measured before its place
/// is taken from the points [unverified: provisional]. A dent that leaves no gap covers a tenth of it.
const SEEN: f64 = 0.4;
/// Most points from which noise and spacing are taken.
const SAMPLE: usize = 200;
/// In so many steps the way to another face is looked at.
const STEPS: u32 = 16;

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
    /// Whether the program guessed the sides of those.
    guessed: bool,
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

/// A measured point in line with a place, before it is known what it belongs to.
struct Point {
    index: u64,
    at: V3,
    /// Beside the line, in the plane across it.
    beside: [f64; 2],
    /// Along the direction of the place.
    height: f64,
    own: Own,
}
/// What the nominal says about a point.
#[derive(Clone, Copy)]
enum Own {
    /// It is nearest to the face of the place, so far from it.
    Here(f64),
    /// It is nearest to another face that faces as the point does.
    Other(Near),
    /// Neither.
    None,
}
#[derive(Clone, Copy)]
struct Near {
    distance: f64,
    /// The height of its foot on that face.
    foot: f64,
    /// Which way the face faces: against the place, across it, or as it does.
    way: Way,
}
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Way {
    Against,
    Across,
    Same,
    /// The point has no normal.
    Unknown,
}

/// The points of one other face.
struct Sheet {
    way: Way,
    /// The heights of the feet of its points.
    from: f64,
    to: f64,
    /// Where it was measured, as a distance from the nominal; zero when too little of it was.
    offset: f64,
    /// How far a point of it may be from there.
    limit: f64,
}

fn middle(mut v: Vec<f64>) -> Option<f64> {
    v.sort_by(f64::total_cmp);
    v.get(v.len() / 2).copied()
}
/// Up to [`SAMPLE`] of `n` rows, evenly.
fn sample(n: usize) -> impl Iterator<Item = usize> {
    (0..n).step_by(n.div_ceil(SAMPLE).max(1))
}

/// The nominal around a place.
struct Site<'a> {
    surface: fid_scan_cmp::NominalRef<'a, 'a>,
    probe: &'a Probe,
    /// Two directions across that of the place.
    across: [V3; 2],
}
impl<'a> Site<'a> {
    fn new(surface: fid_scan_cmp::NominalRef<'a, 'a>, probe: &'a Probe) -> Result<Site<'a>> {
        Ok(Site { surface, probe, across: cover::across(probe.direction)? })
    }
    fn from(&self, q: V3, facing: Option<V3>, max_distance: f64) -> Result<Option<f64>> {
        let (method, max_angle) = match facing {
            Some(_) => (Method::Normal, self.probe.max_angle),
            None => (Method::Shortest, std::f64::consts::PI),
        };
        let found = deviation(q, facing, self.surface, &DevParams { method, max_distance, max_angle })
            .map_err(|e| Error::with(e.code(), e.to_string()))?;
        Ok(if let DevResult::Valid(d) = found { Some(d) } else { None })
    }
    /// The place `beside` the line at the height `up`.
    fn place(&self, beside: [f64; 2], up: f64) -> V3 {
        let ([a, b], d) = (self.across, self.probe.direction);
        std::array::from_fn(|k| self.probe.position[k] + ((beside[0] * a[k] + beside[1] * b[k]) + up * d[k]))
    }
    /// Whether the face of the place lies all over a circle around `beside`.
    fn faces(&self, beside: [f64; 2], ring: &[[f64; 2]]) -> Result<bool> {
        for r in ring {
            let q = self.place([beside[0] + r[0], beside[1] + r[1]], 0.);
            if self.from(q, Some(self.probe.direction), self.probe.search_radius)?.is_none() {
                return Ok(false);
            }
        }
        Ok(true)
    }
    /// Whether another face of the nominal comes within `reach` of that of the place, along its direction.
    fn crossed(&self, reach: f64) -> Result<bool> {
        let (d, radius) = (self.probe.direction, self.probe.search_radius);
        let step = reach / f64::from(STEPS);
        for beside in cover::ring(0.5 * radius)?.into_iter().chain(cover::ring(radius)?) {
            let Some(own) = self.from(self.place(beside, 0.), Some(d), radius)? else { continue };
            for side in [-1., 1.] {
                for k in 1..=STEPS {
                    let at = self.place(beside, side * (f64::from(k) * step) - own);
                    // Inside the material below the face, outside above it, and no other face nearer.
                    let clear = self.from(at, None, ANYWHERE)?.is_some_and(|e| side * e > 0.51 * step);
                    if !clear {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }
}

/// The measured points around a place.
struct Look<'a> {
    source: &'a Source<'a>,
    site: Site<'a>,
    /// The part of a deviation along the direction of the place that the value has.
    share: f64,
    /// The least cosine of two directions that count as the same.
    least: f64,
}
impl Look<'_> {
    fn read(&self, index: u64) -> Result<Point> {
        let at = self.source.place(index)?;
        let offset = std::array::from_fn(|k| at[k] - self.site.probe.position[k]);
        let (d, radius) = (self.site.probe.direction, self.site.probe.search_radius);
        let height = dot(offset, d);
        let beside = self.site.across.map(|a| dot(offset, a));
        let near = height.abs() <= radius;
        let here = if near { self.site.from(at, Some(d), radius)? } else { None };
        let own = if let Some(d) = here {
            Own::Here(d)
        } else if let Some(n) = self.source.normal(index)? {
            // What faces as the place does could be the place itself, moved far.
            let to = |n: V3| self.site.from(at, Some(n), if dot(n, d) >= self.least { radius } else { ANYWHERE });
            let other = n.map(|x| 0. - x);
            let found = match to(n)? {
                Some(distance) => Some((n, distance)),
                // The program can have guessed the wrong side.
                None if self.source.guessed => to(other)?.map(|distance| (other, distance)),
                None => None,
            };
            found.map_or(Own::None, |(n, distance)| {
                let along = dot(n, d);
                let same = along >= self.least;
                let way = if same {
                    Way::Same
                } else if along <= 0. - self.least {
                    Way::Against
                } else {
                    Way::Across
                };
                Own::Other(Near { distance, foot: height - distance * along, way })
            })
        } else if near {
            Own::None
        } else {
            let found = self.site.from(at, None, radius)?;
            found.map_or(Own::None, |distance| Own::Other(Near { distance, foot: height, way: Way::Unknown }))
        };
        Ok(Point { index, at, beside, height, own })
    }

    /// The middle distance of the points `rows` from their nearest one, and the standard deviation of the
    /// noise, from how much the distances from the nominal differ between those two. `known` holds these
    /// distances by index.
    fn texture(&self, rows: &[&Point], known: &BTreeMap<u64, f64>) -> Result<Option<(f64, f64)>> {
        let s = self.source;
        let (mut apart, mut differ) = (Vec::new(), Vec::new());
        for p in sample(rows.len()).filter_map(|i| rows.get(i)) {
            let at = s.points.point(p.index).ok_or_else(invalid)?;
            let near = s.index.knn(s.points, at, 2).map_err(|e| Error::new(e.code()))?;
            let Some(h) = near.iter().find(|h| h.index != p.index) else { continue };
            apart.push(fid_num::f::sqrt(h.dist2).map_err(|_| invalid())?);
            if let (Some(a), Some(b)) = (known.get(&p.index), known.get(&h.index)) {
                differ.push((a - b).abs());
            }
        }
        // The middle difference of two normal values is 0.954 standard deviations.
        Ok(middle(apart).map(|spacing| (spacing, middle(differ).unwrap_or(0.) / 0.954)))
    }

    /// The other faces that were measured in line with the place. `basis` is the spacing and the noise on
    /// the face of the place.
    fn sheets(&self, points: &[Point], basis: (f64, f64)) -> Result<Vec<Sheet>> {
        let allowed = |(spacing, noise): (f64, f64)| DEVIATIONS * noise + SPACINGS * spacing;
        let mut rows: Vec<(Near, &Point)> =
            points.iter().filter_map(|p| if let Own::Other(n) = p.own { Some((n, p)) } else { None }).collect();
        rows.sort_by(|(a, p), (b, q)| a.way.cmp(&b.way).then(a.foot.total_cmp(&b.foot)).then(p.index.cmp(&q.index)));
        let known: BTreeMap<u64, f64> = rows.iter().map(|(n, p)| (p.index, n.distance)).collect();
        let mut out = Vec::new();
        // One face has feet at heights that follow each other closely.
        for part in rows.chunk_by(|(a, _), (b, _)| a.way == b.way && b.foot - a.foot <= 2. * basis.0) {
            let (Some((first, _)), Some((last, _))) = (part.first(), part.last()) else { continue };
            let mut sheet =
                Sheet { way: first.way, from: first.foot, to: last.foot, offset: 0., limit: allowed(basis) };
            let mut seen = Cover::new(self.site.probe.search_radius);
            part.iter().for_each(|(_, p)| seen.add(p.beside));
            if seen.share() >= SEEN {
                let own: Vec<&Point> = part.iter().map(|(_, p)| *p).collect();
                sheet.offset = middle(part.iter().map(|(n, _)| n.distance).collect()).unwrap_or(0.);
                if let Some(texture) = self.texture(&own, &known)? {
                    sheet.limit = allowed(texture);
                }
            }
            out.push(sheet);
        }
        Ok(out)
    }

    /// Whether a point belongs to one of the other faces.
    fn elsewhere(&self, near: &Near, sheets: &[Sheet], limit: f64) -> bool {
        let radius = self.site.probe.search_radius;
        let sheet = sheets.iter().find(|s| s.way == near.way && (s.from..=s.to).contains(&near.foot));
        let (offset, limit) = sheet.map_or((0., limit), |s| (s.offset, s.limit));
        // A face at the height of the place that faces as it does could be the place itself, moved.
        let offset = if near.way == Way::Same && near.foot.abs() <= radius { 0. } else { offset };
        (near.distance - offset).abs() <= limit
    }
    fn behind(&self, q: V3) -> Result<Option<f64>> {
        let back = self.site.probe.direction.map(|x| 0. - x);
        Ok(self.site.from(q, Some(back), ANYWHERE)?.filter(|d| *d > 0.))
    }
    /// The points behind the opposite face with their distances from it, when they are spread wider than a
    /// dent that leaves no gap.
    fn under(&self, points: &[Point], sheets: &[Sheet], limit: f64) -> Result<BTreeMap<u64, f64>> {
        let mut out = BTreeMap::new();
        let (mut low, mut high) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for p in points {
            let known = match &p.own {
                Own::Here(_) => true,
                Own::Other(near) => self.elsewhere(near, sheets, limit),
                Own::None => false,
            };
            let Some(d) = (if known { None } else { self.below(p)? }) else { continue };
            out.insert(p.index, d);
            for k in 0..2 {
                low[k] = if p.beside[k] < low[k] { p.beside[k] } else { low[k] };
                high[k] = if p.beside[k] > high[k] { p.beside[k] } else { high[k] };
            }
        }
        let gap = gap_limit(self.site.probe.search_radius);
        if high[0] - low[0] <= gap && high[1] - low[1] <= gap {
            out.clear();
        }
        Ok(out)
    }
    /// How far a point lies behind the opposite face, when enough of its neighbours do as well.
    fn below(&self, p: &Point) -> Result<Option<f64>> {
        let s = self.source;
        if p.height >= 0. - self.site.probe.search_radius {
            return Ok(None);
        }
        let Some(d) = self.behind(p.at)? else { return Ok(None) };
        let at = s.points.point(p.index).ok_or_else(invalid)?;
        let near = s.index.knn(s.points, at, NEIGHBOURS + 1).map_err(|e| Error::new(e.code()))?;
        let mut count = 0;
        for h in near.iter().filter(|h| h.index != p.index).take(NEIGHBOURS) {
            count += usize::from(self.behind(s.place(h.index)?)?.is_some());
        }
        Ok((count >= AGREE).then_some(d))
    }
}

/// Of `others` those where the face of the place has a hole and their own face has another point close by.
fn swapped<'a>(here: &[&Point], others: &[&'a Point], spacing: f64) -> Vec<&'a Point> {
    if spacing <= 0. || here.is_empty() {
        return Vec::new();
    }
    let cell = |b: [f64; 2]| b.map(|x| (x / spacing).floor() as i64);
    let mut cells: [BTreeMap<[i64; 2], Vec<&Point>>; 2] = Default::default();
    for (list, map) in [here, others].into_iter().zip(&mut cells) {
        list.iter().for_each(|p| map.entry(cell(p.beside)).or_default().push(p));
    }
    // The square of the distance across the direction to the nearest one, up to three spacings.
    let nearest = |p: &Point, map: &BTreeMap<[i64; 2], Vec<&Point>>| {
        let [i, j] = cell(p.beside);
        let mut best = 9. * spacing * spacing;
        for q in (-3..=3).flat_map(|a| (-3..=3).filter_map(move |b| map.get(&[i + a, j + b]))).flatten() {
            let (x, y) = (q.beside[0] - p.beside[0], q.beside[1] - p.beside[1]);
            let d = x * x + y * y;
            if q.index != p.index && d < best {
                best = d;
            }
        }
        best
    };
    let [this, other] = &cells;
    let holes: Vec<f64> = others.iter().map(|p| nearest(p, this)).collect();
    let usual = middle(holes.clone()).unwrap_or(0.);
    let wide = |d: f64| d > 6.25 * usual && d > 0.5 * spacing * spacing;
    let twice = |p: &Point| nearest(p, other) < 0.25 * spacing * spacing;
    others.iter().zip(holes).filter(|(p, d)| wide(*d) && twice(p)).map(|(p, _)| *p).collect()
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
        let mut covers: Vec<Cover> = probes.iter().map(|(p, _)| Cover::new(p.search_radius)).collect();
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
                // The normals of a file and the triangles of a mesh were measured.
                let sided = !matches!(self.elements.get(root), Some(Element::Cloud(c)) if !c.has_normals());
                let guessed = !sided && normals.iter().any(|(id, _)| id != root && self.side_guessed(*id));
                let bare = !sided && later.is_empty();
                let span = span(points);
                let left_out = |i: u64| excluded.iter().any(|e| e.element == *root && (e.first..=e.last).contains(&i));
                let source = Source { project: self, points, index, span, to, back, own, later: &later, guessed };
                for ((probe, allowed), (found, cover)) in probes.iter().zip(out.iter_mut().zip(&mut covers)) {
                    let look = Look {
                        source: &source,
                        site: Site::new(surface, probe)?,
                        share: dot(probe.direction, allowed.along),
                        least: fid_num::f::cos(probe.max_angle).map_err(|_| invalid())?,
                    };
                    let centre = source.back.apply_point(&probe.position).map_err(turn)?;
                    let facing = source.back.apply_dir(&probe.direction).map_err(turn)?;
                    let line = in_line(&source.index, points, &source.span, centre, facing, probe.search_radius)?;
                    let mut measured = Vec::with_capacity(line.len());
                    for (k, i) in line.into_iter().enumerate() {
                        if k.is_multiple_of(64) && self.cancel.is_cancelled() {
                            return Err(Error::new("scan.cloud.cancelled"));
                        }
                        measured.push(look.read(i)?);
                    }
                    let here: Vec<&Point> = measured.iter().filter(|p| matches!(p.own, Own::Here(_))).collect();
                    let known: BTreeMap<u64, f64> = (measured.iter())
                        .filter_map(|p| if let Own::Here(d) = p.own { Some((p.index, d)) } else { None })
                        .collect();
                    let basis = look.texture(&here, &known)?.unwrap_or((0., 0.));
                    let limit = DEVIATIONS * basis.1 + SPACINGS * basis.0;
                    let sheets = look.sheets(&measured, basis)?;
                    let mut others = Vec::new();
                    let under = look.under(&measured, &sheets, limit)?;
                    for p in &measured {
                        let i = p.index;
                        let d = match &p.own {
                            Own::Here(d) => d * look.share,
                            Own::Other(near) if look.elsewhere(near, &sheets, limit) => {
                                others.push(p);
                                continue;
                            }
                            _ => {
                                if let Some(&d) = under.get(&p.index) {
                                    found.far += 1;
                                    found.farthest = if d > found.farthest { d } else { found.farthest };
                                    continue;
                                }
                                p.height * look.share
                            }
                        };
                        found.total += 1;
                        if left_out(i) {
                            found.excluded += 1;
                            continue;
                        }
                        if matches!(p.own, Own::Here(_)) {
                            cover.add(p.beside);
                        }
                        if !(allowed.lower..=allowed.upper).contains(&d) {
                            found.count += 1;
                            let at = found.worst.partition_point(|w| w.2.abs() >= d.abs());
                            found.worst.insert(at, (*root, i, d));
                            found.worst.truncate(NAMED);
                        }
                    }
                    for p in swapped(&here, &others, basis.0) {
                        if left_out(p.index) {
                            found.total += 1;
                            found.excluded += 1;
                            continue;
                        }
                        found.swapped += 1;
                        if found.swapped_points.len() < NAMED {
                            found.swapped_points.push((*root, p.index));
                        }
                    }
                    let larger = if allowed.upper.abs() > allowed.lower.abs() { allowed.upper } else { allowed.lower };
                    if (guessed || bare) && !found.side_guessed {
                        found.side_guessed = look.site.crossed(probe.search_radius + limit + larger.abs())?;
                    }
                }
            }
            // All roots together show where the face was measured.
            for ((probe, _), (found, cover)) in probes.iter().zip(out.iter_mut().zip(&covers)) {
                if self.cancel.is_cancelled() {
                    return Err(Error::new("scan.cloud.cancelled"));
                }
                let site = Site::new(surface, probe)?;
                found.nothing_here = !cover.middle();
                found.gap = found.nothing_here || cover.gap(&|beside, ring| site.faces(beside, ring))?;
            }
            Ok(())
        })?;
        Ok(out)
    }
}
