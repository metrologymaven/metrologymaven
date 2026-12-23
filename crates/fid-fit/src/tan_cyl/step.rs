//! One axis with the depths of the points about it, and the program of a step from it (rules 4 and 5 of
//! [`super`]).
//!
//! Lengths are in centred, scaled units, those of the program in units of `k`, the form. With `s = 1`
//! for a bore and `-1` for a shaft the depth of point `i` is `t_i = s (rho_i - r)`. For a step `d` of the
//! crossings and `y` of the radius it is `t_i + s (g_i . d - y)` to first order, with `g_i` the gradient
//! of `rho_i`.

use fid_num::f::{total_max, total_min};
use fid_num::red;
use fid_solv::conic::{solve_lp, solve_qp, Cone, ConicProblemBuilder, Csc};

use super::num;
use crate::contract::FitError;
use crate::radial::Cloud;
use crate::tan_rock::TanVariant;

/// Rows of the points nearest to touching (and, for the minimax, of the deepest), and of an even stride.
const NEAR: usize = 96;
const STRIDE: usize = 160;

/// What is fitted.
#[derive(Clone, Copy)]
pub(super) struct Problem<'a> {
    pub cloud: &'a Cloud<'a>,
    /// 4: both crossings are free; 2: the direction is fixed, and they move together.
    pub m: usize,
    /// 1 for a bore, -1 for a shaft.
    pub s: f64,
    pub variant: TanVariant,
    /// The given radius.
    pub radius: Option<f64>,
}

/// An axis and what it gives.
#[derive(Clone)]
pub(super) struct Axis {
    pub x: Vec<f64>,
    pub rho: Vec<f64>,
    /// The gradients, by component.
    pub g: Vec<Vec<f64>>,
    pub r: f64,
    /// Depths; one is negative only where the radius is given and does not fit.
    pub t: Vec<f64>,
    pub out: f64,
    pub deep: f64,
}

/// The solution of a step's program and its multipliers.
pub(super) struct Step {
    pub d: Vec<f64>,
    /// Multipliers of `t_i >= 0` and, for the minimax, of `T >= t_i`, for a cost that counts every point
    /// once and not divided by their number.
    pub touch: Vec<(usize, f64)>,
    pub far: Vec<(usize, f64)>,
    /// The depths that the program expects.
    pub t: Vec<f64>,
}

impl Problem<'_> {
    pub fn n(&self) -> usize {
        self.cloud.n()
    }

    pub fn four(&self, x: &[f64]) -> Result<[f64; 4], FitError> {
        match *x {
            [u, v] => Ok([u, v, u, v]),
            [a, b, c, d] => Ok([a, b, c, d]),
            _ => Err(num("crossings")),
        }
    }

    pub fn axis(&self, x: &[f64]) -> Result<Axis, FitError> {
        let at = self.four(x)?;
        let n = self.n();
        let mut a = Axis {
            x: x.to_vec(),
            rho: super::alloc(n)?,
            g: vec![Vec::new(); self.m],
            r: 0.0,
            t: super::alloc(n)?,
            out: 0.0,
            deep: 0.0,
        };
        for g in &mut a.g {
            g.try_reserve_exact(n).map_err(|_| num("allocation_failed"))?;
        }
        let (mut lo, mut hi) = (f64::INFINITY, 0.0);
        for i in 0..n {
            let foot = self.cloud.foot(i, &at)?;
            lo = total_min(lo, foot.rho)?;
            hi = total_max(hi, foot.rho)?;
            a.rho.push(foot.rho);
            if self.m == 2 {
                a.g[0].push(-foot.u[0]);
                a.g[1].push(-foot.u[1]);
            } else {
                for (g, v) in a.g.iter_mut().zip(foot.grad()) {
                    g.push(-v);
                }
            }
        }
        a.r = self.radius.unwrap_or(if self.s > 0.0 { lo } else { hi });
        for rho in &a.rho {
            let t = self.s * (rho - a.r);
            a.out = total_max(a.out, -t)?;
            a.deep = total_max(a.deep, t)?;
            a.t.push(t);
        }
        Ok(a)
    }

    /// The objective: the largest depth, the sum of the depths, or that of their squares. A point on the wrong
    /// side has the depth 0: it takes nothing off the others.
    pub fn value(&self, a: &Axis) -> Result<f64, FitError> {
        let depths = || a.t.iter().map(|t| if *t > 0.0 { *t } else { 0.0 }).collect::<Vec<f64>>();
        Ok(match self.variant {
            TanVariant::ExternalMinimax => a.deep,
            TanVariant::ConstrainedL1 => red::sum(&depths())?,
            TanVariant::ConstrainedL2 => red::sum_sq(&depths())?,
        })
    }

    /// The objective in units of `k` and for one point, with a penalty of the weight `w` for points on the
    /// wrong side.
    pub fn merit(&self, a: &Axis, k: f64, w: f64) -> Result<f64, FitError> {
        let (n, deep, out) = (self.n() as f64, a.deep / k, a.out / k);
        let v = match self.variant {
            TanVariant::ExternalMinimax => deep,
            TanVariant::ConstrainedL1 => self.value(a)? / (n * k),
            TanVariant::ConstrainedL2 => self.value(a)? / k / k / n,
        };
        Ok(v + w * (1.0 + deep) * out)
    }

    fn rows(&self, a: &Axis) -> (Vec<usize>, Vec<usize>) {
        let n = a.t.len();
        if n <= 2 * NEAR + STRIDE {
            return ((0..n).collect(), (0..n).collect());
        }
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_unstable_by(|i, j| a.t[*i].total_cmp(&a.t[*j]).then(i.cmp(j)));
        let pick = |ids: &mut dyn Iterator<Item = &usize>| {
            let mut v: Vec<usize> = ids.take(NEAR).copied().chain((0..n).step_by(n.div_ceil(STRIDE))).collect();
            v.sort_unstable();
            v.dedup();
            v
        };
        (pick(&mut order.iter()), pick(&mut order.iter().rev()))
    }

    /// The step from `a` inside a box of half side `side` (units of `k`); `None` when the solver has none.
    pub fn step(&self, a: &Axis, k: f64, side: f64) -> Result<Option<Step>, FitError> {
        let (m, s, n) = (self.m, self.s, self.n() as f64);
        let free = usize::from(self.radius.is_none());
        let minimax = self.variant == TanVariant::ExternalMinimax;
        let nv = m + free + usize::from(minimax);
        // The derivative of the depth of point i in the variables but the last of the minimax.
        let slope = |i: usize| -> Vec<f64> {
            let mut b: Vec<f64> = a.g.iter().map(|g| s * g[i]).collect();
            if free == 1 {
                b.push(-s);
            }
            b
        };
        let (mut near, deep) = self.rows(a);
        if free == 0 {
            // With a given radius a point too deep for the box cannot come to touch in it.
            near.retain(|&i| a.t[i] / k <= 1.001 * side * a.g.iter().map(|g| g[i].abs()).sum::<f64>());
        }
        let deep = if minimax { deep } else { Vec::new() };
        let (mut rows, mut b): (Vec<Vec<f64>>, Vec<f64>) = (Vec::new(), Vec::new());
        for &i in &near {
            let mut r: Vec<f64> = slope(i).iter().map(|x| -x).collect();
            r.resize(nv, 0.0);
            rows.push(r);
            b.push(a.t[i] / k);
        }
        for &i in &deep {
            let mut r = slope(i);
            r.push(-1.0);
            rows.push(r);
            b.push(-(a.t[i] / k));
        }
        for j in 0..m {
            for sign in [1.0, -1.0] {
                let mut r = vec![0.0; nv];
                r[j] = sign;
                rows.push(r);
                b.push(side);
            }
        }
        let mut cost = vec![0.0; nv];
        let mut square = None;
        let columns = || -> Vec<Vec<f64>> {
            let mut c: Vec<Vec<f64>> = a.g.iter().map(|g| g.iter().map(|x| s * x).collect()).collect();
            if free == 1 {
                c.push(vec![-s; a.t.len()]);
            }
            c
        };
        match self.variant {
            TanVariant::ExternalMinimax => cost[nv - 1] = 1.0,
            TanVariant::ConstrainedL1 => {
                for (c, col) in cost.iter_mut().zip(columns()) {
                    *c = red::sum(&col)? / n;
                }
            }
            TanVariant::ConstrainedL2 => {
                let cols = columns();
                let t: Vec<f64> = a.t.iter().map(|t| t / k).collect();
                for (c, col) in cost.iter_mut().zip(&cols) {
                    *c = 2.0 * (red::dot(col, &t)? / n);
                }
                let (mut colptr, mut rowval, mut nzval) = (vec![0], Vec::new(), Vec::new());
                for j in 0..nv {
                    for i in 0..=j {
                        let x = 2.0 * (red::dot(&cols[i], &cols[j])? / n);
                        rowval.push(i);
                        // The matrix is a Gram matrix; the addition keeps its rounding on the convex side.
                        nzval.push(if i == j { x + 1e-13 } else { x });
                    }
                    colptr.push(rowval.len());
                }
                square = Some(Csc::new(nv, nv, colptr, rowval, nzval));
            }
        }
        let count = rows.len();
        let (mut colptr, mut rowval, mut nzval) = (vec![0], Vec::new(), Vec::new());
        for j in 0..nv {
            for (i, r) in rows.iter().enumerate().filter(|(_, r)| r[j] != 0.0) {
                rowval.push(i);
                nzval.push(r[j]);
            }
            colptr.push(rowval.len());
        }
        let built =
            ConicProblemBuilder::new(cost, Csc::new(count, nv, colptr, rowval, nzval), b, vec![Cone::Nonneg(count)]);
        let quadratic = square.is_some();
        let built = if let Some(p) = square { built.p(p) } else { built };
        let Ok(problem) = built.build() else { return Err(num("program")) };
        let Ok(sol) = (if quadratic { solve_qp(&problem) } else { solve_lp(&problem) }) else { return Ok(None) };
        let scale = if minimax { 1.0 } else { n };
        let pick = |ids: &[usize], from: usize| -> Vec<(usize, f64)> {
            let y = sol.y.iter().skip(from);
            ids.iter().zip(y).filter(|(_, y)| **y > 0.0).map(|(i, y)| (*i, y * scale)).collect()
        };
        let x = &sol.x;
        let t = (0..a.t.len()).map(|i| slope(i).iter().zip(x).fold(a.t[i] / k, |sum, (b, x)| sum + b * x)).collect();
        Ok(Some(Step {
            d: x.iter().take(m).copied().collect(),
            touch: pick(&near, 0),
            far: pick(&deep, near.len()),
            t,
        }))
    }

    /// The best axis from `x0`, by steps that lower the merit inside a box that grows and shrinks; no
    /// crossing goes farther than `reach` from the frame axis. `w` is the weight of [`Problem::merit`].
    pub fn descend(&self, x0: &[f64], k: f64, reach: f64, w: f64) -> Result<Axis, FitError> {
        let mut a = self.axis(x0)?;
        let (mut merit, mut side) = (self.merit(&a, k, w)?, 8.0);
        for _ in 0..super::MAX_STEPS {
            if side < super::BOX_MIN {
                break;
            }
            self.cloud.stop.go_on()?;
            let Some(step) = self.step(&a, k, side)? else {
                side *= 0.25;
                continue;
            };
            let to: Vec<f64> = a.x.iter().zip(&step.d).map(|(x, d)| x + k * d).collect();
            let far = step.d.iter().fold(0.0, |m: f64, d| if d.abs() > m { d.abs() } else { m });
            let next = if self.away(&to)? <= reach { self.axis(&to).ok() } else { None };
            let better = match &next {
                Some(b) => {
                    let v = self.merit(b, k, w)?;
                    (v < merit).then_some(v)
                }
                None => None,
            };
            match (better, next) {
                (Some(v), Some(b)) => {
                    let gain = merit - v;
                    (a, merit) = (b, v);
                    if far >= 0.99 * side {
                        side *= 2.0;
                    } else if gain < super::GAIN * v {
                        break;
                    }
                }
                _ => {
                    if far == 0.0 {
                        break;
                    }
                    side = 0.25 * if far < side { far } else { side };
                }
            }
        }
        Ok(a)
    }

    /// How far the crossings are from the frame axis.
    pub fn away(&self, x: &[f64]) -> Result<f64, FitError> {
        let mut far = 0.0;
        for c in x.chunks_exact(2) {
            far = total_max(far, red::norm2(c)?)?;
        }
        Ok(far)
    }
}
