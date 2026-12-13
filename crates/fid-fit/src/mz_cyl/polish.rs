//! The minimum where six contacts could not be certified (module documentation of [`super`], step
//! 3).
//!
//! Six contacts fix the axis and the two radii by themselves. Where the points are symmetric, as
//! with rings of evenly spaced points, fewer carry the minimum and the curvature of the cylinder
//! fixes the rest. The minimum is then a solution of the optimality conditions: the contacts are on
//! their cylinders, `g(x) = 0`, and some multipliers `l` make `c + J(x)^T l = 0`. [`polish`] solves
//! them with Newton's method, from the contacts alone and never from an iterate of the solver.
//!
//! The second derivative is a central difference of the gradients, which affects how fast the
//! method converges and not where.

use fid_num::f::total_max;
use fid_num::la::{lstsq, mat_t_vec, Mat};
use fid_solv::cert::recomp::ActiveSetProblem;
use fid_solv::cert::{CertError, RowLabel};

use super::problem::{MzCyl, NP};
use crate::contract::FitError;

const MAX_ITER: u32 = 40;
/// Largest last step, in form units.
const STEP_TOL: f64 = 1e-9;
/// Step of the central difference, as a fraction of the size of the part.
const DIFF: f64 = 1e-4;
const RCOND: f64 = 1e-13;

fn cert(e: CertError) -> FitError {
    super::cert_err(e)
}

/// Parameters at which `set` satisfies the optimality conditions, or `None` when Newton's method
/// does not get there.
fn polish(prob: &MzCyl<'_>, set: &[RowLabel]) -> Result<Option<[f64; NP]>, FitError> {
    let m = set.len();
    if !(4..NP).contains(&m) {
        return Ok(None);
    }
    let start = prob.start_from_set(set).map_err(cert)?;
    let Ok(mut x) = <[f64; NP]>::try_from(start) else {
        return Ok(None);
    };
    let c = prob.objective_gradient(&x).map_err(cert)?;
    // Multipliers of the starting point: J^T l = -c in the least-squares sense.
    let jac = prob.constraint_gradients(set, &x).map_err(cert)?;
    let minus_c: Vec<f64> = c.iter().map(|v| -v).collect();
    let Ok(first) = lstsq(&jac.transpose()?, &minus_c, RCOND) else {
        return Ok(None);
    };
    let mut l = first.x;
    let h = DIFF / prob.k;
    for _ in 0..MAX_ITER {
        let (g, jac) = match prob.residuals_and_jacobian(set, &x) {
            Ok(v) => v,
            Err(_) => return Ok(None),
        };
        let mut rows = vec![vec![0.0; NP + m]; NP + m];
        let mut rhs = minus_c.clone();
        rhs.extend(g.iter().map(|v| -v));
        // The Lagrangian does not bend in the two radii.
        for j in 0..NP - 2 {
            let (mut up, mut down) = (x, x);
            up[j] += h;
            down[j] -= h;
            let (Ok(a), Ok(b)) = (prob.constraint_gradients(set, &up), prob.constraint_gradients(set, &down)) else {
                return Ok(None);
            };
            let (a, b) = (mat_t_vec(&a, &l)?, mat_t_vec(&b, &l)?);
            for (row, (a, b)) in rows.iter_mut().zip(a.iter().zip(&b)) {
                row[j] = (a - b) / (2.0 * h);
            }
        }
        for i in 0..m {
            for j in 0..NP {
                rows[j][NP + i] = jac.get(i, j)?;
                rows[NP + i][j] = jac.get(i, j)?;
            }
        }
        let Ok(s) = lstsq(&Mat::from_rows(&rows)?, &rhs, RCOND) else {
            return Ok(None);
        };
        if s.diag.rank < NP + m {
            return Ok(None);
        }
        let mut step = 0.0;
        for (v, d) in x.iter_mut().zip(&s.x) {
            *v += d;
            step = total_max(step, d.abs())?;
        }
        l = s.x.iter().skip(NP).copied().collect();
        if step <= STEP_TOL {
            return Ok(Some(x));
        }
    }
    Ok(None)
}

/// Parameters of a zone and its contacts.
type Zone = ([f64; NP], Vec<RowLabel>);

/// Parameters and contacts of the narrowest zone found for `set` or, for six contacts, for `set`
/// and for five of them: one may carry nothing. The parameters hold every point of `prob`. There is
/// no certificate: the global check alone says how good the zone is.
pub(super) fn narrowest(prob: &MzCyl<'_>, set: &[RowLabel]) -> Result<Option<Zone>, FitError> {
    let mut sets = vec![set.to_vec()];
    if set.len() == NP {
        sets.extend((0..NP).map(|k| set.iter().enumerate().filter(|(i, _)| *i != k).map(|(_, l)| *l).collect()));
    }
    let mut best: Option<Zone> = None;
    for s in sets {
        let x = if s.len() == NP {
            <[f64; NP]>::try_from(prob.start_from_set(&s).map_err(cert)?).ok()
        } else {
            polish(prob, &s)?
        };
        let Some([a, b, u, v, _, _]) = x else { continue };
        let Ok(Ok(x)) = prob.lift([a, b, u, v]).map(<[f64; NP]>::try_from) else { continue };
        if best.as_ref().is_none_or(|(y, _)| x[4] - x[5] < y[4] - y[5]) {
            best = Some((x, s));
        }
    }
    Ok(best)
}
