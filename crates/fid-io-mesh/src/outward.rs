//! Which way the triangles of an imported mesh face. A deviation is positive outside of the nominal, and outside
//! is where its triangles face to: a mesh that is inside out turns the sign of every deviation.
//!
//! Only one thing is changed, and only when it is beyond doubt: a file whose shells are all closed and which
//! encloses less than nothing is turned round as a whole. Everything else that looks wrong is named. A nominal in
//! which a shell seems to be inside out is refused, until the caller says with `flip` what is to be done.
use fid_geo_types::Mesh;
use fid_io_reg::env::import::StageSink;
use fid_io_reg::report::{Code, ReportBuilder};
use fid_io_reg::{IoError, UntrustedText};
use std::collections::BTreeMap;

type V3 = [f64; 3];

/// A shell with gaps counts as closed for the question which way it faces, when what is missing is at most this
/// share of its area [unverified: a choice of this program].
const MOST_MISSING: f64 = 0.05;
/// How many looks from a point at a triangle are taken at most to see which shell lies within which.
const MOST_LOOKS: u64 = 100_000_000;
/// So many comparisons of two boxes count as one look.
const BOXES: u64 = 32;

/// A connected part of the mesh.
#[derive(Debug, Clone)]
struct Shell {
    closed: bool,
    /// Six times the enclosed volume, below zero when the triangles face inwards. Gaps count as covered.
    volume: f64,
    /// Twice the area, and twice the area of what covers the gaps.
    area: f64,
    missing: f64,
    triangles: u64,
    low: V3,
    high: V3,
}
impl Shell {
    fn holds(&self, p: V3) -> bool {
        (0..3).all(|k| self.low[k] <= p[k] && p[k] <= self.high[k])
    }
    fn long(&self) -> f64 {
        (0..3).map(|k| self.high[k] - self.low[k]).fold(0., f64::max)
    }
    /// Whether it encloses something, and is not a sheet with a border or without thickness.
    fn solid(&self) -> bool {
        let slack = if self.closed { 0. } else { self.missing };
        (self.closed || self.missing <= MOST_MISSING * self.area)
            && self.volume.abs() > (2. * slack + 1e-9 * self.area) * self.long()
    }
}

/// A shell that seems to be inside out.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Doubt {
    /// Its number from 1, in the order of the file.
    pub(crate) number: usize,
    pub(crate) triangles: u64,
    /// The share of its area that is missing.
    pub(crate) missing: f64,
    pub(crate) low: V3,
    pub(crate) high: V3,
}

/// What was found.
#[derive(Debug, Default)]
pub(crate) struct Seen {
    pub(crate) shells: usize,
    /// All shells are closed, and the whole encloses less than nothing.
    pub(crate) inside_out: bool,
    /// Shells that face inwards and do not lie in the material of another, when the whole is turned if it is to be.
    pub(crate) doubts: Vec<Doubt>,
    /// Shells of which it is not known, because they have a border or because others touch them.
    pub(crate) unknown: usize,
    /// Shells that face inwards and were not looked at any more, because there are too many.
    pub(crate) unlooked: usize,
    /// Shells that face inwards and lie in the material of another.
    pub(crate) hollows: usize,
    /// Edges where more than two triangles meet.
    pub(crate) crowded: u64,
    /// Edges that two triangles run along in the same direction, so that one of the two is the wrong way round.
    pub(crate) against: u64,
}

fn sub(a: V3, b: V3) -> V3 {
    std::array::from_fn(|k| a[k] - b[k])
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn length(a: V3) -> Option<f64> {
    fid_num::f::sqrt(dot(a, a)).ok()
}
/// Which part of all directions the triangle fills as seen from `p`, above zero from behind.
fn filled(p: V3, triangle: [V3; 3]) -> Option<f64> {
    let [a, b, c] = triangle.map(|q| sub(q, p));
    let (x, y, z) = (length(a)?, length(b)?, length(c)?);
    let over = dot(a, cross(b, c));
    let under = x * y * z + dot(a, b) * z + dot(b, c) * x + dot(c, a) * y;
    Some(fid_num::f::atan2(over, under).ok()? / std::f64::consts::TAU)
}

/// The first vertex at the place of each, so that triangles that share no vertex by number are joined.
fn places(mesh: &Mesh) -> Option<Vec<u32>> {
    let n = u32::try_from(mesh.vertex_count()).ok().filter(|n| *n < u32::MAX / 4)?;
    let size = (n as usize * 2).next_power_of_two().max(16);
    let mut slots = vec![u32::MAX; size];
    let mut first = Vec::with_capacity(n as usize);
    for i in 0..n {
        let bits = mesh.vertex(u64::from(i))?.map(|x| (x + 0.).to_bits());
        let mixed = bits.iter().fold(0u64, |h, b| (h ^ b).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(29));
        let mut at = (mixed ^ (mixed >> 32)) as usize & (size - 1);
        first.push(loop {
            let slot = slots.get_mut(at)?;
            if *slot == u32::MAX {
                *slot = i;
                break i;
            }
            if mesh.vertex(u64::from(*slot))?.map(|x| (x + 0.).to_bits()) == bits {
                break *slot;
            }
            at = (at + 1) & (size - 1);
        });
    }
    Some(first)
}

fn root(parent: &mut [u32], mut i: u32) -> u32 {
    while let Some(&up) = parent.get(i as usize).filter(|up| **up != i) {
        let next = parent.get(up as usize).copied().unwrap_or(up);
        if let Some(p) = parent.get_mut(i as usize) {
            *p = next;
        }
        i = next;
    }
    i
}

/// An edge of a triangle, kept with its lower end: its higher end, and the triangle twice, plus one when the
/// triangle runs along it from the higher end to the lower one.
type Edge = (u32, u32);

/// The edges of all triangles, in one group for each lower end and sorted within it. Gives where each group ends.
fn edges<I: Iterator<Item = (u32, [u32; 3])>>(first: &[u32], corners: impl Fn() -> I) -> Option<(Vec<Edge>, Vec<u32>)> {
    let of = |[a, b, c]: [u32; 3]| [(a, b), (b, c), (c, a)];
    // How many begin at each vertex, then where the next one of each goes.
    let mut place = vec![0u32; first.len()];
    for (x, y) in corners().flat_map(|(_, c)| of(c)) {
        *place.get_mut(x.min(y) as usize)? += 1;
    }
    let mut sum = 0u32;
    for p in &mut place {
        sum = sum.checked_add(std::mem::replace(p, sum))?;
    }
    let mut edges = vec![(0, 0); sum as usize];
    for (t, c) in corners() {
        for (x, y) in of(c) {
            let at = place.get_mut(x.min(y) as usize)?;
            *edges.get_mut(*at as usize)? = (x.max(y), 2 * t + u32::from(x > y));
            *at += 1;
        }
    }
    let mut start = 0;
    for end in &place {
        edges.get_mut(start..*end as usize)?.sort_unstable();
        start = *end as usize;
    }
    Some((edges, place))
}
/// The triangles around each edge.
fn around<'a>(edges: &'a [Edge], ends: &'a [u32]) -> impl Iterator<Item = &'a [Edge]> {
    let mut start = 0;
    ends.iter().flat_map(move |end| {
        let group = edges.get(start..*end as usize).unwrap_or_default();
        start = *end as usize;
        group.chunk_by(|x, y| x.0 == y.0)
    })
}

/// Which vertex stands for each: one for all those that are the same corner of one surface. Vertices at one place
/// are the same when that joins two loose edges, as at a seam or between triangles that share no vertex. Bodies
/// that only touch each other stay apart, as far as that can be told.
pub(crate) fn joined(mesh: &Mesh) -> Option<Vec<u32>> {
    let first = places(mesh)?;
    if first.iter().zip(0u32..).all(|(first, i)| *first == i) {
        return Some(first);
    }
    let count = u32::try_from(mesh.triangle_count()).ok().filter(|n| *n < u32::MAX / 6)?;
    let faces: Vec<[u32; 3]> = mesh.triangles().map(|t| t.map(|v| v as u32)).collect();
    let place = |v: u32| first.get(v as usize).copied();
    let corners = || {
        let whole = |[a, b, c]: &[u32; 3]| a != b && b != c && c != a;
        let at = move |t: &[u32; 3]| Some([place(t[0])?, place(t[1])?, place(t[2])?]).filter(whole);
        (0..count).zip(&faces).filter_map(move |(i, t)| Some((i, at(t)?)))
    };
    let (edges, ends) = edges(&first, corners)?;
    let mut same: Vec<u32> = (0..first.len() as u32).collect();
    let mut shell: Vec<u32> = (0..count).collect();
    let unite = |parent: &mut [u32], x: u32, y: u32| {
        let (x, y) = (root(parent, x), root(parent, y));
        if let Some(p) = parent.get_mut(x.max(y) as usize) {
            *p = x.min(y);
        }
    };
    // The two vertices of the file at the ends of an edge at these places, and the triangle.
    type Loose = (u32, u32, u32);
    let mut crowded: Vec<(u32, u32)> = Vec::new();
    let mut loose: Vec<Loose> = Vec::new();
    let mut start = 0;
    for (low, end) in (0u32..).zip(&ends) {
        for group in edges.get(start..*end as usize)?.chunk_by(|x, y| x.0 == y.0) {
            loose_edges(low, group, &faces, place, &mut loose, |x, y| unite(&mut shell, x, y));
            if let [x, y] = loose.as_slice() {
                unite(&mut same, x.0, y.0);
                unite(&mut same, x.1, y.1);
                unite(&mut shell, x.2, y.2);
            } else if loose.len() > 2 {
                crowded.push((low, start as u32));
            }
            start += group.len();
        }
    }
    // Where more loose edges meet, the two of one body belong together. What is left is joined as one, and has
    // more than two triangles at the edge.
    for (low, start) in crowded {
        let group = edges.get(start as usize..)?.chunk_by(|x, y| x.0 == y.0).next()?;
        loose_edges(low, group, &faces, place, &mut loose, |_, _| ());
        for e in &mut loose {
            // The triangle is not needed any more, but its body.
            e.2 = root(&mut shell, e.2);
        }
        loose.sort_unstable_by_key(|e| e.2);
        let mut left: Option<Loose> = None;
        for own in loose.chunk_by(|x, y| x.2 == y.2) {
            let with = if own.len() == 2 { *own.first()? } else { *left.get_or_insert(*own.first()?) };
            for e in own {
                unite(&mut same, with.0, e.0);
                unite(&mut same, with.1, e.1);
            }
        }
    }
    Some((0..first.len() as u32).map(|v| root(&mut same, v)).collect())
}

/// The edges of `group`, which begin at the place `low`, that no other triangle shares by the numbers of the file.
/// Gives the triangles of the others in pairs to `shared`.
fn loose_edges(
    low: u32,
    group: &[Edge],
    faces: &[[u32; 3]],
    place: impl Fn(u32) -> Option<u32>,
    loose: &mut Vec<(u32, u32, u32)>,
    mut shared: impl FnMut(u32, u32),
) {
    loose.clear();
    loose.extend(group.iter().filter_map(|(high, x)| {
        let t = faces.get((x / 2) as usize)?;
        let at = |p: u32| t.iter().copied().find(|v| place(*v) == Some(p));
        Some((at(low)?, at(*high)?, x / 2))
    }));
    loose.sort_unstable();
    let same = |x: &(u32, u32, u32), y: &(u32, u32, u32)| (x.0, x.1) == (y.0, y.1);
    let mut single = 0;
    let mut start = 0;
    while let Some(first) = loose.get(start).copied() {
        let mut end = start + 1;
        while let Some(next) = loose.get(end).filter(|e| same(&first, e)) {
            shared(first.2, next.2);
            end += 1;
        }
        if end == start + 1 {
            if let Some(slot) = loose.get_mut(single) {
                *slot = first;
            }
            single += 1;
        }
        start = end;
    }
    loose.truncate(single);
}

/// Looks at the mesh. `flip` is what the caller decided about
/// turning it. `None` when it is too large to look at.
pub(crate) fn look(mesh: &Mesh, flip: Option<bool>) -> Option<Seen> {
    let first = joined(mesh)?;
    let count = u32::try_from(mesh.triangle_count()).ok().filter(|n| *n < u32::MAX / 6)?;
    let corner = |t: [u64; 3]| {
        let [a, b, c] = t.map(|v| first.get(v as usize).copied());
        Some([a?, b?, c?]).filter(|[a, b, c]| a != b && b != c && c != a)
    };
    let corners = || (0..count).zip(mesh.triangles()).filter_map(|(i, t)| Some((i, corner(t)?)));
    let (edges, ends) = edges(&first, corners)?;
    // Triangles belong together across an edge that only the two of them have. Bodies that touch along an edge
    // or a side stay apart.
    let mut parent: Vec<u32> = (0..count).collect();
    let (mut against, mut crowded) = (0, 0);
    for pair in around(&edges, &ends) {
        crowded += u64::from(pair.len() > 2);
        let [(_, x), (_, y)] = pair else { continue };
        against += u64::from(x & 1 == y & 1);
        let (x, y) = (root(&mut parent, x / 2), root(&mut parent, y / 2));
        if let Some(p) = parent.get_mut(x.max(y) as usize) {
            *p = x.min(y);
        }
    }
    let origin = mesh.vertex(0).unwrap_or_default();
    let at = |v: u32| mesh.vertex(u64::from(v)).map(|p| sub(p, origin));
    // The shell of each triangle, by the number of its first triangle.
    let mut of = vec![u32::MAX; count as usize];
    let mut shells: Vec<Shell> = Vec::new();
    for (i, [a, b, c]) in corners() {
        // The first triangle of a shell has the lowest number in it, so its place is filled first.
        let head = root(&mut parent, i);
        let mut shell = *of.get(head as usize)?;
        if shell == u32::MAX {
            shell = u32::try_from(shells.len()).ok()?;
            let (low, high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
            shells.push(Shell { closed: true, volume: 0., area: 0., missing: 0., triangles: 0, low, high });
            *of.get_mut(head as usize)? = shell;
        }
        *of.get_mut(i as usize)? = shell;
        let shell = shells.get_mut(shell as usize)?;
        let (a, b, c) = (at(a)?, at(b)?, at(c)?);
        shell.triangles += 1;
        shell.volume += dot(a, cross(b, c));
        shell.area += length(cross(sub(b, a), sub(c, a)))?;
        for v in [a, b, c] {
            shell.low = std::array::from_fn(|k| shell.low[k].min(v[k]));
            shell.high = std::array::from_fn(|k| shell.high[k].max(v[k]));
        }
    }
    cover(&edges, &ends, &of, &mut shells, at)?;
    let clean = against == 0 && shells.iter().all(|s| s.closed);
    let whole: f64 = shells.iter().map(|s| s.volume).sum();
    let scale = shells.iter().map(|s| s.area * s.long()).fold(0., f64::max);
    let inside_out = clean && whole < -1e-9 * scale;
    let turn = if flip.unwrap_or(inside_out) { -1. } else { 1. };
    let mut seen = Seen { shells: shells.len(), inside_out, against, crowded, ..Default::default() };
    seen.unknown = shells.iter().filter(|s| !s.solid()).count();
    // Only a shell that faces inwards can be wrong. It is right as a hollow in the material of another.
    let inward: Vec<(usize, &Shell)> =
        shells.iter().enumerate().filter(|(_, s)| s.solid() && turn * s.volume < 0.).collect();
    if inward.is_empty() {
        return Some(seen);
    }
    let mut order: Vec<(u32, u32)> = of.iter().copied().zip(0..count).filter(|x| x.0 != u32::MAX).collect();
    order.sort_unstable();
    let faces: Vec<[u32; 3]> = mesh.triangles().map(|t| corner(t).unwrap_or_default()).collect();
    let faces = |shell: usize| {
        let start = order.partition_point(|x| (x.0 as usize) < shell);
        order.iter().skip(start).take_while(move |x| x.0 as usize == shell).filter_map(|x| {
            let [a, b, c] = *faces.get(x.1 as usize)?;
            Some([at(a)?, at(b)?, at(c)?])
        })
    };
    let mut looks = 0u64;
    let count = inward.len();
    for (done, (n, shell)) in inward.into_iter().enumerate() {
        // A hollow lies in the material as a whole. A body that is sunk into another does so only in part, so it is
        // looked at from the corners that are furthest out, and the middles of some triangles all over it.
        let mut from: Vec<V3> = Vec::with_capacity(14);
        let mut out: [Option<(f64, V3)>; 6] = [None; 6];
        let step = shell.triangles / 8 + 1;
        for (t, [a, b, c]) in (0u64..).zip(faces(n)) {
            let p: V3 = std::array::from_fn(|k| (a[k] + b[k] + c[k]) / 3.);
            for corner in [a, b, c] {
                for (best, x) in out.iter_mut().zip(corner.into_iter().flat_map(|x| [x, -x])) {
                    if best.is_none_or(|(most, _)| x > most) {
                        // Just beside the corner, on the triangle.
                        *best = Some((x, std::array::from_fn(|k| corner[k] + 0.02 * (p[k] - corner[k]))));
                    }
                }
            }
            if t % step == 0 {
                from.push(p);
            }
        }
        from.extend(out.iter().flatten().map(|(_, p)| *p));
        let (mut within, mut outside) = (false, false);
        for p in from {
            looks += shells.len() as u64 / BOXES + 1;
            // A closed shell fills no direction, or as much of one side as of the other, outside of its box. One
            // with a border does.
            let near = |s: &Shell| !s.closed || s.holds(p);
            let others: Vec<usize> =
                shells.iter().enumerate().filter(|(m, s)| *m != n && near(s)).map(|(m, _)| m).collect();
            looks += others.iter().filter_map(|m| shells.get(*m)).map(|s| s.triangles).sum::<u64>();
            if looks >= MOST_LOOKS {
                break;
            }
            let sum: f64 = others.iter().flat_map(|m| faces(*m)).filter_map(|t| filled(p, t)).sum::<f64>() * turn;
            // Where another shell touches it, the next place may say more.
            if (sum - sum.round()).abs() < 0.2 {
                *(if sum.round() >= 1. { &mut within } else { &mut outside }) = true;
            }
            if outside {
                break;
            }
        }
        if outside {
            seen.doubts.push(Doubt {
                number: n + 1,
                triangles: shell.triangles,
                missing: shell.missing / shell.area,
                low: std::array::from_fn(|k| shell.low[k] + origin[k]),
                high: std::array::from_fn(|k| shell.high[k] + origin[k]),
            });
        } else if looks >= MOST_LOOKS {
            seen.unlooked = count - done;
            break;
        } else if within {
            seen.hollows += 1;
        } else {
            seen.unknown += 1;
        }
    }
    Some(seen)
}

/// Finds the shells with gaps, and covers each gap from its middle: the volume is then that of a closed shell, and
/// the area of the covers says how well it is known.
fn cover(edges: &[Edge], ends: &[u32], of: &[u32], shells: &mut [Shell], at: impl Fn(u32) -> Option<V3>) -> Option<()> {
    // Edges that a shell runs along more often one way than the other: the shell, from where and to where.
    let mut open: Vec<(u32, u32, u32)> = Vec::new();
    let mut ways: Vec<(u32, i64)> = Vec::new();
    let mut start = 0;
    for (low, end) in (0u32..).zip(ends) {
        let group = edges.get(start..*end as usize)?;
        start = *end as usize;
        for group in group.chunk_by(|x, y| x.0 == y.0) {
            let high = group.first()?.0;
            ways.clear();
            for (_, x) in group {
                ways.push((*of.get((x / 2) as usize)?, if x & 1 == 0 { 1 } else { -1 }));
            }
            // Thousands of triangles can lie on top of each other, so nothing is searched for.
            ways.sort_unstable();
            for own in ways.chunk_by(|x, y| x.0 == y.0) {
                let shell = own.first()?.0;
                let more: i64 = own.iter().map(|w| w.1).sum();
                let edge = if more > 0 { (shell, low, high) } else { (shell, high, low) };
                open.extend(std::iter::repeat_n(edge, more.unsigned_abs() as usize));
            }
        }
    }
    // The gaps of a shell are apart when no edge joins them.
    let mut number: BTreeMap<(u32, u32), u32> = BTreeMap::new();
    for (shell, x, y) in &open {
        for v in [x, y] {
            let next = number.len() as u32;
            number.entry((*shell, *v)).or_insert(next);
        }
    }
    let mut parent: Vec<u32> = (0..number.len() as u32).collect();
    let place = |shell: u32, v: u32| number.get(&(shell, v)).copied();
    for (shell, x, y) in &open {
        let (x, y) = (root(&mut parent, place(*shell, *x)?), root(&mut parent, place(*shell, *y)?));
        *parent.get_mut(x.max(y) as usize)? = x.min(y);
    }
    let mut middle = vec![([0.; 3], 0.); parent.len()];
    for ((_, v), i) in &number {
        let (p, gap) = (at(*v)?, root(&mut parent, *i));
        let (sum, n) = middle.get_mut(gap as usize)?;
        *sum = std::array::from_fn(|k| sum[k] + p[k]);
        *n += 1.;
    }
    for (shell, x, y) in &open {
        let (sum, n) = *middle.get(root(&mut parent, place(*shell, *x)?) as usize)?;
        let (m, x, y) = (sum.map(|s: f64| s / n), at(*x)?, at(*y)?);
        let shell = shells.get_mut(*shell as usize)?;
        shell.closed = false;
        shell.volume += dot(m, cross(y, x));
        shell.missing += length(cross(sub(y, m), sub(x, m)))?;
    }
    Some(())
}

/// Triangles whose normal in the file points as their corners say, and those where it points the other way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Normals {
    pub with: u64,
    pub against: u64,
}
impl Normals {
    /// A normal that is zero or lies along the triangle says nothing.
    pub(crate) fn add(&mut self, normal: [f32; 3], corners: [[f32; 3]; 3]) {
        let ([a, b, c], normal) = (corners.map(|p| p.map(f64::from)), normal.map(f64::from));
        let n = cross(sub(b, a), sub(c, a));
        let along = dot(n, normal);
        if along * along > 0.25 * dot(n, n) * dot(normal, normal) {
            self.with += u64::from(along > 0.);
            self.against += u64::from(along < 0.);
        }
    }
}

/// Decides about a mesh that was read, and says so in the report: the mesh turned round, or `None` when it stays
/// as it is in the file. A nominal in which a shell seems to be inside out is refused, and so is one whose own
/// normals say the opposite where nothing else tells; a scan never is. `place` says what the coordinates are.
pub(crate) fn outward(
    mesh: &Mesh,
    normals: Normals,
    place: &str,
    sink: &mut StageSink<'_, '_>,
    report: &mut ReportBuilder,
) -> Result<Option<Mesh>, IoError> {
    const DECIDE: &str = "Look at the part, or export it again. If it is right as it is, import it with `flip`: \
                          false; to turn the whole file round, with `flip`: true. A measurement has the role actual";
    let (scan, flip) = (sink.role() == Some("actual"), sink.flip());
    // Refuses, or only says it when the caller has decided or it is a scan.
    let asks = !scan && flip.is_none();
    let mut say = |code: &str, words: &str| {
        if let Ok(code) = Code::new(code) {
            report.warn(&code, None, &UntrustedText::new(words));
        }
    };
    let seen = look(mesh, flip);
    let Some(seen) = &seen else {
        if asks {
            say("facing_not_checked", "the mesh is too large to see whether its triangles face outward");
        }
        return turned(mesh, flip == Some(true));
    };
    if let Some(d) = seen.doubts.first() {
        let at = |p: V3| p.map(|x| format!("{x:.4}")).join(", ");
        let gap = if d.missing > 0. { format!(", gaps up to {:.2} %", 100. * d.missing) } else { String::new() };
        let why = format!(
            "{} of {} shells seem to be inside out: deviations would have the wrong sign. The first is number {}, {} \
             triangles{gap}, from ({}) to ({}){place}.{}",
            seen.doubts.len(),
            seen.shells,
            d.number,
            d.triangles,
            at(d.low),
            at(d.high),
            // Then the others may be those that are wrong.
            if seen.inside_out { " Or it is right and the others are not." } else { "" }
        );
        if asks {
            return Err(sink.reject("mesh_inside_out", None, [why, DECIDE.to_owned()]));
        }
        say("mesh_inside_out", &why);
    }
    let Normals { with, against } = normals;
    if seen.unknown > 0 && against > 0 {
        let why = format!(
            "the file contradicts itself about which side is outside: at {against} of {} triangles the normal points \
             one way and the order of the corners the other, and the mesh is not closed. Deviations there would \
             have the wrong sign.",
            with + against
        );
        // A few are the sloppy normals of very thin triangles.
        if asks && against.saturating_mul(100) > with + against {
            return Err(sink.reject("normals_contradict", None, [why, DECIDE.to_owned()]));
        }
        say("normals_contradict", &why);
    }
    let turn = flip.unwrap_or(seen.inside_out);
    if turn {
        let why = if flip.is_some() { "as asked for" } else { "its triangles faced into the material" };
        say(
            "mesh_turned",
            &format!("the whole mesh was turned round: {why}. Look at the sign of the first comparison"),
        );
    }
    if seen.unknown > 0 && asks {
        say(
            "facing_not_checked",
            &format!(
                "{} of {} shells are open or touch another, so nobody checked that they face outward. If they do \
                 not, deviations have the wrong sign: look at the first comparison",
                seen.unknown, seen.shells
            ),
        );
    }
    if seen.unlooked > 0 && asks {
        say(
            "facing_not_checked",
            &format!(
                "{} of {} shells face inwards, and there are too many to see whether all of them are hollows. If one \
                 is a part of its own, deviations from it have the wrong sign",
                seen.unlooked, seen.shells
            ),
        );
    }
    if seen.hollows > 0 && asks {
        say(
            "hollows_in_mesh",
            &format!(
                "shells in the material of another that face inwards and count as hollows: {}. If one is a part of its \
                 own, it is inside out",
                seen.hollows
            ),
        );
    }
    if seen.crowded > 0 && !scan {
        say(
            "bodies_touch",
            &format!(
                "at {} edges more than two triangles meet, as where bodies touch with a whole side. A comparison \
                 finds no value on those bodies, not even far from there. Give each body vertices of its own, or \
                 a file of its own",
                seen.crowded
            ),
        );
    }
    if seen.against > 0 {
        say(
            "triangles_against_each_other",
            &format!(
                "at {} edges the two triangles face opposite ways. A comparison with this mesh as the nominal can \
                 find no value at all. `mesh check-defects` names the places",
                seen.against
            ),
        );
    }
    turned(mesh, turn)
}

/// The mesh with every triangle the other way round. The vertices and their numbers stay.
fn turned(mesh: &Mesh, turn: bool) -> Result<Option<Mesh>, IoError> {
    if !turn {
        return Ok(None);
    }
    let faces: Vec<[u64; 3]> = mesh.triangles().map(|[a, b, c]| [a, c, b]).collect();
    Mesh::new(mesh.frame(), mesh.vertices().clone(), mesh.vertex_attrs().clone(), faces)
        .map(Some)
        .map_err(|_| IoError::Malformed { at: fid_io_reg::Position::byte(0), reason: "turned_mesh" })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use fid_geo_types::FrameRef;

    type Faces = Vec<[V3; 3]>;

    /// A block from `low` to `high`, each side of `n` by `n` squares, whose triangles share no vertex by number, as
    /// in an STL file.
    fn block(low: V3, high: V3, n: usize) -> Faces {
        let mut out = Vec::new();
        for axis in 0..3 {
            let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
            for (top, i, j) in [false, true].iter().flat_map(|t| (0..n * n).map(move |k| (*t, k / n, k % n))) {
                let at = |i: usize, j: usize| {
                    let mut p = if top { high } else { low };
                    p[u] = low[u] + (high[u] - low[u]) * i as f64 / n as f64;
                    p[v] = low[v] + (high[v] - low[v]) * j as f64 / n as f64;
                    p
                };
                let [a, b, c, d] = [at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)];
                out.extend(if top { [[a, b, c], [a, c, d]] } else { [[a, c, b], [a, d, c]] });
            }
        }
        out
    }
    fn cube(low: f64, high: f64) -> Faces {
        block([low; 3], [high; 3], 2)
    }
    fn inv(faces: Faces) -> Faces {
        faces.into_iter().map(|[a, b, c]| [a, c, b]).collect()
    }
    fn mesh(all: &[Faces]) -> Mesh {
        let points: Vec<V3> = all.iter().flatten().flatten().copied().collect();
        let faces: Vec<[u64; 3]> = (0..points.len() as u64 / 3).map(|t| [3 * t, 3 * t + 1, 3 * t + 2]).collect();
        Mesh::from_points(FrameRef::from_bytes([1; 16]), &points, &faces).unwrap()
    }
    /// The mesh as every command reads it.
    fn vertices(m: &Mesh) -> usize {
        let of = joined(m).unwrap();
        of.iter().zip(0u32..).filter(|(of, i)| **of == *i).count()
    }
    /// Each group of triangles with vertices of its own, shared within it.
    fn grouped(groups: &[Faces]) -> Mesh {
        let (mut points, mut faces) = (Vec::new(), Vec::new());
        for g in groups {
            let start = points.len();
            for t in g {
                faces.push(t.map(|p| {
                    let known = points.iter().skip(start).position(|q: &V3| *q == p);
                    known.map_or_else(
                        || {
                            points.push(p);
                            points.len() as u64 - 1
                        },
                        |k| (start + k) as u64,
                    )
                }));
            }
        }
        Mesh::from_points(FrameRef::from_bytes([1; 16]), &points, &faces).unwrap()
    }

    #[test]
    fn seams_are_joined_and_touching_bodies_are_not() {
        // A cube of 2 by 2 squares on a side has 26 vertices.
        let one = cube(0., 1.);
        let sides: Vec<Faces> = one.chunks(8).map(<[_]>::to_vec).collect();
        let pairs: Vec<Faces> = one.chunks(2).map(<[_]>::to_vec).collect();
        for groups in [&[one.clone()][..], &sides, &pairs] {
            assert_eq!(vertices(&grouped(groups)), 26);
        }
        assert_eq!(vertices(&mesh(std::slice::from_ref(&one))), 26);
        // Touching at a corner, along an edge and with a side, and the same body twice.
        for x in [[1., 1., 1.], [1., 1., 0.], [1., 0., 0.], [0.; 3]] {
            let other = block(x, x.map(|x| x + 1.), 2);
            let m = grouped(&[one.clone(), other.clone()]);
            assert_eq!(vertices(&m), 52, "{x:?}");
            let seen = look(&m, None).unwrap();
            assert_eq!((seen.shells, seen.unknown, seen.crowded), (2, 0, 0), "{x:?}");
            // The same with triangles that share nothing: a corner and an edge can be told, a side cannot.
            let loose = mesh(&[one.clone(), other]);
            let seen = look(&loose, None).unwrap();
            assert_eq!(vertices(&loose) == 52, x[0] + x[1] >= 2., "{x:?}");
            assert_eq!(seen.crowded == 0, x[0] + x[1] >= 2., "{x:?}");
        }
        // A sheet keeps its border, and a reversed triangle stays part of the surface.
        let open: Vec<Faces> = one.iter().take(20).map(|t| vec![*t]).collect();
        assert_eq!(vertices(&grouped(&open)), vertices(&mesh(&open)));
        let mut turned = one;
        turned[5].swap(0, 1);
        assert_eq!(vertices(&mesh(&[turned])), 26);
    }

    /// Bodies that were never united: a boss sunk into a block, whichever of its triangles comes first.
    #[test]
    fn a_body_sunk_into_another_is_no_hollow() {
        let part = block([0.; 3], [100., 60., 40.], 3);
        let boss = block([40., 20., 39.], [60., 40., 60.], 2);
        assert_eq!(of(&[part.clone(), boss.clone()]), (false, vec![], 0));
        for first in 0..boss.len() {
            let mut boss = inv(boss.clone());
            boss.rotate_left(first);
            assert_eq!(of(&[part.clone(), boss]), (false, vec![2], 0), "{first}");
        }
    }

    /// The sides of touching bodies are open pieces, each in one plane. They enclose a hollow all the same.
    #[test]
    fn a_hollow_between_touching_plates_is_right() {
        let plate = |z: f64| block([0., 0., z], [100., 60., z + 10.], 3);
        let hollow = inv(block([40., 20., 13.], [60., 40., 17.], 2));
        let (inside_out, doubts, unknown) = of(&[plate(0.), plate(10.), plate(20.), hollow]);
        assert!(!inside_out && doubts.is_empty() && unknown > 0, "{doubts:?}");
    }

    #[test]
    fn many_hollows_do_not_take_long() {
        let far = |i: u32| [i % 50, i / 50 % 50, i / 2500].map(|k| 1. + 2. * f64::from(k));
        let small = (0..60_000).map(|i| inv(block(far(i), far(i).map(|x| x + 1.), 1)));
        let all: Vec<Faces> = std::iter::once(cube(0., 101.)).chain(small).collect();
        let m = mesh(&all);
        let start = std::time::Instant::now();
        let seen = look(&m, None).unwrap();
        assert!(seen.doubts.is_empty() && seen.unlooked > 0 && seen.hollows + seen.unlooked == 60_000);
        assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
    }

    /// Whether the whole is inside out, the numbers of the doubtful shells, how many are unknown.
    fn of(all: &[Faces]) -> (bool, Vec<usize>, usize) {
        let seen = look(&mesh(all), None).unwrap();
        (seen.inside_out, seen.doubts.iter().map(|d| d.number).collect(), seen.unknown)
    }

    #[test]
    fn a_file_that_is_inside_out_as_a_whole_is_seen() {
        let (big, cavity, island) = (cube(0., 9.), cube(2., 7.), cube(4., 5.));
        assert_eq!(of(std::slice::from_ref(&big)), (false, vec![], 0));
        assert_eq!(of(&[inv(big.clone())]), (true, vec![], 0));
        // With a hollow, and with a body in the hollow.
        let part = [big, inv(cavity), island];
        for n in 1..=3 {
            assert_eq!(of(&part[..n]), (false, vec![], 0));
            let all: Vec<Faces> = part[..n].iter().cloned().map(inv).collect();
            assert_eq!(of(&all), (true, vec![], 0));
        }
        // What the caller decides is judged as it will be.
        let seen = |all: &[Faces], flip| look(&mesh(all), Some(flip)).unwrap().doubts.len();
        assert_eq!([seen(&part, false), seen(&part, true)], [0, 2]);
    }

    #[test]
    fn a_hollow_stays_a_hollow_in_a_part_with_a_gap() {
        let (mut big, cavity) = (cube(0., 9.), inv(cube(3., 6.)));
        big[0][0][0] += 1e-7;
        assert_eq!(of(&[big.clone(), cavity.clone()]), (false, vec![], 0));
        big.remove(20);
        assert_eq!(of(&[big, cavity.clone()]), (false, vec![], 0));
        // Beside a body that touches it with a whole side nothing is known of the two.
        let beside = block([9., 0., 0.], [18., 9., 9.], 2);
        let (inside_out, doubts, unknown) = of(&[cube(0., 9.), cavity.clone(), beside]);
        assert!(!inside_out && doubts.is_empty() && unknown > 0);
        // More hollows than anyone counts.
        let many: Vec<Faces> = (0..5000)
            .map(|i| [i % 18, i / 18 % 18, i / 324].map(|k| 0.5 + 0.45 * f64::from(k)))
            .map(|p| inv(block(p, p.map(|x| x + 0.2), 1)))
            .collect();
        let part = [vec![cube(0., 9.)], many].concat();
        assert_eq!(of(&part), (false, vec![], 0));
        assert_eq!(of(&part.into_iter().map(inv).collect::<Vec<_>>()), (true, vec![], 0));
    }

    #[test]
    fn one_shell_against_the_others_is_named_and_nothing_is_turned() {
        // Beside each other, touching at an edge or a corner, and one in the box around the other.
        for x in [[5., 0., 0.], [1., 1., 0.], [1., 1., 1.]] {
            let small = block(x, x.map(|x| x + 0.9), 1);
            assert_eq!(of(&[cube(0., 1.), small.clone()]), (false, vec![], 0), "{x:?}");
            assert_eq!(of(&[cube(0., 1.), inv(small.clone())]), (false, vec![2], 0), "{x:?}");
            // The whole is turned, and then the small one is wrong.
            assert_eq!(of(&[inv(cube(0., 1.)), small.clone()]), (true, vec![2], 0), "{x:?}");
        }
        // An inside-out body with one triangle missing, or a corner that is off.
        let mut gap = inv(cube(0., 9.));
        gap[3][1][1] += 1e-7;
        assert_eq!(of(&[gap.clone()]), (false, vec![1], 0));
        gap.pop();
        assert_eq!(of(&[gap]), (false, vec![1], 0));
    }

    #[test]
    fn a_sheet_is_not_judged() {
        let mut open = inv(cube(0., 1.));
        open.truncate(30);
        assert_eq!(of(&[open]), (false, vec![], 1));
        let mut one = cube(0., 1.);
        one[3].swap(1, 2);
        let seen = look(&mesh(&[one]), None).unwrap();
        assert!(!seen.inside_out && seen.against == 3 && seen.doubts.is_empty());
    }

    #[test]
    fn one_triangle_very_often_takes_no_time() {
        let one = [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]];
        let start = std::time::Instant::now();
        let seen = look(&mesh(&[vec![one; 300_000]]), None).unwrap();
        assert!(seen.unknown == 300_000 && !seen.inside_out && seen.doubts.is_empty());
        assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
    }

    /// Seconds for a large closed mesh whose triangles share no vertex by number.
    #[test]
    #[ignore = "a measurement"]
    fn how_long_a_large_mesh_takes() {
        let m = mesh(&[inv(cube(0., 1.)), block([2.; 3], [3.; 3], 915)]);
        let start = std::time::Instant::now();
        let seen = look(&m, None).unwrap();
        println!("{} triangles, {:?}", m.triangle_count(), start.elapsed());
        assert!(!seen.inside_out || !seen.doubts.is_empty());
    }
}
