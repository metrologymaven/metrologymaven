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
//!    a 45 degree grid when a translation is locked. If one does not finish, refuse with
//!    `not_converged`, because it could have ended lowest;
//! 3. take the lowest minimum. If it is nearly flat, or a different rotation fits equally well,
//!    refuse with `ambiguous_rotation`;
//! 4. refine it with the gradient summed over the residuals, which does not lose the digits that
//!    the moments lose.

use crate::constr::{pose_from_params, ConstrError, ConstraintSet, Dof, B_MAX};
use crate::pairs::{dot, sub, PairsError, AMBIGUOUS_GAP_MIN, MAX_LOCKED_ITERS};
use core::cmp::Ordering;
use core::f64::consts::{FRAC_PI_2, PI};
use fid_geo_frame::xform::{mat_mul, mat_vec};
use fid_geo_frame::{Matrix3, Rigid};
use fid_num::f as numf;

/// Grid steps in a full turn (15 degrees each).
const TURN_STEPS: usize = 24;
/// Grid steps between the extra starts of a problem with a locked translation.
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
    t_locked: [bool; 3],
    /// Free angles as indices 0, 1, 2 for a, b, c.
    free: Vec<usize>,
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
    angles: [f64; 3],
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
    let (mut angles, mut iterations) = ([0.0; 3], 0);
    if !p.free.is_empty() {
        let best = p.global_minimum()?;
        angles = best.angles;
        iterations = best.iterations + p.refine(&mut angles)?;
    }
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
        let far = if t_locked.contains(&true) { dot(y_mean, y_mean) + dot(q_mean, q_mean) } else { 0.0 };
        let size2 = spread + far;
        if !size2.is_finite() {
            return Err(PairsError::NanInput);
        }
        let far = numf::sqrt(far).map_err(|_| PairsError::NanInput)?;
        Ok(Problem { y, q, weights, w_sum, y_mean, q_mean, b, spread, size2, far, t_locked, free })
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

    /// Value, gradient and Hessian over the free angles, from the moments.
    fn local(&self, angles: [f64; 3]) -> Result<Local, PairsError> {
        let r = rotation(angles, [0; 3])?;
        let n = self.free.len();
        let (mut grad, mut hess) = ([0.0; 3], [[0.0; 3]; 3]);
        let moved = mat_vec(&r, &self.y_mean);
        let mut first = [[0.0; 3]; 3];
        for i in 0..n {
            let ri = rotation(angles, order(&[self.free[i]]))?;
            first[i] = mat_vec(&ri, &self.y_mean);
            grad[i] = -2.0 * inner(&ri, &self.b);
        }
        for i in 0..n {
            for j in 0..=i {
                let rij = rotation(angles, order(&[self.free[i], self.free[j]]))?;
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

    /// The angles after `step`, brought back to where the step was aimed in the locked
    /// coordinates.
    ///
    /// With a locked translation and a part far from the origin, `F` is a narrow curved valley:
    /// any turn that moves the part's mean along a locked axis costs the square of that move. A
    /// straight step leaves the valley by the square of its length, so a plain descent has to
    /// creep. Correcting the step for the valley's curvature lets it take full steps.
    fn trial(&self, here: &Local, angles: [f64; 3], step: &[f64; 3]) -> Result<[f64; 3], PairsError> {
        let mut next = angles;
        self.advance(&mut next, step);
        if !self.t_locked.contains(&true) {
            return Ok(next);
        }
        let n = self.free.len();
        for _ in 0..4 {
            let moved = mat_vec(&rotation(next, [0; 3])?, &self.y_mean);
            let mut slopes = [[0.0; 3]; 3];
            for (slot, i) in slopes.iter_mut().zip(&self.free) {
                *slot = mat_vec(&rotation(next, order(&[*i]))?, &self.y_mean);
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
            self.advance(&mut next, &back);
            if length <= 1e-15 {
                break;
            }
        }
        Ok(next)
    }

    fn global_minimum(&self) -> Result<Candidate, PairsError> {
        let mut found: Vec<Candidate> = Vec::new();
        for angles in self.starts()? {
            let c = self.descend(angles)?;
            // It could have ended below all the others.
            if c.end == End::Limit {
                return Err(PairsError::NotConverged);
            }
            found.push(c);
        }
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
        let r = rotation(best.angles, [0; 3])?;
        let tie = best.f + TIE_TOL * self.spread;
        for c in &found {
            if c.f <= tie && !same_rotation(&r, &rotation(c.angles, [0; 3])?) {
                return Err(PairsError::AmbiguousRotation);
            }
        }
        // After the ties: at b = 90 degrees a and c turn about the same axis, so `F` is flat in them
        // although the rotation is unique.
        if self.free.contains(&1) && best.angles[1].abs() > B_MAX {
            return Err(ConstrError::LockParameterisationSingular { b: best.angles[1] }.into());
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
        // A locked translation far from the origin makes valleys narrower than the grid, and the
        // grid's low points can then all lie in the wrong one.
        if self.t_locked.contains(&true) {
            for a in (0..n[0]).step_by(COARSE) {
                for b in (0..n[1]).step_by(COARSE) {
                    for c in (0..n[2]).step_by(COARSE) {
                        low.push((0.0, [a, b, c]));
                    }
                }
            }
        }
        Ok(low.into_iter().map(|(_, k)| [angle(0, k[0]), angle(1, k[1]), angle(2, k[2])]).collect())
    }

    /// Newton with a line search. Where the Hessian is not positive definite, the step divides by
    /// the sizes of its curvatures instead, which moves away from saddles and follows the narrow
    /// valleys that a locked translation far from the origin makes.
    fn descend(&self, start: [f64; 3]) -> Result<Candidate, PairsError> {
        let n = self.free.len();
        let flat = FLAT_TOL * self.size2;
        let mut angles = start;
        let mut here = self.local(angles)?;
        let mut end = End::Limit;
        let mut iterations = 0;
        while iterations < MAX_LOCKED_ITERS {
            iterations += 1;
            let newton = solve_spd(&here.hess, &here.grad, n, flat)?;
            let convex = newton.is_some();
            let mut step = match newton {
                Some(x) => x,
                None => solve_by_size(&here.hess, &here.grad, n, flat)?,
            };
            let length = largest(&step);
            if length <= 1e-8 {
                end = if convex { End::Minimum } else { End::Flat };
                if convex {
                    self.advance(&mut angles, &step);
                    here = self.local(angles)?;
                }
                break;
            }
            if length > MAX_STEP {
                step = step.map(|x| x * (MAX_STEP / length));
            }
            let mut moved = false;
            for _ in 0..40 {
                let next = self.trial(&here, angles, &step)?;
                let r = rotation(next, [0; 3])?;
                let (f, noise) = (self.value(&r), self.noise(&r));
                // Near the minimum a good step changes `F` by less than its rounding.
                if f < here.f || (convex && length <= 1e-4 && f <= here.f + noise) {
                    angles = next;
                    moved = true;
                    break;
                }
                step = step.map(|x| 0.5 * x);
            }
            if !moved {
                // Blocked by the rounding of `F` next to the minimum; `refine` goes the rest of the way.
                end = match (convex, length <= 1e-3) {
                    (true, true) => End::Minimum,
                    (true, false) => End::Limit,
                    (false, _) => End::Flat,
                };
                break;
            }
            here = self.local(angles)?;
        }
        Ok(Candidate { f: here.f, angles: self.canonical(angles), end, iterations })
    }

    fn advance(&self, angles: &mut [f64; 3], step: &[f64; 3]) {
        for (i, x) in self.free.iter().zip(step) {
            angles[*i] -= x;
        }
    }

    /// The same rotation with `a` and `c` in (-pi, pi], and `|b| <= pi/2` when all are free.
    fn canonical(&self, mut x: [f64; 3]) -> [f64; 3] {
        for &i in &self.free {
            x[i] = wrap(x[i]);
        }
        if self.free.len() == 3 && x[1].abs() > FRAC_PI_2 {
            x = [wrap(x[0] + PI), if x[1] > 0.0 { PI - x[1] } else { -PI - x[1] }, wrap(x[2] + PI)];
        }
        x
    }

    /// Newton steps with the gradient summed over the residuals; returns their number.
    ///
    /// Refuses a minimum whose curvature in some direction is below `AMBIGUOUS_GAP_MIN` of what
    /// the same points would give if they fitted exactly: noise then picks the rotation. Only
    /// mirrored, nearly symmetric sets come below it.
    fn refine(&self, angles: &mut [f64; 3]) -> Result<usize, PairsError> {
        let n = self.free.len();
        let mut last = f64::INFINITY;
        for iteration in 0..6 {
            let r = rotation(*angles, [0; 3])?;
            let mut d = [[[0.0; 3]; 3]; 3];
            for (slot, i) in d.iter_mut().zip(&self.free) {
                *slot = rotation(*angles, order(&[*i]))?;
            }
            let (mut grad, mut exact) = ([0.0; 3], [[0.0; 3]; 3]);
            for j in 0..self.weights.len() {
                if self.weights[j] <= 0.0 {
                    continue;
                }
                let w = 2.0 * (self.weights[j] / self.w_sum);
                let (yc, qc) = (sub(self.y[j], self.y_mean), sub(self.q[j], self.q_mean));
                for k in 0..3 {
                    let (y, q) = if self.t_locked[k] { (self.y[j], self.q[j][k]) } else { (yc, qc[k]) };
                    let e = w * (dot(r[k], y) - q);
                    let slope = [0, 1, 2].map(|i| dot(d[i][k], y));
                    for i in 0..n {
                        grad[i] += e * slope[i];
                        for m in 0..n {
                            exact[i][m] += w * (slope[i] * slope[m]);
                        }
                    }
                }
            }
            let hess = self.local(*angles)?.hess;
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
            self.advance(angles, &step);
            if longest <= 1e-16 {
                return Ok(iteration + 1);
            }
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

fn same_rotation(a: &Matrix3, b: &Matrix3) -> bool {
    a.iter().flatten().zip(b.iter().flatten()).all(|(x, y)| (x - y).abs() <= SAME_ROTATION)
}

fn largest(x: &[f64; 3]) -> f64 {
    x.iter().fold(0.0, |m, v| if v.abs() > m { v.abs() } else { m })
}

/// Solves `|h| x = g` for the leading `n` unknowns, with `|h|` the symmetric `h` with its
/// eigenvalues made positive and directions of curvature below `floor` left out.
fn solve_by_size(h: &Matrix3, g: &[f64; 3], n: usize, floor: f64) -> Result<[f64; 3], PairsError> {
    // Cyclic Jacobi: `a` becomes diagonal, the columns of `v` are the eigenvectors.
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
    let mut x = [0.0; 3];
    for (j, row) in a.iter().enumerate().take(n) {
        let size = row[j].abs();
        if size > floor {
            let along = (0..n).fold(0.0, |s, i| s + v[i][j] * g[i]) / size;
            for i in 0..n {
                x[i] += along * v[i][j];
            }
        }
    }
    Ok(x)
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
