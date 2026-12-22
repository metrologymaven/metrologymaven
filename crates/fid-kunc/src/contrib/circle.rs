//! Circle fit as an operator of a budget. Spec node `UNC.MODEL.CONTRIB.CIRC`, algorithm [`ALGORITHM_ID`] =
//! `unc.op.fit_circle@1.0.0`.
//!
//! [`value`] returns how much the diameter or the roundness of a fitted circle changes if its points move by `d_i`
//! along their radii, outwards positive. The directions of the points are parameters.
//!
//! # First order
//!
//! A circle moved by `(a, b)` and larger by `r` is `a x + b y + r` further out in the direction `(x, y)`. What is left
//! out is about `d^2 / R`: 1e-10 m for 1 um on a radius of 10 mm. So no size is a parameter, and the residual of a
//! point is `e_i = d_i - (a x_i + b y_i + r)`.
//!
//! # Methods (the outputs are `2 r` and the largest `e_i` less the smallest)
//!
//! - `ls`: the sum of the squares of `e_i` is smallest. The normal equations are solved with pivoting. The diameter is
//!   a weighted sum of the deviations, `2 w_i d_i`, added by `fid_num::red::dot`, and `2 w_i` are its derivatives.
//! - `mz`: the largest `|e_i|` is smallest. `mc`: `r` is smallest with every `e_i <= 0`. `mi`: `r` is largest with
//!   every `e_i >= 0`, which is `-mc` of `-d`.
//!
//! The last three are linear programs, `min t` with `t + ... >= b_k`, solved by the dual simplex method. The active
//! set is as large as the number of unknowns. It starts with points spread around the circle, whose multipliers are
//! not negative. Each step takes in the point that is farthest beyond, and lets the one go whose multiplier reaches
//! zero first (the lowest index of equals). It ends if no point is beyond by more than 2^-44 of the largest deviation.
//! More than [`MAX_STEPS`] steps are `no_convergence`. None of these outputs is smooth, and neither is the roundness of
//! `ls`, so they have no derivative.
//!
//! # Parameters (pinned; first failure wins)
//!
//! Method and output; 3 to [`MAX_POINTS`] directions, at least 4 with `mz` (`point_count`); each a unit vector to 1e-9
//! (`direction`); no roundness with `mc` and `mi` (`no_roundness`); with `mz` neighbours at least [`MIN_APART`] apart
//! (`too_close`); with `mc` and `mi` no gap between neighbours of half a circle or more (`gap`), or the circle would
//! have no limit; and directions that determine three unknowns (`undetermined`), so not all at two places.
//!
//! # What the first order cannot decide
//!
//! If two opposite points carry the circle of `mc` or `mi`, the centre can move across them, `b` say, without a change
//! of the first order. The diameter stays the same. The roundness does not, and `b^2 / (2 R)` decides it, which is not
//! here. With points that are nearly opposite it depends on the size as well. Two points at nearly the same place can
//! decide a minimum zone alone and leave its diameter open in the same way. So these are refused.
//!
//! # A part that is not round
//!
//! The operator returns the change from a perfect circle. For the least-squares diameter that is all there is to say,
//! because the errors of the points add to the form. Everything else depends on which points carry the circle, and the
//! form of the part decides that and not the errors: with 24 points and three lobes of 3 u the minimum-zone diameter
//! has 0.76 u and not 0.59 u. The form is not in the deviations of a model, so [`needs_form`] says that the number is
//! not to be relied on.
//!
//! Determinism: D0. KNP-1: no FMA, no `f64::min`/`max`.

use core::cmp::Ordering;
use core::fmt;

use fid_kci::kci::json::{to_canonical, Json};
use fid_kci::AlgorithmId;
use fid_num::la::Mat;
use fid_num::{f, red};

use crate::dist::UnitCode;
use crate::model::OperatorNode;
use crate::prop::lpu::tan::{OperatorTangent, ProviderError, SamplePoint, ScalarView, TangentOut};

/// Algorithm ID of the operator.
pub const ALGORITHM_ID: &str = "unc.op.fit_circle@1.0.0";
/// Most points.
pub const MAX_POINTS: usize = 64;
/// The output port.
pub const OUTPUT_PORT: &str = "y";
/// Most steps of the search for a minimum.
pub const MAX_STEPS: usize = 1000;
/// How far apart neighbours have to be for a minimum zone, in radians, or nearly so: 2 sin(x / 2).
pub const MIN_APART: f64 = 0.01;
/// How far the length of a direction may be from 1.
const UNIT: f64 = 1e-9;
/// A pivot smaller than this part of the largest one leaves an unknown open.
const PIVOT: f64 = 1e-12;
/// How far a point may be beyond, as a part of the largest deviation: 2^-44.
const BEYOND: f64 = 256.0 * f64::EPSILON;

/// Why the operator has no result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CircleError {
    /// The parameters are refused, with the reason.
    Params(&'static str),
    /// Not one value for each point.
    InputCount,
    /// A value is no finite number.
    NotFinite,
    /// The search for the minimum did not end.
    NoConvergence,
    /// An overflow.
    Numeric,
    /// The output is not smooth.
    NoDerivative,
    /// A value is not in metres.
    Unit,
}

impl CircleError {
    /// Stable code.
    pub const fn code(&self) -> &'static str {
        match self {
            CircleError::Params(reason) => reason,
            CircleError::InputCount => "input_count",
            CircleError::NotFinite => "not_finite",
            CircleError::NoConvergence => "no_convergence",
            CircleError::Numeric => "numeric",
            CircleError::NoDerivative => "no_derivative",
            CircleError::Unit => "unit",
        }
    }
}

impl fmt::Display for CircleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for CircleError {}

/// The fitting method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FitMethod {
    /// Least squares.
    LeastSquares,
    /// Minimum zone.
    MinimumZone,
    /// Minimum circumscribed.
    Circumscribed,
    /// Maximum inscribed.
    Inscribed,
}

impl FitMethod {
    const ALL: [(FitMethod, &'static str); 4] = [
        (FitMethod::LeastSquares, "ls"),
        (FitMethod::MinimumZone, "mz"),
        (FitMethod::Circumscribed, "mc"),
        (FitMethod::Inscribed, "mi"),
    ];
}

/// What of the circle is returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Output {
    /// The change of the diameter.
    Diameter,
    /// The roundness: how far the residuals are apart.
    Roundness,
}

impl Output {
    const ALL: [(Output, &'static str); 2] = [(Output::Diameter, "diameter"), (Output::Roundness, "roundness")];
}

fn wire<T: PartialEq + Copy>(all: &[(T, &'static str)], v: T) -> &'static str {
    all.iter().find(|(x, _)| *x == v).map_or("", |(_, s)| s)
}

fn read<T: Copy>(all: &[(T, &'static str)], v: &Json, reason: &'static str) -> Result<T, CircleError> {
    let found = match v {
        Json::Str(s) => all.iter().find(|(_, name)| name == s).map(|(x, _)| *x),
        _ => None,
    };
    found.ok_or(CircleError::Params(reason))
}

/// The parameters. JSON form: `{"directions":[[x,y]..],"method","output"}`, the parts of a direction as 16 lowercase hex
/// digits of the IEEE-754 bits, in the order of the input ports `d0`, `d1` and so on.
#[derive(Debug, Clone, PartialEq)]
pub struct CircleParams {
    directions: Vec<[f64; 2]>,
    method: FitMethod,
    output: Output,
}

fn number(v: &Json) -> Result<f64, CircleError> {
    let bad = CircleError::Params("not_canonical_f64");
    let Json::Str(s) = v else { return Err(bad) };
    if s.len() != 16 || !s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err(bad);
    }
    u64::from_str_radix(s, 16).map(f64::from_bits).map_err(|_| bad)
}

/// The name of the port of point `i`.
pub fn port(i: usize) -> String {
    format!("d{i}")
}

impl CircleParams {
    /// Checks the parameters (see the module documentation).
    pub fn new(directions: Vec<[f64; 2]>, method: FitMethod, output: Output) -> Result<CircleParams, CircleError> {
        let bad = |reason| Err(CircleError::Params(reason));
        let least = if method == FitMethod::MinimumZone { 4 } else { 3 };
        if !(least..=MAX_POINTS).contains(&directions.len()) {
            return bad("point_count");
        }
        check_directions(&directions)?;
        let p = CircleParams { directions, method, output };
        let sorted = p.sorted();
        let next = sorted.iter().skip(1).chain(sorted.first());
        if method == FitMethod::MinimumZone {
            let apart = |a: usize, b: usize| {
                let ([ax, ay], [bx, by]) = (p.at(a), p.at(b));
                (ax - bx) * (ax - bx) + (ay - by) * (ay - by)
            };
            if sorted.iter().zip(next).any(|(a, b)| apart(*a, *b) < MIN_APART * MIN_APART) {
                return bad("too_close");
            }
        } else if method != FitMethod::LeastSquares {
            if output == Output::Roundness {
                return bad("no_roundness");
            }
            // A little less than 4 is a neighbour at the same place, turned back by the rounding.
            let gap = |key: f64| (2.0 - UNIT..4.0 - UNIT).contains(&key);
            if sorted.iter().zip(next).any(|(a, b)| gap(p.key(*a, *b))) {
                return bad("gap");
            }
        }
        if ls_weights(&p.directions).is_none() {
            return bad("undetermined");
        }
        // A start without its multipliers would only show with the first value.
        if method != FitMethod::LeastSquares && p.extreme(&vec![0.0; p.directions.len()]).is_err() {
            return bad("undetermined");
        }
        Ok(p)
    }

    /// The directions, in order.
    pub fn directions(&self) -> &[[f64; 2]] {
        &self.directions
    }

    /// Reads the parameter object.
    pub fn from_json(v: &Json) -> Result<CircleParams, CircleError> {
        let bad = |reason| Err(CircleError::Params(reason));
        const KEYS: [&str; 3] = ["directions", "method", "output"];
        let Json::Obj(all) = v else { return bad("not_object") };
        if all.iter().any(|(k, _)| !KEYS.contains(&k.as_str())) {
            return bad("unknown_key");
        }
        if all.len() > KEYS.len() {
            return bad("duplicate_key");
        }
        let get = |key: &str| all.iter().find(|(k, _)| k == key).map(|(_, v)| v);
        let get = |key: &str| get(key).ok_or(CircleError::Params("missing_key"));
        let method = read(&FitMethod::ALL, get("method")?, "method")?;
        let output = read(&Output::ALL, get("output")?, "output")?;
        let Json::Arr(rows) = get("directions")? else { return bad("direction") };
        if rows.len() > MAX_POINTS {
            return bad("point_count");
        }
        let mut directions = Vec::with_capacity(rows.len());
        for row in rows {
            let Json::Arr(row) = row else { return bad("direction") };
            let [x, y] = row.as_slice() else { return bad("direction") };
            directions.push([number(x)?, number(y)?]);
        }
        CircleParams::new(directions, method, output)
    }

    /// Reads the RFC 8785 bytes of a parameter object.
    pub fn from_canonical(bytes: &[u8]) -> Result<CircleParams, CircleError> {
        let v = crate::model::reader::read(bytes).map_err(|_| CircleError::Params("not_json"))?;
        CircleParams::from_json(&v)
    }

    /// The parameter object.
    pub fn to_json(&self) -> Json {
        let hex = |x: &f64| Json::Str(format!("{:016x}", x.to_bits()));
        let rows = self.directions.iter().map(|d| Json::Arr(d.iter().map(hex).collect()));
        let text = |s: &str| Json::Str(s.to_owned());
        Json::Obj(vec![
            ("directions".to_owned(), Json::Arr(rows.collect())),
            ("method".to_owned(), text(wire(&FitMethod::ALL, self.method))),
            ("output".to_owned(), text(wire(&Output::ALL, self.output))),
        ])
    }

    /// RFC 8785 bytes of [`Self::to_json`].
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, CircleError> {
        to_canonical(&self.to_json()).map_err(|_| CircleError::Params("not_json"))
    }

    /// Whether the ports of `op` are those of the points, `d0`, `d1` and so on in metres with one edge each, and one
    /// output `y` in metres.
    pub fn check_ports(&self, op: &OperatorNode) -> bool {
        let metre = UnitCode::Metre;
        self.directions.len() == op.ports_in.len()
            && op.ports_in.iter().enumerate().all(|(i, p)| p.name == port(i) && p.unit == metre && p.arity == 1)
            && matches!(op.ports_out.as_slice(), [y] if y.name == OUTPUT_PORT && y.unit == metre)
    }

    fn at(&self, i: usize) -> [f64; 2] {
        self.directions.get(i).copied().unwrap_or([0.0, 0.0])
    }

    /// Where point `i` is from point `from`, counterclockwise: 0 at the same place, 2 opposite, below 4. It grows with
    /// the angle and needs no angle.
    fn key(&self, from: usize, i: usize) -> f64 {
        let ([ax, ay], [bx, by]) = (self.at(from), self.at(i));
        let (dot, cross) = (ax * bx + ay * by, ax * by - ay * bx);
        let part = dot / (dot.abs() + cross.abs());
        if cross >= 0.0 {
            1.0 - part
        } else {
            3.0 + part
        }
    }

    /// The points in the order around the circle, from point 0.
    fn sorted(&self) -> Vec<usize> {
        let mut keys: Vec<(f64, usize)> = (0..self.directions.len()).map(|i| (self.key(0, i), i)).collect();
        keys.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(Ordering::Equal).then(a.1.cmp(&b.1)));
        keys.into_iter().map(|(_, i)| i).collect()
    }

    /// `(a, b, r)` of the circle for these deviations.
    fn circle(&self, d: &[f64]) -> Result<[f64; 3], CircleError> {
        if self.method == FitMethod::LeastSquares {
            return least_squares(&self.directions, d).ok_or(CircleError::Numeric);
        }
        self.extreme(d)
    }

    fn extreme(&self, d: &[f64]) -> Result<[f64; 3], CircleError> {
        let sorted = self.sorted();
        let n = sorted.len();
        let get = |i: usize| sorted.get(i % n).copied().unwrap_or(0);
        if self.method == FitMethod::MinimumZone {
            // Two rows for each point: outwards, then inwards.
            let row = |k: usize| {
                let ([x, y], s) = (self.at(k / 2), if k.is_multiple_of(2) { 1.0 } else { -1.0 });
                ([1.0, s * x, s * y, s], s * d.get(k / 2).copied().unwrap_or(0.0))
            };
            // The multipliers of four points in order around a circle have signs in turn.
            let start = [2 * get(0), 2 * get(n / 4) + 1, 2 * get(n / 2), 2 * get(3 * n / 4) + 1];
            let [_, a, b, r] = lowest(2 * n, row, start)?;
            return Ok([a, b, r]);
        }
        let sign = if self.method == FitMethod::Circumscribed { 1.0 } else { -1.0 };
        let row = |k: usize| {
            let [x, y] = self.at(k);
            ([1.0, x, y], sign * d.get(k).copied().unwrap_or(0.0))
        };
        // The last point within half a circle from point 0 and the one after it: the centre is between the three.
        let first = get(0);
        let within = (0..n).take_while(|i| self.key(first, get(*i)) <= 2.0).count();
        let [r, a, b] = lowest(n, row, [first, get(within.saturating_sub(1)), get(within)])?;
        Ok([sign * a, sign * b, sign * r])
    }
}

fn check_directions(directions: &[[f64; 2]]) -> Result<(), CircleError> {
    let unit = |[x, y]: &[f64; 2]| {
        let off = x * x + y * y - 1.0;
        off.is_finite() && off.abs() <= 2.0 * UNIT
    };
    if directions.iter().all(unit) {
        Ok(())
    } else {
        Err(CircleError::Params("direction"))
    }
}

/// The solution of `rows x = rhs` with partial pivoting, or `None` without a clear one.
fn solve<const M: usize>(mut rows: [[f64; M]; M], mut rhs: [f64; M]) -> Option<[f64; M]> {
    let mut largest = 0.0;
    for i in 0..M {
        let size = |k: usize| rows.get(k).and_then(|r| r.get(i)).map_or(0.0, |x| x.abs());
        let mut p = i;
        for k in i + 1..M {
            if size(k) > size(p) {
                p = k;
            }
        }
        let pivot = size(p);
        if pivot > largest {
            largest = pivot;
        }
        if !pivot.is_finite() || pivot <= PIVOT * largest {
            return None;
        }
        rows.swap(i, p);
        rhs.swap(i, p);
        let (top, right) = (*rows.get(i)?, *rhs.get(i)?);
        for k in i + 1..M {
            let row = rows.get_mut(k)?;
            let factor = *row.get(i)? / *top.get(i)?;
            row.iter_mut().zip(top).for_each(|(x, t)| *x -= factor * t);
            *rhs.get_mut(k)? -= factor * right;
        }
    }
    let mut x = [0.0; M];
    for i in (0..M).rev() {
        let row = rows.get(i)?;
        let known: f64 = row.iter().zip(&x).skip(i + 1).fold(0.0, |sum, (r, x)| sum + r * x);
        *x.get_mut(i)? = (*rhs.get(i)? - known) / *row.get(i)?;
    }
    x.iter().all(|x| x.is_finite()).then_some(x)
}

fn transposed<const M: usize>(rows: &[[f64; M]; M]) -> [[f64; M]; M] {
    core::array::from_fn(|i| core::array::from_fn(|j| rows.get(j).and_then(|r| r.get(i)).copied().unwrap_or(0.0)))
}

/// `min x_0` with `row_k x >= b_k` for `count` rows, whose first number is 1, from the active set `active`.
fn lowest<const M: usize>(
    count: usize,
    row: impl Fn(usize) -> ([f64; M], f64),
    mut active: [usize; M],
) -> Result<[f64; M], CircleError> {
    let stuck = CircleError::NoConvergence;
    let scale = (0..count).fold(0.0, |s, k| {
        let b = row(k).1.abs();
        if b > s {
            b
        } else {
            s
        }
    });
    let mut goal = [0.0; M];
    if let Some(first) = goal.first_mut() {
        *first = 1.0;
    }
    for _ in 0..MAX_STEPS {
        let (rows, rhs) = (active.map(|k| row(k).0), active.map(|k| row(k).1));
        let x = solve(rows, rhs).ok_or(stuck)?;
        let turned = transposed(&rows);
        let multipliers = solve(turned, goal).ok_or(stuck)?;
        if multipliers.iter().any(|m| *m < -1e-9) {
            return Err(stuck);
        }
        let (mut worst, mut enters) = (BEYOND * scale, None);
        for k in 0..count {
            let (r, b) = row(k);
            let beyond = b - r.iter().zip(&x).fold(0.0, |sum, (r, x)| sum + r * x);
            if beyond > worst && !active.contains(&k) {
                (worst, enters) = (beyond, Some(k));
            }
        }
        let Some(enters) = enters else { return Ok(x) };
        let shares = solve(turned, row(enters).0).ok_or(stuck)?;
        let (mut least, mut leaves) = (f64::INFINITY, None);
        for (slot, ((m, s), k)) in multipliers.iter().zip(&shares).zip(&active).enumerate() {
            if *s > 1e-12 {
                let ratio = if *m > 0.0 { m / s } else { 0.0 };
                let lower = leaves.is_some_and(|(_, other)| ratio == least && *k < other);
                if ratio < least || lower {
                    (least, leaves) = (ratio, Some((slot, *k)));
                }
            }
        }
        let (slot, _) = leaves.ok_or(stuck)?;
        *active.get_mut(slot).ok_or(stuck)? = enters;
    }
    Err(stuck)
}

/// The matrix of the normal equations.
fn gram(directions: &[[f64; 2]]) -> [[f64; 3]; 3] {
    let mut m = [[0.0; 3]; 3];
    for [x, y] in directions {
        let r = [*x, *y, 1.0];
        for (row, a) in m.iter_mut().zip(r) {
            row.iter_mut().zip(r).for_each(|(cell, b)| *cell += a * b);
        }
    }
    m
}

fn least_squares(directions: &[[f64; 2]], d: &[f64]) -> Option<[f64; 3]> {
    let mut rhs = [0.0; 3];
    for ([x, y], d) in directions.iter().zip(d) {
        rhs.iter_mut().zip([*x, *y, 1.0]).for_each(|(sum, r)| *sum += r * d);
    }
    solve(gram(directions), rhs)
}

/// How much the least-squares radius changes with the deviation of each point.
fn ls_weights(directions: &[[f64; 2]]) -> Option<Vec<f64>> {
    let [a, b, c] = solve(gram(directions), [0.0, 0.0, 1.0])?;
    Some(directions.iter().map(|[x, y]| a * x + b * y + c).collect())
}

/// The standard uncertainty of a least-squares diameter for a standard uncertainty of 1 of every point, if their
/// errors are independent: `2 sqrt(w_1^2 + ... + w_n^2)`. For evenly spread points it is `2 / sqrt(n)`. Any number of
/// points from 3 on.
pub fn ls_diameter_spread(directions: &[[f64; 2]]) -> Result<f64, CircleError> {
    if directions.len() < 3 {
        return Err(CircleError::Params("point_count"));
    }
    check_directions(directions)?;
    let w = ls_weights(directions).ok_or(CircleError::Params("undetermined"))?;
    let sum = red::sum_sq(&w).map_err(|_| CircleError::Numeric)?;
    f::sqrt(sum).map(|root| 2.0 * root).map_err(|_| CircleError::Numeric)
}

/// The plane of a circle: a point in it and two perpendicular unit vectors.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plane {
    /// The origin of the coordinates in the plane.
    pub origin: [f64; 3],
    /// The first axis.
    pub u: [f64; 3],
    /// The second axis.
    pub v: [f64; 3],
}

/// What the points of a fitted least-squares circle say about its uncertainty.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Arrangement {
    /// [`ls_diameter_spread`] of the points.
    pub factor: f64,
    /// The largest angle between neighbours, seen from the centre, in radians.
    pub largest_gap: f64,
    /// The root of the sum of the squared radial residuals over `n - 3`. Three points have none.
    pub scatter: Option<f64>,
    /// The same of the distances from the plane.
    pub out_of_plane: Option<f64>,
}

/// The arrangement of `points` around the circle with the centre `centre` in `plane` and the radius `radius`.
/// `direction` if a point is at the centre.
pub fn arrangement(
    points: &[[f64; 3]],
    plane: &Plane,
    centre: [f64; 2],
    radius: f64,
) -> Result<Arrangement, CircleError> {
    let bad = |_| CircleError::Numeric;
    let along = |p: &[f64; 3], axis: &[f64; 3]| {
        let ([px, py, pz], [ox, oy, oz], [x, y, z]) = (*p, plane.origin, *axis);
        (px - ox) * x + (py - oy) * y + (pz - oz) * z
    };
    let (mut directions, mut angles, mut residuals) = (Vec::new(), Vec::new(), Vec::new());
    let ([ux, uy, uz], [vx, vy, vz]) = (plane.u, plane.v);
    let normal = [uy * vz - uz * vy, uz * vx - ux * vz, ux * vy - uy * vx];
    let mut heights = Vec::new();
    for p in points {
        let (x, y) = (along(p, &plane.u) - centre[0], along(p, &plane.v) - centre[1]);
        let length = f::hypot(x, y).map_err(bad)?;
        if length == 0.0 {
            return Err(CircleError::Params("direction"));
        }
        directions.push([x / length, y / length]);
        angles.push(f::atan2(y, x).map_err(bad)?);
        residuals.push(length - radius);
        heights.push(along(p, &normal));
    }
    let factor = ls_diameter_spread(&directions)?;
    angles.sort_by(f64::total_cmp);
    let around = angles.first().map(|a| a + core::f64::consts::TAU);
    let mut largest_gap = 0.0;
    for (a, b) in angles.iter().zip(angles.iter().skip(1).copied().chain(around)) {
        if b - a > largest_gap {
            largest_gap = b - a;
        }
    }
    let spread = |of: &[f64]| match points.len() {
        0..=3 => Ok(None),
        n => {
            let sum = red::sum_sq(of).map_err(bad)?;
            f::sqrt(sum / (n - 3) as f64).map(Some).map_err(bad)
        }
    };
    Ok(Arrangement { factor, largest_gap, scatter: spread(&residuals)?, out_of_plane: spread(&heights)? })
}

/// Whether a least-squares diameter follows points with the standard uncertainty `u_point` in a straight line. Not if
/// `u_diameter` is more than 0.05 of the diameter: on an arc the diameter goes with one over the height of the arc.
/// And not if `u_point^2 / radius`, about the shift of the mean that is left out, is more than 0.1 `u_diameter`.
pub fn follows_straight(u_point: f64, u_diameter: f64, radius: f64) -> bool {
    u_diameter <= 0.1 * radius && u_point * u_point <= 0.1 * u_diameter * radius
}

/// The standard uncertainty of a sum of two independent parts.
pub fn together(a: f64, b: f64) -> Result<f64, CircleError> {
    f::hypot(a, b).map_err(|_| CircleError::Numeric)
}

/// Whether `scatter` of `n` points is more than independent errors of the standard uncertainty `u` explain. The limit
/// is `u (1 + 1.64 / sqrt(2 (n - 3)))`, about the 95 % point of the scatter of normal errors.
pub fn scatters_more(scatter: f64, u: f64, n: usize) -> Result<bool, CircleError> {
    let root = f::sqrt(2.0 * n.saturating_sub(3) as f64).map_err(|_| CircleError::Numeric)?;
    Ok(scatter > u * (1.0 + 1.64 / root))
}

/// Whether the output for these parameters depends on the form of the part, which no model has: every one but the
/// least-squares diameter. So do parameters that cannot be read.
pub fn needs_form(params: &Json) -> bool {
    !CircleParams::from_json(params).is_ok_and(|p| (p.method, p.output) == (FitMethod::LeastSquares, Output::Diameter))
}

/// The output for the deviations `d`, one for each point.
pub fn value(p: &CircleParams, d: &[f64]) -> Result<f64, CircleError> {
    if d.len() != p.directions.len() {
        return Err(CircleError::InputCount);
    }
    if d.iter().any(|d| !d.is_finite()) {
        return Err(CircleError::NotFinite);
    }
    let y = match (p.method, p.output) {
        (FitMethod::LeastSquares, Output::Diameter) => red::dot(&slopes(p)?, d).map_err(|_| CircleError::Numeric)?,
        (_, Output::Diameter) => 2.0 * p.circle(d)?[2],
        (_, Output::Roundness) => {
            let [a, b, r] = p.circle(d)?;
            let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
            for ([x, y], d) in p.directions.iter().zip(d) {
                let e = d - (a * x + b * y + r);
                low = if e < low { e } else { low };
                high = if e > high { e } else { high };
            }
            high - low
        }
    };
    if y.is_finite() {
        Ok(y + 0.0)
    } else {
        Err(CircleError::Numeric)
    }
}

/// The derivatives of the least-squares diameter.
pub fn slopes(p: &CircleParams) -> Result<Vec<f64>, CircleError> {
    if (p.method, p.output) != (FitMethod::LeastSquares, Output::Diameter) {
        return Err(CircleError::NoDerivative);
    }
    let w = ls_weights(&p.directions).ok_or(CircleError::Params("undetermined"))?;
    Ok(w.into_iter().map(|w| 2.0 * w).collect())
}

/// The derivatives for LPU.
#[derive(Debug, Clone)]
pub struct CircleTangent {
    id: AlgorithmId,
}

impl CircleTangent {
    /// The provider for [`ALGORITHM_ID`].
    pub fn new() -> Result<CircleTangent, fid_kci::CardError> {
        Ok(CircleTangent { id: AlgorithmId::parse(ALGORITHM_ID)? })
    }
}

fn provider_error(e: CircleError) -> ProviderError {
    ProviderError::new(e.code(), &e.to_string())
}

impl OperatorTangent for CircleTangent {
    fn alg_id(&self) -> &AlgorithmId {
        &self.id
    }

    fn jacobian(&self, params: &[u8], inputs: &[ScalarView]) -> Result<TangentOut, ProviderError> {
        let p = CircleParams::from_canonical(params).map_err(provider_error)?;
        let d: Vec<f64> = inputs.iter().map(|i| i.value).collect();
        value(&p, &d).map_err(provider_error)?;
        if inputs.iter().any(|i| i.unit != UnitCode::Metre) {
            return Err(provider_error(CircleError::Unit));
        }
        let row = slopes(&p).map_err(provider_error)?;
        let jac = Mat::new(1, row.len(), row).map_err(|_| provider_error(CircleError::Numeric))?;
        Ok(TangentOut { jac, kinks: Vec::new() })
    }

    /// Four points at quarter turns, and four on a part of a circle.
    fn sample_points(&self) -> Vec<SamplePoint> {
        let point = |directions: Vec<[f64; 2]>| -> Result<SamplePoint, CircleError> {
            let d = [2e-6, -1e-6, 5e-7, 1e-6];
            let inputs = d.iter().map(|&value| ScalarView { value, unit: UnitCode::Metre }).collect();
            let p = CircleParams::new(directions, FitMethod::LeastSquares, Output::Diameter)?;
            Ok(SamplePoint { params: p.canonical_bytes()?, inputs })
        };
        let points: Result<Vec<SamplePoint>, CircleError> = [
            point(vec![[1.0, 0.0], [0.0, 1.0], [-1.0, 0.0], [0.0, -1.0]]),
            point(vec![[1.0, 0.0], [0.8, 0.6], [0.6, 0.8], [0.0, 1.0]]),
        ]
        .into_iter()
        .collect();
        points.unwrap_or_default()
    }
}
