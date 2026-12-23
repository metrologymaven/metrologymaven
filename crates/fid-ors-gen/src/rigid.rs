//! Rigid transforms in 256-bit numbers, and the transform that solves a set of alignment equations.
//!
//! An equation is `d . (R m + t - n) = 0` for a measured point `m`, a nominal point `n` and a
//! direction `d`. [`solve`] finds the transform with the smallest sum of squares of the left sides
//! near a start, by Gauss-Newton steps. With six independent equations that is their solution.

use fid_rdl_gen::{Hp, HpError};

/// A vector.
pub type V3 = [Hp; 3];

/// Most steps of [`solve`]. From a start within a tenth of a radian it takes about seven.
const MAX_STEPS: u32 = 60;
/// A step below `2^-216`, about 1e-65, changes no digit that is written.
const DONE_EXP: i32 = -216;
/// A pivot below `2^-100` of the largest entry means that the equations do not fix the transform.
const PIVOT_EXP: i32 = -100;

/// Why there is no solution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SolveError {
    /// The equations leave a motion free.
    Singular,
    /// The steps did not become small.
    NotConverged,
    /// A number left the range of the arithmetic.
    Number(HpError),
}

impl std::fmt::Display for SolveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SolveError::Singular => f.write_str("the equations leave a motion free"),
            SolveError::NotConverged => f.write_str("the solution was not reached"),
            SolveError::Number(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for SolveError {}

impl From<HpError> for SolveError {
    fn from(e: HpError) -> SolveError {
        SolveError::Number(e)
    }
}

pub fn dot(a: V3, b: V3) -> Hp {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

pub fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

pub fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub fn scale(a: V3, k: Hp) -> V3 {
    a.map(|x| x * k)
}

pub fn norm(a: V3) -> Result<Hp, HpError> {
    dot(a, a).sqrt()
}

/// A unit quaternion `(w, x, y, z)`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Quat(Hp, V3);

impl Quat {
    fn from_vector(r: V3) -> Result<Quat, HpError> {
        let angle = norm(r)?;
        if angle.is_zero() {
            return Ok(Quat(Hp::ONE, r));
        }
        let (s, c) = angle.scale_pow2(-1).try_sin_cos()?;
        Ok(Quat(c, scale(r, (s / angle)?)))
    }

    /// The rotation vector with an angle of 0 to pi.
    fn to_vector(self) -> Result<V3, HpError> {
        let (w, v) = if self.0.is_negative() { (-self.0, self.1.map(|x| -x)) } else { (self.0, self.1) };
        let s = norm(v)?;
        if s.is_zero() {
            return Ok(v);
        }
        Ok(scale(v, (Hp::atan2(s, w)?.scale_pow2(1) / s)?))
    }

    /// `self` after `first`, with the length corrected to 1.
    fn after(self, first: Quat) -> Result<Quat, HpError> {
        let (a, b) = (self, first);
        let w = a.0 * b.0 - dot(a.1, b.1);
        let v = add(add(scale(b.1, a.0), scale(a.1, b.0)), cross(a.1, b.1));
        let n = (w * w + dot(v, v)).sqrt()?;
        Ok(Quat((w / n)?, [(v[0] / n)?, (v[1] / n)?, (v[2] / n)?]))
    }

    fn rotate(self, p: V3) -> V3 {
        let t = scale(cross(self.1, p), Hp::from_u64(2));
        add(add(p, scale(t, self.0)), cross(self.1, t))
    }
}

/// `x -> R x + t`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rigid {
    q: Quat,
    t: V3,
}

impl Rigid {
    /// From a rotation vector in rad and a translation in m.
    pub fn new(rotation: V3, translation: V3) -> Result<Rigid, HpError> {
        Ok(Rigid { q: Quat::from_vector(rotation)?, t: translation })
    }

    /// The rotation vector, with an angle of 0 to pi.
    pub fn rotation(&self) -> Result<V3, HpError> {
        self.q.to_vector()
    }

    pub fn translation(&self) -> V3 {
        self.t
    }

    pub fn apply(&self, p: V3) -> V3 {
        add(self.q.rotate(p), self.t)
    }

    /// The point that this transform moves to `p`.
    pub fn undo(&self, p: V3) -> V3 {
        Quat(self.q.0, self.q.1.map(|x| -x)).rotate(sub(p, self.t))
    }

    /// A direction turned by the rotation.
    pub fn turn(&self, d: V3) -> V3 {
        self.q.rotate(d)
    }

    /// The direction that the rotation turns to `d`.
    pub fn unturn(&self, d: V3) -> V3 {
        Quat(self.q.0, self.q.1.map(|x| -x)).rotate(d)
    }

    /// This transform, then a rotation by `rotation` about the origin, then a shift.
    pub fn then(&self, rotation: V3, shift: V3) -> Result<Rigid, HpError> {
        let step = Quat::from_vector(rotation)?;
        Ok(Rigid { q: step.after(self.q)?, t: add(step.rotate(self.t), shift) })
    }
}

/// `d . (T m - n) = 0`.
#[derive(Debug, Clone, Copy)]
pub struct Equation {
    pub measured: V3,
    pub nominal: V3,
    pub direction: V3,
}

/// Solves the 6 by 6 system `a x = b` by elimination with the largest pivot of the column.
pub(crate) fn solve6(mut a: [[Hp; 7]; 6]) -> Result<[Hp; 6], SolveError> {
    let mut top = Hp::ZERO;
    for x in a.iter().flat_map(|row| &row[..6]) {
        if x.abs() > top {
            top = x.abs();
        }
    }
    let floor = top.try_scale_pow2(PIVOT_EXP)?;
    for col in 0..6 {
        let mut best = col;
        for row in col + 1..6 {
            if a[row][col].abs() > a[best][col].abs() {
                best = row;
            }
        }
        if a[best][col].abs() <= floor {
            return Err(SolveError::Singular);
        }
        a.swap(col, best);
        for row in 0..6 {
            if row != col {
                let k = (a[row][col] / a[col][col])?;
                let pivot = a[col];
                for (x, p) in a[row].iter_mut().zip(pivot).skip(col) {
                    *x = *x - k * p;
                }
            }
        }
    }
    let mut out = [Hp::ZERO; 6];
    for (i, x) in out.iter_mut().enumerate() {
        *x = (a[i][6] / a[i][i])?;
    }
    Ok(out)
}

/// The transform that solves `equations`, found from `start`.
pub fn solve(equations: &[Equation], start: Rigid) -> Result<Rigid, SolveError> {
    let done = Hp::ONE.try_scale_pow2(DONE_EXP)?;
    let mut at = start;
    for _ in 0..MAX_STEPS {
        // The normal equations of the linearised problem. Rotating the moved point p by a small w
        // moves it by w x p, so the row of an equation is (p x d, d).
        let mut a = [[Hp::ZERO; 7]; 6];
        for e in equations {
            let p = at.apply(e.measured);
            let turn = cross(p, e.direction);
            let row = [turn[0], turn[1], turn[2], e.direction[0], e.direction[1], e.direction[2]];
            let miss = dot(e.direction, sub(p, e.nominal));
            for (line, &ri) in a.iter_mut().zip(&row) {
                for (x, &rj) in line.iter_mut().zip(&row) {
                    *x = *x + ri * rj;
                }
                line[6] = line[6] - ri * miss;
            }
        }
        let step = solve6(a)?;
        at = at.then([step[0], step[1], step[2]], [step[3], step[4], step[5]])?;
        if step.iter().all(|x| x.abs() < done) {
            return Ok(at);
        }
    }
    Err(SolveError::NotConverged)
}
