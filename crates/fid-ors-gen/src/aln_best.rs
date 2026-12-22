//! Best fits whose solution is known although the points do not fit exactly (`UNC.ORS.ALN.BEST`).
//!
//! A best fit makes the sum of squared deviations as small as possible. At the minimum the deviations
//! are orthogonal to every column of the Jacobian, which says how each deviation changes with a small
//! motion. A case begins with a chosen transform and random deviations. Their part along the columns is
//! taken away, and the measured data are placed so that they have just these deviations after the
//! chosen transform. So it is the solution. The data are rounded to 16 digits, as a file has to have
//! them, and the solution is computed again for the rounded data. That is the expected transform.
//!
//! **Surfaces** (`align.run_bestfit@1`, input `ors-bestfit-input/v1`). Each face of the nominal part has
//! the points that were measured on it. The deviation of a point is its distance from the face.
//!
//! | Shape | Points `q` of the surface | Extent |
//! |---|---|---|
//! | `plane` | `(q - centre) . normal = 0` | a disc with `radius` about `centre` |
//! | `cylinder` | `radius` away from the axis through `centre` along `axis` | `half_length` to both sides of `centre` |
//! | `sphere` | `radius` away from `centre` | all of it |
//! | `polynomial` | `z = c0 x^2 + c1 x y + c2 y^2 + c3 x^3 + c4 x^2 y + c5 x y^2 + c6 y^3` | `\|x\|` and `\|y\|` up to `half_size` |
//!
//! At the solution every point is nearest to a point inside its own face, and all other faces are
//! at least 1 mm away from it. The minimum over the distances from the nearest points is the same for
//! a solver that minimises the three components of each distance (point to point) and for one that
//! takes the component along the normal (point to plane), if both look for the nearest points again.
//!
//! **Features** (`align.run_bestfit_features@1`, input `ors-featurefit-input/v1`). Each pair has a measured
//! and a nominal feature. `L` is the `length` of the pair. The residuals are, with the measured
//! feature moved:
//!
//! | Type | Residuals |
//! |---|---|
//! | `point`, `sphere` | the difference of the positions, 3 components |
//! | `vector_point` | the difference along the nominal `direction` |
//! | `plane` | the difference of the points along the nominal `direction`, and `L` times the measured direction in the two directions across the nominal one |
//! | `circle` | the difference of the positions, 3 components, and the two angle terms of the plane |
//! | `cylinder` | from the nominal point to the nearest point of the measured axis, in the two directions across the nominal axis, and the two angle terms of the plane |
//!
//! These are the deviations of `ALN.BFIT.FEAT.DEV`. Which two directions are taken across a nominal
//! direction does not change the sum of squares. Diameters are not used.
//!
//! Directions in a file are rounded, so a reader has to give them length 1. `rms` is the root of
//! the mean square of the distances, or of all residuals of all features. Every weight is 1.

use crate::aln_exact;
use crate::common::{
    axis, canonical, dec, obj, record, rounded, rounded1, six, start_near, suite_files as files_of, text, texts,
    transform_components, write_suite_files, Component, Draw, Oracle, Origin,
};
pub use crate::common::{write_draft, Case, GenError};
use crate::rigid::{add, cross, dot, norm, scale, solve6, sub, Rigid, SolveError, V3};
use fid_canon::CValue;
use fid_rdl_gen::make::read_file;
use fid_rdl_gen::{geometry_rng, Hp, HpError, MAX_ORACLE_FILE_BYTES};
use std::collections::BTreeMap;
use std::path::Path;

/// The seed of the published cases, `ALN2`.
pub const SEED: u64 = 0x414C_4E32;
/// Version of this generator. It changes with every change of what it writes.
pub const GENERATOR_VERSION: &str = "1.0.0";
/// The generator in the records.
pub const GENERATOR_ID: &str = "fid-ors-gen.aln-best";
/// The version of the suite `ors-aln` that has these cases and the exact ones.
pub const SUITE_VERSION: &str = "0.2.0";
/// The program that solves every case again.
pub const ORACLE_ID: &str = "ors-oracle.bestfit-decimal";
/// Tolerance of every component of the transform, in m or rad, and of the RMS residual in m.
pub const TOLERANCE: (f64, f64) = (1e-8, 1e-10);
/// Largest difference between the chosen and the expected values, in m or rad.
pub const MAX_SHIFT: &str = "1e-12";
/// Largest difference between the expected values and those of the oracle, in m or rad.
pub const MAX_DEVIATION: &str = "1e-45";
/// `schema` of the input of `align.run_bestfit@1`.
pub const SURFACE_SCHEMA: &str = "ors-bestfit-input/v1";
/// `schema` of the input of `align.run_bestfit_features@1`.
pub const FEATURE_SCHEMA: &str = "ors-featurefit-input/v1";
/// Points or pairs of the large case of each command, at least.
pub const LARGE: usize = 100_000;

const COMPONENTS: &[Component] = &{
    let [a, b, c, d, e, f] = transform_components(TOLERANCE.0);
    [a, b, c, d, e, f, Component { name: "rms", kind: "length", unit: "m", tolerance: TOLERANCE.1 }]
};
pub(crate) const ORACLE: Oracle = Oracle {
    id: ORACLE_ID,
    code: &[
        include_bytes!("../../../tools/rdl/bestfit_oracle.py"),
        include_bytes!("../../../tools/rdl/align_oracle.py"),
    ],
    max_deviation: MAX_DEVIATION,
};
/// The results of the oracle for the exact cases, which are in the suite as well.
pub(crate) const EXACT_RESULTS: &[u8] = include_bytes!("../../../fixtures/ors/aln/exact/oracle.json");

/// One residual and how it changes with a turn about the origin and a shift.
pub(crate) type Row = (Hp, [Hp; 6]);
pub(crate) type Mat6 = [[Hp; 6]; 6];

// ------------------------------------------------------------------ surfaces

/// A face of the nominal part.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Shape {
    Plane { centre: V3, normal: V3, radius: Hp },
    Cylinder { centre: V3, axis: V3, radius: Hp, half_length: Hp },
    Sphere { centre: V3, radius: Hp },
    Polynomial { c: [Hp; 7], half_size: Hp },
}

pub(crate) fn unit(v: V3) -> Result<V3, HpError> {
    Ok(scale(v, (Hp::ONE / norm(v)?)?))
}

/// Two unit vectors that are orthogonal to the unit vector `u` and to each other.
fn across(u: V3) -> Result<(V3, V3), HpError> {
    let least = (0..3).fold(0, |a, i| match (u.get(i), u.get(a)) {
        (Some(x), Some(y)) if x.abs() < y.abs() => i,
        _ => a,
    });
    let e1 = unit(cross(u, axis(least)))?;
    Ok((e1, unit(cross(u, e1))?))
}

/// `z`, its first derivatives and its second derivatives (xx, xy, yy) of a polynomial face.
fn height(c: &[Hp; 7], x: Hp, y: Hp) -> (Hp, [Hp; 2], [Hp; 3]) {
    let k = Hp::from_u64;
    let [a, b, d, e, f, g, h] = *c;
    let z = a * x * x + b * x * y + d * y * y + e * x * x * x + f * x * x * y + g * x * y * y + h * y * y * y;
    let zx = k(2) * a * x + b * y + k(3) * e * x * x + k(2) * f * x * y + g * y * y;
    let zy = b * x + k(2) * d * y + f * x * x + k(2) * g * x * y + k(3) * h * y * y;
    let xx = k(2) * a + k(6) * e * x + k(2) * f * y;
    let xy = b + k(2) * f * x + k(2) * g * y;
    let yy = k(2) * d + k(2) * g * x + k(6) * h * y;
    (z, [zx, zy], [xx, xy, yy])
}

impl Shape {
    /// The signed distance of `p` from the surface without its bounds, the normal at the nearest point,
    /// and the nearest point.
    pub(crate) fn nearest(&self, p: V3) -> Result<(Hp, V3, V3), SolveError> {
        Ok(match self {
            Shape::Plane { centre, normal, .. } => {
                let d = dot(sub(p, *centre), *normal);
                (d, *normal, sub(p, scale(*normal, d)))
            }
            Shape::Cylinder { centre, axis, radius, .. } => {
                let v = sub(p, *centre);
                let out = sub(v, scale(*axis, dot(v, *axis)));
                let rho = norm(out)?;
                let n = scale(out, (Hp::ONE / rho)?);
                (rho - *radius, n, sub(p, scale(n, rho - *radius)))
            }
            Shape::Sphere { centre, radius } => {
                let v = sub(p, *centre);
                let rho = norm(v)?;
                let n = scale(v, (Hp::ONE / rho)?);
                (rho - *radius, n, sub(p, scale(n, rho - *radius)))
            }
            Shape::Polynomial { c, .. } => {
                // The nearest point (x, y, z(x, y)) has x - px + (z - pz) zx = 0, and the same for y.
                let done = Hp::ONE.try_scale_pow2(-230)?;
                let (mut x, mut y) = (p[0], p[1]);
                for _ in 0..60 {
                    let (z, [zx, zy], [xx, xy, yy]) = height(c, x, y);
                    let off = z - p[2];
                    let (f, g) = (x - p[0] + off * zx, y - p[1] + off * zy);
                    let (a, b, d) = (Hp::ONE + zx * zx + off * xx, zx * zy + off * xy, Hp::ONE + zy * zy + off * yy);
                    let det = a * d - b * b;
                    let (dx, dy) = (((d * f - b * g) / det)?, ((a * g - b * f) / det)?);
                    (x, y) = (x - dx, y - dy);
                    if dx.abs() < done && dy.abs() < done {
                        let (z, [zx, zy], _) = height(c, x, y);
                        let n = unit([-zx, -zy, Hp::ONE])?;
                        let foot = [x, y, z];
                        return Ok((dot(sub(p, foot), n), n, foot));
                    }
                }
                return Err(SolveError::NotConverged);
            }
        })
    }

    /// A random point inside the bounds, at least a tenth of the size away from them.
    pub(crate) fn sample(&self, draw: &mut Draw) -> Result<V3, HpError> {
        let inner = dec("0.9")?;
        let mut within = |size: Hp| draw.between(-(size * inner), size * inner);
        Ok(match self {
            Shape::Plane { centre, normal, radius } => {
                let (e1, e2) = across(*normal)?;
                let limit = *radius * inner;
                loop {
                    let (a, b) = (within(*radius), within(*radius));
                    if a * a + b * b <= limit * limit {
                        break add(*centre, add(scale(e1, a), scale(e2, b)));
                    }
                }
            }
            Shape::Cylinder { centre, axis, radius, half_length } => {
                let along = within(*half_length);
                let (e1, e2) = across(*axis)?;
                let turn = draw.direction()?;
                let out = unit(add(scale(e1, dot(turn, e1)), scale(e2, dot(turn, e2))))?;
                add(*centre, add(scale(*axis, along), scale(out, *radius)))
            }
            Shape::Sphere { centre, radius } => add(*centre, scale(draw.direction()?, *radius)),
            Shape::Polynomial { c, half_size } => {
                let (x, y) = (within(*half_size), within(*half_size));
                [x, y, height(c, x, y).0]
            }
        })
    }

    /// Whether the point `q` of the surface is inside its bounds, by at least 1 mm.
    fn has(&self, q: V3) -> Result<bool, HpError> {
        let edge = dec("0.001")?;
        Ok(match self {
            Shape::Plane { centre, radius, .. } => norm(sub(q, *centre))? < *radius - edge,
            Shape::Cylinder { centre, axis, half_length, .. } => {
                dot(sub(q, *centre), *axis).abs() < *half_length - edge
            }
            Shape::Sphere { .. } => true,
            Shape::Polynomial { half_size, .. } => q[0].abs() < *half_size - edge && q[1].abs() < *half_size - edge,
        })
    }

    /// A bound that the distance of `p` from the face is not below.
    fn at_least(&self, p: V3) -> Result<Hp, SolveError> {
        // The face is inside a ball about its centre.
        let (centre, reach) = match self {
            Shape::Plane { centre, radius, .. } | Shape::Sphere { centre, radius } => (*centre, *radius),
            Shape::Cylinder { centre, radius, half_length, .. } => {
                (*centre, (*radius * *radius + *half_length * *half_length).sqrt()?)
            }
            // The other cases have no face of this shape beside another.
            Shape::Polynomial { .. } => return Ok(Hp::ZERO),
        };
        let from_ball = norm(sub(p, centre))? - reach;
        let from_surface = self.nearest(p)?.0.abs();
        Ok(if from_ball > from_surface { from_ball } else { from_surface })
    }

    /// The shape as a file has it, and as a reader gets it from there.
    pub(crate) fn rounded(&self) -> Result<(CValue, Shape), HpError> {
        Ok(match self {
            Shape::Plane { centre, normal, radius } => {
                let ((ct, centre), (nt, n), (rt, radius)) = (rounded(*centre)?, rounded(*normal)?, rounded1(*radius)?);
                let o =
                    [("centre", texts(&ct)), ("normal", texts(&nt)), ("radius", text(&rt)), ("type", text("plane"))];
                (obj(o), Shape::Plane { centre, normal: unit(n)?, radius })
            }
            Shape::Cylinder { centre, axis, radius, half_length } => {
                let ((ct, centre), (at, a)) = (rounded(*centre)?, rounded(*axis)?);
                let ((rt, radius), (lt, half_length)) = (rounded1(*radius)?, rounded1(*half_length)?);
                let o = [
                    ("axis", texts(&at)),
                    ("centre", texts(&ct)),
                    ("half_length", text(&lt)),
                    ("radius", text(&rt)),
                    ("type", text("cylinder")),
                ];
                (obj(o), Shape::Cylinder { centre, axis: unit(a)?, radius, half_length })
            }
            Shape::Sphere { centre, radius } => {
                let ((ct, centre), (rt, radius)) = (rounded(*centre)?, rounded1(*radius)?);
                let o = [("centre", texts(&ct)), ("radius", text(&rt)), ("type", text("sphere"))];
                (obj(o), Shape::Sphere { centre, radius })
            }
            Shape::Polynomial { c, half_size } => {
                let mut list = Vec::new();
                let mut back = [Hp::ZERO; 7];
                for (x, b) in c.iter().zip(&mut back) {
                    let (t, v) = rounded1(*x)?;
                    list.push(t);
                    *b = v;
                }
                let (ht, half_size) = rounded1(*half_size)?;
                let o = [("coefficients", texts(&list)), ("half_size", text(&ht)), ("type", text("polynomial"))];
                (obj(o), Shape::Polynomial { c: back, half_size })
            }
        })
    }
}

// ------------------------------------------------------------------ features

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Point,
    VectorPoint,
    Sphere,
    Plane,
    Circle,
    Cylinder,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Point => "point",
            Kind::VectorPoint => "vector_point",
            Kind::Sphere => "sphere",
            Kind::Plane => "plane",
            Kind::Circle => "circle",
            Kind::Cylinder => "cylinder",
        }
    }

    fn residuals(self) -> usize {
        match self {
            Kind::VectorPoint => 1,
            Kind::Point | Kind::Sphere | Kind::Plane => 3,
            Kind::Cylinder => 4,
            Kind::Circle => 5,
        }
    }

    /// Whether the nominal feature has a direction, and whether the measured one has.
    fn directions(self) -> (bool, bool) {
        match self {
            Kind::Point | Kind::Sphere => (false, false),
            Kind::VectorPoint => (true, false),
            Kind::Plane | Kind::Circle | Kind::Cylinder => (true, true),
        }
    }
}

/// A nominal feature. Without a direction, `along` is Z and has no meaning.
#[derive(Debug, Clone, Copy)]
struct Nominal {
    kind: Kind,
    at: V3,
    along: V3,
    e1: V3,
    e2: V3,
    length: Hp,
}

impl Nominal {
    fn new(kind: Kind, at: V3, along: V3, length: Hp) -> Result<Nominal, HpError> {
        let along = unit(along)?;
        let (e1, e2) = across(along)?;
        Ok(Nominal { kind, at, along, e1, e2, length })
    }

    /// The residuals for the moved measured position `p` and direction `u`.
    fn rows(&self, p: V3, u: V3, out: &mut Vec<Row>) {
        let position = |d: V3| {
            let turn = cross(p, d);
            (dot(sub(p, self.at), d), [turn[0], turn[1], turn[2], d[0], d[1], d[2]])
        };
        let angle = |e: V3| {
            let turn = scale(cross(u, e), self.length);
            (dot(u, e) * self.length, [turn[0], turn[1], turn[2], Hp::ZERO, Hp::ZERO, Hp::ZERO])
        };
        match self.kind {
            Kind::Point | Kind::Sphere => out.extend([axis(0), axis(1), axis(2)].map(position)),
            Kind::VectorPoint => out.push(position(self.along)),
            Kind::Plane => out.extend([position(self.along), angle(self.e1), angle(self.e2)]),
            Kind::Circle => {
                out.extend([axis(0), axis(1), axis(2)].map(position));
                out.extend([angle(self.e1), angle(self.e2)]);
            }
            Kind::Cylinder => {
                // The offset is (I - u u^T)(p - at). A turn w moves p by w x p and u by w x u.
                let v = sub(p, self.at);
                let along = dot(v, u);
                let offset = |e: V3| {
                    let eu = dot(e, u);
                    let shift = sub(e, scale(u, eu));
                    let turn = sub(cross(p, shift), cross(u, add(scale(v, eu), scale(e, along))));
                    (dot(v, shift), [turn[0], turn[1], turn[2], shift[0], shift[1], shift[2]])
                };
                out.extend([offset(self.e1), offset(self.e2), angle(self.e1), angle(self.e2)]);
            }
        }
    }

    /// The moved position and direction that have the residuals `r`. `free` is where the position is
    /// in the directions that the residuals do not see.
    fn place(&self, r: &[Hp], free: &[Hp; 2]) -> Result<(V3, V3), HpError> {
        let r = |i: usize| r.get(i).copied().unwrap_or(Hp::ZERO);
        let tilted = |a: Hp, b: Hp| -> Result<V3, HpError> {
            let (a, b) = ((a / self.length)?, (b / self.length)?);
            let c = (Hp::ONE - a * a - b * b).sqrt()?;
            Ok(add(scale(self.along, c), add(scale(self.e1, a), scale(self.e2, b))))
        };
        let beside = add(scale(self.e1, free[0]), scale(self.e2, free[1]));
        Ok(match self.kind {
            Kind::Point | Kind::Sphere => (add(self.at, [r(0), r(1), r(2)]), self.along),
            Kind::VectorPoint => (add(add(self.at, scale(self.along, r(0))), beside), self.along),
            Kind::Plane => (add(add(self.at, scale(self.along, r(0))), beside), tilted(r(1), r(2))?),
            Kind::Circle => (add(self.at, [r(0), r(1), r(2)]), tilted(r(3), r(4))?),
            Kind::Cylinder => {
                let u = tilted(r(2), r(3))?;
                let v = add(scale(self.e1, r(0)), scale(self.e2, r(1)));
                // The nearest point of the axis is orthogonal to the axis, seen from the nominal point.
                let foot = sub(v, scale(self.along, (dot(v, u) / dot(self.along, u))?));
                (add(add(self.at, foot), scale(u, free[0])), u)
            }
        })
    }
}

// ------------------------------------------------------------------ the least-squares problem

/// What was measured, with what it belongs to.
enum Data {
    /// Points on faces.
    Surface(Vec<(Shape, Vec<V3>)>),
    /// Pairs of features, each with the measured position and direction.
    Features(Vec<(Nominal, V3, V3)>),
}

/// The sums over all residuals that a fit needs.
pub(crate) struct Sums {
    /// `J^T r`.
    pub(crate) gradient: [Hp; 6],
    /// `J^T J`.
    pub(crate) normal: Mat6,
    pub(crate) squares: Hp,
    residuals: usize,
}

impl Sums {
    pub(crate) fn new() -> Sums {
        Sums { gradient: [Hp::ZERO; 6], normal: [[Hp::ZERO; 6]; 6], squares: Hp::ZERO, residuals: 0 }
    }

    pub(crate) fn add(&mut self, (r, row): &Row, normal: bool) {
        self.squares = self.squares + *r * *r;
        self.residuals += 1;
        for (g, x) in self.gradient.iter_mut().zip(row) {
            *g = *g + *x * *r;
        }
        if normal {
            for (line, x) in self.normal.iter_mut().zip(row) {
                for (n, y) in line.iter_mut().zip(row) {
                    *n = *n + *x * *y;
                }
            }
        }
    }

    fn rms(&self) -> Result<Hp, HpError> {
        (self.squares / Hp::from_u64(self.residuals as u64))?.sqrt()
    }

    fn largest(&self) -> Hp {
        largest(&self.gradient)
    }
}

pub(crate) fn largest(v: &[Hp]) -> Hp {
    v.iter().fold(Hp::ZERO, |a, x| if x.abs() > a { x.abs() } else { a })
}

/// The solution of `m x = b`.
pub(crate) fn solved(m: &Mat6, b: &[Hp; 6]) -> Result<[Hp; 6], SolveError> {
    let mut a = [[Hp::ZERO; 7]; 6];
    for ((line, row), b) in a.iter_mut().zip(m).zip(b) {
        for (x, y) in line.iter_mut().zip(row.iter().chain([b])) {
            *x = *y;
        }
    }
    solve6(a)
}

impl Data {
    fn sums(&self, at: &Rigid, normal: bool) -> Result<Sums, SolveError> {
        let mut sums = Sums::new();
        match self {
            Data::Surface(faces) => {
                for (shape, points) in faces {
                    for m in points {
                        let p = at.apply(*m);
                        let (d, n, _) = shape.nearest(p)?;
                        let turn = cross(p, n);
                        sums.add(&(d, [turn[0], turn[1], turn[2], n[0], n[1], n[2]]), normal);
                    }
                }
            }
            Data::Features(pairs) => {
                let mut rows = Vec::new();
                for (nominal, position, direction) in pairs {
                    rows.clear();
                    nominal.rows(at.apply(*position), at.turn(*direction), &mut rows);
                    rows.iter().for_each(|row| sums.add(row, normal));
                }
            }
        }
        Ok(sums)
    }

    /// The transform next to `start` where the gradient is zero, and the RMS residual there.
    ///
    /// These are Newton steps with the derivative of the gradient at the start, from differences.
    /// `start` is as close as the rounding of the data, so each step gains about 14 digits.
    fn solve(&self, start: &Rigid) -> Result<(Rigid, Hp), SolveError> {
        let step = dec("1e-26")?;
        let done = Hp::ONE.try_scale_pow2(-200)?;
        let first = self.sums(start, false)?;
        let mut slope = [[Hp::ZERO; 6]; 6];
        for i in 0..6 {
            let nudge = [(0, 3), (3, 6)].map(|(from, to)| {
                let v = if (from..to).contains(&i) { axis(i - from) } else { [Hp::ZERO; 3] };
                scale(v, step)
            });
            let there = self.sums(&start.then(nudge[0], nudge[1])?, false)?;
            for ((line, a), b) in slope.iter_mut().zip(there.gradient).zip(first.gradient) {
                if let Some(x) = line.get_mut(i) {
                    *x = ((a - b) / step)?;
                }
            }
        }
        let (mut at, mut sums) = (*start, first);
        for _ in 0..12 {
            let x = solved(&slope, &sums.gradient)?.map(|x| -x);
            at = at.then([x[0], x[1], x[2]], [x[3], x[4], x[5]])?;
            sums = self.sums(&at, false)?;
            if largest(&x) < done {
                return Ok((at, sums.rms()?));
            }
        }
        Err(SolveError::NotConverged)
    }
}

/// Takes from the residuals `r` their part along the columns of the Jacobian. `sums` gives the sums for
/// residuals, and `rows` calls its argument with the Jacobian of each. The Jacobian can depend on the
/// residuals a little, so this is repeated until nothing is left.
fn orthogonal(
    r: &mut [Hp],
    mut jacobian: impl FnMut(&[Hp]) -> Result<Vec<[Hp; 6]>, SolveError>,
) -> Result<(), SolveError> {
    let done = Hp::ONE.try_scale_pow2(-200)?;
    for _ in 0..40 {
        let rows = jacobian(r)?;
        let mut sums = Sums::new();
        r.iter().zip(&rows).for_each(|(r, row)| sums.add(&(*r, *row), true));
        if sums.largest() < done {
            return Ok(());
        }
        let x = solved(&sums.normal, &sums.gradient)?;
        for (r, row) in r.iter_mut().zip(&rows) {
            *r = row.iter().zip(&x).fold(*r, |r, (a, b)| r - *a * *b);
        }
    }
    Err(SolveError::NotConverged)
}

// ------------------------------------------------------------------ the cases

/// How large the chosen turn is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Turn {
    Generic,
    Large,
}

/// What one case is made of.
struct Plan {
    name: &'static str,
    turn: Turn,
    /// Largest deviation before the projection, in m.
    size: &'static str,
    reference: bool,
}

const SURFACES: [Plan; 5] = [
    Plan { name: "block", turn: Turn::Generic, size: "1e-5", reference: true },
    Plan { name: "cylinder", turn: Turn::Generic, size: "1e-4", reference: false },
    Plan { name: "freeform", turn: Turn::Generic, size: "3e-5", reference: false },
    Plan { name: "large", turn: Turn::Generic, size: "5e-5", reference: false },
    Plan { name: "spheres", turn: Turn::Large, size: "2e-6", reference: true },
];
const FEATURES: [Plan; 5] = [
    Plan { name: "holes", turn: Turn::Generic, size: "2e-5", reference: false },
    Plan { name: "large", turn: Turn::Generic, size: "5e-5", reference: false },
    Plan { name: "mixed", turn: Turn::Large, size: "1e-4", reference: false },
    Plan { name: "points", turn: Turn::Large, size: "1e-4", reference: true },
    Plan { name: "vector_points", turn: Turn::Generic, size: "2e-6", reference: true },
];

/// The faces of a surface case, each with the number of its points.
fn faces(name: &str, draw: &mut Draw) -> Result<Vec<(Shape, usize)>, HpError> {
    let mut plane = |at: [&str; 3], main: usize, radius: &str| -> Result<Shape, HpError> {
        let centre = draw.near(at, ["0.005"; 3])?;
        // Up to a few degrees away from the axis.
        let normal = unit(add(axis(main), draw.near(["0"; 3], ["0.05"; 3])?))?;
        Ok(Shape::Plane { centre, normal, radius: dec(radius)? })
    };
    Ok(match name {
        "block" => vec![
            (plane(["0.1", "0.08", "0.2"], 2, "0.05")?, 40),
            (plane(["0.1", "-0.1", "0.05"], 1, "0.04")?, 30),
            (plane(["0.3", "0.08", "0.05"], 0, "0.04")?, 30),
        ],
        "large" => vec![
            (plane(["0.2", "0.2", "0.4"], 2, "0.1")?, LARGE / 2),
            (plane(["0.2", "-0.1", "0.15"], 1, "0.1")?, LARGE / 4),
            (plane(["0.5", "0.2", "0.15"], 0, "0.1")?, LARGE / 4 + 1),
        ],
        "cylinder" => {
            let top = plane(["0.05", "0.05", "0.3"], 2, "0.03")?;
            let side = plane(["0.3", "0.05", "0.1"], 0, "0.05")?;
            let axis = unit(add(axis(2), draw.near(["0"; 3], ["0.05"; 3])?))?;
            let centre = draw.near(["0.05", "0.05", "0.1"], ["0.005"; 3])?;
            let bore = Shape::Cylinder { centre, axis, radius: dec("0.04")?, half_length: dec("0.06")? };
            vec![(bore, 90), (top, 40), (side, 40)]
        }
        "spheres" => {
            let mut out = Vec::new();
            for (at, radius, n) in [
                (["0.05", "0.05", "0.03"], "0.0125", 30),
                (["0.45", "0.1", "0.05"], "0.015", 30),
                (["0.2", "0.4", "0.08"], "0.01", 25),
                (["0.25", "0.2", "0.3"], "0.02", 35),
            ] {
                out.push((Shape::Sphere { centre: draw.near(at, ["0.01"; 3])?, radius: dec(radius)? }, n));
            }
            out
        }
        // About 25 mm high over a square of 200 mm.
        _ => {
            let mut c = [Hp::ZERO; 7];
            for (x, at) in c.iter_mut().zip(["1.5", "1", "-1.2", "8", "-10", "9", "11"]) {
                *x = dec(at)? * draw.between(dec("0.8")?, dec("1.2")?);
            }
            vec![(Shape::Polynomial { c, half_size: dec("0.1")? }, 180)]
        }
    })
}

/// The nominal features of a feature case.
fn features(name: &str, draw: &mut Draw) -> Result<Vec<(Kind, V3, V3, &'static str)>, HpError> {
    use Kind::{Circle, Cylinder, Plane, Point, Sphere, VectorPoint};
    let list: &[(Kind, [&str; 3], usize, &'static str)] = match name {
        "holes" => &[
            (Plane, ["0.15", "0.1", "0"], 2, "0.18"),
            (Circle, ["0.02", "0.02", "0"], 2, "0.01"),
            (Circle, ["0.28", "0.03", "0"], 2, "0.01"),
            (Circle, ["0.27", "0.18", "0"], 2, "0.012"),
            (Circle, ["0.03", "0.17", "0"], 2, "0.012"),
            (Cylinder, ["0.15", "0.1", "-0.02"], 2, "0.05"),
        ],
        "mixed" => &[
            (Plane, ["0.2", "0.15", "0.1"], 2, "0.2"),
            (Plane, ["0.2", "0", "0.05"], 1, "0.15"),
            (Cylinder, ["0.35", "0.1", "0.04"], 0, "0.06"),
            (Cylinder, ["0.1", "0.2", "0.05"], 2, "0.08"),
            (Circle, ["0.05", "0.05", "0.1"], 2, "0.02"),
            (Sphere, ["0.3", "0.3", "0.15"], 2, "0.01"),
            (Sphere, ["0.02", "0.28", "0.12"], 2, "0.01"),
            (VectorPoint, ["0.4", "0.2", "0.06"], 0, "0.01"),
            (VectorPoint, ["0.12", "0.02", "0.03"], 1, "0.01"),
            (Point, ["0.22", "0.31", "0.02"], 2, "0.01"),
        ],
        "points" => &[
            (Point, ["0.05", "0.05", "0.02"], 2, "0.01"),
            (Point, ["0.6", "0.08", "0.05"], 2, "0.01"),
            (Point, ["0.3", "0.45", "0.04"], 2, "0.01"),
            (Point, ["0.25", "0.2", "0.3"], 2, "0.01"),
            (Point, ["0.5", "0.4", "0.22"], 2, "0.01"),
            (Sphere, ["0.1", "0.35", "0.18"], 2, "0.01"),
            (Sphere, ["0.45", "0.15", "0.27"], 2, "0.01"),
        ],
        "vector_points" => &[
            (VectorPoint, ["0.08", "0.07", "0.1"], 2, "0.01"),
            (VectorPoint, ["0.75", "0.1", "0.13"], 2, "0.01"),
            (VectorPoint, ["0.35", "0.5", "0.06"], 2, "0.01"),
            (VectorPoint, ["0.6", "0.45", "0.08"], 2, "0.01"),
            (VectorPoint, ["0.12", "0.02", "0.05"], 1, "0.01"),
            (VectorPoint, ["0.7", "0.03", "0.07"], 1, "0.01"),
            (VectorPoint, ["0.4", "0.01", "0.02"], 1, "0.01"),
            (VectorPoint, ["0.02", "0.3", "0.04"], 0, "0.01"),
            (VectorPoint, ["0.01", "0.15", "0.09"], 0, "0.01"),
            (Sphere, ["0.5", "0.25", "0.2"], 2, "0.01"),
        ],
        // Vector points on a shell, and points.
        _ => {
            let mut out = Vec::with_capacity(LARGE);
            for i in 0..LARGE {
                let at = draw.near(["0.3", "0.25", "0.1"], ["0.3", "0.25", "0.1"])?;
                let normal = if i % 4 == 0 { axis(2) } else { draw.direction()? };
                out.push((if i % 4 == 0 { Point } else { VectorPoint }, at, normal, "0.01"));
            }
            return Ok(out);
        }
    };
    let mut out = Vec::new();
    for (kind, at, main, length) in list {
        let tilt = draw.near(["0"; 3], ["0.05"; 3])?;
        out.push((*kind, draw.near(*at, ["0.01"; 3])?, unit(add(axis(*main), tilt))?, *length));
    }
    Ok(out)
}

fn chosen(turn: Turn, draw: &mut Draw) -> Result<Rigid, HpError> {
    let direction = draw.direction()?;
    let angle = match turn {
        Turn::Generic => draw.between(dec("0.3")?, dec("2.5")?),
        Turn::Large => (Hp::pi() * dec("170")? / dec("180")?)?,
    };
    Rigid::new(scale(direction, angle), draw.near(["0"; 3], ["0.8"; 3])?)
}

/// The measured data of a surface case, and the JSON of the faces with their points.
fn surface(plan: &Plan, truth: &Rigid, draw: &mut Draw) -> Result<(Data, CValue, Hp), SolveError> {
    let size = dec(plan.size)?;
    let (mut all, mut list, mut at) = (Vec::new(), Vec::new(), Vec::new());
    for (shape, count) in faces(plan.name, draw)? {
        let (json, shape) = shape.rounded()?;
        for _ in 0..count {
            // The nearest point to a sample is on the surface of the rounded shape.
            let (_, n, q) = shape.nearest(shape.sample(draw)?)?;
            at.push((q, n));
        }
        all.push((shape, count));
        list.push(json);
    }
    let mut r: Vec<Hp> = at.iter().map(|_| draw.between(-size, size)).collect();
    // The normal at the nearest point does not change with the distance from it, and p x n = q x n.
    let row = |(q, n): &(V3, V3)| {
        let turn = cross(*q, *n);
        [turn[0], turn[1], turn[2], n[0], n[1], n[2]]
    };
    orthogonal(&mut r, |_| Ok(at.iter().map(row).collect()))?;
    let squares = r.iter().fold(Hp::ZERO, |a, x| a + *x * *x);
    let rms = (squares / Hp::from_u64(r.len() as u64))?.sqrt()?;

    let mut placed = at.iter().zip(&r).map(|((q, n), r)| truth.undo(add(*q, scale(*n, *r))));
    let (mut data, mut json) = (Vec::new(), Vec::new());
    for ((shape, count), shape_json) in all.into_iter().zip(list) {
        let (mut points, mut texts_of) = (Vec::with_capacity(count), Vec::with_capacity(count));
        for p in placed.by_ref().take(count) {
            let (t, p) = rounded(p)?;
            points.push(p);
            texts_of.push(texts(&t));
        }
        data.push((shape, points));
        json.push(obj([("points", CValue::Arr(texts_of)), ("shape", shape_json)]));
    }
    Ok((Data::Surface(data), CValue::Arr(json), rms))
}

/// The measured data of a feature case, and the JSON of the pairs.
fn pairs(plan: &Plan, truth: &Rigid, draw: &mut Draw) -> Result<(Data, CValue, Hp), SolveError> {
    let size = dec(plan.size)?;
    let (mut nominals, mut nominal_json) = (Vec::new(), Vec::new());
    for (kind, at, along, length) in features(plan.name, draw)? {
        let ((at_text, at), (along_text, along)) = (rounded(at)?, rounded(along)?);
        let mut o = BTreeMap::from([("position".to_owned(), texts(&at_text))]);
        if kind.directions().0 {
            o.insert("direction".to_owned(), texts(&along_text));
        }
        nominals.push((Nominal::new(kind, at, along, dec(length)?)?, length));
        nominal_json.push(CValue::Obj(o));
    }
    // Up to 1 mm beside the nominal feature, where the residuals do not see it.
    let beside = dec("0.001")?;
    let free: Vec<[Hp; 2]> = nominals.iter().map(|_| [0; 2].map(|_| draw.between(-beside, beside))).collect();
    let count = nominals.iter().map(|(n, _)| n.kind.residuals()).sum();
    let mut r: Vec<Hp> = (0..count).map(|_| draw.between(-size, size)).collect();
    let place = |r: &[Hp]| -> Result<Vec<(V3, V3)>, HpError> {
        let mut rest = r;
        let mut out = Vec::with_capacity(nominals.len());
        for ((nominal, _), free) in nominals.iter().zip(&free) {
            let (own, others) = rest.split_at_checked(nominal.kind.residuals()).unwrap_or((rest, &[]));
            out.push(nominal.place(own, free)?);
            rest = others;
        }
        Ok(out)
    };
    orthogonal(&mut r, |r| {
        let mut rows = Vec::with_capacity(r.len());
        for ((nominal, _), (p, u)) in nominals.iter().zip(place(r)?) {
            nominal.rows(p, u, &mut rows);
        }
        Ok(rows.into_iter().map(|(_, row)| row).collect())
    })?;
    let squares = r.iter().fold(Hp::ZERO, |a, x| a + *x * *x);
    let rms = (squares / Hp::from_u64(r.len() as u64))?.sqrt()?;

    let (mut data, mut json) = (Vec::new(), Vec::new());
    for (((nominal, length), nominal_json), (p, u)) in nominals.iter().zip(nominal_json).zip(place(&r)?) {
        let (position_text, position) = rounded(truth.undo(p))?;
        let mut o = BTreeMap::from([("position".to_owned(), texts(&position_text))]);
        let mut direction = u;
        let mut pair =
            BTreeMap::from([("nominal".to_owned(), nominal_json), ("type".to_owned(), text(nominal.kind.name()))]);
        if nominal.kind.directions().1 {
            let (t, d) = rounded(truth.unturn(u))?;
            o.insert("direction".to_owned(), texts(&t));
            pair.insert("length".to_owned(), text(length));
            direction = unit(d)?;
        }
        pair.insert("measured".to_owned(), CValue::Obj(o));
        data.push((*nominal, position, direction));
        json.push(CValue::Obj(pair));
    }
    Ok((Data::Features(data), CValue::Arr(json), rms))
}

/// Checks that each point is nearest to the inside of its own face, and far from all others.
pub(crate) fn check_faces(faces: &[(Shape, Vec<V3>)], at: &Rigid) -> Result<bool, SolveError> {
    let far = dec("0.001")?;
    for (i, (shape, points)) in faces.iter().enumerate() {
        for m in points {
            let p = at.apply(*m);
            let (_, _, foot) = shape.nearest(p)?;
            if !shape.has(foot)? {
                return Ok(false);
            }
            for (j, (other, _)) in faces.iter().enumerate() {
                if i != j && other.at_least(p)? < far {
                    return Ok(false);
                }
            }
        }
    }
    Ok(true)
}

fn make(on_surface: bool, plan: &Plan, seed: u64, stream: u64) -> Result<Case, GenError> {
    let command = if on_surface { "run_bestfit" } else { "run_bestfit_features" };
    let name = format!("{command}.{}", plan.name);
    let failed = |error| GenError::Solve { case: name.clone(), error };
    let mut draw = Draw(geometry_rng(seed, stream));
    let truth = chosen(plan.turn, &mut draw)?;
    let (data, json, rms) =
        if on_surface { surface(plan, &truth, &mut draw) } else { pairs(plan, &truth, &mut draw) }.map_err(failed)?;

    let (expected, expected_rms) = data.solve(&truth).map_err(failed)?;
    if let Data::Surface(faces) = &data {
        if !check_faces(faces, &expected).map_err(failed)? {
            return Err(GenError::Construction { case: name, what: "a point is not nearest to its own face" });
        }
    }
    let limit = dec(MAX_SHIFT)?;
    let mut values = Vec::new();
    let (found, wanted) = (six(&expected)?, six(&truth)?);
    for (a, b) in found.into_iter().chain([expected_rms]).zip(wanted.into_iter().chain([rms])) {
        let shift = (a - b).abs();
        if shift > limit {
            return Err(GenError::NotExact { case: name });
        }
        values.push((a, shift));
    }

    let (schema, field) = if on_surface { (SURFACE_SCHEMA, "faces") } else { (FEATURE_SCHEMA, "pairs") };
    let input = canonical(&obj([
        ("command", CValue::Str(format!("align.{command}@1"))),
        (field, json),
        ("schema", text(schema)),
        // Turned by 1 to 3 degrees about the origin and then shifted by up to 2 mm.
        ("start", start_near(&truth, &mut draw, ["0.02", "0.05"], "0.002")?),
        ("transform", text("measured_to_nominal")),
        ("unit", text("m")),
    ]))?;
    let origin = Origin {
        aim: &format!("align.{command}.best"),
        case: plan.name,
        generator: (GENERATOR_ID, GENERATOR_VERSION),
        seed,
        method: format!(
            "{command} {}: residuals orthogonal to the Jacobian at a chosen transform, data rounded to 16 digits; solution for the rounded data in 256-bit arithmetic",
            plan.name
        ),
        source: "Metrology Maven fid-ors-gen, best-fit alignment cases (UNC.ORS.ALN.BEST)",
    };
    let record = record(&origin, &input, COMPONENTS, &values)?;
    let mut tags = Vec::new();
    if plan.turn == Turn::Large {
        tags.push("large_rotation");
    }
    if plan.reference {
        tags.push("xfm_reference");
    }
    let note = "The points do not fit exactly. The solution is the smallest sum of squares next to the start.";
    Ok(Case { name, tags, note: note.to_owned(), input, components: COMPONENTS.to_vec(), record })
}

/// All cases for a seed.
pub fn generate(seed: u64) -> Result<Vec<Case>, GenError> {
    let mut out = Vec::new();
    for (on_surface, plans, first) in [(true, &SURFACES, 0_u64), (false, &FEATURES, 16)] {
        for (stream, plan) in (first..).zip(plans) {
            out.push(make(on_surface, plan, seed, stream)?);
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------ files

/// The version of the oracle: the start of the digest of its code.
pub fn oracle_version() -> String {
    ORACLE.version()
}

/// The files of the suite: these cases with the results of the oracle in `oracle` entered, the exact
/// cases, the inputs, and `suite.json`, by path. The suite has passed `check_suite` without a finding.
pub fn suite_files(cases: &[Case], oracle: &[u8]) -> Result<BTreeMap<String, Vec<u8>>, GenError> {
    let records = ORACLE.enter(cases, oracle)?;
    let exact = aln_exact::generate(aln_exact::SEED)?;
    let exact_records = aln_exact::ORACLE.enter(&exact, EXACT_RESULTS)?;
    let all: Vec<_> = cases.iter().zip(records).chain(exact.iter().zip(exact_records)).collect();
    files_of(SUITE_VERSION, &all)
}

/// Writes the suite to `dir`, which must be empty or missing.
pub fn write_suite(dir: &Path, cases: &[Case], oracle: &Path) -> Result<usize, GenError> {
    let files = suite_files(cases, &read_file(oracle, MAX_ORACLE_FILE_BYTES)?)?;
    write_suite_files(dir, &files)?;
    Ok(files.keys().filter(|name| name.starts_with("cases/")).count())
}
