//! The proof for a fixed direction (rule 7 of [`super`]): no axis in a square about the start gives an
//! objective lower by more than a tolerance.
//!
//! In the plane across the direction `rho_i(c) = |p_i - c|` is convex, so with the gradient `g_i` at the
//! middle of a square of half side `h`, and `|d|^2 <= 2 h^2` in it,
//!
//! `rho_i + g_i . d <= rho_i(c + d) <= rho_i + g_i . d + |d|^2 / (2 rho_i)`.
//!
//! Let `t_i = s (rho_i - r)` be the depths of an axis in the square whose points are **all on the right side**:
//! the proof says nothing of an axis that a tolerance would allow beside those.
//! For weights `w_i, l_i >= 0`, `sum l_i t_i >= 0`, so the objective is at least
//!
//! - minimax: `sum w_i t_i - sum l_i t_i`, for `sum w_i = 1`;
//! - sum of the depths: the same with `w_i = 1`;
//! - sum of the squares: the same with `w_i = 2 e_i`, less `sum e_i^2`, for any `e_i >= 0`, because `t^2 >=
//!   2 e t - e^2`.
//!
//! With `sum l_i = sum w_i` the radius drops out; a given one stays as a number. What is left is `sum a_i
//! rho_i(c + d)` with `a_i = s (w_i - l_i)`, and by the two bounds at least `sum a_i rho_i - h |sum a_i
//! g_i|_1 - h^2 sum_(a_i < 0) |a_i| / rho_i`. The weights are the multipliers of the step's program, whose
//! value that approaches; the bound is computed from them and holds for any.

use core::f64::consts::SQRT_2;

use fid_num::red;

use super::num;
use super::step::{Axis, Problem};
use crate::contract::FitError;
use crate::tan_rock::TanVariant;

/// Most squares, and most points looked at, in all the searches of a fit.
pub(super) const MAX_CELLS: u32 = 1 << 14;
pub(super) const MAX_WORK: u64 = 1 << 25;
/// Most squares for the finer tolerance, once the coarse one is reached.
pub(super) const FINE_CELLS: u32 = 1 << 11;
const MAX_DEPTH: u32 = 60;

pub(super) enum Proof {
    /// Nothing is lower by more than the tolerance.
    Passed,
    /// An axis that is.
    Better(Vec<f64>),
    /// The limits ran out.
    Open,
}

fn bound(p: &Problem<'_>, a: &Axis, k: f64, h: f64) -> Result<Option<(f64, Vec<f64>)>, FitError> {
    let Some(step) = p.step(a, k, h / k)? else { return Ok(None) };
    let n = a.t.len();
    let (mut w, mut rest) = (vec![0.0; n], 0.0);
    match p.variant {
        TanVariant::ExternalMinimax => {
            let sum = red::sum(&step.far.iter().map(|(_, y)| *y).collect::<Vec<_>>())?;
            if !(sum.is_finite() && sum > 0.0) {
                return Ok(None);
            }
            step.far.iter().for_each(|(i, y)| w[*i] = y / sum);
        }
        TanVariant::ConstrainedL1 => w.fill(1.0),
        TanVariant::ConstrainedL2 => {
            let e: Vec<f64> = step.t.iter().map(|t| if *t > 0.0 { t * k } else { 0.0 }).collect();
            rest = -red::sum_sq(&e)?;
            w = e.iter().map(|e| 2.0 * e).collect();
        }
    }
    let total = red::sum(&w)?;
    let touch = red::sum(&step.touch.iter().map(|(_, y)| *y).collect::<Vec<_>>())?;
    let share = match (p.radius, p.variant) {
        // The multipliers of the squares are for a cost in units of k.
        (Some(_), TanVariant::ConstrainedL2) => k,
        (Some(_), _) => 1.0,
        (None, _) if touch > 0.0 => total / touch,
        (None, _) if total <= 0.0 => 0.0,
        (None, _) => return Ok(None),
    };
    step.touch.iter().for_each(|(i, y)| w[*i] -= y * share);
    // From the radius of the axis, which cancels where it is free, for the sake of rounding.
    let mut value = vec![rest];
    value.extend(w.iter().zip(&a.t).map(|(w, t)| w * t));
    let mut low = red::sum(&value)?;
    for g in &a.g {
        low -= h * red::dot(&w, g)?.abs();
    }
    let bent = w.iter().zip(&a.rho).filter(|(w, _)| p.s * **w < 0.0).map(|(w, r)| w.abs() / r);
    low -= h * h * red::sum(&bent.collect::<Vec<_>>())?;
    if p.radius.is_none() {
        // The weights sum to 0 but for rounding.
        low -= red::sum(&w)?.abs() * a.r;
    }
    Ok(Some((low, a.x.iter().zip(&step.d).map(|(x, d)| x + k * d).collect())))
}

/// What is left of the limits, over all the searches of a fit.
pub(super) struct Budget {
    pub cells: u32,
    pub work: u64,
}

impl Budget {
    pub fn new() -> Budget {
        Budget { cells: MAX_CELLS, work: MAX_WORK }
    }
}

/// Looks for an axis with an objective below `goal` in the square of half side `reach` about the frame axis.
/// Only axes with no point on the wrong side by more than `side` count: 0 for the proof, whose bound is
/// about those, more to find any that a caller takes.
pub(super) fn search(
    p: &Problem<'_>,
    goal: f64,
    k: f64,
    reach: f64,
    side: f64,
    left: &mut Budget,
) -> Result<Proof, FitError> {
    if p.m != 2 {
        return Err(num("direction"));
    }
    let good = |a: &Axis| -> Result<bool, FitError> { Ok(a.out <= side && p.value(a)? < goal) };
    let mut stack = vec![([0.0, 0.0], reach, 0u32)];
    while let Some((c, h, depth)) = stack.pop() {
        p.cloud.stop.go_on()?;
        let n = p.n() as u64;
        if left.cells == 0 || left.work < n || depth > MAX_DEPTH {
            return Ok(Proof::Open);
        }
        left.cells -= 1;
        left.work -= n;
        // A point on the axis has no gradient: the middle is not the only place to split at.
        let Ok(a) = p.axis(&c) else { return Ok(Proof::Open) };
        if good(&a)? {
            return Ok(Proof::Better(c.to_vec()));
        }
        // No distance changes by more than the axis moves: with a given radius the point farthest on the
        // wrong side can be there everywhere in the square.
        if p.radius.is_some() && a.out > SQRT_2 * h * (1.0 + 1e-12) + side {
            continue;
        }
        if let Some((low, to)) = bound(p, &a, k, h)? {
            if low >= goal {
                continue;
            }
            if let Ok(b) = p.axis(&to) {
                if good(&b)? {
                    return Ok(Proof::Better(to));
                }
            }
        }
        let h = 0.5 * h;
        for (x, y) in [(-h, -h), (h, -h), (-h, h), (h, h)] {
            stack.push(([c[0] + x, c[1] + y], h, depth + 1));
        }
    }
    Ok(Proof::Passed)
}
