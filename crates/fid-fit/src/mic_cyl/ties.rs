//! The optimum where five contacts could not be certified (rule 8 of [`super`]).
//!
//! Evenly spaced and symmetric points have more than five contacts, or only the three of the
//! narrowest ring, which leave the tilt free. Neither is a vertex. The axis is then found from the
//! contacts by themselves, the smallest move from the start axis that puts them all at one distance,
//! and the proof of [`super::global`] says whether it is the optimum. No solver iterate is used but
//! the set of rows that the solver found active.

use fid_num::la::{lstsq, Mat};
use fid_solv::cert::RowLabel;

use super::problem::{split, MicCyl, NP};
use super::{alloc, cert_err};
use crate::contract::FitError;

/// Most Newton steps to a set, and most points that join a set.
const MAX_ITER: usize = 32;
/// Largest last step, as a fraction of the length scale.
const STEP_TOL: f64 = 1e-15;
/// Relative rank tolerance of a step.
const RANK_TOL: f64 = 1e-10;
/// Most contacts that are kept.
pub(super) const MAX_CONTACTS: usize = 16;

/// The parameters nearest `start` at which every row of `set` is active; `None` when Newton's method
/// does not find them.
fn at_set(prob: &MicCyl<'_>, set: &[RowLabel], start: &[f64]) -> Result<Option<Vec<f64>>, FitError> {
    let mut p = start.to_vec();
    let mut last = f64::INFINITY;
    for _ in 0..MAX_ITER {
        let Ok((res, jac)) = prob.rows_at(set, &p) else { return Ok(None) };
        let rhs: Vec<f64> = res.iter().map(|x| -x).collect();
        let step = if set.len() >= NP {
            match lstsq(&jac, &rhs, RANK_TOL) {
                Ok(s) if s.diag.rank == NP => s.x,
                _ => return Ok(None),
            }
        } else {
            // The shortest step: J^T y with J J^T y = rhs.
            let t = jac.transpose()?;
            match lstsq(&fid_num::la::mat_mul(&jac, &t)?, &rhs, RANK_TOL) {
                Ok(s) if s.diag.rank == set.len() => fid_num::la::mat_vec(&t, &s.x)?,
                _ => return Ok(None),
            }
        };
        let mut size = 0.0;
        for (x, d) in p.iter_mut().zip(&step) {
            *x += d;
            size = fid_num::f::total_max(size, d.abs())?;
        }
        // Done when a step is rounding, or no longer smaller than the last one though small.
        if size <= STEP_TOL * prob.len_scale || (size >= last && size <= 1e-9 * prob.len_scale) {
            return Ok(Some(p));
        }
        last = size;
    }
    Ok(None)
}

/// The best axis that the sets of rows lead to: its crossings and the distance of the nearest point.
pub(super) fn best_axis(prob: &MicCyl<'_>, sets: &[Vec<RowLabel>]) -> Result<Option<([f64; 4], f64)>, FitError> {
    let (x0, r0) = split(&prob.start).map_err(cert_err)?;
    let mut best = Some((x0, r0));
    for set in sets {
        let mut set: Vec<RowLabel> = set.iter().filter(|l| l.side == 0).copied().collect();
        for _ in 0..MAX_ITER {
            if set.len() < 2 {
                break;
            }
            let Some(p) = at_set(prob, &set, &prob.start)? else { break };
            let (x, _) = split(&p).map_err(cert_err)?;
            let d = prob.cloud.distances(&x)?;
            let Some((i, r)) = d.iter().copied().enumerate().min_by(|a, b| a.1.total_cmp(&b.1)) else { break };
            if best.is_none_or(|(_, b)| r > b) {
                best = Some((x, r));
            }
            let l = RowLabel { point: i as u32, side: 0 };
            if set.contains(&l) || set.len() >= MAX_CONTACTS {
                break;
            }
            set.push(l);
        }
    }
    Ok(best)
}

/// The points at the distance `r` from the axis `x` to within `tol`, at most [`MAX_CONTACTS`] of them:
/// the first, and then each time the one whose gradient is farthest from those chosen.
pub(super) fn contacts(prob: &MicCyl<'_>, x: &[f64; 4], r: f64, tol: f64) -> Result<Vec<u32>, FitError> {
    let mut near = Vec::new();
    for i in 0..prob.cloud.n() {
        let ft = prob.cloud.foot(i, x)?;
        if ft.rho <= r + tol {
            near.push((i as u32, ft.grad(), f64::INFINITY));
        }
    }
    let mut out = alloc(MAX_CONTACTS)?;
    let mut next = 0;
    while let Some(&(i, g, far)) = near.get(next) {
        if out.len() == MAX_CONTACTS || far <= 0.0 {
            break;
        }
        out.push(i);
        let mut widest = (0, -1.0);
        for (k, (_, h, d)) in near.iter_mut().enumerate() {
            let dist = g.iter().zip(h.iter()).map(|(a, b)| (a - b) * (a - b)).sum::<f64>();
            if dist < *d {
                *d = dist;
            }
            if *d > widest.1 {
                widest = (k, *d);
            }
        }
        next = widest.0;
    }
    out.sort_unstable();
    Ok(out)
}

/// The system of a set at `p`.
type Rows = (Vec<f64>, Mat);

impl MicCyl<'_> {
    fn rows_at(&self, set: &[RowLabel], p: &[f64]) -> Result<Rows, FitError> {
        use fid_solv::cert::ActiveSetProblem;
        self.residuals_and_jacobian(set, p).map_err(cert_err)
    }
}
