//! The linearisable maximum-inscribed-cylinder problem of `fid_solv::seq` and `fid_solv::cert`
//! (rules 4 and 5 of [`super`]).
//!
//! Coordinates are those of the least-squares axis: `z` along it, `z = -h` and `z = h` the planes
//! through the first and the last point. Parameters `p = (x1, y1, x2, y2, r)`: where the axis crosses
//! the two planes, and the radius. With `X1 = (x1, y1, -h)`, `D = X2 - X1` and `w = l_i - X1`, point
//! `i` has its foot at `s = w . D / |D|^2` of the way from `X1` to `X2` and the distance `rho_i = |w x
//! D| / |D|`; `u = (w - s D) / rho_i`. Moving the two crossings by `d1` and `d2` moves the foot by
//! `(1 - s) d1 + s d2`, so the gradient of `rho_i` is `-((1 - s) u_x, (1 - s) u_y, s u_x, s u_y)`.
//!
//! Rows: `r - rho_i <= 0` for the working set (label `(i, 0)`), then the 32 facets of the trust
//! region at the first plane (label `(k, 1)`) and at the second (label `(k, 2)`). Objective `-r`.

#![allow(clippy::needless_range_loop)]

use fid_num::f::{total_max, total_min};
use fid_num::la::Mat;
use fid_num::{red, NumError};
use fid_solv::cert::recomp::{ActiveSetProblem, Interval};
use fid_solv::cert::{CertError, RowLabel};
use fid_solv::conic::{Cone, ConicProblem, ConicProblemBuilder, Csc};
use fid_solv::nlls::{self, NllsConfig, NllsProblem};
use fid_solv::seq::LinearisableProblem;

use crate::contract::V3;
use crate::mic_tr::DIRS2;

/// Parameters.
pub(super) const NP: usize = 5;
/// Exact-penalty factor of the merit, above the point rows' multiplier sum (1).
const PENALTY: f64 = 2.0;

fn cb(reason: &'static str) -> CertError {
    CertError::Callback { reason }
}

fn num(e: NumError) -> CertError {
    CertError::Numeric(e)
}

fn ip(x: f64) -> Result<Interval, CertError> {
    Interval::point(x)
}

/// The distance of a point from an axis, the place of its foot and the direction to it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Foot {
    pub rho: f64,
    pub s: f64,
    /// The first two components of `u`.
    pub u: [f64; 2],
}

impl Foot {
    /// The gradient of `-rho` in the four crossings.
    pub fn grad(&self) -> [f64; 4] {
        let ([x, y], s) = (self.u, self.s);
        [(1.0 - s) * x, (1.0 - s) * y, s * x, s * y]
    }
}

/// The points in the frame of the start axis, and the half length `h`.
#[derive(Debug, Clone)]
pub(super) struct Cloud {
    pub l: Vec<f64>,
    pub h: f64,
}

impl Cloud {
    pub fn n(&self) -> usize {
        self.l.len() / 3
    }

    pub fn point(&self, i: usize) -> Option<V3> {
        self.l.get(3 * i..3 * i + 3).map(|s| [s[0], s[1], s[2]])
    }

    /// The axis of the crossings `x`: `X1` and `D`.
    fn axis(&self, x: &[f64; 4]) -> (V3, V3) {
        ([x[0], x[1], -self.h], [x[2] - x[0], x[3] - x[1], 2.0 * self.h])
    }

    pub fn foot(&self, i: usize, x: &[f64; 4]) -> Result<Foot, NumError> {
        let dom = |detail| NumError::Domain { op: "fit.mic_cyl", detail };
        let p = self.point(i).ok_or(dom("point_index"))?;
        let (x1, d) = self.axis(x);
        let w = [p[0] - x1[0], p[1] - x1[1], p[2] - x1[2]];
        let s = red::dot(&w, &d)? / red::sum_sq(&d)?;
        let perp = [w[0] - s * d[0], w[1] - s * d[1], w[2] - s * d[2]];
        let rho = red::norm2(&perp)?;
        if rho.is_nan() || rho <= 0.0 {
            return Err(dom("point_on_axis"));
        }
        Ok(Foot { rho, s, u: [perp[0] / rho, perp[1] / rho] })
    }

    /// Every distance from the axis.
    pub fn distances(&self, x: &[f64; 4]) -> Result<Vec<f64>, NumError> {
        (0..self.n()).map(|i| Ok(self.foot(i, x)?.rho)).collect()
    }
}

#[derive(Debug, Clone, Copy)]
enum Row {
    Point(usize),
    /// Facet and the first of the two parameters it bounds.
    Trust([f64; 2], usize),
}

#[derive(Debug, Clone)]
pub(super) struct MicCyl<'a> {
    pub cloud: &'a Cloud,
    /// The working set, ascending.
    pub idx: Vec<u32>,
    /// The distance of the facets from the start axis.
    pub inradius: f64,
    pub len_scale: f64,
    pub data_scale: f64,
    /// Start of `start_from_set`.
    pub start: Vec<f64>,
}

/// `p` as crossings and radius.
pub(super) fn split(p: &[f64]) -> Result<([f64; 4], f64), CertError> {
    match p {
        [a, b, c, d, r] => Ok(([*a, *b, *c, *d], *r)),
        _ => Err(CertError::Shape { field: "p", expected: NP, got: p.len() }),
    }
}

impl MicCyl<'_> {
    fn row(&self, l: RowLabel) -> Result<Row, CertError> {
        match l.side {
            0 if self.idx.binary_search(&l.point).is_ok() => Ok(Row::Point(l.point as usize)),
            1 | 2 => {
                let a = DIRS2.get(l.point as usize).ok_or(cb("facet"))?;
                Ok(Row::Trust(*a, if l.side == 1 { 0 } else { 2 }))
            }
            _ => Err(cb("row label")),
        }
    }

    fn value_grad(&self, row: Row, x: &[f64; 4], r: f64) -> Result<(f64, [f64; NP]), CertError> {
        match row {
            Row::Point(i) => {
                let ft = self.cloud.foot(i, x).map_err(num)?;
                let g = ft.grad();
                Ok((r - ft.rho, [g[0], g[1], g[2], g[3], 1.0]))
            }
            Row::Trust(a, j) => {
                let mut g = [0.0; NP];
                g[j] = a[0];
                g[j + 1] = a[1];
                Ok(((a[0] * x[j] + a[1] * x[j + 1]) - self.inradius, g))
            }
        }
    }

    fn row_iv(&self, row: Row, b: &[Interval]) -> Result<(Interval, [Interval; NP]), CertError> {
        if b.len() != NP {
            return Err(CertError::Shape { field: "box", expected: NP, got: b.len() });
        }
        let (z, one) = (ip(0.0)?, ip(1.0)?);
        match row {
            Row::Trust(a, j) => {
                let (a0, a1) = (ip(a[0])?, ip(a[1])?);
                let mut g = [z; NP];
                g[j] = a0;
                g[j + 1] = a1;
                Ok((a0.mul(b[j])?.add(a1.mul(b[j + 1])?)?.sub(ip(self.inradius)?)?, g))
            }
            Row::Point(i) => {
                let p = self.cloud.point(i).ok_or(cb("point index"))?;
                let h = ip(self.cloud.h)?;
                let d = [b[2].sub(b[0])?, b[3].sub(b[1])?, h.add(h)?];
                let w = [ip(p[0])?.sub(b[0])?, ip(p[1])?.sub(b[1])?, ip(p[2])?.add(h)?];
                let c = [
                    w[1].mul(d[2])?.sub(w[2].mul(d[1])?)?,
                    w[2].mul(d[0])?.sub(w[0].mul(d[2])?)?,
                    w[0].mul(d[1])?.sub(w[1].mul(d[0])?)?,
                ];
                let dd = d[0].sqr()?.add(d[1].sqr()?)?.add(d[2].sqr()?)?;
                let rho = c[0].sqr()?.add(c[1].sqr()?)?.add(c[2].sqr()?)?.sqrt()?.div(dd.sqrt()?)?;
                let s = w[0].mul(d[0])?.add(w[1].mul(d[1])?)?.add(w[2].mul(d[2])?)?.div(dd)?;
                let ux = w[0].sub(s.mul(d[0])?)?.div(rho)?;
                let uy = w[1].sub(s.mul(d[1])?)?.div(rho)?;
                let t = one.sub(s)?;
                Ok((b[4].sub(rho)?, [t.mul(ux)?, t.mul(uy)?, s.mul(ux)?, s.mul(uy)?, one]))
            }
        }
    }

    fn rows(&self) -> impl Iterator<Item = Row> + '_ {
        let facets = |j| DIRS2.iter().map(move |a| Row::Trust(*a, j));
        self.idx.iter().map(|&i| Row::Point(i as usize)).chain(facets(0)).chain(facets(2))
    }

    /// The smallest distance of the whole cloud from the axis `x`.
    pub fn nearest(&self, x: &[f64; 4]) -> Result<f64, CertError> {
        let mut lo = f64::INFINITY;
        for i in 0..self.cloud.n() {
            lo = total_min(lo, self.cloud.foot(i, x).map_err(num)?.rho).map_err(num)?;
        }
        Ok(lo)
    }
}

/// The equations of a set, for `start_from_set`.
struct SetSystem<'a, 'b> {
    prob: &'a MicCyl<'b>,
    rows: Vec<Row>,
}

impl NllsProblem for SetSystem<'_, '_> {
    fn n_params(&self) -> usize {
        NP
    }

    fn n_resid(&self) -> usize {
        self.rows.len()
    }

    fn eval(&self, p: &[f64], r: &mut [f64], j: &mut [f64]) -> Result<(), NumError> {
        let dom = |detail| NumError::Domain { op: "fit.mic_cyl.start", detail };
        let (x, rad) = split(p).map_err(|_| dom("params"))?;
        for (k, row) in self.rows.iter().enumerate() {
            let (v, g) = self.prob.value_grad(*row, &x, rad).map_err(|_| dom("row"))?;
            *r.get_mut(k).ok_or(dom("resid"))? = v;
            j.get_mut(k * NP..(k + 1) * NP).ok_or(dom("jac"))?.copy_from_slice(&g);
        }
        Ok(())
    }
}

impl ActiveSetProblem for MicCyl<'_> {
    fn n_params(&self) -> usize {
        NP
    }

    fn expected_active(&self) -> usize {
        NP
    }

    fn row_labels(&self) -> Vec<RowLabel> {
        let facets = |side| (0..DIRS2.len() as u32).map(move |point| RowLabel { point, side });
        self.idx.iter().map(|&point| RowLabel { point, side: 0 }).chain(facets(1)).chain(facets(2)).collect()
    }

    fn is_linear(&self) -> bool {
        false
    }

    /// The solution of the set's equations nearest the start of the problem, by `fid_solv::nlls`; the
    /// start itself when that does not converge. It reads no solver iterate.
    fn start_from_set(&self, set: &[RowLabel]) -> Result<Vec<f64>, CertError> {
        let rows = set.iter().map(|l| self.row(*l)).collect::<Result<Vec<_>, _>>()?;
        match nlls::solve(&SetSystem { prob: self, rows }, &self.start, &NllsConfig::default()) {
            Ok(r) => Ok(r.p),
            Err(nlls::SolverError::Numeric { error, .. }) => Err(num(error)),
            Err(_) => Ok(self.start.clone()),
        }
    }

    fn residuals_and_jacobian(&self, set: &[RowLabel], p: &[f64]) -> Result<(Vec<f64>, Mat), CertError> {
        let (x, r) = split(p)?;
        let (mut res, mut rows) = (Vec::with_capacity(set.len()), Vec::with_capacity(set.len()));
        for l in set {
            let (v, g) = self.value_grad(self.row(*l)?, &x, r)?;
            res.push(v);
            rows.push(g);
        }
        Ok((res, Mat::from_rows(&rows).map_err(num)?))
    }

    fn value(&self, p: &[f64]) -> Result<f64, CertError> {
        Ok(-split(p)?.1)
    }

    fn constraint_values(&self, p: &[f64]) -> Result<Vec<f64>, CertError> {
        let (x, r) = split(p)?;
        self.rows().map(|row| Ok(self.value_grad(row, &x, r)?.0)).collect()
    }

    fn objective_gradient(&self, _p: &[f64]) -> Result<Vec<f64>, CertError> {
        Ok(vec![0.0, 0.0, 0.0, 0.0, -1.0])
    }

    fn constraint_gradients(&self, set: &[RowLabel], p: &[f64]) -> Result<Mat, CertError> {
        Ok(self.residuals_and_jacobian(set, p)?.1)
    }

    fn residual_enclosure(&self, set: &[RowLabel], p: &[f64]) -> Result<Option<Vec<Interval>>, CertError> {
        let b = p.iter().map(|&x| ip(x)).collect::<Result<Vec<_>, _>>()?;
        set.iter().map(|l| Ok(self.row_iv(self.row(*l)?, &b)?.0)).collect::<Result<_, _>>().map(Some)
    }

    fn jacobian_enclosure(&self, set: &[RowLabel], b: &[Interval]) -> Result<Option<Vec<Interval>>, CertError> {
        let mut out = Vec::with_capacity(set.len() * NP);
        for l in set {
            out.extend(self.row_iv(self.row(*l)?, b)?.1);
        }
        Ok(Some(out))
    }

    fn value_enclosure(&self, b: &[Interval]) -> Result<Option<Interval>, CertError> {
        Ok(Some(b.last().ok_or(cb("box length"))?.neg()))
    }

    fn data_scale(&self) -> Result<f64, CertError> {
        Ok(self.data_scale)
    }

    fn constraint_enclosure(&self, b: &[Interval]) -> Result<Option<Vec<Interval>>, CertError> {
        self.rows().map(|row| Ok(self.row_iv(row, b)?.0)).collect::<Result<_, _>>().map(Some)
    }

    fn objective_gradient_enclosure(&self, _b: &[Interval]) -> Result<Option<Vec<Interval>>, CertError> {
        let z = ip(0.0)?;
        Ok(Some(vec![z, z, z, z, ip(-1.0)?]))
    }

    fn constraint_gradient_enclosure(
        &self,
        set: &[RowLabel],
        b: &[Interval],
    ) -> Result<Option<Vec<Interval>>, CertError> {
        self.jacobian_enclosure(set, b)
    }
}

impl LinearisableProblem for MicCyl<'_> {
    /// The radius has the scale of the crossings times `2^20`, so that it can always give way to the
    /// distances at an iterate that is slightly infeasible.
    fn scales(&self) -> Vec<f64> {
        let s = self.len_scale;
        vec![s, s, s, s, 1_048_576.0 * s]
    }

    fn local_problem(&self, p: &[f64]) -> Result<(ConicProblem, f64), CertError> {
        let (x, r) = split(p)?;
        let m = self.idx.len() + 2 * DIRS2.len();
        let mut cols: [Vec<f64>; NP] = core::array::from_fn(|_| Vec::with_capacity(m));
        let mut rhs = Vec::with_capacity(m);
        for row in self.rows() {
            let (v, g) = self.value_grad(row, &x, r)?;
            for (col, gj) in cols.iter_mut().zip(g) {
                col.push(gj);
            }
            rhs.push(-v);
        }
        let (mut colptr, mut rowval, mut nzval) = (vec![0], Vec::new(), Vec::new());
        for col in &cols {
            for (i, &x) in col.iter().enumerate().filter(|(_, x)| **x != 0.0) {
                rowval.push(i);
                nzval.push(x);
            }
            colptr.push(rowval.len());
        }
        let a = Csc::new(m, NP, colptr, rowval, nzval);
        let q = self.objective_gradient(p)?;
        let prob = ConicProblemBuilder::new(q, a, rhs, vec![Cone::Nonneg(m)]).build();
        Ok((prob.map_err(|_| cb("local problem"))?, -r))
    }

    /// `-r + PENALTY * max(0, largest row value)` over the rows of the problem.
    fn objective(&self, p: &[f64]) -> Result<f64, CertError> {
        let (x, r) = split(p)?;
        let mut worst = 0.0;
        for row in self.rows() {
            worst = total_max(worst, self.value_grad(row, &x, r)?.0).map_err(num)?;
        }
        fid_num::check_finite("fit.mic_cyl.merit", -r + PENALTY * worst).map_err(num)
    }
}
