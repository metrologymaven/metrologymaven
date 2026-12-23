//! Reads single entities: parameters, transformations and curves, in metres.
//!
//! What a parameter means was written from knowledge of IGES 5.3 and compared with files of an
//! independent program [unverified: against the text of the standard].

use std::collections::{BTreeMap, BTreeSet};

use core::f64::consts::TAU;

use fid_geo_nurbs::{NurbsCurve, NurbsCurveParts};
use fid_io_reg::{Budget, Position};
use fid_num::f;

use super::geom::{
    axpy, cross, curve_of, cut_raw, dist, dot, finite, lift, scale, smooth_pieces, sub, unit, Mat, Piece, Shape, H, P3,
    SAME_M,
};
use super::EntError;
use crate::{DirEntry, IgesFile, IgesParam};

/// Matrices followed from one entity, and composite curves inside one another.
const MAX_CHAIN: usize = 16;
const MAX_NEST: usize = 8;
/// Largest difference of a matrix from an orthonormal one.
const MATRIX_TOL: f64 = 1e-6;
/// Ends of an arc closer than this are one point.
pub(super) const CLOSED_ARC_M: f64 = 1e-6;
/// What the digits of a file may leave between equal points; no arc is as short.
const ROUNDING_M: f64 = 1e-10;
/// Tracked memory of an entity that is read, and of one number of it.
const ENTITY_BYTES: u64 = 256;
const NUMBER_BYTES: u64 = 16;

/// Why something is not in the result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Why {
    pub cause: &'static str,
    pub detail: &'static str,
    /// The directory entry to blame.
    pub because: u32,
}

/// Either the run ends, or only what is being read is left out.
#[derive(Debug)]
pub(super) enum Stop {
    Fatal(EntError),
    Out(Why),
}

pub(super) type Read<T> = Result<T, Stop>;

pub(super) fn out<T>(cause: &'static str, detail: &'static str, because: u32) -> Read<T> {
    Err(Stop::Out(Why { cause, detail, because }))
}

/// The parameters of one entity.
#[derive(Clone, Copy)]
pub(super) struct Args<'a> {
    pub de: u32,
    pub p: &'a [IgesParam],
}

impl<'a> Args<'a> {
    pub fn real(&self, i: usize) -> Read<f64> {
        match self.p.get(i).and_then(IgesParam::as_f64) {
            Some(v) => Ok(v),
            None => out("malformed", "number", self.de),
        }
    }

    pub fn int(&self, i: usize) -> Read<i64> {
        match self.p.get(i) {
            Some(IgesParam::Default) | None => Ok(0),
            Some(p) => match p.as_int() {
                Some(v) => Ok(v),
                None => out("malformed", "integer", self.de),
            },
        }
    }

    /// A count that the parameters that are there can hold, at `each` numbers apiece.
    pub fn count(&self, i: usize, each: usize) -> Read<usize> {
        match usize::try_from(self.int(i)?) {
            Ok(n) if n.saturating_mul(each) <= self.p.len() => Ok(n),
            _ => out("malformed", "count", self.de),
        }
    }

    /// A pointer, or `None` for zero.
    pub fn pointer(&self, i: usize) -> Read<Option<u32>> {
        match self.int(i)? {
            0 => Ok(None),
            v => match u32::try_from(v) {
                Ok(d) => Ok(Some(d)),
                Err(_) => out("malformed", "pointer", self.de),
            },
        }
    }

    pub fn must(&self, i: usize) -> Read<u32> {
        match self.pointer(i)? {
            Some(d) => Ok(d),
            None => out("malformed", "pointer", self.de),
        }
    }

    pub fn reals(&self, i: usize, n: usize) -> Read<Vec<f64>> {
        (i..i.saturating_add(n)).map(|k| self.real(k)).collect()
    }

    pub fn point(&self, i: usize) -> Read<P3> {
        Ok([self.real(i)?, self.real(i + 1)?, self.real(i + 2)?])
    }
}

/// Reads entities of one file.
pub(super) struct Reader<'a> {
    pub file: &'a IgesFile,
    /// Metres per unit of the file, the model space scale included.
    pub k: f64,
    pub budget: &'a mut Budget,
    pub cancel: &'a dyn Fn() -> bool,
    /// Entities touched since the trace was last taken.
    pub trace: BTreeSet<u32>,
    read: BTreeSet<u32>,
    /// Arcs whose ends are apart by less than they can be joined at, taken as full circles.
    pub closed: BTreeSet<u32>,
    /// The curve being read has neighbours or vertices that say how long it is.
    pub link: bool,
    /// Sweep and gap of the arcs with such, whose ends lie together.
    short: BTreeMap<u32, (f64, f64)>,
    matrices: BTreeMap<u32, Result<Mat, Why>>,
    /// The matrices of each entity that has any, its own first.
    pub moved: BTreeMap<u32, Vec<u32>>,
    pub mirrored: BTreeSet<u32>,
}

impl<'a> Reader<'a> {
    pub fn new(file: &'a IgesFile, k: f64, budget: &'a mut Budget, cancel: &'a dyn Fn() -> bool) -> Reader<'a> {
        Reader {
            file,
            k,
            budget,
            cancel,
            trace: BTreeSet::new(),
            read: BTreeSet::new(),
            closed: BTreeSet::new(),
            link: false,
            short: BTreeMap::new(),
            matrices: BTreeMap::new(),
            moved: BTreeMap::new(),
            mirrored: BTreeSet::new(),
        }
    }

    /// Counts `de` as touched, if the file has it.
    pub fn touched(&mut self, de: u32) {
        if self.file.directory.contains_key(&de) {
            self.trace.insert(de);
        }
    }

    /// Charges memory and asks whether to go on.
    pub fn step(&mut self, bytes: u64) -> Result<(), EntError> {
        if (self.cancel)() {
            return Err(EntError::Cancelled);
        }
        let at = Position::byte(0);
        self.budget.charge_alloc(bytes, at).map_err(EntError::Limit)?;
        self.budget.check_wall(at).map_err(EntError::Limit)
    }

    /// The directory entry `de` with its parameters; it counts as touched.
    pub fn get(&mut self, de: u32, from: u32) -> Read<(&'a DirEntry, Args<'a>)> {
        let file = self.file;
        let (Some(d), Some(p)) = (file.directory.get(&de), file.params.get(&de)) else {
            return out("dangling", "", from);
        };
        // The numbers of a list that many entities use are charged once, each use a little.
        let numbers = if self.read.insert(de) { NUMBER_BYTES * p.len() as u64 } else { 0 };
        self.step(ENTITY_BYTES + numbers).map_err(Stop::Fatal)?;
        self.trace.insert(de);
        Ok((d, Args { de, p }))
    }

    /// The transformation of an entity: its matrix, and those that one refers to in turn.
    pub fn matrix(&mut self, de: u32) -> Read<Mat> {
        let mut m = Mat::ONE;
        let mut seen: Vec<u32> = Vec::new();
        let mut at = self.file.directory.get(&de).map_or(0, |d| d.transform);
        while at != 0 {
            let Ok(n) = u32::try_from(at) else { return out("transform_invalid", "pointer", de) };
            if seen.contains(&n) || seen.len() >= MAX_CHAIN {
                return out("transform_invalid", "cyclic", n);
            }
            seen.push(n);
            let one = match self.matrices.get(&n) {
                Some(Ok(m)) => *m,
                Some(Err(w)) => return Err(Stop::Out(*w)),
                None => {
                    let made = self.one_matrix(n, de);
                    if let Err(Stop::Out(w)) = &made {
                        self.matrices.insert(n, Err(*w));
                    }
                    let made = made?;
                    self.matrices.insert(n, Ok(made));
                    made
                }
            };
            self.trace.insert(n);
            m = one.after(&m);
            at = self.file.directory.get(&n).map_or(0, |d| d.transform);
        }
        if !seen.is_empty() {
            if m.mirrors() {
                self.mirrored.insert(de);
            }
            self.moved.insert(de, seen);
        }
        Ok(m)
    }

    fn one_matrix(&mut self, n: u32, de: u32) -> Read<Mat> {
        let (d, a) = self.get(n, de)?;
        if d.entity_type != 124 {
            return out("transform_invalid", "type", n);
        }
        let v = a.reals(0, 12)?;
        let g = |i: usize| v.get(i).copied().unwrap_or(f64::NAN);
        let m = Mat {
            r: [[g(0), g(1), g(2)], [g(4), g(5), g(6)], [g(8), g(9), g(10)]],
            t: scale(self.k, [g(3), g(7), g(11)]),
        };
        if !m.orthonormal(MATRIX_TOL) || !finite(m.t) {
            return out("transform_invalid", "not_orthonormal", n);
        }
        // The digits of a file leave a rotation a little off; axes made with it must not be.
        let side = m.det().signum();
        let (Some(a), t) = (unit(m.r[0]), m.t) else { return out("transform_invalid", "not_orthonormal", n) };
        let Some(b) = unit(axpy(m.r[1], -dot(a, m.r[1]), a)) else {
            return out("transform_invalid", "not_orthonormal", n);
        };
        Ok(Mat { r: [a, b, scale(side, cross(a, b))], t })
    }

    /// A point of three parameters under `m`, in metres.
    pub fn place(&self, a: &Args<'_>, i: usize, m: &Mat) -> Read<P3> {
        let p = m.point(scale(self.k, a.point(i)?));
        if finite(p) {
            Ok(p)
        } else {
            out("malformed", "number", a.de)
        }
    }

    /// A curve as pieces that follow each other, under `m` and its own matrix. `corners` cuts
    /// a B-spline where it has a corner.
    pub fn curve(&mut self, de: u32, from: u32, m: &Mat, corners: bool, nest: usize) -> Read<Vec<Piece>> {
        let (d, a) = self.get(de, from)?;
        let own = self.matrix(de)?;
        let m = m.after(&own);
        let pieces = match (d.entity_type, d.form) {
            (100, _) => vec![self.arc(&a, &m)?],
            (102, _) => {
                if nest >= MAX_NEST {
                    return out("malformed", "nesting", de);
                }
                let n = a.count(0, 1)?;
                let mut all: Vec<Piece> = Vec::new();
                for i in 1..=n {
                    let c = a.must(i)?;
                    let t = self.file.directory.get(&c).map_or(0, |d| d.entity_type);
                    // Points and connection points may stand between the curves.
                    if matches!(t, 116 | 132) {
                        self.touched(c);
                        continue;
                    }
                    let before = self.link;
                    self.link |= n > 1;
                    let made = self.curve(c, de, &m, corners, nest + 1);
                    self.link = before;
                    all.extend(made?);
                }
                if !chain(&mut all, 1e-5) {
                    return out("malformed", "composite_not_connected", de);
                }
                if !self.link {
                    let ends: Vec<(P3, P3)> = all.iter().map(|p| (p.start(), p.end())).collect();
                    let k = ends.len();
                    for (i, p) in all.iter_mut().enumerate() {
                        let beside = |j: usize| ends.get(j % k);
                        match (k > 1, beside(i + k - 1), beside(i + 1)) {
                            (true, Some(before), Some(after)) => self.settle_arc(p, Some((before.1, after.0))),
                            _ => self.settle_arc(p, None),
                        }
                    }
                }
                all
            }
            (104, _) => vec![self.conic(&a, d.form, &m)?],
            (106, 11..=13 | 63) => self.polyline(&a, d.form == 63, &m)?,
            (110, 0) => vec![Piece::line(self.place(&a, 0, &m)?, self.place(&a, 3, &m)?, de)],
            (112, _) => self.b_spline(self.parametric_spline(&a, &m)?, de, corners),
            (126, _) => self.b_spline(self.rational(&a, &m)?, de, corners),
            _ => return out("unsupported", "", de),
        };
        let pieces: Vec<Piece> = pieces.into_iter().filter(|p| !p.is_point(1e-12)).collect();
        if pieces.iter().any(|p| !finite(p.start()) || !finite(p.end())) {
            return out("malformed", "number", de);
        }
        Ok(pieces)
    }

    fn b_spline(&self, c: NurbsCurve, de: u32, corners: bool) -> Vec<Piece> {
        if corners {
            smooth_pieces(c, de)
        } else {
            vec![Piece::nurbs(c, de)]
        }
    }

    /// How far the ends of an arc are apart that may be short or go round.
    pub fn gap_of_arc(&self, p: &Piece) -> Option<f64> {
        self.short.get(&p.from).filter(|_| matches!(p.shape, Shape::Conic { .. })).map(|s| s.1)
    }

    /// An arc whose ends lie together, taken as a circle, is as short as it says where its
    /// neighbours, which end and start at the `ends`, need its length.
    pub fn settle_arc(&mut self, p: &mut Piece, ends: Option<(P3, P3)>) {
        let Some(&(sweep, gap)) = self.short.get(&p.from) else { return };
        let Shape::Conic { .. } = p.shape else { return };
        if ends.is_some_and(|(a, b)| gap > ROUNDING_M && dist(a, b) > 0.5 * gap) {
            // Backwards, its range is below zero.
            p.range = if p.range[0] < 0.0 { [-sweep, 0.0] } else { [0.0, sweep] };
        } else if gap > SAME_M {
            self.closed.insert(p.from);
        }
    }

    /// 100: ZT, centre, start, end; counterclockwise about +Z.
    fn arc(&mut self, a: &Args<'_>, m: &Mat) -> Read<Piece> {
        let v = a.reals(0, 7)?;
        let g = |i: usize| self.k * v.get(i).copied().unwrap_or(f64::NAN);
        let (c, s, e) = ([g(1), g(2), g(0)], [g(3), g(4), g(0)], [g(5), g(6), g(0)]);
        let r = dist(c, s);
        let Some(x) = unit(sub(s, c)) else { return out("malformed", "radius", a.de) };
        let y = [-x[1], x[0], 0.0];
        let gap = dist(s, e);
        let mut sweep = turn(sub(e, c), x, y, gap == 0.0, a.de)?;
        // An arc that is shorter than what ends are joined at is a circle that did not quite
        // meet its start, unless what stands beside it says otherwise.
        if sweep < 1.0 && gap <= CLOSED_ARC_M {
            if self.link {
                self.short.insert(a.de, (sweep, gap));
            } else if gap > SAME_M {
                self.closed.insert(a.de);
            }
            sweep = TAU;
        } else if gap <= SAME_M {
            sweep = TAU;
        }
        let shape = Shape::Conic { c: m.point(c), x: m.dir(x), y: m.dir(y), a: r, b: r };
        Ok(Piece { shape, range: [0.0, sweep], from: a.de })
    }

    /// 104: A x2 + B xy + C y2 + D x + E y + F = 0 in the plane Z = ZT, from start to end.
    fn conic(&self, p: &Args<'_>, form: i32, m: &Mat) -> Read<Piece> {
        let v = p.reals(0, 11)?;
        let g = |i: usize| v.get(i).copied().unwrap_or(f64::NAN);
        let (a, b, c, d, e, f0) = (g(0), g(1), g(2), g(3), g(4), g(5));
        let bad = |detail| out("malformed", detail, p.de);
        let num = |r: Result<f64, fid_num::NumError>| r.or_else(|_| out("malformed", "number", p.de));
        let angle = if b == 0.0 { 0.0 } else { 0.5 * num(f::atan2(b, a - c))? };
        let (s, k) = (num(f::sin(angle))?, num(f::cos(angle))?);
        // In axes turned by the angle there is no mixed term.
        let (a1, c1) = (a * k * k + b * k * s + c * s * s, a * s * s - b * k * s + c * k * k);
        let (d1, e1) = (d * k + e * s, e * k - d * s);
        let large = a1.abs().max(c1.abs());
        if !(large > 0.0 && large.is_finite()) {
            return bad("conic");
        }
        // Points and directions of the turned axes in space.
        let to = |x: f64, y: f64| m.point([self.k * (x * k - y * s), self.k * (x * s + y * k), self.k * g(6)]);
        let (dx, dy) = (m.dir([k, s, 0.0]), m.dir([-s, k, 0.0]));
        let turned = |i: usize| (g(i) * k + g(i + 1) * s, g(i + 1) * k - g(i) * s);
        let (start, end) = (turned(7), turned(9));
        let parabola = form == 3 || a1.abs().min(c1.abs()) <= 1e-12 * large;
        let quadratic = |ctrl: Vec<P3>, w: Option<Vec<f64>>| {
            let parts = NurbsCurveParts {
                degree: 2,
                knots: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
                ctrl,
                weights: w,
                periodic: false,
            };
            match NurbsCurve::new(parts) {
                Ok(c) => Ok(Piece::nurbs(c, p.de)),
                Err(_) => out("malformed", "conic", p.de),
            }
        };
        if parabola {
            // Along `t` the parabola is flat, across it opens: q = (alpha t2 + beta t + gamma).
            let flat_x = a1.abs() >= c1.abs();
            let (q2, l_t, l_q) = if flat_x { (a1, d1, e1) } else { (c1, e1, d1) };
            if l_q == 0.0 {
                return bad("conic");
            }
            let q = |t: f64| -(q2 * t * t + l_t * t + f0) / l_q;
            let slope = |t: f64| -(2.0 * q2 * t + l_t) / l_q;
            let (t0, t1) = if flat_x { (start.0, end.0) } else { (start.1, end.1) };
            let at = |t: f64, q: f64| if flat_x { to(t, q) } else { to(q, t) };
            let middle = q(t0) + slope(t0) * 0.5 * (t1 - t0);
            return quadratic(vec![at(t0, q(t0)), at(0.5 * (t0 + t1), middle), at(t1, q(t1))], None);
        }
        let (x0, y0) = (-d1 / (2.0 * a1), -e1 / (2.0 * c1));
        let level = d1 * d1 / (4.0 * a1) + e1 * e1 / (4.0 * c1) - f0;
        let (a2, b2) = (level / a1, level / c1);
        if a2 > 0.0 && b2 > 0.0 {
            let (ra, rb) = (num(f::sqrt(a2))?, num(f::sqrt(b2))?);
            let local = |q: (f64, f64)| ((q.0 - x0) / ra, (q.1 - y0) / rb);
            let (ls, le) = (local(start), local(end));
            let t0 = num(f::atan2(ls.1, ls.0))?;
            let mut t1 = num(f::atan2(le.1, le.0))?;
            let same = (start.0 - end.0).abs().max((start.1 - end.1).abs()) * self.k <= SAME_M;
            if same {
                t1 = t0 + TAU;
            } else if t1 <= t0 {
                t1 += TAU;
            }
            let (mut ra, mut rb) = (self.k * ra, self.k * rb);
            if (ra - rb).abs() <= 1e-12 * ra {
                (ra, rb) = (ra, ra);
            }
            let shape = Shape::Conic { c: to(x0, y0), x: dx, y: dy, a: ra, b: rb };
            return Ok(Piece { shape, range: [t0, t1], from: p.de });
        }
        if a2 == 0.0 || b2 == 0.0 || (a2 < 0.0 && b2 < 0.0) || !(a2 * b2).is_finite() {
            return bad("conic");
        }
        // A hyperbola: along the first axis cosh, along the other sinh.
        let along_x = a2 > 0.0;
        let (ra, rb) = (num(f::sqrt(a2.abs()))?, num(f::sqrt(b2.abs()))?);
        let (sa, sb) = if along_x { (ra, rb) } else { (rb, ra) };
        let split = |q: (f64, f64)| if along_x { (q.0 - x0, q.1 - y0) } else { (q.1 - y0, q.0 - x0) };
        let (hs, he) = (split(start), split(end));
        let side = if hs.0 < 0.0 { -1.0 } else { 1.0 };
        let (s0, s1) = (hs.1 / sb, he.1 / sb);
        let (c0, c1) = (num(f::sqrt(1.0 + s0 * s0))?, num(f::sqrt(1.0 + s1 * s1))?);
        let d = c0 * c1 - s0 * s1 + 1.0;
        let w = num(f::sqrt(0.5 * d))?;
        let at = |h: f64, q: f64| if along_x { to(x0 + side * h, y0 + q) } else { to(x0 + q, y0 + side * h) };
        let ctrl = vec![at(sa * c0, sb * s0), at(sa * (c0 + c1) / d, sb * (s0 + s1) / d), at(sa * c1, sb * s1)];
        quadratic(ctrl, Some(vec![1.0, w, 1.0]))
    }

    /// The points of a copious data entity (106), without their vectors.
    pub fn points(&self, a: &Args<'_>, m: &Mat) -> Read<Vec<P3>> {
        let (first, each) = match a.int(0)? {
            1 => (3, 2),
            2 => (2, 3),
            3 => (2, 6),
            _ => return out("malformed", "copious_data", a.de),
        };
        let n = a.count(1, each)?;
        let mut all = Vec::with_capacity(n);
        for i in 0..n {
            let at = first + each * i;
            let p = if each == 2 { [a.real(at)?, a.real(at + 1)?, a.real(2)?] } else { a.point(at)? };
            all.push(m.point(scale(self.k, p)));
        }
        Ok(all)
    }

    fn polyline(&self, a: &Args<'_>, closed: bool, m: &Mat) -> Read<Vec<Piece>> {
        let mut c = self.points(a, m)?;
        c.dedup_by(|p, q| dist(*p, *q) <= 1e-12);
        if let (true, Some(&p), Some(&q)) = (closed, c.first(), c.last()) {
            if dist(p, q) > SAME_M {
                c.push(p);
            }
        }
        if c.len() < 2 {
            return out("malformed", "copious_data", a.de);
        }
        Ok(c.windows(2).filter_map(|w| Some(Piece::line(*w.first()?, *w.last()?, a.de))).collect())
    }

    /// 112: CTYPE, H, NDIM, N, N + 1 breakpoints, then A B C D of X, Y and Z for each piece.
    fn parametric_spline(&self, a: &Args<'_>, m: &Mat) -> Read<NurbsCurve> {
        let n = a.count(3, 13)?;
        if n == 0 {
            return out("malformed", "spline", a.de);
        }
        let t = a.reals(4, n + 1)?;
        let mut ctrl: Vec<P3> = Vec::with_capacity(3 * n + 1);
        let mut knots = vec![*t.first().unwrap_or(&f64::NAN); 4];
        for (i, w) in t.windows(2).enumerate() {
            let h = w.last().unwrap_or(&f64::NAN) - w.first().unwrap_or(&f64::NAN);
            let mut b = [[0.0; 3]; 4];
            for axis in 0..3 {
                let c = a.reals(5 + n + 12 * i + 4 * axis, 4)?;
                for (q, v) in b.iter_mut().zip(bernstein(&c, h)) {
                    q[axis] = v;
                }
            }
            // The next piece says where the joint is.
            ctrl.extend(b.iter().take(if i + 1 == n { 4 } else { 3 }).map(|p| m.point(scale(self.k, *p))));
            knots.extend([*w.last().unwrap_or(&f64::NAN); 3]);
        }
        knots.push(*t.last().unwrap_or(&f64::NAN));
        match NurbsCurve::new(NurbsCurveParts { degree: 3, knots, ctrl, weights: None, periodic: false }) {
            Ok(c) => Ok(c),
            Err(e) => out("geometry_refused", e.code(), a.de),
        }
    }

    /// 126: K, M, four flags, K + M + 2 knots, weights, points, V0, V1.
    fn rational(&self, a: &Args<'_>, m: &Mat) -> Read<NurbsCurve> {
        let k = a.count(0, 5)?;
        let p = a.count(1, 1)?;
        let n = k + 1;
        let knots = a.reals(6, k + p + 2)?;
        let w = 6 + k + p + 2;
        let mut c: Vec<H> = Vec::with_capacity(n);
        for i in 0..n {
            let weight = a.real(w + i)?;
            if !(weight > 0.0 && weight.is_finite()) {
                return out("geometry_refused", "bad_weight", a.de);
            }
            c.push(lift(self.place(a, w + n + 3 * i, m)?, weight));
        }
        let (lo, hi) = domain(p, &knots, n);
        let (v0, v1) = range(a, w + 4 * n, lo, hi);
        let made = cut_raw(p, &knots, &c, v0, v1).and_then(|(k, c)| curve_of(p, k, &c));
        match made {
            Some(c) => Ok(c),
            // Say what is wrong with the curve as it stands, if GEO can.
            None => match NurbsCurve::new(NurbsCurveParts {
                degree: p,
                knots,
                ctrl: c.iter().map(|h| [h[0], h[1], h[2]]).collect(),
                weights: None,
                periodic: false,
            }) {
                Err(e) => out("geometry_refused", e.code(), a.de),
                Ok(_) => out("geometry_refused", "bad_range", a.de),
            },
        }
    }
}

/// The angle from `x` counterclockwise to `d`; a full turn when `whole`.
fn turn(d: P3, x: P3, y: P3, whole: bool, de: u32) -> Read<f64> {
    if whole {
        return Ok(TAU);
    }
    match f::atan2(dot(d, y), dot(d, x)) {
        Ok(t) if t > 0.0 => Ok(t),
        Ok(t) => Ok(t + TAU),
        Err(_) => out("malformed", "number", de),
    }
}

/// `a + b s + c s2 + d s3` over `[0, h]` in Bernstein form.
pub(super) fn bernstein(c: &[f64], h: f64) -> [f64; 4] {
    let g = |i: usize| c.get(i).copied().unwrap_or(f64::NAN);
    let (a, b, c, d) = (g(0), g(1) * h, g(2) * h * h, g(3) * h * h * h);
    [a, a + b / 3.0, a + 2.0 * b / 3.0 + c / 3.0, a + b + c + d]
}

/// The domain of a knot vector for `n` points of degree `p`.
pub(super) fn domain(p: usize, knots: &[f64], n: usize) -> (f64, f64) {
    (knots.get(p).copied().unwrap_or(f64::NAN), knots.get(n).copied().unwrap_or(f64::NAN))
}

/// The range that the parameters `i` and `i + 1` give, where it is one inside `[lo, hi]`, else
/// the whole.
pub(super) fn range(a: &Args<'_>, i: usize, lo: f64, hi: f64) -> (f64, f64) {
    let g = |i: usize| a.p.get(i).and_then(IgesParam::as_f64);
    match (g(i), g(i + 1)) {
        (Some(x), Some(y)) if x < y && y > lo && x < hi => (x.max(lo), y.min(hi)),
        _ => (lo, hi),
    }
}

/// Turns pieces so that each starts where the one before ends; false when two do not meet
/// within `tol`.
pub(super) fn chain(all: &mut [Piece], tol: f64) -> bool {
    if let [first, second, ..] = all {
        let (a, b) = (second.start(), second.end());
        let gap = |p: P3| dist(p, a).min(dist(p, b));
        // Only a first piece that fits with its start alone runs the wrong way.
        if gap(first.end()) > tol && gap(first.start()) <= tol {
            *first = first.reversed();
        }
    }
    let mut end: Option<P3> = None;
    for p in all {
        if let Some(e) = end {
            if dist(e, p.start()) > tol {
                if dist(e, p.end()) > tol {
                    return false;
                }
                *p = p.reversed();
            }
        }
        end = Some(p.end());
    }
    true
}
