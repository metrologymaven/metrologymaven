//! Surfaces. A sweep of a line or an arc becomes the plane, cylinder, cone, sphere or torus that
//! it is, where that differs from it by no more than [`EXACT_M`]; else it stays a sweep, which
//! the STEP reader's builder turns into a B-spline.

use core::f64::consts::{FRAC_PI_2, TAU};

use fid_geo_nurbs::{NurbsSurface, NurbsSurfaceParts, Surface};
use fid_num::f;

use super::geom::{
    across, axpy, cross, dist, dot, finite, iso, lerp, lift, norm, scale, split_weights, sub, unit, Mat, Piece, Shape,
    H, P3, SAME_M,
};
use super::read::{bernstein, chain, out, range, Args, Read, Reader};

/// Largest distance of a sweep from the analytic surface that replaces it.
const EXACT_M: f64 = 1e-9;
/// An angle this close to a full turn is one: writers round it to six digits.
const FULL_TURN: f64 = 2e-5;
/// Offsets and other surfaces inside one another.
const MAX_NEST: usize = 8;

/// An origin with two perpendicular unit directions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Axes {
    pub o: P3,
    pub z: P3,
    pub x: P3,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Srf {
    Plane(Axes),
    Cylinder(Axes, f64),
    /// Radius at the origin and half angle; it grows along the axis.
    Cone(Axes, f64, f64),
    Sphere(Axes, f64),
    Torus(Axes, f64, f64),
    Nurbs(Box<NurbsSurface>),
    /// A curve along a vector.
    Extrude(Piece, P3),
    /// A curve about the axis through the point along the direction.
    Revolve(Piece, P3, P3),
    Offset(Box<Srf>, f64),
}

/// The edge that a surface has by itself.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Natural {
    Loop(Vec<Piece>),
    /// Closed in every direction: a sphere, a torus. Between two poles it has a seam, run there
    /// and back.
    Whole(Option<Vec<Piece>>),
    /// None that is finite.
    Unbounded,
}

/// A surface as a face uses it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Surf {
    pub srf: Srf,
    /// Whether the normal of [`Srf`] in STEP's sense is that of the entity, after a mirror.
    pub agrees: bool,
    pub natural: Natural,
    /// The part of each parameter that the entity covers, on a sphere or a torus.
    pub span: [Option<[f64; 2]>; 2],
    /// The parameter range of a B-spline surface, where its own parameters are those of the
    /// entity.
    pub own_parameters: bool,
}

impl Srf {
    /// Turns the start of the first angle to `seam`, where that lies in a plane with the axis.
    pub fn start_at(&mut self, seam: &Piece) {
        let (Srf::Cylinder(at, _) | Srf::Cone(at, _, _) | Srf::Sphere(at, _)) = self else { return };
        let radial = |p: P3| {
            let q = sub(p, at.o);
            axpy(q, -dot(q, at.z), at.z)
        };
        let Some(x) = unit(radial(seam.part(0.5))) else { return };
        let side = cross(at.z, x);
        if [0.0, 0.25, 0.75, 1.0].iter().all(|&s| {
            let r = radial(seam.part(s));
            dot(r, side).abs() <= SAME_M && dot(r, x) >= -SAME_M
        }) {
            at.x = x;
        }
    }

    /// A point with the normal as STEP defines it for this surface, not normalised.
    pub fn normal(&self) -> Option<(P3, P3)> {
        let got = match self {
            Srf::Plane(a) => (a.o, a.z),
            Srf::Cylinder(a, r) => (axpy(a.o, *r, a.x), a.x),
            Srf::Cone(a, r, half) => {
                let n = axpy(scale(f::cos(*half).ok()?, a.x), -f::sin(*half).ok()?, a.z);
                (axpy(a.o, *r, a.x), n)
            }
            Srf::Sphere(a, r) => (axpy(a.o, *r, a.x), a.x),
            Srf::Torus(a, major, minor) => (axpy(a.o, major + minor, a.x), a.x),
            Srf::Nurbs(n) => {
                let ((u0, u1), (v0, v1)) = n.domain();
                let d = n.eval(0.5 * (u0 + u1), 0.5 * (v0 + v1), 1).ok()?;
                (d.p, cross(d.su?, d.sv?))
            }
            Srf::Extrude(c, v) => {
                let t = c.range[0] + 0.37 * (c.range[1] - c.range[0]);
                (c.at(t), cross(c.tangent(t), *v))
            }
            Srf::Revolve(c, a, d) => {
                let t = c.range[0] + 0.37 * (c.range[1] - c.range[0]);
                let p = c.at(t);
                (p, cross(cross(*d, sub(p, *a)), c.tangent(t)))
            }
            Srf::Offset(b, _) => return b.normal(),
        };
        (finite(got.0) && norm(got.1) > 0.0).then_some(got)
    }
}

impl Srf {
    /// How far `p` lies from the surface, along its normal in STEP's sense; `None` where that is
    /// not simple.
    fn height(&self, p: P3) -> Option<f64> {
        let split = |a: &Axes| {
            let q = sub(p, a.o);
            let h = dot(q, a.z);
            (norm(axpy(q, -h, a.z)), h)
        };
        Some(match self {
            Srf::Plane(a) => dot(sub(p, a.o), a.z),
            Srf::Cylinder(a, r) => split(a).0 - r,
            Srf::Cone(a, r, half) => {
                let (d, h) = split(a);
                (d - r) * f::cos(*half).ok()? - h * f::sin(*half).ok()?
            }
            Srf::Sphere(a, r) => dist(p, a.o) - r,
            Srf::Torus(a, major, minor) => {
                let (d, h) = split(a);
                f::hypot(d - major, h).ok()? - minor
            }
            _ => return None,
        })
    }
}

impl Surf {
    /// Puts an offset on the side of its basis where the edges of the face are, if they say so:
    /// writers do not agree on where the vector of the entity is compared.
    pub fn side_of_edges(&mut self, edges: &[Piece]) {
        let Srf::Offset(base, by) = &mut self.srf else { return };
        let off = |by: f64| {
            let one = |p: &Piece| [0.0, 0.3, 0.7].map(|s| base.height(p.part(s)).map(|h| (h - by).abs()));
            edges.iter().flat_map(one).try_fold(0.0, |m: f64, h| Some(m.max(h?)))
        };
        if let (Some(here), Some(there)) = (off(*by), off(-*by)) {
            if there < here {
                *by = -*by;
            }
        }
    }
}

/// Rotates `p` by an angle about the axis.
fn about(p: P3, a: P3, d: P3, angle: f64) -> P3 {
    let foot = axpy(a, dot(sub(p, a), d), d);
    let r = sub(p, foot);
    let (s, c) = (f::sin(angle).unwrap_or(f64::NAN), f::cos(angle).unwrap_or(f64::NAN));
    axpy(axpy(foot, c, r), s, cross(d, r))
}

fn turned(p: &Piece, a: P3, d: P3, angle: f64) -> Piece {
    let dir = |v: P3| sub(about(axpy(a, 1.0, v), a, d, angle), a);
    let shape = match &p.shape {
        Shape::Line(q, r) => Shape::Line(about(*q, a, d, angle), about(*r, a, d, angle)),
        Shape::Conic { c, x, y, a: ra, b } => {
            Shape::Conic { c: about(*c, a, d, angle), x: dir(*x), y: dir(*y), a: *ra, b: *b }
        }
        Shape::Nurbs(n) => {
            let mut parts = n.clone().into_parts();
            parts.ctrl.iter_mut().for_each(|q| *q = about(*q, a, d, angle));
            match fid_geo_nurbs::NurbsCurve::new(parts) {
                Ok(c) => Shape::Nurbs(c),
                Err(_) => p.shape.clone(),
            }
        }
    };
    Piece { shape, range: p.range, from: p.from }
}

fn moved(p: &Piece, by: P3) -> Piece {
    let shape = match &p.shape {
        Shape::Line(q, r) => Shape::Line(axpy(*q, 1.0, by), axpy(*r, 1.0, by)),
        Shape::Conic { c, x, y, a, b } => Shape::Conic { c: axpy(*c, 1.0, by), x: *x, y: *y, a: *a, b: *b },
        Shape::Nurbs(n) => {
            let mut parts = n.clone().into_parts();
            parts.ctrl.iter_mut().for_each(|q| *q = axpy(*q, 1.0, by));
            match fid_geo_nurbs::NurbsCurve::new(parts) {
                Ok(c) => Shape::Nurbs(c),
                Err(_) => p.shape.clone(),
            }
        }
    };
    Piece { shape, range: p.range, from: p.from }
}

/// The circle that `p` runs on about the axis, from `t0` to `t1`; `None` on the axis.
fn ring(p: P3, a: P3, d: P3, t0: f64, t1: f64, from: u32) -> Option<Piece> {
    let c = axpy(a, dot(sub(p, a), d), d);
    let r = dist(p, c);
    if r <= SAME_M {
        return None;
    }
    let x = unit(sub(about(p, a, d, t0), c))?;
    Some(Piece { shape: Shape::Conic { c, x, y: cross(d, x), a: r, b: r }, range: [0.0, t1 - t0], from })
}

/// Four sides with those left out that are a point.
fn sides(all: Vec<Option<Piece>>) -> Natural {
    let l: Vec<Piece> = all.into_iter().flatten().filter(|p| !p.is_point(SAME_M)).collect();
    if l.is_empty() {
        Natural::Whole(None)
    } else {
        Natural::Loop(l)
    }
}

fn same_course(a: &Piece, b: &Piece) -> bool {
    [0.0, 0.3, 0.5, 0.8, 1.0].iter().all(|&s| dist(a.part(s), b.part(s)) <= SAME_M)
}

/// A row of a surface that is no longer than this, or a point that lies so near to the axis, is a
/// pole: ends are joined over at least as much.
const POLE_GAP_M: f64 = 1e-6;

/// The boundary of a B-spline surface over a part of its domain.
fn net_boundary(n: &NurbsSurface, [u0, u1]: [f64; 2], [v0, v1]: [f64; 2], from: u32) -> Natural {
    let side = |fixed_v: bool, at: f64, r: [f64; 2]| iso(n, fixed_v, at, r).map(|c| Piece::nurbs(c, from));
    let (Some(low), Some(high)) = (side(true, v0, [u0, u1]), side(true, v1, [u0, u1])) else {
        return Natural::Unbounded;
    };
    let (Some(left), Some(right)) = (side(false, u0, [v0, v1]), side(false, u1, [v0, v1])) else {
        return Natural::Unbounded;
    };
    let closed_u = same_course(&left, &right);
    let closed_v = same_course(&low, &high);
    let poles = low.is_point(POLE_GAP_M) && high.is_point(POLE_GAP_M);
    let poles_u = left.is_point(POLE_GAP_M) && right.is_point(POLE_GAP_M);
    if closed_u && closed_v && !poles && !poles_u {
        return Natural::Whole(None);
    }
    let straight = |p: Piece| -> Vec<Piece> {
        match p.shape {
            Shape::Nurbs(c) => super::geom::smooth_pieces(c, from),
            _ => vec![p],
        }
    };
    let back = |p: Piece| -> Vec<Piece> {
        let mut v: Vec<Piece> = straight(p).iter().map(Piece::reversed).collect();
        v.reverse();
        v
    };
    let mut all = Vec::new();
    for (p, turn) in [(low, false), (right, false), (high, true), (left, true)] {
        if !p.is_point(POLE_GAP_M) {
            all.extend(if turn { back(p) } else { straight(p) });
        }
    }
    if all.is_empty() {
        Natural::Unbounded
    } else if (closed_u && poles) || (closed_v && poles_u) {
        Natural::Whole(Some(all))
    } else {
        Natural::Loop(all)
    }
}

impl Surf {
    /// The seam of a surface that is closed between two poles, for a face that has only `holes`
    /// in it: the builder needs one to know that the face is not inside a hole. A sphere may
    /// have its axis anywhere, so it gets one whose poles and seam are far from the holes.
    /// `None` where a hole meets the seam, or the surface has none.
    pub fn seam(&mut self, holes: &[Vec<Piece>], from: u32) -> Option<Vec<Piece>> {
        const POINTS: u32 = 32;
        let loops: Vec<Vec<P3>> = holes
            .iter()
            .map(|l| l.iter().flat_map(|p| (0..POINTS).map(|i| p.part(f64::from(i) / f64::from(POINTS)))).collect())
            .collect();
        let next = |l: &[P3], i: usize| l.get((i + 1) % l.len().max(1)).copied().unwrap_or([f64::NAN; 3]);
        let coarse =
            loops.iter().flat_map(|l| l.iter().enumerate().map(|(i, &p)| dist(p, next(l, i)))).fold(0.0, f64::max);
        let clear = |seam: &Piece| {
            loops.iter().flatten().filter_map(|&q| seam.project(q)).map(|p| p.1).fold(f64::INFINITY, f64::min)
        };
        let Srf::Sphere(at, r) = &mut self.srf else {
            let Natural::Whole(Some(s)) = &self.natural else { return None };
            return s.iter().all(|p| clear(p) > coarse).then(|| s.clone());
        };
        let y = cross(at.z, at.x);
        let mut best: Option<(f64, Piece, Axes)> = None;
        for z in [
            at.z,
            at.x,
            y,
            axpy(at.z, 1.0, at.x),
            axpy(at.z, -1.0, at.x),
            axpy(at.z, 1.0, y),
            axpy(at.z, -1.0, y),
            axpy(at.x, 1.0, y),
            axpy(at.x, -1.0, y),
        ] {
            let z = unit(z)?;
            let (x, y) = (across(z), cross(z, across(z)));
            // Each hole must leave out both poles and less than half of the sphere.
            let small = loops.iter().all(|l| {
                let place = |p: P3| {
                    let q = sub(p, at.o);
                    Some((f::atan2(dot(q, y), dot(q, x)).ok()?, dot(q, z) / *r))
                };
                let mut turn = 0.0;
                let mut area = 0.0;
                for (i, &p) in l.iter().enumerate() {
                    let (Some((a, h)), Some((b, k))) = (place(p), place(next(l, i))) else { return false };
                    let d = b - a - ((b - a) / TAU).round() * TAU;
                    turn += d;
                    area += 0.5 * (h + k) * d;
                }
                turn.abs() < 1.0 && area.abs() < TAU
            });
            if !small {
                continue;
            }
            for i in 0..24 {
                let angle = TAU * f64::from(i) / 24.0;
                let x = axpy(scale(f::cos(angle).ok()?, x), f::sin(angle).ok()?, y);
                let up = Piece {
                    shape: Shape::Conic { c: at.o, x, y: z, a: *r, b: *r },
                    range: [-FRAC_PI_2, FRAC_PI_2],
                    from,
                };
                let near = clear(&up);
                if near > coarse && best.as_ref().map_or(true, |b| near > b.0) {
                    best = Some((near, up, Axes { o: at.o, z, x }));
                }
            }
        }
        let (_, up, axes) = best?;
        *at = axes;
        self.span = [None, None];
        Some(vec![up.reversed(), up])
    }
}

fn analytic(srf: Srf, wanted: P3, natural: Natural) -> Surf {
    let agrees = srf.normal().map_or(true, |(_, n)| dot(n, wanted) > 0.0);
    Surf { srf, agrees, natural, span: [None, None], own_parameters: false }
}

impl Reader<'_> {
    /// A surface under `m` and its own matrix.
    pub fn surface(&mut self, de: u32, from: u32, m: &Mat, nest: usize) -> Read<Surf> {
        let (d, a) = self.get(de, from)?;
        let own = self.matrix(de)?;
        let m = m.after(&own);
        let made = match d.entity_type {
            108 if d.form == -1 => return out("unsupported", "hole", de),
            108 => self.plane(&a, &m)?,
            114 => self.spline_net(&a, &m)?,
            118 => self.ruled(&a, d.form, &m)?,
            120 => self.revolved(&a, &m)?,
            122 => self.tabulated(&a, &m)?,
            128 => self.net(&a, &m)?,
            140 => {
                if nest >= MAX_NEST {
                    return out("malformed", "nesting", de);
                }
                let base = self.surface(a.must(4)?, de, &m, nest + 1)?;
                let toward = m.dir(a.point(0)?);
                let by = a.real(3)? * self.k;
                let Some((_, n)) = base.srf.normal() else { return out("malformed", "normal", de) };
                let side = dot(n, toward);
                if !by.is_finite() {
                    return out("malformed", "offset_direction", de);
                }
                let whole = matches!(base.natural, Natural::Whole(_));
                let natural = if whole { Natural::Whole(None) } else { Natural::Unbounded };
                let by = if side > 0.0 { by } else { -by };
                Surf { srf: Srf::Offset(Box::new(base.srf), by), natural, own_parameters: false, ..base }
            }
            190 | 192 | 194 | 196 | 198 => self.quadric(d.entity_type, &a, &m)?,
            _ => return out("unsupported", "", de),
        };
        Ok(made)
    }

    /// 108: A x + B y + C z = D, a boundary curve and where to show a sign.
    fn plane(&mut self, a: &Args<'_>, m: &Mat) -> Read<Surf> {
        let n = a.point(0)?;
        let l = norm(n);
        let Some(z) = unit(n) else { return out("malformed", "plane", a.de) };
        let o = m.point(scale(self.k * a.real(3)? / l, z));
        let z = m.dir(z);
        let natural = match a.pointer(4)? {
            Some(c) => Natural::Loop(self.curve(c, a.de, m, true, 0)?),
            None => Natural::Unbounded,
        };
        Ok(analytic(Srf::Plane(Axes { o, z, x: across(z) }), z, natural))
    }

    /// The point of a point entity (116) under `m`.
    pub fn point_entity(&mut self, de: u32, from: u32, m: &Mat) -> Read<P3> {
        let (d, a) = self.get(de, from)?;
        if d.entity_type != 116 {
            return out("malformed", "point", de);
        }
        let own = self.matrix(de)?;
        self.place(&a, 0, &m.after(&own))
    }

    fn direction_entity(&mut self, de: u32, from: u32, m: &Mat) -> Read<P3> {
        let (d, a) = self.get(de, from)?;
        if d.entity_type != 123 {
            return out("malformed", "direction", de);
        }
        let own = self.matrix(de)?;
        match unit(m.after(&own).dir(a.point(0)?)) {
            Some(u) => Ok(u),
            None => out("malformed", "direction", de),
        }
    }

    /// 190 to 198: plane, cylinder, cone, sphere and torus.
    fn quadric(&mut self, t: i32, a: &Args<'_>, m: &Mat) -> Read<Surf> {
        let de = a.de;
        let o = self.point_entity(a.must(0)?, de, m)?;
        let k = self.k;
        let size = move |v: f64| if v > 0.0 && (v * k).is_finite() { Ok(v * k) } else { out("malformed", "size", de) };
        // Where the axis and the reference direction stand, by type.
        let (axis_at, ref_at) = match t {
            190 => (1, 2),
            192 => (1, 3),
            194 => (1, 4),
            196 => (2, 3),
            _ => (1, 4),
        };
        let z = match a.pointer(axis_at)? {
            Some(d) => self.direction_entity(d, de, m)?,
            None if t == 196 => m.dir([0.0, 0.0, 1.0]),
            None => return out("malformed", "direction", de),
        };
        let x = match a.pointer(ref_at)? {
            Some(d) => {
                let v = self.direction_entity(d, de, m)?;
                unit(axpy(v, -dot(v, z), z)).unwrap_or_else(|| across(z))
            }
            None => across(z),
        };
        let at = Axes { o, z, x };
        let (srf, natural) = match t {
            190 => (Srf::Plane(at), Natural::Unbounded),
            192 => (Srf::Cylinder(at, size(a.real(2)?)?), Natural::Unbounded),
            194 => {
                let r = a.real(2)?;
                let half = a.real(3)?.to_radians();
                if !(half > 0.0 && half < FRAC_PI_2 && r >= 0.0 && (r * k).is_finite()) {
                    return out("malformed", "size", de);
                }
                (Srf::Cone(at, r * k, half), Natural::Unbounded)
            }
            196 => (Srf::Sphere(at, size(a.real(1)?)?), Natural::Whole(None)),
            _ => (Srf::Torus(at, size(a.real(2)?)?, size(a.real(3)?)?), Natural::Whole(None)),
        };
        Ok(Surf { srf, agrees: true, natural, span: [None, None], own_parameters: false })
    }

    /// One curve to sweep. A composite one would need its pieces brought to one form.
    fn generatrix(&mut self, de: u32, from: u32, m: &Mat) -> Read<Piece> {
        let mut c = self.curve(de, from, m, false, 0)?;
        match (c.pop(), c.is_empty()) {
            (Some(p), true) => Ok(p),
            (None, _) => out("malformed", "curve_without_length", de),
            _ => out("unsupported", "composite_generatrix", de),
        }
    }

    /// 122: a curve and the end of the line that starts at its start.
    fn tabulated(&mut self, a: &Args<'_>, m: &Mat) -> Read<Surf> {
        let c = self.generatrix(a.must(0)?, a.de, m)?;
        let v = sub(self.place(a, 1, m)?, c.start());
        let Some(along) = unit(v) else { return out("malformed", "direction", a.de) };
        let t = c.range[0] + 0.37 * (c.range[1] - c.range[0]);
        let wanted = scale(m.det(), cross(c.tangent(t), v));
        let far = moved(&c, v);
        let up = |p: P3| Some(Piece::line(p, axpy(p, 1.0, v), a.de));
        let natural =
            sides(vec![Some(c.clone()), up(c.end()), Some(far.reversed()), up(c.start()).map(|p| p.reversed())]);
        let srf = match &c.shape {
            Shape::Line(p, q) => match unit(cross(sub(*q, *p), v)) {
                Some(z) => Some(Srf::Plane(Axes { o: *p, z, x: unit(sub(*q, *p)).unwrap_or(along) })),
                None => return out("malformed", "direction", a.de),
            },
            Shape::Conic { c: o, x, y, a: r, b } if r == b => {
                let z = cross(*x, *y);
                (norm(cross(z, along)) * r.max(norm(v)) <= EXACT_M)
                    .then_some(Srf::Cylinder(Axes { o: *o, z, x: *x }, *r))
            }
            _ => None,
        };
        // At the point where the wanted normal was taken, not at that of the surface itself.
        if let Some(Srf::Cylinder(at, r)) = srf {
            let outward = sub(c.at(t), at.o);
            let agrees = dot(outward, wanted) > 0.0;
            return Ok(Surf { srf: Srf::Cylinder(at, r), agrees, natural, span: [None, None], own_parameters: false });
        }
        let srf = srf.unwrap_or(Srf::Extrude(c, v));
        Ok(analytic(srf, wanted, natural))
    }

    /// 120: an axis (a line), a curve, and the angles from which to which it turns.
    fn revolved(&mut self, a: &Args<'_>, m: &Mat) -> Read<Surf> {
        let de = a.de;
        let axis_de = a.must(0)?;
        let axis = self.generatrix(axis_de, de, m)?;
        let Shape::Line(foot, tip) = axis.shape else { return out("malformed", "axis", axis_de) };
        let Some(d) = unit(sub(tip, foot)) else { return out("malformed", "axis", axis_de) };
        // Under a mirror the turn runs the other way about the mirrored axis.
        let d = scale(m.det().signum(), d);
        let c = self.generatrix(a.must(1)?, de, m)?;
        let (sa, ta) = (a.real(2)?, a.real(3)?);
        let sweep = ta - sa;
        if !(sweep > 1e-12 && sweep <= TAU + FULL_TURN && sa.abs() < 1e6) {
            return out("malformed", "angles", de);
        }
        let full = (sweep - TAU).abs() <= FULL_TURN;
        let ta = if full { sa + TAU } else { ta };
        let t = c.range[0] + 0.37 * (c.range[1] - c.range[0]);
        let p = c.at(t);
        let wanted = scale(m.det().signum(), cross(c.tangent(t), cross(d, sub(p, foot))));
        let on_axis = |q: P3| norm(cross(sub(q, foot), d)) <= POLE_GAP_M;
        let natural = if full && on_axis(c.start()) && on_axis(c.end()) {
            let seam = turned(&c, foot, d, sa);
            Natural::Whole(Some(vec![seam.reversed(), seam]))
        } else if full && dist(c.start(), c.end()) <= SAME_M {
            Natural::Whole(None)
        } else {
            sides(vec![
                Some(turned(&c, foot, d, sa)),
                ring(c.end(), foot, d, sa, ta, de),
                Some(turned(&c, foot, d, ta).reversed()),
                ring(c.start(), foot, d, sa, ta, de).map(|r| r.reversed()),
            ])
        };
        let made = match &c.shape {
            Shape::Line(p, q) => of_line(*p, *q, foot, d),
            Shape::Conic { c: o, x, y, a: r, b } if r == b => of_arc(&c, *o, cross(*x, *y), *r, foot, d),
            _ => None,
        };
        let Some((mut srf, span)) = made else {
            let c = match (&c.shape, c.to_nurbs()) {
                (Shape::Nurbs(_), _) => c,
                (_, Some(n)) => Piece::nurbs(n, c.from),
                _ => return out("malformed", "curve", de),
            };
            let srf = Srf::Revolve(c, foot, d);
            let agrees = m.mirrors();
            return Ok(Surf { srf, agrees, natural, span: [None, None], own_parameters: false });
        };
        let outward = match &srf {
            Srf::Plane(at) => at.z,
            Srf::Cylinder(at, _) => sub(p, axpy(at.o, dot(sub(p, at.o), at.z), at.z)),
            Srf::Cone(at, _, half) => {
                let r = sub(p, axpy(at.o, dot(sub(p, at.o), at.z), at.z));
                let tan = f::tan(*half).unwrap_or(f64::NAN);
                axpy(r, -norm(r) * tan, at.z)
            }
            Srf::Torus(at, major, _) => {
                let r = sub(p, axpy(at.o, dot(sub(p, at.o), at.z), at.z));
                sub(p, axpy(at.o, *major, unit(r).unwrap_or([0.0; 3])))
            }
            Srf::Sphere(at, _) => sub(p, at.o),
            _ => wanted,
        };
        // The angle of the surface starts where that of the entity does, so that a seam in the
        // file is the seam of the surface.
        if let Srf::Cylinder(at, _) | Srf::Cone(at, _, _) | Srf::Sphere(at, _) | Srf::Torus(at, _, _) = &mut srf {
            at.x = sub(about(axpy(foot, 1.0, at.x), foot, d, sa), foot);
        }
        let span = [span.map(|_| [0.0, sweep]), span];
        Ok(Surf { srf, agrees: dot(outward, wanted) > 0.0, natural, span, own_parameters: false })
    }

    /// 118: between two curves. Exact where both have the same parameters.
    fn ruled(&mut self, a: &Args<'_>, form: i32, m: &Mat) -> Read<Surf> {
        let de = a.de;
        let one = self.generatrix(a.must(0)?, de, m)?;
        let mut two = self.generatrix(a.must(1)?, de, m)?;
        if a.int(2)? == 1 {
            two = two.reversed();
        }
        let (Some(p), Some(q)) = (one.to_nurbs(), two.to_nurbs()) else { return out("malformed", "curve", de) };
        let (k, l) = (p.knots().as_slice(), q.knots().as_slice());
        let ((u0, u1), (w0, w1)) = (p.domain(), q.domain());
        let part = |x: f64, a: f64, b: f64| (x - a) / (b - a);
        let alike = p.degree() == q.degree()
            && k.len() == l.len()
            && k.iter().zip(l).all(|(x, y)| (part(*x, u0, u1) - part(*y, w0, w1)).abs() <= 1e-9);
        if !alike || (form == 0 && !paired_by_length(&one, &two)) {
            return out("unsupported", if form == 0 { "ruled_by_arc_length" } else { "ruled_pairing" }, de);
        }
        let weight = |w: Option<&[f64]>, i: usize| w.and_then(|w| w.get(i).copied()).unwrap_or(1.0);
        let mut c: Vec<H> = Vec::with_capacity(2 * p.ctrl().len());
        for (i, (&x, &y)) in p.ctrl().iter().zip(q.ctrl()).enumerate() {
            c.push(lift(x, weight(p.weights(), i)));
            c.push(lift(y, weight(q.weights(), i)));
        }
        let (ctrl, weights) = split_weights(&c);
        let parts = NurbsSurfaceParts {
            degree_u: p.degree(),
            degree_v: 1,
            // The parameters of the entity run from 0 to 1 on both curves.
            knots_u: k.iter().map(|x| if *x == u1 { 1.0 } else { part(*x, u0, u1) }).collect(),
            knots_v: vec![0.0, 0.0, 1.0, 1.0],
            n_u: p.ctrl().len(),
            n_v: 2,
            ctrl,
            weights,
            periodic_u: false,
            periodic_v: false,
        };
        // The first parameter of the entity goes with the length of the curves, or with their
        // own, which for an arc is the angle: that of the B-spline is neither unless it is a line.
        let line = |c: &Piece| matches!(c.shape, Shape::Line(..));
        let same = |c: &Piece| line(c) || (form == 1 && matches!(c.shape, Shape::Nurbs(_)));
        let own_parameters = same(&one) && same(&two);
        Ok(Surf { own_parameters, ..self.net_of(parts, a, None, m)? })
    }

    fn net_of(&self, parts: NurbsSurfaceParts, a: &Args<'_>, at: Option<usize>, m: &Mat) -> Read<Surf> {
        let n = match NurbsSurface::new(parts) {
            Ok(n) => n,
            Err(e) => return out("geometry_refused", e.code(), a.de),
        };
        let ((u0, u1), (v0, v1)) = n.domain();
        let (u, v) = match at {
            Some(i) => {
                let (u, v) = (range(a, i, u0, u1), range(a, i + 2, v0, v1));
                ([u.0, u.1], [v.0, v.1])
            }
            None => ([u0, u1], [v0, v1]),
        };
        let natural = net_boundary(&n, u, v, a.de);
        Ok(Surf {
            srf: Srf::Nurbs(Box::new(n)),
            agrees: !m.mirrors(),
            natural,
            span: [None, None],
            own_parameters: true,
        })
    }

    /// 128: K1, K2, M1, M2, five flags, the knots, weights and points (first index fastest),
    /// and the ranges.
    fn net(&mut self, a: &Args<'_>, m: &Mat) -> Read<Surf> {
        let (k1, k2) = (a.count(0, 1)?, a.count(1, 1)?);
        let (m1, m2) = (a.count(2, 1)?, a.count(3, 1)?);
        let (n1, n2) = (k1 + 1, k2 + 1);
        if n1.checked_mul(n2).and_then(|n| n.checked_mul(4)).map_or(true, |n| n > a.p.len()) {
            return out("malformed", "count", a.de);
        }
        let knots_u = a.reals(9, k1 + m1 + 2)?;
        let at = 9 + k1 + m1 + 2;
        let knots_v = a.reals(at, k2 + m2 + 2)?;
        let w = at + k2 + m2 + 2;
        let x = w + n1 * n2;
        let mut c: Vec<H> = Vec::with_capacity(n1 * n2);
        for i in 0..n1 {
            for j in 0..n2 {
                let q = j * n1 + i;
                let weight = a.real(w + q)?;
                if !(weight > 0.0 && weight.is_finite()) {
                    return out("geometry_refused", "bad_weight", a.de);
                }
                c.push(lift(self.place(a, x + 3 * q, m)?, weight));
            }
        }
        let (ctrl, weights) = split_weights(&c);
        let parts = NurbsSurfaceParts {
            degree_u: m1,
            degree_v: m2,
            knots_u,
            knots_v,
            n_u: n1,
            n_v: n2,
            ctrl,
            weights,
            periodic_u: false,
            periodic_v: false,
        };
        self.net_of(parts, a, Some(x + 3 * n1 * n2), m)
    }

    /// 114: CTYPE, PTYPE, M, N, the breakpoints of both, then 48 coefficients per patch. After
    /// the patches of a row, and after the last row, stand patches without meaning.
    fn spline_net(&mut self, a: &Args<'_>, m: &Mat) -> Read<Surf> {
        let (nu, nv) = (a.count(2, 48)?, a.count(3, 48)?);
        if nu == 0 || nv == 0 {
            return out("malformed", "count", a.de);
        }
        let tu = a.reals(4, nu + 1)?;
        let tv = a.reals(5 + nu, nv + 1)?;
        let first = 6 + nu + nv;
        let there = a.p.len().saturating_sub(first);
        let need = |rows: usize, cols: usize| rows.saturating_mul(cols).saturating_mul(48);
        let row = if there >= need(nu, nv + 1) {
            nv + 1
        } else if there >= need(nu, nv) {
            nv
        } else {
            return out("malformed", "count", a.de);
        };
        let (rows, cols) = (3 * nu + 1, 3 * nv + 1);
        let mut ctrl = vec![[f64::NAN; 3]; rows * cols];
        let step = |t: &[f64], i: usize| match (t.get(i), t.get(i + 1)) {
            (Some(a), Some(b)) => b - a,
            _ => f64::NAN,
        };
        for i in 0..nu {
            for j in 0..nv {
                let at = first + 48 * (i * row + j);
                let mut patch = [[[0.0; 3]; 4]; 4];
                for axis in 0..3 {
                    // Powers of the first parameter are fastest.
                    let mut half = [[0.0; 4]; 4];
                    for (q, h) in half.iter_mut().enumerate() {
                        *h = bernstein(&a.reals(at + 16 * axis + 4 * q, 4)?, step(&tu, i));
                    }
                    for (p, line) in patch.iter_mut().enumerate() {
                        let along = half.map(|h| h[p]);
                        for (point, v) in line.iter_mut().zip(bernstein(&along, step(&tv, j))) {
                            point[axis] = v;
                        }
                    }
                }
                for (p, line) in patch.iter().enumerate() {
                    for (q, point) in line.iter().enumerate() {
                        if let Some(c) = ctrl.get_mut((3 * i + p) * cols + 3 * j + q) {
                            *c = m.point(scale(self.k, *point));
                        }
                    }
                }
            }
        }
        let knots = |t: &[f64]| -> Vec<f64> {
            let ends = [t.first().copied(), t.last().copied()];
            let mut k: Vec<f64> = t.iter().flat_map(|&x| [x; 3]).collect();
            if let [Some(a), Some(b)] = ends {
                k.insert(0, a);
                k.push(b);
            }
            k
        };
        let parts = NurbsSurfaceParts {
            degree_u: 3,
            degree_v: 3,
            knots_u: knots(&tu),
            knots_v: knots(&tv),
            n_u: rows,
            n_v: cols,
            ctrl,
            weights: None,
            periodic_u: false,
            periodic_v: false,
        };
        self.net_of(parts, a, None, m)
    }

    /// Curves in the parameter plane of a B-spline surface, on the surface, to `tol`.
    pub fn on_surface(&mut self, de: u32, from: u32, s: &NurbsSurface, tol: f64) -> Read<Vec<Piece>> {
        // The parameters have no unit and no matrix of the model.
        let k = std::mem::replace(&mut self.k, 1.0);
        let flat = self.curve(de, from, &Mat::ONE, true, 0);
        self.k = k;
        let mut all = Vec::new();
        for p in flat? {
            self.step(1024).map_err(super::read::Stop::Fatal)?;
            match lifted(&p, s, tol) {
                Some(q) => all.push(q),
                None => return out("no_curve_in_space", "parameter_curve", de),
            }
        }
        if chain(&mut all, 1e-5) {
            Ok(all)
        } else {
            out("loop_open", "parameter_curve", de)
        }
    }
}

/// A curve in the parameter plane as cubics in space, each measured at five points.
fn lifted(p: &Piece, s: &NurbsSurface, tol: f64) -> Option<Piece> {
    let ((u0, u1), (v0, v1)) = s.domain();
    let near = 1e-6;
    let at = |t: f64| -> Option<(P3, P3)> {
        let (q, d) = (p.at(t), p.tangent(t));
        let slack = |a: f64, b: f64| near * (b - a);
        if q[0] < u0 - slack(u0, u1)
            || q[0] > u1 + slack(u0, u1)
            || q[1] < v0 - slack(v0, v1)
            || q[1] > v1 + slack(v0, v1)
        {
            return None;
        }
        let e = s.eval(q[0].clamp(u0, u1), q[1].clamp(v0, v1), 1).ok()?;
        Some((e.p, axpy(scale(d[0], e.su?), d[1], e.sv?)))
    };
    let mut stack = vec![(p.range[0], p.range[1], 0)];
    let mut parts: Vec<(f64, f64, [P3; 4])> = Vec::new();
    while let Some((a, b, depth)) = stack.pop() {
        let ((pa, da), (pb, db)) = (at(a)?, at(b)?);
        let h = (b - a) / 3.0;
        let c = [pa, axpy(pa, h, da), axpy(pb, -h, db), pb];
        let on = |r: f64| {
            let (x, y, z) = (lerp(c[0], c[1], r), lerp(c[1], c[2], r), lerp(c[2], c[3], r));
            lerp(lerp(x, y, r), lerp(y, z, r), r)
        };
        let mut fits = depth >= 2;
        for r in [0.15, 0.35, 0.5, 0.65, 0.85] {
            fits = fits && dist(on(r), at(a + r * (b - a))?.0) <= tol;
        }
        if fits {
            parts.push((a, b, c));
        } else if depth >= 12 {
            return None;
        } else {
            let mid = 0.5 * (a + b);
            stack.push((mid, b, depth + 1));
            stack.push((a, mid, depth + 1));
        }
    }
    let mut knots = vec![p.range[0]; 4];
    let mut ctrl = Vec::with_capacity(3 * parts.len() + 1);
    for (i, (_, b, c)) in parts.iter().enumerate() {
        ctrl.extend(c.iter().skip(usize::from(i > 0)));
        knots.extend([*b; 3]);
    }
    knots.push(p.range[1]);
    let parts = fid_geo_nurbs::NurbsCurveParts { degree: 3, knots, ctrl, weights: None, periodic: false };
    Some(Piece::nurbs(fid_geo_nurbs::NurbsCurve::new(parts).ok()?, p.from))
}

/// Whether equal parts of the length of both curves belong to equal parts of their parameters.
fn paired_by_length(a: &Piece, b: &Piece) -> bool {
    if matches!((&a.shape, &b.shape), (Shape::Line(..), Shape::Line(..))) {
        return true;
    }
    const N: usize = 256;
    let lengths = |p: &Piece| -> Vec<f64> {
        let mut sum = 0.0;
        let mut last = p.start();
        (1..=N)
            .map(|i| {
                let q = p.part(i as f64 / N as f64);
                sum += dist(last, q);
                last = q;
                sum
            })
            .collect()
    };
    let (x, y) = (lengths(a), lengths(b));
    let (Some(&lx), Some(&ly)) = (x.last(), y.last()) else { return false };
    lx > 0.0 && ly > 0.0 && x.iter().zip(&y).all(|(p, q)| (p / lx - q / ly).abs() * lx.max(ly) <= 1e-6)
}

/// The surface that a segment makes about an axis: a plane, a cylinder or a cone.
fn of_line(p: P3, q: P3, a: P3, d: P3) -> Option<(Srf, Option<[f64; 2]>)> {
    let split = |x: P3| {
        let h = dot(sub(x, a), d);
        let r = sub(x, axpy(a, h, d));
        (h, r, norm(r))
    };
    let ((h0, r0, n0), (h1, r1, n1)) = (split(p), split(q));
    let (hm, _, nm) = split(lerp(p, q, 0.5));
    // A line that is skew to the axis, or crosses it, has another radius in the middle.
    if (nm - 0.5 * (n0 + n1)).abs() > EXACT_M || (hm - 0.5 * (h0 + h1)).abs() > EXACT_M {
        return None;
    }
    let x = unit(if n0 >= n1 { r0 } else { r1 })?;
    let at = |h: f64, z: P3| Axes { o: axpy(a, h, d), z, x };
    if (h1 - h0).abs() <= EXACT_M {
        return Some((Srf::Plane(at(h0, d)), None));
    }
    if (n1 - n0).abs() <= EXACT_M {
        return Some((Srf::Cylinder(at(h0, d), 0.5 * (n0 + n1)), None));
    }
    let up = if (n1 > n0) == (h1 > h0) { d } else { scale(-1.0, d) };
    let half = f::atan2((n1 - n0).abs(), (h1 - h0).abs()).ok()?;
    let (h, r) = if n0 >= n1 { (h0, n0) } else { (h1, n1) };
    Some((Srf::Cone(at(h, up), r, half), None))
}

/// The surface that an arc in a plane with the axis makes: a sphere or a torus, with the part
/// of its second angle that the arc covers.
fn of_arc(c: &Piece, o: P3, z: P3, r: f64, a: P3, d: P3) -> Option<(Srf, Option<[f64; 2]>)> {
    if dot(z, d).abs() * r > EXACT_M || dot(sub(o, a), z).abs() > EXACT_M {
        return None;
    }
    let h = dot(sub(o, a), d);
    let foot = axpy(a, h, d);
    let out_v = sub(o, foot);
    let major = norm(out_v);
    let sweep = c.range[1] - c.range[0];
    // The side of the axis that the arc is on; on both it covers its surface twice.
    let mid = sub(c.part(0.5), foot);
    let x = if major > EXACT_M { unit(out_v)? } else { unit(axpy(mid, -dot(mid, d), d))? };
    let reach = |s: f64| dot(sub(c.part(s), foot), x);
    if (0..=32).any(|i| reach(f64::from(i) / 32.0) < -EXACT_M) {
        return None;
    }
    let angle = |p: P3| {
        let q = sub(p, o);
        f::atan2(dot(q, d), dot(q, x)).ok()
    };
    let v0 = angle(c.start())?;
    let up = dot(cross(z, sub(c.start(), o)), axpy(scale(-f::sin(v0).ok()?, x), f::cos(v0).ok()?, d)) > 0.0;
    let v1 = if up { v0 + sweep } else { v0 - sweep };
    let span = Some([v0.min(v1), v0.max(v1)]);
    let at = Axes { o: foot, z: d, x };
    if major <= EXACT_M {
        return Some((Srf::Sphere(at, r), span));
    }
    (major > r + EXACT_M).then_some((Srf::Torus(at, major, r), span))
}
