//! Section curves of meshes and the stored section element (spec node `SCAN.SECT.CUT`).
//!
//! # Plane and triangles (REQ-SCAN.SECT.CUT-002, -003)
//!
//! The distance of a vertex is `n . (v - p0)` in binary64 without FMA. A vertex at distance
//! exactly zero counts as on the **positive** side, so every triangle is either on one side or
//! has exactly two crossed edges. A crossed edge is interpolated from its vertex with the lower
//! index to the one with the higher index, and an endpoint at distance zero is copied, so the
//! triangles sharing an edge compute the same point bit for bit. Consecutive identical points
//! (several edges meeting in a vertex on the plane) become one, and a curve that shrinks to one
//! point is dropped. A face lying in the plane therefore gives its outline when the material is
//! on the negative side of the plane and nothing when it is on the positive side.
//!
//! Vertices with identical coordinates are the same vertex here, so a triangle soup as read from
//! an STL file gives connected curves.
//!
//! # Curves
//!
//! One curve per connected chain of segments. Each triangle's segment is directed by its winding,
//! and a chain is followed in that direction. A chain with ends starts at the end with the lowest
//! edge key (the two vertex numbers in ascending order) that has an outgoing segment; a closed
//! one at its lowest edge key. The curves are ordered by the edge key of their first point. Where
//! more than two segments meet (a non-manifold edge) the unused one continuing in the direction of
//! travel with the lowest triangle number is taken.
//!
//! Every segment keeps its triangle number and the unit outward normal of the triangle projected
//! into the plane, which is what gives a deviation its sign. It is zero when the triangle has none.
//!
//! # Digest
//!
//! SHA-256 of `"FIDSECT" | 1 | definition digest | sources | chordal tolerance | slab thickness |
//! planes`, little-endian, every list with its length. See [`SectionElement::digest`].

use crate::bytes::Layout;
use crate::def::Plane;
pub use crate::slice::CutError;
use crate::slice::{signed_distance, write_frame, write_slab, Frame2d, Place, Slab};
use crate::vec3::{cross, reject, sub, unit, V3};
use fid_geo_types::Mesh;
use fid_types::Digest;

/// A section curve in metres. Closed curves do not repeat the first point.
#[derive(Debug, Clone, PartialEq)]
pub struct Curve {
    pub closed: bool,
    pub points: Vec<V3>,
    /// Per segment: the unit in-plane normal pointing out of the material, or zero if unknown.
    pub normals: Vec<V3>,
    /// Per segment: the triangle or face it lies on.
    pub sources: Vec<u64>,
}

impl Curve {
    /// The end points of segment `i`.
    pub fn segment(&self, i: usize) -> Option<(V3, V3)> {
        let a = *self.points.get(i)?;
        let b = match self.points.get(i + 1) {
            Some(b) => *b,
            None if self.closed && i + 1 == self.points.len() => *self.points.first()?,
            None => return None,
        };
        Some((a, b))
    }

    fn write(&self, h: &mut Layout) {
        h.u8(u8::from(self.closed));
        h.len(self.points.len());
        for p in &self.points {
            h.all(p);
        }
        h.len(self.normals.len());
        for (n, s) in self.normals.iter().zip(&self.sources) {
            h.all(n);
            h.u64(*s);
        }
    }
}

type Key = (u64, u64);

struct Segment {
    ends: [Key; 2],
    points: [V3; 2],
    normal: V3,
    triangle: u64,
}

/// A mesh prepared for cutting by many planes: vertices moved into the frame of the planes and
/// joined where their coordinates are identical.
pub struct Cutter<'m> {
    mesh: &'m Mesh,
    points: Vec<V3>,
    same: Vec<u64>,
    skip: Vec<bool>,
    skipped: u64,
}

impl<'m> Cutter<'m> {
    /// `skip(i)` leaves triangle `i` out, for example because it was synthesized by a hole fill.
    pub fn new(mesh: &'m Mesh, place: Place<'_>, skip: &dyn Fn(u64) -> bool) -> Result<Cutter<'m>, CutError> {
        let mut points = Vec::with_capacity(mesh.vertex_count() as usize);
        for i in 0..mesh.vertex_count() {
            let p = mesh.vertex(i).ok_or(CutError::Mesh)?;
            let q = place(&p).ok_or(CutError::NonFinite)?;
            points.push(q.map(|v| if v == 0.0 { 0.0 } else { v }));
        }
        let bits = |i: u64| points.get(i as usize).map(|p| p.map(f64::to_bits));
        let mut order: Vec<u64> = (0..points.len() as u64).collect();
        order.sort_unstable_by(|&a, &b| bits(a).cmp(&bits(b)).then(a.cmp(&b)));
        let mut same: Vec<u64> = (0..points.len() as u64).collect();
        let mut first = None;
        for &i in &order {
            match first {
                Some(f) if bits(f) == bits(i) => {
                    if let Some(s) = same.get_mut(i as usize) {
                        *s = f;
                    }
                }
                _ => first = Some(i),
            }
        }
        let skip: Vec<bool> = (0..mesh.triangle_count()).map(skip).collect();
        let skipped = skip.iter().filter(|s| **s).count() as u64;
        Ok(Cutter { mesh, points, same, skip, skipped })
    }

    /// The number of triangles left out.
    pub fn skipped(&self) -> u64 {
        self.skipped
    }

    /// The section curves of the mesh in `plane`.
    pub fn cut(&self, plane: &Plane) -> Result<Vec<Curve>, CutError> {
        let mut dist = Vec::with_capacity(self.points.len());
        for p in &self.points {
            let d = signed_distance(plane, p);
            if !d.is_finite() {
                return Err(CutError::NonFinite);
            }
            dist.push(d);
        }
        let mut segments = Vec::new();
        for ((i, t), skip) in self.mesh.triangles().enumerate().zip(&self.skip) {
            if *skip {
                continue;
            }
            let at = |v: u64| dist.get(v as usize).copied().ok_or(CutError::Mesh);
            let d = [at(t[0])?, at(t[1])?, at(t[2])?];
            let up = d.map(|v| v >= 0.0);
            if up[0] == up[1] && up[1] == up[2] {
                continue;
            }
            segments.push(self.segment(i as u64, t, d, up, plane)?);
        }
        link(&segments)
    }

    fn segment(&self, i: u64, t: [u64; 3], d: [f64; 3], up: [bool; 3], plane: &Plane) -> Result<Segment, CutError> {
        let mut ends = [(0, 0); 2];
        let mut points = [[0.0; 3]; 2];
        let get = |v: u64| self.points.get(v as usize).copied().ok_or(CutError::Mesh);
        for k in 0..3 {
            let j = (k + 1) % 3;
            if up[k] == up[j] {
                continue;
            }
            // Entered where the winding goes up, left where it goes down.
            let slot = usize::from(up[k]);
            let id = |v: u64| self.same.get(v as usize).copied().ok_or(CutError::Mesh);
            let (a, b) = (id(t[k])?, id(t[j])?);
            let (lo, hi, dl, dh) = if a < b { (a, b, d[k], d[j]) } else { (b, a, d[j], d[k]) };
            let (p, q) = (get(lo)?, get(hi)?);
            ends[slot] = (lo, hi);
            points[slot] = if dl == 0.0 {
                p
            } else if dh == 0.0 {
                q
            } else {
                let s = dl / (dl - dh);
                [p[0] + s * (q[0] - p[0]), p[1] + s * (q[1] - p[1]), p[2] + s * (q[2] - p[2])]
            };
        }
        let (a, b, c) = (get(t[0])?, get(t[1])?, get(t[2])?);
        let normal = unit(&cross(&sub(&b, &a), &sub(&c, &a)))
            .and_then(|n| unit(&reject(&n, &plane.normal())))
            .unwrap_or([0.0; 3]);
        Ok(Segment { ends, points, normal, triangle: i })
    }
}

/// The end `.2` (0 or 1) of segment `.1` at edge key `.0`.
type End = (Key, usize, usize);

/// Joins segments into curves (module documentation).
fn link(segments: &[Segment]) -> Result<Vec<Curve>, CutError> {
    // (edge key, segment, end), sorted: the ends meeting at a key are neighbours.
    let mut ends: Vec<End> = Vec::with_capacity(2 * segments.len());
    for (i, s) in segments.iter().enumerate() {
        ends.push((s.ends[0], i, 0));
        ends.push((s.ends[1], i, 1));
    }
    ends.sort_unstable();
    let at = |key: &Key| {
        let lo = ends.partition_point(|e| e.0 < *key);
        let hi = lo + ends.get(lo..).map_or(0, |rest| rest.partition_point(|e| e.0 == *key));
        ends.get(lo..hi).unwrap_or(&[])
    };
    let mut used = vec![false; segments.len()];
    let mut out: Vec<(Key, Curve)> = Vec::new();
    // Ends of open chains first, those with an outgoing segment before the rest, then loops.
    for pass in 0..3 {
        let mut i = 0;
        while let Some(&(key, ..)) = ends.get(i) {
            let group = at(&key);
            i += group.len().max(1);
            loop {
                let free = || group.iter().filter(|(_, s, _)| !used.get(*s).copied().unwrap_or(true));
                let (outgoing, incoming) = free().fold((0u64, 0u64), |(o, n), e| match e.2 {
                    0 => (o + 1, n),
                    _ => (o, n + 1),
                });
                let start = match pass {
                    0 if (outgoing + incoming) % 2 == 1 && outgoing > incoming => free().find(|e| e.2 == 0),
                    1 if (outgoing + incoming) % 2 == 1 => free().next(),
                    2 => free().find(|e| e.2 == 0).or_else(|| free().next()),
                    _ => None,
                };
                let Some(&(_, seg, end)) = start else { break };
                if let Some(curve) = walk(segments, &at, &mut used, key, (seg, end), pass == 2)? {
                    out.push((key, curve));
                }
            }
        }
    }
    out.sort_by_key(|(key, _)| *key);
    Ok(out.into_iter().map(|(_, c)| c).collect())
}

fn walk<'e>(
    segments: &[Segment],
    at: &dyn Fn(&Key) -> &'e [End],
    used: &mut [bool],
    start: Key,
    first: (usize, usize),
    round: bool,
) -> Result<Option<Curve>, CutError> {
    let mut curve = Curve { closed: false, points: Vec::new(), normals: Vec::new(), sources: Vec::new() };
    let mut next = Some(first);
    let mut last = start;
    while let Some((i, end)) = next {
        let s = segments.get(i).ok_or(CutError::Mesh)?;
        if let Some(u) = used.get_mut(i) {
            *u = true;
        }
        let (a, b) = (s.points[end], s.points[1 - end]);
        if curve.points.is_empty() {
            curve.points.push(a);
        }
        if a != b {
            curve.points.push(b);
            curve.normals.push(s.normal);
            curve.sources.push(s.triangle);
        }
        last = s.ends[1 - end];
        if round && last == start {
            break;
        }
        let free = || at(&last).iter().filter(|(_, s, _)| !used.get(*s).copied().unwrap_or(true));
        next = free().find(|e| e.2 == end).or_else(|| free().next()).map(|e| (e.1, e.2));
    }
    if last == start && curve.normals.len() > 1 {
        curve.closed = true;
        curve.points.pop();
    }
    Ok((!curve.normals.is_empty()).then_some(curve))
}

/// What a cut source was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Actual = 1,
    Nominal = 2,
    Alignment = 3,
}

/// A cut source by element ID and digest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Source {
    pub role: Role,
    pub element: [u8; 16],
    pub digest: Digest,
}

/// The actual part of one section.
#[derive(Debug, Clone, PartialEq)]
pub enum Actual {
    Curves(Vec<Curve>),
    Points(Slab),
}

/// The nominal part of one section.
#[derive(Debug, Clone, PartialEq)]
pub struct Nominal {
    pub curves: Vec<Curve>,
    /// The construction that made the curves and its algorithm.
    pub construction: String,
    pub algorithm: String,
}

/// The section in one plane.
#[derive(Debug, Clone, PartialEq)]
pub struct PlaneSection {
    pub plane: Plane,
    pub frame: Frame2d,
    pub actual: Option<Actual>,
    pub nominal: Option<Nominal>,
}

/// The stored section of up to one actual and one nominal source (REQ-SCAN.SECT.CUT-001).
#[derive(Debug, Clone, PartialEq)]
pub struct SectionElement {
    /// The canonical JSON of the definition; its SHA-256 is `def_digest`.
    pub definition: Vec<u8>,
    pub def_digest: Digest,
    pub sources: Vec<Source>,
    /// Chordal tolerance of the nominal curves in metres.
    pub chordal_tolerance: f64,
    /// Slab thickness in metres; `None` for a mesh.
    pub slab_thickness: Option<f64>,
    pub planes: Vec<PlaneSection>,
}

impl SectionElement {
    pub fn digest(&self) -> Digest {
        let mut h = Layout::new(b"FIDSECT", 1);
        h.digest(&self.def_digest);
        h.len(self.sources.len());
        for s in &self.sources {
            h.u8(s.role as u8);
            h.bytes(&s.element);
            h.digest(&s.digest);
        }
        h.f64(self.chordal_tolerance);
        h.u8(u8::from(self.slab_thickness.is_some()));
        h.f64(self.slab_thickness.unwrap_or(0.0));
        h.len(self.planes.len());
        for p in &self.planes {
            write_frame(&mut h, &p.plane, &p.frame);
            match &p.actual {
                None => h.u8(0),
                Some(Actual::Curves(curves)) => {
                    h.u8(1);
                    write_curves(&mut h, curves);
                }
                Some(Actual::Points(slab)) => {
                    h.u8(2);
                    write_slab(&mut h, slab);
                }
            }
            h.u8(u8::from(p.nominal.is_some()));
            if let Some(n) = &p.nominal {
                h.bytes(n.construction.as_bytes());
                h.bytes(n.algorithm.as_bytes());
                write_curves(&mut h, &n.curves);
            }
        }
        h.finish()
    }
}

fn write_curves(h: &mut Layout, curves: &[Curve]) {
    h.len(curves.len());
    for c in curves {
        c.write(h);
    }
}
