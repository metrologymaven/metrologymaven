//! The locked case of [`crate::pairs`] (spec node `ALN.XFM.PAIRS`, REQ-002, -007).
//!
//! In the lock frame the moved point is `R y + t`, with `y` the measured point under the start
//! pose, `R = Rz(c) Ry(b) Rx(a)` and locked parameters 0 (`ALN.BFIT.CONSTR`). Each free
//! translation has a closed form, so the weighted mean squared distance depends on the free
//! angles only:
//!
//! `F(R) = spread - 2 <R, B> + sum over locked axes k of (r_k . y_mean - q_mean_k)^2`
//!
//! with `B` the weighted cross-covariance. One pass over the points gives the moments, and each
//! evaluation of `F` then costs the same for any number of points. That makes a full scan of the
//! free angles cheap, so the result does not depend on the start pose:
//!
//! 1. evaluate `F` on a 15 degree grid over every rotation the free angles can express;
//! 2. descend by Newton from every grid point that no neighbour beats (the 64 lowest), and from
//!    a 45 degree grid, because two minima can share one low point of the fine grid. If a descent
//!    neither finishes nor stops where another one finished, refuse with `not_converged`, because
//!    it could have ended lowest;
//! 3. take the lowest minimum. If it is nearly flat, or a different rotation fits equally well,
//!    refuse with `ambiguous_rotation`;
//! 4. refine it with the gradient summed over the residuals, which does not lose the digits that
//!    the moments lose, and refuse if that makes the fit worse.
//!
//! With all three angles free the steps turn `R` itself instead of changing the angles, because
//! near `b` = 90 degrees two of those do the same.

use crate::constr::{pose_from_params, ConstrError, ConstraintSet, Dof, B_MAX};
use crate::pairs::{dot, small_rotation, sub, PairsError, AMBIGUOUS_GAP_MIN, MAX_LOCKED_ITERS};
use core::cmp::Ordering;
use core::f64::consts::{FRAC_PI_2, PI};
use fid_geo_frame::xform::{mat_mul, mat_vec};
use fid_geo_frame::{Matrix3, Rigid};
use fid_num::f as numf;

/// Grid steps in a full turn (15 degrees each).
const TURN_STEPS: usize = 24;
/// Grid steps between the extra starts.
const COARSE: usize = 3;
/// Most grid points a descent starts from.
const MAX_STARTS: usize = 64;
/// Curvature below this fraction of the problem's squared size counts as flat.
const FLAT_TOL: f64 = 1e-13;
/// Two minima fit equally well when their mean squares differ by less than this fraction of the
/// spread of the points.
const TIE_TOL: f64 = 1e-9;
/// Longest step of one angle in one Newton iteration, in radians.
const MAX_STEP: f64 = 0.5;
/// Largest element difference of two rotation matrices that count as the same rotation.
const SAME_ROTATION: f64 = 1e-3;
/// The same, for an unfinished descent that stopped where another one finished.
const SAME_POINT: f64 = 1e-6;
/// Most escapes from a saddle in one descent.
const MAX_ESCAPES: usize = 8;
/// Least gain of an escape, in units of the rounding of `F`. Along a direction in which `F` is
/// flat its rounding alone gives gains of a few units, again and again.
const ESCAPE_GAIN: f64 = 16.0;

struct Problem<'a> {
    y: Vec<[f64; 3]>,
    q: Vec<[f64; 3]>,
    weights: &'a [f64],
    w_sum: f64,
    y_mean: [f64; 3],
    q_mean: [f64; 3],
    b: Matrix3,
    /// Weighted mean square of both centred point sets.
    spread: f64,
    /// Squared size that rounding errors of `F` scale with.
    size2: f64,
    /// Distance of the two means from the origin when a translation is locked, else 0.
    far: f64,
    /// Size of the coordinates: the distance of the means from the origin and the spread.
    reach: f64,
    t_locked: [bool; 3],
    /// Free angles as indices 0, 1, 2 for a, b, c.
    free: Vec<usize>,
}

/// A rotation, with its angles except while all three are free: those are then read off `r` at the
/// end of a descent.
#[derive(Clone, Copy)]
struct Turn {
    angles: [f64; 3],
    r: Matrix3,
}

struct Local {
    f: f64,
    grad: [f64; 3],
    hess: Matrix3,
    /// Locked coordinates of the moved mean, and their derivatives by the free angles.
    held: [f64; 3],
    slopes: Matrix3,
}

#[derive(Clone, Copy, PartialEq)]
enum End {
    Minimum,
    Flat,
    Limit,
}

#[derive(Clone, Copy)]
struct Candidate {
    f: f64,
    turn: Turn,
    end: End,
    iterations: usize,
}

/// Global weighted least-squares pose over the free parameters of `cs`, with the Newton
/// iterations spent on the returned minimum.
pub(crate) fn solve(
    measured: &[[f64; 3]],
    reference: &[[f64; 3]],
    weights: &[f64],
    w_sum: f64,
    cs: &ConstraintSet,
) -> Result<(Rigid, usize), PairsError> {
    let p = Problem::new(measured, reference, weights, w_sum, cs)?;
    let (mut turn, mut iterations) = (p.turn([0.0; 3])?, 0);
    if !p.free.is_empty() {
        let best = p.global_minimum()?;
        turn = best.turn;
        iterations = best.iterations + p.refine(&mut turn)?;
    }
    let angles = p.finished(turn)?.angles;
    let r = rotation(angles, [0; 3])?;
    let moved = mat_vec(&r, &p.y_mean);
    let mut free = Vec::with_capacity(cs.n_free());
    for d in cs.locks().free() {
        let k = d.index();
        free.push(if k < 3 { p.q_mean[k] - moved[k] } else { angles[k - 3] });
    }
    Ok((pose_from_params(cs, &free)?.pose(), iterations))
}

impl<'a> Problem<'a> {
    fn new(
        measured: &[[f64; 3]],
        reference: &[[f64; 3]],
        weights: &'a [f64],
        w_sum: f64,
        cs: &ConstraintSet,
    ) -> Result<Problem<'a>, PairsError> {
        let (m, l) = cs.lock_coordinates();
        let map = |x: &Rigid, p: &[f64; 3]| {
            let (v, t) = (mat_vec(&x.r(), p), x.t());
            [v[0] + t[0], v[1] + t[1], v[2] + t[2]]
        };
        let y: Vec<[f64; 3]> = measured.iter().map(|p| map(&m, p)).collect();
        let q: Vec<[f64; 3]> = reference.iter().map(|p| map(&l, p)).collect();
        let used = || (0..weights.len()).filter(|&i| weights[i] > 0.0);
        let (mut y_mean, mut q_mean) = ([0.0; 3], [0.0; 3]);
        for i in used() {
            for k in 0..3 {
                y_mean[k] += weights[i] * y[i][k];
                q_mean[k] += weights[i] * q[i][k];
            }
        }
        for k in 0..3 {
            y_mean[k] /= w_sum;
            q_mean[k] /= w_sum;
        }
        let mut b = [[0.0; 3]; 3];
        let mut spread = 0.0;
        for i in used() {
            let w = weights[i] / w_sum;
            let (yc, qc) = (sub(y[i], y_mean), sub(q[i], q_mean));
            for (row, qk) in b.iter_mut().zip(qc) {
                for (x, yj) in row.iter_mut().zip(yc) {
                    *x += w * (qk * yj);
                }
            }
            spread += w * (dot(yc, yc) + dot(qc, qc));
        }
        let t_locked = [Dof::Tx, Dof::Ty, Dof::Tz].map(|d| cs.locks().is_locked(d));
        let free = [Dof::Rx, Dof::Ry, Dof::Rz]
            .iter()
            .enumerate()
            .filter(|(_, d)| !cs.locks().is_locked(**d))
            .map(|(i, _)| i)
            .collect();
        let reach2 = dot(y_mean, y_mean) + dot(q_mean, q_mean);
        let far = if t_locked.contains(&true) { reach2 } else { 0.0 };
        let size2 = spread + far;
        if !(size2 + reach2).is_finite() {
            return Err(PairsError::NanInput);
        }
        let far = numf::sqrt(far).map_err(|_| PairsError::NanInput)?;
        let reach = numf::sqrt(reach2 + spread).map_err(|_| PairsError::NanInput)?;
        Ok(Problem { y, q, weights, w_sum, y_mean, q_mean, b, spread, size2, far, reach, t_locked, free })
    }

    fn turn(&self, angles: [f64; 3]) -> Result<Turn, PairsError> {
        Ok(Turn { angles, r: rotation(angles, [0; 3])? })
    }

    fn all_free(&self) -> bool {
        self.free.len() == 3
    }

    /// Derivative of the rotation by free parameter `i`.
    fn first(&self, at: &Turn, i: usize) -> Result<Matrix3, PairsError> {
        if self.all_free() {
            return Ok(mat_mul(&cross_matrix(i), &at.r));
        }
        rotation(at.angles, order(&[self.free[i]]))
    }

    /// Second derivative by free parameters `i` and `j`.
    fn second(&self, at: &Turn, i: usize, j: usize) -> Result<Matrix3, PairsError> {
        if !self.all_free() {
            return rotation(at.angles, order(&[self.free[i], self.free[j]]));
        }
        let (x, y) = (cross_matrix(i), cross_matrix(j));
        let (mut sum, other) = (mat_mul(&x, &y), mat_mul(&y, &x));
        for (row, o) in sum.iter_mut().zip(other) {
            for (s, o) in row.iter_mut().zip(o) {
                *s = 0.5 * (*s + o);
            }
        }
        Ok(mat_mul(&sum, &at.r))
    }

    /// The rotation a step of `-step` in the free parameters away.
    fn advance(&self, at: &Turn, step: &[f64; 3]) -> Result<Turn, PairsError> {
        if self.all_free() {
            return Ok(Turn { angles: at.angles, r: mat_mul(&small_rotation(step.map(|x| -x)), &at.r) });
        }
        let mut angles = at.angles;
        for (i, x) in self.free.iter().zip(step) {
            angles[*i] -= x;
        }
        self.turn(angles)
    }

    /// The same rotation with its angles in (-pi, pi], and `|b| <= pi/2` when all are free.
    fn finished(&self, mut at: Turn) -> Result<Turn, PairsError> {
        if self.all_free() {
            let (r, bad) = (at.r, |_| PairsError::NanInput);
            let level = numf::sqrt(r[0][0] * r[0][0] + r[1][0] * r[1][0]).map_err(bad)?;
            at.angles = [
                numf::atan2(r[2][1], r[2][2]).map_err(bad)?,
                numf::atan2(-r[2][0], level).map_err(bad)?,
                numf::atan2(r[1][0], r[0][0]).map_err(bad)?,
            ];
        }
        for &i in &self.free {
            at.angles[i] = wrap(at.angles[i]);
        }
        Ok(at)
    }

    /// `F` without its constant `spread`.
    fn value(&self, r: &Matrix3) -> f64 {
        let mut f = -2.0 * inner(r, &self.b);
        for (k, row) in r.iter().enumerate() {
            if self.t_locked[k] {
                let e = dot(*row, self.y_mean) - self.q_mean[k];
                f += e * e;
            }
        }
        f
    }

    /// Value, gradient and Hessian over the free parameters, from the moments.
    fn local(&self, at: &Turn) -> Result<Local, PairsError> {
        let r = at.r;
        let n = self.free.len();
        let (mut grad, mut hess) = ([0.0; 3], [[0.0; 3]; 3]);
        let moved = mat_vec(&r, &self.y_mean);
        let mut first = [[0.0; 3]; 3];
        for i in 0..n {
            let ri = self.first(at, i)?;
            first[i] = mat_vec(&ri, &self.y_mean);
            grad[i] = -2.0 * inner(&ri, &self.b);
        }
        for i in 0..n {
            for j in 0..=i {
                let rij = self.second(at, i, j)?;
                let second = mat_vec(&rij, &self.y_mean);
                let mut h = -2.0 * inner(&rij, &self.b);
                for k in 0..3 {
                    if self.t_locked[k] {
                        h += 2.0 * (first[i][k] * first[j][k] + (moved[k] - self.q_mean[k]) * second[k]);
                    }
                }
                hess[i][j] = h;
                hess[j][i] = h;
            }
            for (k, slope) in first[i].iter().enumerate() {
                if self.t_locked[k] {
                    grad[i] += 2.0 * ((moved[k] - self.q_mean[k]) * slope);
                }
            }
        }
        for k in 0..3 {
            if !self.t_locked[k] {
                for row in &mut first {
                    row[k] = 0.0;
                }
            }
        }
        Ok(Local { f: self.value(&r), grad, hess, held: moved, slopes: first })
    }

    /// Rounding error of `F`, whose locked part is the square of a small difference.
    fn noise(&self, r: &Matrix3) -> f64 {
        let moved = mat_vec(r, &self.y_mean);
        let off = (0..3).filter(|&k| self.t_locked[k]).fold(0.0, |s, k| s + (moved[k] - self.q_mean[k]).abs());
        1e-15 * (self.spread + off * self.far)
    }

    /// The rotation after `step`, brought back to where the step was aimed in the locked
    /// coordinates.
    ///
    /// With a locked translation and a part far from the origin, `F` is a narrow curved valley:
    /// any turn that moves the part's mean along a locked axis costs the square of that move. A
    /// straight step leaves the valley by the square of its length, so a plain descent has to
    /// creep. Correcting the step for the valley's curvature lets it take full steps. Where the
    /// mean lies on a locked axis the aim can be out of reach, so the plain step is returned if it
    /// is lower.
    fn trial(&self, here: &Local, at: &Turn, step: &[f64; 3]) -> Result<Turn, PairsError> {
        let plain = self.advance(at, step)?;
        if !self.t_locked.contains(&true) {
            return Ok(plain);
        }
        let mut next = plain;
        let n = self.free.len();
        for _ in 0..4 {
            let moved = mat_vec(&next.r, &self.y_mean);
            let mut slopes = [[0.0; 3]; 3];
            for (i, slot) in slopes.iter_mut().enumerate().take(n) {
                *slot = mat_vec(&self.first(&next, i)?, &self.y_mean);
            }
            let (mut jj, mut je, mut size) = ([[0.0; 3]; 3], [0.0; 3], 0.0);
            for k in (0..3).filter(|&k| self.t_locked[k]) {
                let aim = (0..n).fold(here.held[k], |x, i| x - here.slopes[i][k] * step[i]);
                let e = moved[k] - aim;
                for i in 0..n {
                    je[i] += slopes[i][k] * e;
                    for j in 0..n {
                        jj[i][j] += slopes[i][k] * slopes[j][k];
                    }
                    size += slopes[i][k] * slopes[i][k];
                }
            }
            let back = solve_by_size(&jj, &je, n, 1e-10 * size)?;
            let length = largest(&back);
            if length > MAX_STEP {
                break;
            }
            next = self.advance(&next, &back)?;
            if length <= 1e-15 {
                break;
            }
        }
        Ok(if self.value(&plain.r) < self.value(&next.r) { plain } else { next })
    }

    fn global_minimum(&self) -> Result<Candidate, PairsError> {
        let mut found: Vec<Candidate> = Vec::new();
        for angles in self.starts()? {
            found.push(self.descend(angles)?);
        }
        // An unfinished descent could have ended below all the others, unless it stopped at a
        // minimum that another one reached.
        for c in found.iter().filter(|c| c.end == End::Limit) {
            let mut known = false;
            for m in found.iter().filter(|m| m.end == End::Minimum) {
                known |= close(&c.turn.r, &m.turn.r, SAME_POINT);
            }
            if !known {
                return Err(PairsError::NotConverged);
            }
        }
        found.retain(|c| c.end != End::Limit);
        let mut best = *found.first().ok_or(PairsError::SolveFailed("no_start"))?;
        for c in &found {
            if c.f.total_cmp(&best.f) == Ordering::Less {
                best = *c;
            }
        }
        // A descent that stalled within rounding of a minimum does not outrank that minimum.
        let level = best.f + 1e-14 * self.size2;
        if best.end != End::Minimum {
            if let Some(c) = found.iter().find(|c| c.end == End::Minimum && c.f <= level) {
                best = *c;
            }
        }
        let tie = best.f + TIE_TOL * self.spread;
        for c in &found {
            if c.f <= tie && !close(&best.turn.r, &c.turn.r, SAME_ROTATION) {
                return Err(PairsError::AmbiguousRotation);
            }
        }
        // After the ties: at b = 90 degrees a and c turn about the same axis, so `F` is flat in them
        // although the rotation is unique.
        if self.free.contains(&1) && best.turn.angles[1].abs() > B_MAX {
            return Err(ConstrError::LockParameterisationSingular { b: best.turn.angles[1] }.into());
        }
        if best.end == End::Flat {
            return Err(PairsError::AmbiguousRotation);
        }
        Ok(best)
    }

    /// Grid points that none of their neighbours beats, lowest first.
    fn starts(&self) -> Result<Vec<[f64; 3]>, PairsError> {
        let is_free = |i: usize| self.free.contains(&i);
        // With a and c both free, b in [-90, 90] degrees already covers every rotation.
        let half_b = is_free(0) && is_free(2);
        let count = |i: usize| match (is_free(i), i == 1 && half_b) {
            (false, _) => 1,
            (true, true) => TURN_STEPS / 2 + 1,
            (true, false) => TURN_STEPS,
        };
        let n = [count(0), count(1), count(2)];
        let step = PI / 12.0;
        let angle = |i: usize, k: usize| {
            if !is_free(i) {
                0.0
            } else if i == 1 && half_b {
                k as f64 * step - FRAC_PI_2
            } else {
                (k as f64 + 1.0) * step - PI
            }
        };
        let at = |k: [usize; 3]| (k[0] * n[1] + k[1]) * n[2] + k[2];
        let mut f = Vec::with_capacity(n[0] * n[1] * n[2]);
        for a in 0..n[0] {
            for b in 0..n[1] {
                for c in 0..n[2] {
                    f.push(self.value(&rotation([angle(0, a), angle(1, b), angle(2, c)], [0; 3])?));
                }
            }
        }
        let mut low: Vec<(f64, [usize; 3])> = Vec::new();
        for a in 0..n[0] {
            for b in 0..n[1] {
                for c in 0..n[2] {
                    let k = [a, b, c];
                    let here = f[at(k)];
                    let mut beaten = false;
                    for i in 0..3 {
                        let wraps = !(i == 1 && half_b);
                        for up in [false, true] {
                            let mut other = k;
                            other[i] = match (up, wraps) {
                                (true, true) => (k[i] + 1) % n[i],
                                (false, true) => (k[i] + n[i] - 1) % n[i],
                                (true, false) => (k[i] + 1).min(n[i] - 1),
                                (false, false) => k[i].saturating_sub(1),
                            };
                            beaten |= f[at(other)] < here;
                        }
                    }
                    if !beaten {
                        low.push((here, k));
                    }
                }
            }
        }
        low.sort_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)));
        low.truncate(MAX_STARTS);
        // The low points can all lie in the wrong valley: a thin part has two minima about a half
        // turn apart, which a locked rotation can bring into one basin of the grid, and a locked
        // translation far from the origin makes valleys narrower than the grid.
        for a in (0..n[0]).step_by(COARSE) {
            for b in (0..n[1]).step_by(COARSE) {
                for c in (0..n[2]).step_by(COARSE) {
                    if !low.iter().any(|l| l.1 == [a, b, c]) {
                        low.push((0.0, [a, b, c]));
                    }
                }
            }
        }
        Ok(low.into_iter().map(|(_, k)| [angle(0, k[0]), angle(1, k[1]), angle(2, k[2])]).collect())
    }

    /// Newton with a line search. Where the Hessian is not positive definite, the step divides by
    /// the sizes of its curvatures instead, which moves away from saddles and follows the narrow
    /// valleys that a locked translation far from the origin makes. Where such a step gains
    /// nothing, `escape` looks further along the flattest direction.
    fn descend(&self, start: [f64; 3]) -> Result<Candidate, PairsError> {
        let n = self.free.len();
        let flat = FLAT_TOL * self.size2;
        let mut at = self.turn(start)?;
        let mut here = self.local(&at)?;
        let mut end = End::Limit;
        let (mut iterations, mut escapes) = (0, 0);
        while iterations < MAX_LOCKED_ITERS {
            iterations += 1;
            let newton = solve_spd(&here.hess, &here.grad, n, flat)?;
            let convex = newton.is_some();
            let mut step = match newton {
                Some(x) => x,
                None => solve_by_size(&here.hess, &here.grad, n, flat)?,
            };
            let length = largest(&step);
            if convex && length <= 1e-8 {
                end = End::Minimum;
                at = self.advance(&at, &step)?;
                here = self.local(&at)?;
                break;
            }
            if length > MAX_STEP {
                step = step.map(|x| x * (MAX_STEP / length));
            }
            let mut moved = false;
            for _ in 0..if length > 1e-8 { 40 } else { 0 } {
                let next = self.trial(&here, &at, &step)?;
                let (f, noise) = (self.value(&next.r), self.noise(&next.r));
                // Near the minimum a good step changes `F` by less than its rounding.
                if f < here.f || (convex && length <= 1e-4 && f <= here.f + noise) {
                    at = next;
                    moved = true;
                    break;
                }
                step = step.map(|x| 0.5 * x);
            }
            if !moved && convex {
                // Blocked by the rounding of `F` next to the minimum; `refine` goes the rest of the way.
                end = if length <= 1e-3 { End::Minimum } else { End::Limit };
                break;
            }
            if !moved {
                escapes += 1;
                if escapes > MAX_ESCAPES {
                    break;
                }
                match self.escape(&here, &at)? {
                    Some(next) => at = next,
                    None => {
                        end = End::Flat;
                        break;
                    }
                }
            }
            here = self.local(&at)?;
        }
        Ok(Candidate { f: here.f, turn: self.finished(at)?, end, iterations })
    }

    /// A lower point along the direction of least curvature, if there is one. Next to a saddle
    /// `F` changes by less than its rounding over a short step, though it falls further away.
    fn escape(&self, here: &Local, at: &Turn) -> Result<Option<Turn>, PairsError> {
        let n = self.free.len();
        let (sizes, v) = eigen(&here.hess, n)?;
        let least = (1..n).fold(0, |m, j| if sizes[j] < sizes[m] { j } else { m });
        let mut length = MAX_STEP;
        for _ in 0..20 {
            for side in [length, -length] {
                let next = self.trial(here, at, &[0, 1, 2].map(|i| side * v[i][least]))?;
                if self.value(&next.r) < here.f - ESCAPE_GAIN * self.noise(&next.r) {
                    return Ok(Some(next));
                }
            }
            length *= 0.5;
        }
        Ok(None)
    }

    /// Newton steps with the gradient summed over the residuals; returns their number.
    ///
    /// Refuses a minimum whose curvature in some direction is below `AMBIGUOUS_GAP_MIN` of what
    /// the same points would give if they fitted exactly: noise then picks the rotation. Only
    /// mirrored, nearly symmetric sets come below it. Refuses with `not_converged` when the steps
    /// make the fit worse: the descent then did not end at a minimum.
    fn refine(&self, at: &mut Turn) -> Result<usize, PairsError> {
        let n = self.free.len();
        let mut last = f64::INFINITY;
        let mut first = None;
        for iteration in 0..7 {
            let r = at.r;
            let mut d = [[[0.0; 3]; 3]; 3];
            for (i, slot) in d.iter_mut().enumerate().take(n) {
                *slot = self.first(at, i)?;
            }
            let (mut grad, mut exact, mut cost) = ([0.0; 3], [[0.0; 3]; 3], 0.0);
            for j in 0..self.weights.len() {
                if self.weights[j] <= 0.0 {
                    continue;
                }
                let w = 2.0 * (self.weights[j] / self.w_sum);
                let (yc, qc) = (sub(self.y[j], self.y_mean), sub(self.q[j], self.q_mean));
                for k in 0..3 {
                    let (y, q) = if self.t_locked[k] { (self.y[j], self.q[j][k]) } else { (yc, qc[k]) };
                    let off = dot(r[k], y) - q;
                    let e = w * off;
                    cost += e * off;
                    let slope = [0, 1, 2].map(|i| dot(d[i][k], y));
                    for i in 0..n {
                        grad[i] += e * slope[i];
                        for m in 0..n {
                            exact[i][m] += w * (slope[i] * slope[m]);
                        }
                    }
                }
            }
            // The residuals carry the rounding of the coordinates, at any distance of the part.
            let round = 1e-14 * self.reach;
            let root = numf::sqrt(cost).map_err(|_| PairsError::NanInput)?;
            if root > *first.get_or_insert(root) * (1.0 + 1e-9) + round {
                return Err(PairsError::NotConverged);
            }
            if iteration == 6 {
                break;
            }
            let hess = self.local(at)?.hess;
            let mut margin = hess;
            for (row, e) in margin.iter_mut().zip(exact) {
                for (x, y) in row.iter_mut().zip(e) {
                    *x -= AMBIGUOUS_GAP_MIN * y;
                }
            }
            if solve_spd(&margin, &grad, n, 0.0)?.is_none() {
                return Err(PairsError::AmbiguousRotation);
            }
            let Some(step) = solve_spd(&hess, &grad, n, 0.0)? else {
                return Err(PairsError::AmbiguousRotation);
            };
            let longest = largest(&step);
            if longest >= 0.5 * last {
                return Ok(iteration);
            }
            last = longest;
            *at = self.advance(at, &step)?;
        }
        Ok(6)
    }
}

/// `Rz Ry Rx` with the factor of angle `i` differentiated `order[i]` (0, 1 or 2) times.
fn rotation(angles: [f64; 3], order: [u8; 3]) -> Result<Matrix3, PairsError> {
    let mut sc = [[0.0; 3]; 3];
    for i in 0..3 {
        let s = numf::sin(angles[i]).map_err(|_| PairsError::NanInput)?;
        let c = numf::cos(angles[i]).map_err(|_| PairsError::NanInput)?;
        sc[i] = match order[i] {
            0 => [s, c, 1.0],
            1 => [c, -s, 0.0],
            _ => [-s, -c, 0.0],
        };
    }
    let [[sa, ca, ua], [sb, cb, ub], [sc, cc, uc]] = sc;
    let rx = [[ua, 0.0, 0.0], [0.0, ca, -sa], [0.0, sa, ca]];
    let ry = [[cb, 0.0, sb], [0.0, ub, 0.0], [-sb, 0.0, cb]];
    let rz = [[cc, -sc, 0.0], [sc, cc, 0.0], [0.0, 0.0, uc]];
    Ok(mat_mul(&rz, &mat_mul(&ry, &rx)))
}

/// The matrix of the cross product with axis `i`.
fn cross_matrix(i: usize) -> Matrix3 {
    let mut m = [[0.0; 3]; 3];
    let (j, k) = ((i + 1) % 3, (i + 2) % 3);
    m[k][j] = 1.0;
    m[j][k] = -1.0;
    m
}

fn order(which: &[usize]) -> [u8; 3] {
    let mut o = [0; 3];
    for &i in which {
        o[i] += 1;
    }
    o
}

fn inner(a: &Matrix3, b: &Matrix3) -> f64 {
    (dot(a[0], b[0]) + dot(a[1], b[1])) + dot(a[2], b[2])
}

fn wrap(x: f64) -> f64 {
    let turns = ((x / PI - 1.0) * 0.5).ceil();
    x - turns * (2.0 * PI)
}

fn close(a: &Matrix3, b: &Matrix3, tol: f64) -> bool {
    a.iter().flatten().zip(b.iter().flatten()).all(|(x, y)| (x - y).abs() <= tol)
}

fn largest(x: &[f64; 3]) -> f64 {
    x.iter().fold(0.0, |m, v| if v.abs() > m { v.abs() } else { m })
}

/// Solves `|h| x = g` for the leading `n` unknowns, with `|h|` the symmetric `h` with its
/// eigenvalues made positive and directions of curvature below `floor` left out. Each direction
/// is cut to `MAX_STEP` by itself, so a long step along a flat one does not shorten the others.
fn solve_by_size(h: &Matrix3, g: &[f64; 3], n: usize, floor: f64) -> Result<[f64; 3], PairsError> {
    let (values, v) = eigen(h, n)?;
    let mut x = [0.0; 3];
    for (j, value) in values.iter().enumerate().take(n) {
        let size = value.abs();
        if size > floor {
            let along = (0..n).fold(0.0, |s, i| s + v[i][j] * g[i]) / size;
            let along = if along.abs() > MAX_STEP { MAX_STEP.copysign(along) } else { along };
            for i in 0..n {
                x[i] += along * v[i][j];
            }
        }
    }
    Ok(x)
}

/// Eigenvalues of the leading `n` rows and columns of the symmetric `h`, and the eigenvectors as
/// the columns of a matrix (cyclic Jacobi).
fn eigen(h: &Matrix3, n: usize) -> Result<([f64; 3], Matrix3), PairsError> {
    let mut a = *h;
    let mut v = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for _ in 0..12 {
        for (p, q) in [(0, 1), (0, 2), (1, 2)] {
            if q >= n || a[p][q] == 0.0 {
                continue;
            }
            let tau = (a[q][q] - a[p][p]) / (2.0 * a[p][q]);
            let root = if tau.abs() > 1e150 {
                tau.abs()
            } else {
                numf::sqrt(1.0 + tau * tau).map_err(|_| PairsError::NanInput)?
            };
            let t = if tau < 0.0 { -1.0 } else { 1.0 } / (tau.abs() + root);
            let c = 1.0 / numf::sqrt(1.0 + t * t).map_err(|_| PairsError::NanInput)?;
            let s = t * c;
            for row in a.iter_mut().chain(v.iter_mut()) {
                (row[p], row[q]) = (c * row[p] - s * row[q], s * row[p] + c * row[q]);
            }
            for k in 0..3 {
                (a[p][k], a[q][k]) = (c * a[p][k] - s * a[q][k], s * a[p][k] + c * a[q][k]);
            }
            a[p][q] = 0.0;
            a[q][p] = 0.0;
        }
    }
    Ok(([a[0][0], a[1][1], a[2][2]], v))
}

/// Solves `h x = g` for the leading `n` unknowns by Cholesky; `None` when a pivot is
/// not above `floor`, so `h` is not safely positive definite.
pub(crate) fn solve_spd(h: &Matrix3, g: &[f64; 3], n: usize, floor: f64) -> Result<Option<[f64; 3]>, PairsError> {
    let mut l = [[0.0; 3]; 3];
    for i in 0..n {
        for j in 0..=i {
            let mut s = h[i][j];
            for k in 0..j {
                s -= l[i][k] * l[j][k];
            }
            if !s.is_finite() {
                return Err(PairsError::NanInput);
            }
            if i == j {
                if s <= floor {
                    return Ok(None);
                }
                l[i][i] = numf::sqrt(s).map_err(|_| PairsError::NanInput)?;
            } else {
                l[i][j] = s / l[j][j];
            }
        }
    }
    let mut x = *g;
    for i in 0..n {
        for k in 0..i {
            x[i] -= l[i][k] * x[k];
        }
        x[i] /= l[i][i];
    }
    for i in (0..n).rev() {
        for k in i + 1..n {
            x[i] -= l[k][i] * x[k];
        }
        x[i] /= l[i][i];
    }
    for v in x.iter_mut().skip(n) {
        *v = 0.0;
    }
    Ok(Some(x))
}
