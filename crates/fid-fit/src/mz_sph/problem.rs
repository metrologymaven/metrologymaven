//! The linearisable minimum-zone sphere problem of `fid_solv::seq` and `fid_solv::cert` (spec node
//! `KRN.MZ.RND.SPH`), the circle's of `mz_circ` with one coordinate more.
//!
//! Parameters `p = (cx, cy, cz, r_outer, r_inner)` in centred, scaled units; with `rho_i = |q_i - c|`
//! the rows are `rho_i - r_outer <= 0` (label `(i, 0)`) and `r_inner - rho_i <= 0` (label `(i, 1)`),
//! the objective is `r_outer - r_inner`. A vertex has 5 active rows.

#![allow(clippy::needless_range_loop)]

use crate::contract::V3;
use fid_num::f::{total_max, total_min};
use fid_num::la::Mat;
use fid_num::red;
use fid_solv::cert::recomp::{ActiveSetProblem, Interval};
use fid_solv::cert::{CertError, RowLabel};
use fid_solv::conic::{Cone, ConicProblem, ConicProblemBuilder, Csc};
use fid_solv::seq::LinearisableProblem;

/// Step-bound scale factor for `r_outer` and `r_inner` so offsets can always absorb infeasibility.
pub const R_SCALE: f64 = 1_048_576.0;

/// Exact-penalty factor of the merit function (dominates multiplier sum `1 + 1 = 2`).
pub const PENALTY: f64 = 4.0;

const ON_CENTRE_REL: f64 = 1e-14;

fn cb(reason: &'static str) -> CertError {
    CertError::Callback { reason }
}

fn num(e: fid_num::NumError) -> CertError {
    CertError::Numeric(e)
}

fn ip(x: f64) -> Result<Interval, CertError> {
    Interval::point(x)
}

/// The problem in centred, scaled coordinates.
#[derive(Debug, Clone)]
pub(crate) struct MzSphereProblem<'a> {
    /// The whole cloud, stride 3.
    pub q: &'a [f64],
    /// The working set: the points that own rows, ascending. Labels carry these indices.
    idx: Vec<u32>,
    /// Start `(c, r_outer, r_inner)` of `start_from_set`.
    pub start0: [f64; 5],
    /// Step-bound scale of the centre.
    pub len_scale: f64,
    /// KKT data scale.
    pub data_scale: f64,
    labels: Vec<RowLabel>,
}

impl<'a> MzSphereProblem<'a> {
    pub(crate) fn new(
        q: &'a [f64],
        idx: Vec<u32>,
        start0: [f64; 5],
        len_scale: f64,
        data_scale: f64,
    ) -> Result<Self, fid_num::NumError> {
        let n = idx.len();
        let mut labels = Vec::new();
        labels
            .try_reserve_exact(2 * n)
            .map_err(|_| fid_num::NumError::Domain { op: "fit.mz_sph", detail: "allocation_failed" })?;
        for &point in &idx {
            labels.push(RowLabel { point, side: 0 });
            labels.push(RowLabel { point, side: 1 });
        }
        Ok(Self { q, idx, start0, len_scale, data_scale, labels })
    }

    fn check_p(p: &[f64]) -> Result<[f64; 5], CertError> {
        p.try_into().map_err(|_| CertError::Shape { field: "p", expected: 5, got: p.len() })
    }

    /// `q_i - c`.
    fn diff(&self, i: usize, c: V3) -> Result<V3, CertError> {
        let q = self.q.get(3 * i..3 * i + 3).ok_or(cb("point index"))?;
        Ok([q[0] - c[0], q[1] - c[1], q[2] - c[2]])
    }

    fn dist_only(&self, i: usize, c: V3) -> Result<f64, CertError> {
        red::norm2(&self.diff(i, c)?).map_err(num)
    }

    /// `rho_i` and its gradient in the centre; at a point on the centre the gradient is zero, which
    /// is a subgradient.
    fn dist_grad(&self, i: usize, c: V3) -> Result<(f64, V3), CertError> {
        let d = self.diff(i, c)?;
        let rho = red::norm2(&d).map_err(num)?;
        if rho <= ON_CENTRE_REL * self.len_scale {
            return Ok((rho, [0.0; 3]));
        }
        Ok((rho, [-d[0] / rho, -d[1] / rho, -d[2] / rho]))
    }

    fn row_grad(side: u8, g: V3) -> [f64; 5] {
        if side == 0 {
            [g[0], g[1], g[2], -1.0, 0.0]
        } else {
            [-g[0], -g[1], -g[2], 0.0, 1.0]
        }
    }

    fn g_val(&self, l: RowLabel, x: [f64; 5]) -> Result<f64, CertError> {
        let i = l.point as usize;
        if l.side > 1 {
            return Err(cb("unknown row label"));
        }
        let rho = self.dist_only(i, centre(x))?;
        Ok(if l.side == 0 { rho - x[3] } else { x[4] - rho })
    }

    /// `rho_i` over the box `b` and its gradient.
    fn dist_grad_iv(&self, i: usize, b: &[Interval]) -> Result<(Interval, [Interval; 3]), CertError> {
        if b.len() != 5 {
            return Err(CertError::Shape { field: "box", expected: 5, got: b.len() });
        }
        let q = self.q.get(3 * i..3 * i + 3).ok_or(cb("point index"))?;
        let d = [ip(q[0])?.sub(b[0])?, ip(q[1])?.sub(b[1])?, ip(q[2])?.sub(b[2])?];
        let rho = d[0].sqr()?.add(d[1].sqr()?)?.add(d[2].sqr()?)?.sqrt()?;
        Ok((rho, [d[0].div(rho)?.neg(), d[1].div(rho)?.neg(), d[2].div(rho)?.neg()]))
    }

    fn g_iv(&self, l: RowLabel, b: &[Interval]) -> Result<Interval, CertError> {
        let rho = self.dist_grad_iv(l.point as usize, b)?.0;
        if l.side == 0 {
            rho.sub(b[3])
        } else {
            b[4].sub(rho)
        }
    }

    /// `(c, max_i rho_i, min_i rho_i)` over the whole cloud.
    pub(crate) fn lift(&self, c: V3) -> Result<Vec<f64>, CertError> {
        let (mut hi, mut lo) = (0.0_f64, f64::INFINITY);
        for i in 0..self.q.len() / 3 {
            let rho = self.dist_only(i, c)?;
            hi = total_max(hi, rho).map_err(num)?;
            lo = total_min(lo, rho).map_err(num)?;
        }
        Ok(vec![c[0], c[1], c[2], hi, lo])
    }
}

fn centre(x: [f64; 5]) -> V3 {
    [x[0], x[1], x[2]]
}

fn start_or_error(
    r: Result<fid_solv::nlls::NllsResult, fid_solv::nlls::SolverError>,
    x0: Vec<f64>,
) -> Result<Vec<f64>, CertError> {
    use fid_solv::nlls::{SolverError, Stage};
    match r {
        Ok(r) => Ok(r.p),
        Err(SolverError::Numeric { error, .. }) => Err(CertError::Numeric(error)),
        Err(SolverError::NonFinite { stage, index, .. }) => {
            let op = match stage {
                Stage::Start => "fit.mz_sph.start.start",
                Stage::Residual => "fit.mz_sph.start.residual",
                Stage::Jacobian => "fit.mz_sph.start.jacobian",
                Stage::Cost => "fit.mz_sph.start.cost",
                Stage::Step => "fit.mz_sph.start.step",
            };
            Err(CertError::Numeric(fid_num::NumError::Infinite { op, index }))
        }
        Err(_) => Ok(x0),
    }
}

struct SetSystem<'a> {
    prob: &'a MzSphereProblem<'a>,
    set: &'a [RowLabel],
}

impl fid_solv::nlls::NllsProblem for SetSystem<'_> {
    fn n_params(&self) -> usize {
        5
    }

    fn n_resid(&self) -> usize {
        self.set.len()
    }

    fn eval(&self, p: &[f64], r: &mut [f64], j: &mut [f64]) -> Result<(), fid_num::NumError> {
        let dom = |detail| fid_num::NumError::Domain { op: "fit.mz_sph.start", detail };
        let x = MzSphereProblem::check_p(p).map_err(|_| dom("params"))?;
        for (k, l) in self.set.iter().enumerate() {
            let (rho, g) = self.prob.dist_grad(l.point as usize, centre(x)).map_err(|_| dom("distance"))?;
            let rv = if l.side == 0 { rho - x[3] } else { x[4] - rho };
            *r.get_mut(k).ok_or(dom("resid"))? = rv;
            let row = MzSphereProblem::row_grad(l.side, g);
            j.get_mut(k * 5..(k + 1) * 5).ok_or(dom("jac"))?.copy_from_slice(&row);
        }
        Ok(())
    }
}

impl ActiveSetProblem for MzSphereProblem<'_> {
    fn n_params(&self) -> usize {
        5
    }

    fn expected_active(&self) -> usize {
        5
    }

    fn row_labels(&self) -> Vec<RowLabel> {
        self.labels.clone()
    }

    fn is_linear(&self) -> bool {
        false
    }

    fn start_from_set(&self, set: &[RowLabel]) -> Result<Vec<f64>, CertError> {
        let x0 = self.start0.to_vec();
        let sys = SetSystem { prob: self, set };
        start_or_error(fid_solv::nlls::solve(&sys, &x0, &fid_solv::nlls::NllsConfig::default()), x0)
    }

    fn residuals_and_jacobian(&self, set: &[RowLabel], p: &[f64]) -> Result<(Vec<f64>, Mat), CertError> {
        let x = Self::check_p(p)?;
        let mut res = Vec::with_capacity(set.len());
        let mut rows = Vec::with_capacity(set.len());
        for &l in set {
            let (rho, g) = self.dist_grad(l.point as usize, centre(x))?;
            res.push(if l.side == 0 { rho - x[3] } else { x[4] - rho });
            rows.push(Self::row_grad(l.side, g).to_vec());
        }
        Ok((res, Mat::from_rows(&rows).map_err(num)?))
    }

    fn value(&self, p: &[f64]) -> Result<f64, CertError> {
        let x = Self::check_p(p)?;
        fid_num::check_finite("fit.mz_sph.value", x[3] - x[4]).map_err(num)
    }

    fn constraint_values(&self, p: &[f64]) -> Result<Vec<f64>, CertError> {
        let x = Self::check_p(p)?;
        let mut out = Vec::with_capacity(self.labels.len());
        for &l in &self.labels {
            out.push(self.g_val(l, x)?);
        }
        Ok(out)
    }

    fn objective_gradient(&self, _p: &[f64]) -> Result<Vec<f64>, CertError> {
        Ok(vec![0.0, 0.0, 0.0, 1.0, -1.0])
    }

    fn constraint_gradients(&self, set: &[RowLabel], p: &[f64]) -> Result<Mat, CertError> {
        Ok(self.residuals_and_jacobian(set, p)?.1)
    }

    fn residual_enclosure(&self, set: &[RowLabel], p: &[f64]) -> Result<Option<Vec<Interval>>, CertError> {
        let x = Self::check_p(p)?;
        let b = [ip(x[0])?, ip(x[1])?, ip(x[2])?, ip(x[3])?, ip(x[4])?];
        let mut out = Vec::with_capacity(set.len());
        for &l in set {
            out.push(self.g_iv(l, &b)?);
        }
        Ok(Some(out))
    }

    fn jacobian_enclosure(&self, set: &[RowLabel], b: &[Interval]) -> Result<Option<Vec<Interval>>, CertError> {
        let z = ip(0.0)?;
        let p1 = ip(1.0)?;
        let m1 = ip(-1.0)?;
        let mut out = Vec::with_capacity(set.len() * 5);
        for &l in set {
            let (_, g) = self.dist_grad_iv(l.point as usize, b)?;
            if l.side == 0 {
                out.extend_from_slice(&[g[0], g[1], g[2], m1, z]);
            } else {
                out.extend_from_slice(&[g[0].neg(), g[1].neg(), g[2].neg(), z, p1]);
            }
        }
        Ok(Some(out))
    }

    fn value_enclosure(&self, b: &[Interval]) -> Result<Option<Interval>, CertError> {
        if b.len() != 5 {
            return Err(CertError::Shape { field: "box", expected: 5, got: b.len() });
        }
        Ok(Some(b[3].sub(b[4])?))
    }

    fn data_scale(&self) -> Result<f64, CertError> {
        Ok(self.data_scale)
    }

    fn constraint_enclosure(&self, b: &[Interval]) -> Result<Option<Vec<Interval>>, CertError> {
        let mut out = Vec::with_capacity(self.labels.len());
        for &l in &self.labels {
            out.push(self.g_iv(l, b)?);
        }
        Ok(Some(out))
    }

    fn objective_gradient_enclosure(&self, _b: &[Interval]) -> Result<Option<Vec<Interval>>, CertError> {
        Ok(Some(vec![ip(0.0)?, ip(0.0)?, ip(0.0)?, ip(1.0)?, ip(-1.0)?]))
    }

    fn constraint_gradient_enclosure(
        &self,
        set: &[RowLabel],
        b: &[Interval],
    ) -> Result<Option<Vec<Interval>>, CertError> {
        self.jacobian_enclosure(set, b)
    }
}

impl LinearisableProblem for MzSphereProblem<'_> {
    fn scales(&self) -> Vec<f64> {
        let (c, r) = (self.len_scale, R_SCALE * self.len_scale);
        vec![c, c, c, r, r]
    }

    fn local_problem(&self, p: &[f64]) -> Result<(ConicProblem, f64), CertError> {
        let x = Self::check_p(p)?;
        let m = self.labels.len();
        let mut cols: [Vec<f64>; 5] = core::array::from_fn(|_| Vec::with_capacity(m));
        let mut rhs = Vec::with_capacity(m);
        for &i in &self.idx {
            let (rho, g) = self.dist_grad(i as usize, centre(x))?;
            // side 0: rho - r_outer <= 0
            let r0 = Self::row_grad(0, g);
            for j in 0..5 {
                cols[j].push(r0[j]);
            }
            rhs.push(x[3] - rho);
            // side 1: r_inner - rho <= 0
            let r1 = Self::row_grad(1, g);
            for j in 0..5 {
                cols[j].push(r1[j]);
            }
            rhs.push(rho - x[4]);
        }
        let mut colptr = Vec::with_capacity(6);
        let mut rowval = Vec::with_capacity(m * 4);
        let mut nzval = Vec::with_capacity(m * 4);
        colptr.push(0);
        for col in &cols {
            for (r, &val) in col.iter().enumerate() {
                if val != 0.0 {
                    rowval.push(r);
                    nzval.push(val);
                }
            }
            colptr.push(rowval.len());
        }
        let a = Csc::new(m, 5, colptr, rowval, nzval);
        let q = self.objective_gradient(p)?;
        let prob =
            ConicProblemBuilder::new(q, a, rhs, vec![Cone::Nonneg(m)]).build().map_err(|_| cb("local problem"))?;
        Ok((prob, x[3] - x[4]))
    }

    fn objective(&self, p: &[f64]) -> Result<f64, CertError> {
        let x = Self::check_p(p)?;
        let mut viol = 0.0_f64;
        for &l in &self.labels {
            viol = total_max(viol, self.g_val(l, x)?).map_err(num)?;
        }
        fid_num::check_finite("fit.mz_sph.merit", (x[3] - x[4]) + PENALTY * viol).map_err(num)
    }
}
