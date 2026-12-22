//! The second-order cone program of the smallest enclosing ball (rule 4 of [`super`]).
//!
//! Variables `(c, r)`. Point `i` owns the cone `(r, q_i - c)`, in canonical form the rows `-r + s_0
//! = 0` and `c_j + s_j = q_ij`; its first multiplier is the point's weight in the optimum, and all of
//! them sum to 1.

use core::cmp::Ordering;

use fid_num::{f, red};
use fid_solv::conic::{solve_socp, Cone, ConicProblemBuilder, Csc};

use super::{alloc, CONE_MAX};
use crate::contract::FitError;
use crate::mic_tr::{DIRS2, DIRS3};

/// The points of the program: all of them, or the extreme ones of the direction table and an even
/// stride, ascending.
fn chosen(q: &[f64], dim: usize) -> Result<Vec<u32>, FitError> {
    let n = q.len() / 3;
    let mut set: Vec<u32> = alloc(CONE_MAX)?;
    if n <= CONE_MAX {
        set.extend(0..n as u32);
        return Ok(set);
    }
    let dirs: Vec<[f64; 3]> = if dim == 2 { DIRS2.iter().map(|d| [d[0], d[1], 0.0]).collect() } else { DIRS3.to_vec() };
    for d in &dirs {
        let mut best = (0u32, f64::NEG_INFINITY);
        for (i, p) in q.chunks_exact(3).enumerate() {
            let x = red::dot(p, d)?;
            if f::total_cmp(x, best.1)? == Ordering::Greater {
                best = (i as u32, x);
            }
        }
        set.push(best.0);
    }
    set.extend((0..n).step_by(n.div_ceil(CONE_MAX - dirs.len())).map(|i| i as u32));
    set.sort_unstable();
    set.dedup();
    Ok(set)
}

/// The at most `dim + 2` points of largest multiplier, no two of them equal, ties by index; `None` when the solver
/// gives no solution.
pub(super) fn solve(q: &[f64], dim: usize) -> Result<Option<Vec<u32>>, FitError> {
    let ids = chosen(q, dim)?;
    let (m, w) = (ids.len(), dim + 1);
    let mut b = alloc(m * w)?;
    for &i in &ids {
        b.push(0.0);
        b.extend_from_slice(q.get(3 * i as usize..3 * i as usize + dim).ok_or(super::domain("point_index"))?);
    }
    // One entry per row: column j holds +1 in the row of coordinate j, the last one -1 in s_0's.
    let (mut colptr, mut rows, mut vals) = (alloc(w + 1)?, alloc(m * w)?, alloc(m * w)?);
    colptr.push(0);
    for j in 0..w {
        let (row, x) = if j < dim { (j + 1, 1.0) } else { (0, -1.0) };
        rows.extend((0..m).map(|k| k * w + row));
        vals.extend((0..m).map(|_| x));
        colptr.push(rows.len());
    }
    let mut cost = vec![0.0; dim];
    cost.push(1.0);
    let a = Csc::new(m * w, w, colptr, rows, vals);
    let problem = ConicProblemBuilder::new(cost, a, b, vec![Cone::Soc(w); m])
        .build()
        .map_err(|_| FitError::SeqFailed { cause: "conic", starts: 1 })?;
    let Ok(sol) = solve_socp(&problem) else { return Ok(None) };

    let mut order: Vec<(f64, u32)> = alloc(m)?;
    order.extend(sol.y.chunks_exact(w).zip(&ids).map(|(y, &i)| (y[0], i)));
    order.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    // Copies of one point share its multiplier; one of them stands for all.
    let mut top: Vec<u32> = alloc(dim + 2)?;
    for (_, i) in order {
        let p = super::point(q, i)?;
        let mut copy = false;
        for &j in &top {
            copy |= super::point(q, j)? == p;
        }
        if !copy {
            top.push(i);
        }
        if top.len() == dim + 2 {
            break;
        }
    }
    Ok(Some(top))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// The program finds the contacts by itself: the three of largest multiplier are those of the
    /// acute triangle, among points inside.
    #[test]
    fn multipliers_name_the_contacts() {
        let xyz = [
            0.1, 0.1, 0.0, 0.0, 4.0, 0.0, 0.5, -1.0, 0.0, -3.0, -2.0, 0.0, 1.0, 1.0, 0.0, 3.0, -2.0, 0.0, 0.3, 0.2, 0.0,
        ];
        let mut top: Vec<u32> = solve(&xyz, 2).unwrap().unwrap().into_iter().take(3).collect();
        top.sort_unstable();
        assert_eq!(top, [1, 3, 5]);
    }
}
