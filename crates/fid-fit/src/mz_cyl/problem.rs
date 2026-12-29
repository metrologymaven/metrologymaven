//! The minimum-zone cylinder problem handed to `fid_solv::seq` and certified by `fid_solv::cert`
//! (module documentation of [`super`], rule 3).
//!
//! Parameters `(a, b, u, v, c, e)`, all in units of the form scale `k`, about a frame
//! `(P0, A, E1, E2, R0)` in the centred, scaled coordinates of `contract::Centred`. The axis has
//! direction `D = A + k a E1 + k b E2` and passes through `P0 + k u E1 + k v E2`. With `rho_i` the
//! distance of point `i` from it and `h_i = (rho_i - R0) / k`, the rows are `h_i - c <= 0` (side
//! 0, the outer cylinder) and `e - h_i <= 0` (side 1, the inner one), and the objective is
//! `c - e`, the zone width over `k`.
//!
//! With `w = q_i - P`, `t = (w . D) / |D|^2`, `g1 = (w - t D) . E1 / rho` and `g2` likewise, the
//! gradient of `h_i` in `(a, b, u, v)` is `[-t g1, -t g2, -g1, -g2]`: `k` cancels, so the rows are
//! of order one whatever the size of the form deviation.
//!
//! The problem holds some of the points only (`idx`); its row labels are indices into all of them.

// Indexed loops over the parameter columns mirror the formulas term by term.
#![allow(clippy::needless_range_loop)]

use fid_num::f::{total_max, total_min};
use fid_num::la::Mat;
use fid_num::red;
use fid_solv::cert::recomp::{ActiveSetProblem, Interval};
use fid_solv::cert::{CertError, RowLabel};
use fid_solv::conic::{Cone, ConicProblem, ConicProblemBuilder, Csc};
use fid_solv::seq::LinearisableProblem;

use crate::contract::V3;

/// Parameters.
pub(crate) const NP: usize = 6;

/// Step-bound scale of `c` and `e`: large, so they can absorb any violation whatever the trust
/// radius and the linear programme is always feasible.
pub const BOUND_SCALE: f64 = 1_048_576.0;

/// Exact-penalty factor of the merit, above the multiplier sum of 2.
pub const PENALTY: f64 = 4.0;

fn cb(reason: &'static str) -> CertError {
    CertError::Callback { reason }
}

fn num(e: fid_num::NumError) -> CertError {
    CertError::Numeric(e)
}

fn ip(x: f64) -> Result<Interval, CertError> {
    Interval::point(x)
}

/// An axis and a radius in centred, scaled coordinates; `(a, e1, e2)` is orthonormal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Frame {
    pub p0: V3,
    pub a: V3,
    pub e1: V3,
    pub e2: V3,
    pub r0: f64,
}

/// Distance of `q` from the axis through `p` along `d` (any length), and the point's `t`.
fn distance(q: V3, p: V3, d: V3) -> Result<(f64, f64, V3), CertError> {
    let w = [q[0] - p[0], q[1] - p[1], q[2] - p[2]];
    let t = red::dot(&w, &d).map_err(num)? / red::dot(&d, &d).map_err(num)?;
    let perp = [w[0] - t * d[0], w[1] - t * d[1], w[2] - t * d[2]];
    Ok((red::norm2(&perp).map_err(num)?, t, perp))
}

/// `rho` of every point of `q` about the axis.
pub(crate) fn distances(q: &[f64], p: V3, d: V3) -> Result<Vec<f64>, CertError> {
    let mut out = Vec::new();
    out.try_reserve_exact(q.len() / 3).map_err(|_| cb("allocation_failed"))?;
    for x in q.as_chunks::<3>().0 {
        out.push(distance([x[0], x[1], x[2]], p, d)?.0);
    }
    Ok(out)
}

#[derive(Debug, Clone)]
pub(crate) struct MzCyl<'a> {
    /// Every point.
    pub q: &'a [f64],
    /// The points of this problem, ascending.
    pub idx: Vec<u32>,
    pub fr: Frame,
    /// Form scale, a power of two.
    pub k: f64,
    /// KKT data scale.
    pub data_scale: f64,
}

impl MzCyl<'_> {
    fn point(&self, i: u32) -> Result<V3, CertError> {
        let i = i as usize;
        let s = self.q.get(3 * i..3 * i + 3).ok_or(cb("point index"))?;
        Ok([s[0], s[1], s[2]])
    }

    fn check_p(p: &[f64]) -> Result<[f64; NP], CertError> {
        p.try_into().map_err(|_| CertError::Shape { field: "p", expected: NP, got: p.len() })
    }

    /// The axis of `p`: a point on it and its direction (not a unit vector).
    pub(crate) fn axis(&self, p: &[f64]) -> Result<(V3, V3), CertError> {
        let x = Self::check_p(p)?;
        let mut d = [0.0; 3];
        let mut pp = [0.0; 3];
        for j in 0..3 {
            d[j] = self.fr.a[j] + self.k * (x[0] * self.fr.e1[j] + x[1] * self.fr.e2[j]);
            pp[j] = self.fr.p0[j] + self.k * (x[2] * self.fr.e1[j] + x[3] * self.fr.e2[j]);
        }
        Ok((pp, d))
    }

    /// `h_i` and its gradient in `(a, b, u, v)`.
    fn h_grad(&self, i: u32, p: V3, d: V3) -> Result<(f64, [f64; 4]), CertError> {
        let (rho, t, perp) = distance(self.point(i)?, p, d)?;
        if rho.is_nan() || rho <= 0.0 {
            return Err(cb("point on the axis"));
        }
        let g1 = red::dot(&perp, &self.fr.e1).map_err(num)? / rho;
        let g2 = red::dot(&perp, &self.fr.e2).map_err(num)? / rho;
        Ok(((rho - self.fr.r0) / self.k, [-(t * g1), -(t * g2), -g1, -g2]))
    }

    fn row(side: u8, g: [f64; 4]) -> [f64; NP] {
        if side == 0 {
            [g[0], g[1], g[2], g[3], -1.0, 0.0]
        } else {
            [-g[0], -g[1], -g[2], -g[3], 0.0, 1.0]
        }
    }

    fn value_of(side: u8, h: f64, x: &[f64; NP]) -> f64 {
        if side == 0 {
            h - x[4]
        } else {
            x[5] - h
        }
    }

    fn h_grad_iv(&self, i: u32, b: &[Interval]) -> Result<(Interval, [Interval; 4]), CertError> {
        let [a, bb, u, v, _, _] = b else {
            return Err(CertError::Shape { field: "box", expected: NP, got: b.len() });
        };
        let z = ip(0.0)?;
        let k = ip(self.k)?;
        let q = self.point(i)?;
        let mut d = [z; 3];
        let mut w = [z; 3];
        for j in 0..3 {
            let (e1, e2) = (ip(self.fr.e1[j])?, ip(self.fr.e2[j])?);
            d[j] = ip(self.fr.a[j])?.add(k.mul(a.mul(e1)?.add(bb.mul(e2)?)?)?)?;
            let pj = ip(self.fr.p0[j])?.add(k.mul(u.mul(e1)?.add(v.mul(e2)?)?)?)?;
            w[j] = ip(q[j])?.sub(pj)?;
        }
        let dot = |x: &[Interval; 3], y: &[Interval; 3]| -> Result<Interval, CertError> {
            x[0].mul(y[0])?.add(x[1].mul(y[1])?)?.add(x[2].mul(y[2])?)
        };
        let dd = d[0].sqr()?.add(d[1].sqr()?)?.add(d[2].sqr()?)?;
        let t = dot(&w, &d)?.div(dd)?;
        // rho = |w x D| / |D|: no subtraction of nearly equal terms.
        let c = [
            w[1].mul(d[2])?.sub(w[2].mul(d[1])?)?,
            w[2].mul(d[0])?.sub(w[0].mul(d[2])?)?,
            w[0].mul(d[1])?.sub(w[1].mul(d[0])?)?,
        ];
        let rho = c[0].sqr()?.add(c[1].sqr()?)?.add(c[2].sqr()?)?.div(dd)?.sqrt()?;
        let mut perp = [z; 3];
        for j in 0..3 {
            perp[j] = w[j].sub(t.mul(d[j])?)?;
        }
        let iv3 = |x: V3| -> Result<[Interval; 3], CertError> { Ok([ip(x[0])?, ip(x[1])?, ip(x[2])?]) };
        let g1 = dot(&perp, &iv3(self.fr.e1)?)?.div(rho)?;
        let g2 = dot(&perp, &iv3(self.fr.e2)?)?.div(rho)?;
        let h = rho.sub(ip(self.fr.r0)?)?.div(k)?;
        Ok((h, [t.mul(g1)?.neg(), t.mul(g2)?.neg(), g1.neg(), g2.neg()]))
    }

    /// `(a, b, u, v)` lifted onto this problem's points: `c` the largest and `e` the smallest `h`.
    pub(crate) fn lift(&self, x: [f64; 4]) -> Result<Vec<f64>, CertError> {
        let mut p = vec![x[0], x[1], x[2], x[3], 0.0, 0.0];
        let (pp, d) = self.axis(&p)?;
        let (mut hi, mut lo) = (f64::NEG_INFINITY, f64::INFINITY);
        for &i in &self.idx {
            let h = self.h_grad(i, pp, d)?.0;
            hi = total_max(hi, h).map_err(num)?;
            lo = total_min(lo, h).map_err(num)?;
        }
        p[4] = hi;
        p[5] = lo;
        Ok(p)
    }
}

/// The set's equations as a least-squares system for `start_from_set`.
struct SetSystem<'a, 'b> {
    prob: &'a MzCyl<'b>,
    set: &'a [RowLabel],
}

impl fid_solv::nlls::NllsProblem for SetSystem<'_, '_> {
    fn n_params(&self) -> usize {
        NP
    }

    fn n_resid(&self) -> usize {
        self.set.len()
    }

    fn eval(&self, p: &[f64], r: &mut [f64], j: &mut [f64]) -> Result<(), fid_num::NumError> {
        let dom = |detail| fid_num::NumError::Domain { op: "fit.mz_cyl.start", detail };
        let x = MzCyl::check_p(p).map_err(|_| dom("params"))?;
        let (pp, d) = self.prob.axis(p).map_err(|_| dom("axis"))?;
        for (i, l) in self.set.iter().enumerate() {
            let (h, g) = self.prob.h_grad(l.point, pp, d).map_err(|_| dom("distance"))?;
            *r.get_mut(i).ok_or(dom("resid"))? = MzCyl::value_of(l.side, h, &x);
            j.get_mut(i * NP..(i + 1) * NP).ok_or(dom("jac"))?.copy_from_slice(&MzCyl::row(l.side, g));
        }
        Ok(())
    }
}

impl ActiveSetProblem for MzCyl<'_> {
    fn n_params(&self) -> usize {
        NP
    }

    fn expected_active(&self) -> usize {
        NP
    }

    fn row_labels(&self) -> Vec<RowLabel> {
        self.idx.iter().flat_map(|&point| [0, 1].map(|side| RowLabel { point, side })).collect()
    }

    fn is_linear(&self) -> bool {
        false
    }

    /// Levenberg-Marquardt on the set's equations from the frame axis. It reads the set and the
    /// problem data only, never an iterate of the solver. Where it stops without converging, the
    /// frame axis is the start; a numeric error passes through.
    fn start_from_set(&self, set: &[RowLabel]) -> Result<Vec<f64>, CertError> {
        use fid_solv::nlls::{solve, NllsConfig, SolverError};
        let x0 = vec![0.0; NP];
        match solve(&SetSystem { prob: self, set }, &x0, &NllsConfig::default()) {
            Ok(r) => Ok(r.p),
            Err(SolverError::Numeric { error, .. }) => Err(CertError::Numeric(error)),
            Err(SolverError::NonFinite { index, .. }) => {
                Err(CertError::Numeric(fid_num::NumError::Infinite { op: "fit.mz_cyl.start", index }))
            }
            Err(_) => Ok(x0),
        }
    }

    fn residuals_and_jacobian(&self, set: &[RowLabel], p: &[f64]) -> Result<(Vec<f64>, Mat), CertError> {
        let x = Self::check_p(p)?;
        let (pp, d) = self.axis(p)?;
        let mut res = Vec::with_capacity(set.len());
        let mut rows = Vec::with_capacity(set.len());
        for l in set {
            let (h, g) = self.h_grad(l.point, pp, d)?;
            res.push(Self::value_of(l.side, h, &x));
            rows.push(Self::row(l.side, g).to_vec());
        }
        Ok((res, Mat::from_rows(&rows).map_err(num)?))
    }

    fn value(&self, p: &[f64]) -> Result<f64, CertError> {
        let x = Self::check_p(p)?;
        fid_num::check_finite("fit.mz_cyl.value", x[4] - x[5]).map_err(num)
    }

    fn constraint_values(&self, p: &[f64]) -> Result<Vec<f64>, CertError> {
        let x = Self::check_p(p)?;
        let (pp, d) = self.axis(p)?;
        let mut out = Vec::with_capacity(2 * self.idx.len());
        for &i in &self.idx {
            let h = self.h_grad(i, pp, d)?.0;
            out.extend([0, 1].map(|side| Self::value_of(side, h, &x)));
        }
        Ok(out)
    }

    fn objective_gradient(&self, _p: &[f64]) -> Result<Vec<f64>, CertError> {
        Ok(vec![0.0, 0.0, 0.0, 0.0, 1.0, -1.0])
    }

    fn constraint_gradients(&self, set: &[RowLabel], p: &[f64]) -> Result<Mat, CertError> {
        Ok(self.residuals_and_jacobian(set, p)?.1)
    }

    fn residual_enclosure(&self, set: &[RowLabel], p: &[f64]) -> Result<Option<Vec<Interval>>, CertError> {
        let mut b = Vec::with_capacity(p.len());
        for &x in p {
            b.push(ip(x)?);
        }
        let mut out = Vec::with_capacity(set.len());
        for l in set {
            let h = self.h_grad_iv(l.point, &b)?.0;
            out.push(if l.side == 0 { h.sub(b[4])? } else { b[5].sub(h)? });
        }
        Ok(Some(out))
    }

    fn jacobian_enclosure(&self, set: &[RowLabel], b: &[Interval]) -> Result<Option<Vec<Interval>>, CertError> {
        let (z, p1, m1) = (ip(0.0)?, ip(1.0)?, ip(-1.0)?);
        let mut out = Vec::with_capacity(set.len() * NP);
        for l in set {
            let g = self.h_grad_iv(l.point, b)?.1;
            if l.side == 0 {
                out.extend(g);
                out.extend([m1, z]);
            } else {
                out.extend(g.map(Interval::neg));
                out.extend([z, p1]);
            }
        }
        Ok(Some(out))
    }

    fn value_enclosure(&self, b: &[Interval]) -> Result<Option<Interval>, CertError> {
        match b {
            [_, _, _, _, c, e] => Ok(Some(c.sub(*e)?)),
            _ => Err(CertError::Shape { field: "box", expected: NP, got: b.len() }),
        }
    }

    fn data_scale(&self) -> Result<f64, CertError> {
        Ok(self.data_scale)
    }

    fn constraint_enclosure(&self, b: &[Interval]) -> Result<Option<Vec<Interval>>, CertError> {
        let mut out = Vec::with_capacity(2 * self.idx.len());
        for &i in &self.idx {
            let h = self.h_grad_iv(i, b)?.0;
            out.push(h.sub(b[4])?);
            out.push(b[5].sub(h)?);
        }
        Ok(Some(out))
    }

    fn objective_gradient_enclosure(&self, _b: &[Interval]) -> Result<Option<Vec<Interval>>, CertError> {
        let z = ip(0.0)?;
        Ok(Some(vec![z, z, z, z, ip(1.0)?, ip(-1.0)?]))
    }

    fn constraint_gradient_enclosure(
        &self,
        set: &[RowLabel],
        b: &[Interval],
    ) -> Result<Option<Vec<Interval>>, CertError> {
        self.jacobian_enclosure(set, b)
    }
}

impl LinearisableProblem for MzCyl<'_> {
    fn scales(&self) -> Vec<f64> {
        vec![1.0, 1.0, 1.0, 1.0, BOUND_SCALE, BOUND_SCALE]
    }

    /// Minimise `dc - de` subject to `grad g . dp <= -g` for every row.
    fn local_problem(&self, p: &[f64]) -> Result<(ConicProblem, f64), CertError> {
        let x = Self::check_p(p)?;
        let (pp, d) = self.axis(p)?;
        let m = 2 * self.idx.len();
        let mut cols: [Vec<f64>; NP] = core::array::from_fn(|_| Vec::with_capacity(m));
        let mut rhs = Vec::with_capacity(m);
        for &i in &self.idx {
            let (h, g) = self.h_grad(i, pp, d)?;
            for side in [0, 1] {
                for (col, v) in cols.iter_mut().zip(Self::row(side, g)) {
                    col.push(v);
                }
                rhs.push(-Self::value_of(side, h, &x));
            }
        }
        let mut colptr = Vec::with_capacity(NP + 1);
        let mut rowval = Vec::with_capacity(m * NP);
        let mut nzval = Vec::with_capacity(m * NP);
        colptr.push(0);
        for col in &cols {
            for (i, &v) in col.iter().enumerate() {
                if v != 0.0 {
                    rowval.push(i);
                    nzval.push(v);
                }
            }
            colptr.push(rowval.len());
        }
        let a = Csc::new(m, NP, colptr, rowval, nzval);
        let prob = ConicProblemBuilder::new(self.objective_gradient(p)?, a, rhs, vec![Cone::Nonneg(m)])
            .build()
            .map_err(|_| cb("local problem"))?;
        Ok((prob, x[4] - x[5]))
    }

    /// The merit `c - e + PENALTY * max(0, max g)`.
    fn objective(&self, p: &[f64]) -> Result<f64, CertError> {
        let mut viol = 0.0_f64;
        for g in self.constraint_values(p)? {
            viol = total_max(viol, g).map_err(num)?;
        }
        fid_num::check_finite("fit.mz_cyl.merit", self.value(p)? + PENALTY * viol).map_err(num)
    }
}
