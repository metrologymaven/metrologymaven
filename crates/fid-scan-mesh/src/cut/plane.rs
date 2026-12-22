//! Plane cuts and clips (spec node `SCAN.MESHOP.CUT.PLANE`).
//!
//! # Side of a vertex (REQ-001)
//!
//! The sign of `n . (x - p)` with the normal as given is exact: a rounded value decides when it is
//! larger than its error bound, and an error-free expansion of the six products otherwise (Dekker's
//! product and Knuth's sum, no FMA; exact while no product underflows). A vertex on the plane belongs
//! to both parts and never splits a triangle that does not reach across. A triangle lying in the
//! plane goes to the positive part, so that the two parts add up to the input.
//!
//! # New vertices (REQ-002)
//!
//! One per crossing edge, interpolated from the endpoint farther from the plane (ties: the lower
//! number), then moved along the normal by what rounding left. It takes the channels of the endpoint
//! nearer to it. A quadrilateral is cut along its shorter diagonal (ties: the one from the lowest
//! vertex number).
//!
//! # Order of the output
//!
//! The kept input vertices in their order, then the new ones by the edge they lie on; the triangles
//! in the order of their sources. A box clip runs the six half-space clips on this same form, so it
//! equals six separate clips bit for bit (REQ-004).
use crate::edit::{dot, edge, norm, scale, sub, vertices, Result, Tri, BAD, V};
use crate::{
    MeshOp, MeshOpBuilder, MeshOpError, MeshOpOutput, OpParams, ParamsWriter, Registered, TriRef, VerifiedMeshView,
};
use fid_geo_types::{AttributeSet, Mesh, TriangleAttrs};
use fid_types::Determinism;
use std::cmp::Ordering;

const EMPTY: MeshOpError = MeshOpError::Op { code: "scan.mesh.empty_result" };

/// A plane through `point`; the normal need not have unit length.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CutPlane {
    point: V,
    normal: V,
}

impl CutPlane {
    /// Fails `scan.mesh.invalid_parameter` for a non-finite value or a zero normal.
    pub fn new(point: V, normal: V) -> Result<CutPlane> {
        if !point.iter().chain(&normal).all(|v| v.is_finite()) || norm(normal).map_err(|_| BAD)? <= 0. {
            return Err(BAD);
        }
        Ok(CutPlane { point, normal })
    }

    /// The exact side of `x`: `Greater` on the side the normal points to.
    pub fn side(&self, x: V) -> Ordering {
        let (p, n) = (self.point, self.normal);
        let near = dot(sub(x, p), n);
        let size: f64 = (0..3).map(|i| n[i].abs() * (x[i].abs() + p[i].abs())).sum();
        if near.abs() > 1e-14 * size {
            return near.total_cmp(&0.);
        }
        let mut sum = Vec::with_capacity(12);
        for i in 0..3 {
            for (a, b) in [(n[i], x[i]), (-n[i], p[i])] {
                let (hi, lo) = two_product(a, b);
                grow(&mut sum, lo);
                grow(&mut sum, hi);
            }
        }
        sum.last().map_or(Ordering::Equal, |v| if *v > 0. { Ordering::Greater } else { Ordering::Less })
    }

    fn write(&self, w: &mut ParamsWriter) -> Result<()> {
        for (key, v) in [("point", self.point), ("normal", self.normal)] {
            for (axis, x) in ["x", "y", "z"].iter().zip(v) {
                w.f64(&format!("{key}_{axis}"), x)?;
            }
        }
        Ok(())
    }
}

fn two_sum(a: f64, b: f64) -> (f64, f64) {
    let s = a + b;
    let t = s - a;
    (s, (a - (s - t)) + (b - t))
}
fn two_product(a: f64, b: f64) -> (f64, f64) {
    let split = |v: f64| {
        let c = 134_217_729. * v;
        let hi = c - (c - v);
        (hi, v - hi)
    };
    let p = a * b;
    let ((ah, al), (bh, bl)) = (split(a), split(b));
    (p, ((ah * bh - p) + ah * bl + al * bh) + al * bl)
}
/// Adds `v` to a non-overlapping expansion in ascending magnitude, leaving out zeros.
fn grow(e: &mut Vec<f64>, v: f64) {
    let mut q = v;
    let mut out = Vec::with_capacity(e.len() + 1);
    for &x in e.iter() {
        let (s, r) = two_sum(q, x);
        if r != 0. {
            out.push(r);
        }
        q = s;
    }
    if q != 0. {
        out.push(q);
    }
    *e = out;
}

/// A mesh between two clips.
#[derive(Clone)]
struct Work {
    points: Vec<V>,
    /// The input vertex whose channels a vertex has.
    rows: Vec<usize>,
    /// The triangles and the input triangle each came from.
    triangles: Vec<(Tri, u64)>,
}

impl Work {
    fn new(mesh: &Mesh) -> Result<Work> {
        let points = vertices(mesh)?;
        let rows = (0..points.len()).collect();
        Ok(Work { points, rows, triangles: mesh.triangles().zip(0..).collect() })
    }

    /// The parts on the positive and on the negative side.
    fn split(&self, plane: &CutPlane) -> Result<[Work; 2]> {
        let sides: Vec<Ordering> = self.points.iter().map(|&p| plane.side(p)).collect();
        let side = |v: u64| sides.get(v as usize).copied().ok_or(BAD);
        let at = |v: u64| self.points.get(v as usize).copied().ok_or(BAD);
        let mut crossed: Vec<[u64; 2]> = Vec::new();
        for (t, _) in &self.triangles {
            for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                if side(a)? as i8 * side(b)? as i8 == -1 {
                    crossed.push(edge(a, b));
                }
            }
        }
        crossed.sort_unstable();
        crossed.dedup();
        let first = self.points.len() as u64;
        let mut points = self.points.clone();
        let mut rows = self.rows.clone();
        let square = dot(plane.normal, plane.normal);
        for &[a, b] in &crossed {
            let (pa, pb) = (at(a)?, at(b)?);
            let (da, db) = (dot(sub(pa, plane.point), plane.normal), dot(sub(pb, plane.point), plane.normal));
            let (from, to, df, dt, near) = if da.abs() >= db.abs() { (pa, pb, da, db, b) } else { (pb, pa, db, da, a) };
            let t = if df == dt { 0. } else { df / (df - dt) };
            let d = sub(to, from);
            let mut q: V = std::array::from_fn(|i| from[i] + t * d[i]);
            let left = dot(sub(q, plane.point), plane.normal) / square;
            q = sub(q, scale(plane.normal, left));
            if !q.iter().all(|v| v.is_finite()) {
                return Err(MeshOpError::NonFinite);
            }
            points.push(q);
            rows.push(*self.rows.get(near as usize).ok_or(BAD)?);
        }
        let new = |a: u64, b: u64| crossed.binary_search(&edge(a, b)).map(|i| first + i as u64).map_err(|_| BAD);
        let mut parts: [Vec<(Tri, u64)>; 2] = [Vec::new(), Vec::new()];
        for &(t, source) in &self.triangles {
            let s = [side(t[0])?, side(t[1])?, side(t[2])?];
            let (up, down) = (s.contains(&Ordering::Greater), s.contains(&Ordering::Less));
            if !(up && down) {
                parts[usize::from(down)].push((t, source));
                continue;
            }
            let part = |o: Ordering| usize::from(o == Ordering::Less);
            if let Some(k) = s.iter().position(|o| *o == Ordering::Equal) {
                let [a, b, c] = [t[k], t[(k + 1) % 3], t[(k + 2) % 3]];
                let m = new(b, c)?;
                parts[part(s[(k + 1) % 3])].push(([a, b, m], source));
                parts[part(s[(k + 2) % 3])].push(([a, m, c], source));
                continue;
            }
            // The corner alone on its side.
            let k = if s[0] == s[1] {
                2
            } else if s[1] == s[2] {
                0
            } else {
                1
            };
            let [a, b, c] = [t[k], t[(k + 1) % 3], t[(k + 2) % 3]];
            let (ab, ac) = (new(a, b)?, new(a, c)?);
            parts[part(s[k])].push(([a, ab, ac], source));
            let get = |v: u64| points.get(v as usize).copied().ok_or(BAD);
            let square = |a: u64, b: u64| -> Result<f64> {
                let d = sub(get(a)?, get(b)?);
                Ok(dot(d, d))
            };
            let (one, two) = (square(ab, c)?, square(b, ac)?);
            let other = &mut parts[part(s[(k + 1) % 3])];
            // The new vertices have the highest numbers, so the lowest is b or c.
            if one < two || (one == two && c < b) {
                other.extend([([ab, b, c], source), ([ab, c, ac], source)]);
            } else {
                other.extend([([ab, b, ac], source), ([b, c, ac], source)]);
            }
        }
        let [up, down] = parts;
        Ok([compact(&points, &rows, up)?, compact(&points, &rows, down)?])
    }
}

fn compact(points: &[V], rows: &[usize], mut triangles: Vec<(Tri, u64)>) -> Result<Work> {
    let mut ids = vec![u64::MAX; points.len()];
    for v in triangles.iter().flat_map(|(t, _)| t) {
        *ids.get_mut(*v as usize).ok_or(BAD)? = 0;
    }
    let mut out = Work { points: Vec::new(), rows: Vec::new(), triangles: Vec::new() };
    for ((id, p), row) in ids.iter_mut().zip(points).zip(rows) {
        if *id == 0 {
            *id = out.points.len() as u64;
            out.points.push(*p);
            out.rows.push(*row);
        }
    }
    for (t, _) in &mut triangles {
        for v in t {
            *v = *ids.get(*v as usize).ok_or(BAD)?;
        }
    }
    out.triangles = triangles;
    Ok(out)
}

pub(crate) fn pick<T: Copy>(channel: &Option<Vec<T>>, rows: impl Iterator<Item = usize>) -> Option<Vec<T>> {
    let source = channel.as_ref()?;
    rows.map(|i| source.get(i).copied()).collect()
}

/// What a command did, for its record.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Cut {
    Plane(CutPlane, bool),
    HalfSpace(CutPlane),
    Box(CutBox),
}

/// A box: `x = r q + t` with `|q_i - c_i|` at most the half extent, given here by its limits in the
/// box frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CutBox {
    r: [V; 3],
    t: V,
    min: V,
    max: V,
}

impl CutBox {
    /// An axis-aligned box. Fails `scan.mesh.invalid_parameter` when it is inverted or not finite.
    pub fn aligned(min: V, max: V) -> Result<CutBox> {
        CutBox::oriented([[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]], [0.; 3], min, max)
    }
    /// A box with limits `min` and `max` in a frame with rotation `r` (rows) and origin `t`. The
    /// caller has checked that `r` is a rotation.
    pub fn oriented(r: [V; 3], t: V, min: V, max: V) -> Result<CutBox> {
        let finite = r.iter().flatten().chain(&t).chain(&min).chain(&max).all(|v| v.is_finite());
        if !finite || (0..3).any(|k| min[k] >= max[k]) {
            return Err(BAD);
        }
        Ok(CutBox { r, t, min, max })
    }

    /// The faces `-x, +x, -y, +y, -z, +z` with their normals out of the box.
    pub fn faces(&self) -> Result<[CutPlane; 6]> {
        let face = |k: usize| {
            let up = k % 2 == 1;
            let (axis, sign) = (k / 2, if up { 1. } else { -1. });
            let limit = if up { self.max[axis] } else { self.min[axis] };
            let column: V = self.r.map(|row| row[axis]);
            let point: V = std::array::from_fn(|i| self.t[i] + limit * column[i]);
            CutPlane::new(point, scale(column, sign))
        };
        Ok([face(0)?, face(1)?, face(2)?, face(3)?, face(4)?, face(5)?])
    }
}

impl OpParams for Cut {
    fn write(&self, w: &mut ParamsWriter) -> Result<()> {
        match self {
            Cut::Plane(p, up) => {
                p.write(w)?;
                w.str("side", if *up { "positive" } else { "negative" })
            }
            Cut::HalfSpace(p) => p.write(w),
            Cut::Box(b) => {
                let rows = [("r1", b.r[0]), ("r2", b.r[1]), ("r3", b.r[2]), ("t", b.t), ("min", b.min), ("max", b.max)];
                for (key, v) in rows {
                    for (axis, x) in ["x", "y", "z"].iter().zip(v) {
                        w.f64(&format!("{key}_{axis}"), x)?;
                    }
                }
                Ok(())
            }
        }
    }
}

/// The channels of the given rows.
pub(crate) fn pick_rows(source: &AttributeSet, kept: &[usize]) -> Result<AttributeSet> {
    let rows = || kept.iter().copied();
    let normal = match &source.normal {
        Some([x, y, z]) => {
            let column = |c: &Vec<f64>| rows().map(|i| c.get(i).copied()).collect::<Option<Vec<_>>>().ok_or(BAD);
            Some([column(x)?, column(y)?, column(z)?])
        }
        None => None,
    };
    Ok(AttributeSet {
        normal,
        intensity: pick(&source.intensity, rows()),
        colour: pick(&source.colour, rows()),
        scanner_id: pick(&source.scanner_id, rows()),
        timestamp_ns: pick(&source.timestamp_ns, rows()),
        quality: pick(&source.quality, rows()),
        scan_origins: source.scan_origins.clone(),
        grid: None,
    })
}

fn write(work: &Work, inputs: &[VerifiedMeshView<'_>], out: &mut MeshOpBuilder<'_, '_>) -> Result<()> {
    let mesh = inputs.first().ok_or(MeshOpError::NoInput)?.mesh();
    for &p in &work.points {
        out.add_vertex(p)?;
    }
    for &(t, source) in &work.triangles {
        out.derive_triangle(&[TriRef::new(0, source)], t)?;
    }
    out.set_vertex_attrs(pick_rows(mesh.vertex_attrs(), &work.rows)?);
    let from = || work.triangles.iter().map(|t| t.1 as usize);
    let attrs = mesh.triangle_attrs();
    out.set_triangle_attrs(TriangleAttrs {
        scanner_id: pick(&attrs.scanner_id, from()),
        quality: pick(&attrs.quality, from()),
    });
    Ok(())
}

macro_rules! operation {
    ($op:ident, $id:literal) => {
        struct $op<'a>(&'a Work);
        impl MeshOp for $op<'_> {
            const ID: &'static str = $id;
            const DETERMINISM: Determinism = Determinism::D0;
            type Params = Cut;
            fn run(&self, inputs: &[VerifiedMeshView<'_>], _: &Cut, out: &mut MeshOpBuilder<'_, '_>) -> Result<()> {
                write(self.0, inputs, out)
            }
        }
    };
}
operation!(PlaneOp, "mesh.cut_plane@1");
operation!(HalfSpaceOp, "mesh.clip_halfspace@1");
operation!(BoxOp, "mesh.clip_box@1");

fn publish(input: VerifiedMeshView<'_>, work: &Work, cut: Cut) -> Result<MeshOpOutput> {
    if work.triangles.is_empty() {
        return Err(EMPTY);
    }
    match cut {
        Cut::Plane(..) => Registered::new(PlaneOp(work))?.run(&[input], &cut),
        Cut::HalfSpace(_) => Registered::new(HalfSpaceOp(work))?.run(&[input], &cut),
        Cut::Box(_) => Registered::new(BoxOp(work))?.run(&[input], &cut),
    }
}

/// Which part of a plane cut to keep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Positive,
    Negative,
    /// The positive, then the negative part.
    Both,
}

/// `mesh.cut_plane@1`. An empty kept part fails `scan.mesh.empty_result`.
pub fn cut_plane(input: VerifiedMeshView<'_>, plane: &CutPlane, side: Side) -> Result<Vec<MeshOpOutput>> {
    let [up, down] = Work::new(input.mesh())?.split(plane)?;
    let mut out = Vec::new();
    if side != Side::Negative {
        out.push(publish(input, &up, Cut::Plane(*plane, true))?);
    }
    if side != Side::Positive {
        out.push(publish(input, &down, Cut::Plane(*plane, false))?);
    }
    Ok(out)
}

/// `mesh.clip_halfspace@1`: keeps the side opposite the normal.
pub fn clip_halfspace(input: VerifiedMeshView<'_>, plane: &CutPlane) -> Result<MeshOpOutput> {
    let [_, down] = Work::new(input.mesh())?.split(plane)?;
    publish(input, &down, Cut::HalfSpace(*plane))
}

/// `mesh.clip_box@1`: keeps what is inside the box.
pub fn clip_box(input: VerifiedMeshView<'_>, bounds: &CutBox) -> Result<MeshOpOutput> {
    let mut work = Work::new(input.mesh())?;
    for face in bounds.faces()? {
        let [_, down] = work.split(&face)?;
        work = down;
    }
    publish(input, &work, Cut::Box(*bounds))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1/3 and 0.1 are not exact in binary, so these sums are nonzero only in the last bits.
    #[test]
    fn the_side_is_exact_where_rounding_gives_zero() {
        let plane = |p, n| CutPlane::new(p, n).unwrap_or(CutPlane { point: [0.; 3], normal: [0.; 3] });
        let e = f64::EPSILON;
        // n . x = (1 + e)(1 + e) - (1 + 2 e) = e^2 > 0, which every rounding loses.
        let p = plane([0.; 3], [1. + e, -1., 0.]);
        assert_eq!(p.side([1. + e, 1. + 2. * e, 0.]), Ordering::Greater);
        assert_eq!(p.side([-1. - e, -1. - 2. * e, 0.]), Ordering::Less);
        assert_eq!(p.side([1., 1. + e, 5.]), Ordering::Equal);
        assert_eq!(plane([0.1, 0.2, 0.3], [1., 1., 1.]).side([0.3, 0.2, 0.1]), Ordering::Equal);
        assert_eq!(plane([0., 0., 7.], [0., 0., 2.]).side([1., 2., 7. + 1e-15]), Ordering::Greater);
        assert!(CutPlane::new([0.; 3], [0.; 3]).is_err());
        assert!(CutPlane::new([f64::NAN, 0., 0.], [0., 0., 1.]).is_err());
    }
}
