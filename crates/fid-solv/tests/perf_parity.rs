//! End-to-end KNP-1 regression & bit-exactness suite for M5b (`fid-solv` small-LP dual simplex,
//! Revised Bareiss basis reduction, stack `SmallQr` + `cond_const`, outward-rounded `Interval`,
//! and streaming SHA-256 certificate digesting).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use fid_num::f::{sqrt, total_max};
use fid_num::la::Mat;
use fid_solv::cert::active::Thresholds;
use fid_solv::cert::ct::Certificate;
use fid_solv::cert::recomp::{ActiveSetProblem, Interval};
use fid_solv::cert::{certify, CertError, CertKind, RowLabel};
use fid_solv::conic::{solve_lp, Cone, ConicProblem, ConicProblemBuilder, Csc};
use fid_solv::seq::{solve as seq_solve, LinearisableProblem, SeqConfig};

/// 4-parameter linearisable minimax plane problem with a heavily tied OverCap active pool (> 256
/// 4-subsets) and rotated 53-bit coordinates, exercising `seq_lp` (including `warm_basis` and
/// `cached_box_free`), `basis::reduce` (6-limb inline Revised Bareiss), `SmallQr::cond`
/// (`cond_const::<4>`), `krawczyk_const_point_jac`, `Interval`, and streaming SHA-256.
struct TiedMinimaxPlane {
    u: Vec<f64>,
    v: Vec<f64>,
    w: Vec<f64>,
    k2: f64,
    data_scale: f64,
    a_csc: Csc,
    labels: Vec<RowLabel>,
}

impl TiedMinimaxPlane {
    fn new() -> Self {
        let mut s = 0x7137_4491_b5c0_fbcf_u64;
        let mut jitter = || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            ((s >> 11) as f64 / (1_u64 << 53) as f64 - 0.5) * 1e-12
        };
        let mut u = Vec::new();
        let mut v = Vec::new();
        let mut w = Vec::new();
        // 16 points on a 4x4 grid rotated by a non-dyadic angle so u, v have full 53-bit mantissas,
        // with 12 points coplanar on the top/bottom bounding planes to force OverCap (> 256 sets).
        let cos_t = 0.9238795325112867_f64;
        let sin_t = 0.3826834323650898_f64;
        for ix in 0..4_u32 {
            for iy in 0..4_u32 {
                let x = -0.75 + 0.5 * f64::from(ix);
                let y = -0.75 + 0.5 * f64::from(iy);
                let ui = cos_t * x - sin_t * y;
                let vi = sin_t * x + cos_t * y;
                let base_w = 0.02 * ui - 0.015 * vi;
                let dev = if (ix + iy) % 2 == 0 { 0.5 } else { -0.5 };
                let wi = base_w + dev + if ix == 1 && iy == 1 { -0.25 } else { jitter() };
                u.push(ui);
                v.push(vi);
                w.push(wi);
            }
        }
        let n = u.len();
        let k = 1.0 / 8192.0;
        let mut data_scale = 0.0_f64;
        for i in 0..n {
            data_scale = total_max(data_scale, u[i].abs()).unwrap();
            data_scale = total_max(data_scale, v[i].abs()).unwrap();
            data_scale = total_max(data_scale, w[i].abs()).unwrap();
        }
        let mut labels = Vec::with_capacity(2 * n);
        for i in 0..n as u32 {
            labels.push(RowLabel { point: i, side: 0 });
            labels.push(RowLabel { point: i, side: 1 });
        }
        let m = 2 * n;
        let mut colptr = vec![0];
        let mut rowval = Vec::new();
        let mut nzval = Vec::new();
        for col in 0..4 {
            for (r, l) in labels.iter().enumerate() {
                let i = l.point as usize;
                let val = match (l.side, col) {
                    (0, 0) => -u[i],
                    (0, 1) => -v[i],
                    (0, 2) => -1.0,
                    (0, _) => 0.0,
                    (_, 0) => u[i],
                    (_, 1) => v[i],
                    (_, 3) => 1.0,
                    _ => 0.0,
                };
                if val != 0.0 {
                    rowval.push(r);
                    nzval.push(val);
                }
            }
            colptr.push(rowval.len());
        }
        Self { u, v, w, k2: k * k, data_scale, a_csc: Csc::new(m, 4, colptr, rowval, nzval), labels }
    }

    fn g(&self, l: RowLabel, p: &[f64]) -> f64 {
        let i = l.point as usize;
        if l.side == 0 {
            ((self.w[i] - p[2]) - p[0] * self.u[i]) - p[1] * self.v[i]
        } else {
            ((p[3] + p[0] * self.u[i]) + p[1] * self.v[i]) - self.w[i]
        }
    }

    fn grad_row(&self, l: RowLabel) -> [f64; 4] {
        let i = l.point as usize;
        if l.side == 0 {
            [-self.u[i], -self.v[i], -1.0, 0.0]
        } else {
            [self.u[i], self.v[i], 0.0, 1.0]
        }
    }

    fn lift(&self, a: f64, b: f64) -> Vec<f64> {
        let mut hi = f64::NEG_INFINITY;
        let mut lo = f64::INFINITY;
        for i in 0..self.u.len() {
            let t = (self.w[i] - a * self.u[i]) - b * self.v[i];
            if t > hi {
                hi = t;
            }
            if t < lo {
                lo = t;
            }
        }
        vec![a, b, hi, lo]
    }
}

impl ActiveSetProblem for TiedMinimaxPlane {
    fn n_params(&self) -> usize {
        4
    }
    fn expected_active(&self) -> usize {
        4
    }
    fn row_labels(&self) -> Vec<RowLabel> {
        self.labels.clone()
    }
    fn is_linear(&self) -> bool {
        true
    }
    fn start_from_set(&self, _: &[RowLabel]) -> Result<Vec<f64>, CertError> {
        Err(CertError::Callback { reason: "linear" })
    }
    fn residuals_and_jacobian(&self, set: &[RowLabel], p: &[f64]) -> Result<(Vec<f64>, Mat), CertError> {
        let r = set.iter().map(|&l| self.g(l, p)).collect();
        let rows: Vec<[f64; 4]> = set.iter().map(|&l| self.grad_row(l)).collect();
        Ok((r, Mat::from_rows(&rows)?))
    }
    fn value(&self, p: &[f64]) -> Result<f64, CertError> {
        let s = sqrt(1.0 + self.k2 * (p[0] * p[0] + p[1] * p[1]))?;
        Ok((p[2] - p[3]) / s)
    }
    fn constraint_values(&self, p: &[f64]) -> Result<Vec<f64>, CertError> {
        Ok(self.labels.iter().map(|&l| self.g(l, p)).collect())
    }
    fn objective_gradient(&self, p: &[f64]) -> Result<Vec<f64>, CertError> {
        let r2 = p[0] * p[0] + p[1] * p[1];
        let s2 = 1.0 + self.k2 * r2;
        let s = sqrt(s2)?;
        let factor = -(p[2] - p[3]) * self.k2 / (s * s2);
        Ok(vec![factor * p[0], factor * p[1], 1.0 / s, -1.0 / s])
    }
    fn constraint_gradients(&self, set: &[RowLabel], _: &[f64]) -> Result<Mat, CertError> {
        let rows: Vec<[f64; 4]> = set.iter().map(|&l| self.grad_row(l)).collect();
        Ok(Mat::from_rows(&rows)?)
    }
    fn value_enclosure(&self, b: &[Interval]) -> Result<Option<Interval>, CertError> {
        let r2 = b[0].sqr()?.add(b[1].sqr()?)?;
        let s = Interval::point(1.0)?.add(Interval::point(self.k2)?.mul(r2)?)?.sqrt()?;
        Ok(Some(b[2].sub(b[3])?.div(s)?))
    }
    fn data_scale(&self) -> Result<f64, CertError> {
        Ok(self.data_scale)
    }
    fn constraint_enclosure(&self, b: &[Interval]) -> Result<Option<Vec<Interval>>, CertError> {
        let mut out = Vec::with_capacity(self.labels.len());
        for &l in &self.labels {
            let i = l.point as usize;
            let iv = if l.side == 0 {
                Interval::point(self.w[i])?
                    .sub(b[2])?
                    .sub(b[0].mul(Interval::point(self.u[i])?)?)?
                    .sub(b[1].mul(Interval::point(self.v[i])?)?)?
            } else {
                b[3].add(b[0].mul(Interval::point(self.u[i])?)?)?
                    .add(b[1].mul(Interval::point(self.v[i])?)?)?
                    .sub(Interval::point(self.w[i])?)?
            };
            out.push(iv);
        }
        Ok(Some(out))
    }
    fn objective_gradient_enclosure(&self, b: &[Interval]) -> Result<Option<Vec<Interval>>, CertError> {
        let k2 = Interval::point(self.k2)?;
        let r2 = b[0].sqr()?.add(b[1].sqr()?)?;
        let s2 = Interval::point(1.0)?.add(k2.mul(r2)?)?;
        let s = s2.sqrt()?;
        let factor = b[2].sub(b[3])?.mul(k2)?.div(s.mul(s2)?)?.neg();
        let inv_s = Interval::point(1.0)?.div(s)?;
        Ok(Some(vec![factor.mul(b[0])?, factor.mul(b[1])?, inv_s, inv_s.neg()]))
    }
    fn constraint_gradient_enclosure(
        &self,
        set: &[RowLabel],
        _: &[Interval],
    ) -> Result<Option<Vec<Interval>>, CertError> {
        let mut out = Vec::with_capacity(set.len() * 4);
        for &l in set {
            for v in self.grad_row(l) {
                out.push(Interval::point(v)?);
            }
        }
        Ok(Some(out))
    }
}

impl LinearisableProblem for TiedMinimaxPlane {
    fn scales(&self) -> Vec<f64> {
        vec![1.0; 4]
    }
    fn objective(&self, p: &[f64]) -> Result<f64, CertError> {
        let mut viol = 0.0_f64;
        for &l in &self.labels {
            viol = total_max(viol, self.g(l, p))?;
        }
        Ok(self.value(p)? + 4.0 * viol)
    }
    fn local_problem(&self, p: &[f64]) -> Result<(ConicProblem, f64), CertError> {
        let q = self.objective_gradient(p)?;
        let m0 = self.value(p)?;
        let b: Vec<f64> = self.labels.iter().map(|&l| -self.g(l, p)).collect();
        let prob = ConicProblemBuilder::new(q, self.a_csc.clone(), b, vec![Cone::Nonneg(self.labels.len())])
            .build()
            .map_err(|_| CertError::Callback { reason: "conic" })?;
        Ok((prob, m0))
    }
}

#[test]
fn seq_solve_and_overcap_certification_match_clarabel_bit_for_bit() {
    let prob = TiedMinimaxPlane::new();
    let mut cfg = SeqConfig::new(CertKind::Tangential);
    cfg.cert.thresholds = Thresholds { slack_rel: 1e-6, mult_rel: 1e-6 };

    // Two distinct starting points (interior and tilted box-active) must certify bit-identically.
    let s0 = prob.lift(0.0, 0.0);
    let s1 = prob.lift(0.85, -0.45);
    let out0 = seq_solve(&prob, &s0, &cfg).expect("start 0 must certify");
    let out1 = seq_solve(&prob, &s1, &cfg).expect("start 1 must certify");

    assert_eq!(out0.certified.value().to_bits(), out1.certified.value().to_bits());
    assert_eq!(out0.certified.params(), out1.certified.params());
    assert_eq!(out0.certified.certificate().digest(), out1.certified.certificate().digest());

    // Independently solve the final local LP via Clarabel and certify: must match bit-for-bit.
    let (local_opt, _) = prob.local_problem(out0.certified.params()).unwrap();
    let clarabel_sol = solve_lp(&local_opt).expect("Clarabel reference LP must solve");
    let clarabel_cert = certify(&prob, &local_opt, &clarabel_sol, CertKind::Tangential, &cfg.cert)
        .expect("Clarabel certification must succeed");

    assert_eq!(out0.certified.value().to_bits(), clarabel_cert.value().to_bits());
    assert_eq!(out0.certified.params(), clarabel_cert.params());
    assert_eq!(out0.certified.certificate().digest(), clarabel_cert.certificate().digest());
    assert_eq!(
        out0.certified.certificate().to_canonical_json().unwrap(),
        clarabel_cert.certificate().to_canonical_json().unwrap()
    );

    // Canonical JSON round-trip and local_optimum_only flag idempotence + exact digest.
    let mut cert = out0.certified.into_certificate();
    let json = cert.to_canonical_json().unwrap();
    let parsed = Certificate::parse(&json).unwrap();
    assert_eq!(parsed, cert);

    cert.set_local_optimum_only().unwrap();
    let d_once = *cert.digest();
    cert.set_local_optimum_only().unwrap();
    assert_eq!(*cert.digest(), d_once);
    assert!(cert.flags().local_optimum_only);
    let json_flagged = cert.to_canonical_json().unwrap();
    assert_eq!(Certificate::parse(&json_flagged).unwrap(), cert);
}

#[test]
fn public_interval_outward_rounding_soundness_and_fail_closed_edges() {
    let pt = |x: f64| Interval::point(x).unwrap();

    // Non-finite inputs fail closed.
    assert!(Interval::point(f64::NAN).is_err());
    assert!(Interval::point(f64::INFINITY).is_err());
    assert!(Interval::point(f64::NEG_INFINITY).is_err());
    assert!(Interval::new(1.0, 0.0).is_err());
    assert!(Interval::new(f64::NEG_INFINITY, 0.0).is_err());
    assert!(Interval::new(0.0, f64::INFINITY).is_err());

    // Signed zero and subnormal outward enclosures strictly bracket exact real results.
    for &z in &[0.0_f64, -0.0] {
        let sum = pt(z).add(pt(z)).unwrap();
        assert!(sum.lo() < 0.0 && sum.hi() > 0.0);
        let prod = pt(z).mul(Interval::new(-3.0, 5.0).unwrap()).unwrap();
        assert!(prod.lo() < 0.0 && prod.hi() > 0.0);
    }
    let tiny = pt(f64::from_bits(1));
    let tiny_sq = tiny.mul(tiny).unwrap();
    assert!(tiny_sq.lo() <= 0.0 && tiny_sq.hi() >= f64::from_bits(1));
    assert!(tiny.sqr().unwrap().lo() == 0.0);

    // Overflow fails closed on add, sub, mul, div, sqr.
    let big = pt(f64::MAX);
    assert!(big.add(big).is_err());
    assert!(big.sub(big.neg()).is_err());
    assert!(big.mul(pt(2.0)).is_err());
    assert!(big.div(pt(0.5)).is_err());
    assert!(big.sqr().is_err());
    assert!(pt(1.0).div(Interval::new(-1e-300, 1e-300).unwrap()).is_err());
    assert!(pt(1.0).div(pt(0.0)).is_err());
    assert!(pt(1.0).div(pt(-0.0)).is_err());
    assert!(Interval::new(-f64::from_bits(1), 1.0).unwrap().sqrt().is_err());

    // Tight real enclosure on non-dyadic arithmetic.
    let third = pt(1.0).div(pt(3.0)).unwrap();
    assert!(third.lo() < 1.0 / 3.0 && 1.0 / 3.0 < third.hi());
    let back = third.mul(pt(3.0)).unwrap();
    assert!(back.contains(1.0));
    let root2 = pt(2.0).sqrt().unwrap();
    assert!(root2.sqr().unwrap().contains(2.0));
}

/// Generic linearisable LP `min q^T x s.t. A x <= b` for testing public [`fid_solv::seq::solve`]
/// across multi-scale, infeasible, box-constrained, and outer-region edge cases.
struct GenericLinearLp {
    q: Vec<f64>,
    rows: Vec<Vec<f64>>,
    rhs: Vec<f64>,
    scales: Vec<f64>,
    data_scale: f64,
    penalty: f64,
    region: Option<Vec<(f64, f64)>>,
    a_csc: Csc,
    labels: Vec<RowLabel>,
}

impl GenericLinearLp {
    fn new(
        q: Vec<f64>,
        rows: Vec<Vec<f64>>,
        rhs: Vec<f64>,
        scales: Vec<f64>,
        data_scale: f64,
        region: Option<Vec<(f64, f64)>>,
    ) -> Self {
        let n = q.len();
        let m = rows.len();
        let labels: Vec<RowLabel> = (0..m as u32).map(|i| RowLabel { point: i, side: 0 }).collect();
        let mut colptr = vec![0];
        let mut rowval = Vec::new();
        let mut nzval = Vec::new();
        for j in 0..n {
            for (r, row) in rows.iter().enumerate() {
                if row[j] != 0.0 {
                    rowval.push(r);
                    nzval.push(row[j]);
                }
            }
            colptr.push(rowval.len());
        }
        let mut q_sum = 0.0_f64;
        for &qj in &q {
            q_sum += qj.abs();
        }
        let penalty = if q_sum > 0.0 { 10.0 * q_sum } else { 10.0 };
        Self { q, rows, rhs, scales, data_scale, penalty, region, a_csc: Csc::new(m, n, colptr, rowval, nzval), labels }
    }

    fn row_eval(&self, r: usize, p: &[f64]) -> f64 {
        let mut s = -self.rhs[r];
        for (&a, &x) in self.rows[r].iter().zip(p) {
            s += a * x;
        }
        s
    }
}

impl ActiveSetProblem for GenericLinearLp {
    fn n_params(&self) -> usize {
        self.q.len()
    }
    fn expected_active(&self) -> usize {
        self.q.len()
    }
    fn row_labels(&self) -> Vec<RowLabel> {
        self.labels.clone()
    }
    fn is_linear(&self) -> bool {
        true
    }
    fn start_from_set(&self, _: &[RowLabel]) -> Result<Vec<f64>, CertError> {
        Err(CertError::Callback { reason: "linear" })
    }
    fn residuals_and_jacobian(&self, set: &[RowLabel], p: &[f64]) -> Result<(Vec<f64>, Mat), CertError> {
        let mut res = Vec::with_capacity(set.len());
        let mut flat = Vec::with_capacity(set.len() * self.q.len());
        for &l in set {
            let r = l.point as usize;
            res.push(self.row_eval(r, p));
            flat.extend_from_slice(&self.rows[r]);
        }
        Ok((res, Mat::new(set.len(), self.q.len(), flat)?))
    }
    fn value(&self, p: &[f64]) -> Result<f64, CertError> {
        let mut v = 0.0;
        for (&qj, &pj) in self.q.iter().zip(p) {
            v += qj * pj;
        }
        Ok(v)
    }
    fn constraint_values(&self, p: &[f64]) -> Result<Vec<f64>, CertError> {
        Ok((0..self.rows.len()).map(|r| self.row_eval(r, p)).collect())
    }
    fn objective_gradient(&self, _: &[f64]) -> Result<Vec<f64>, CertError> {
        Ok(self.q.clone())
    }
    fn constraint_gradients(&self, set: &[RowLabel], _: &[f64]) -> Result<Mat, CertError> {
        let mut flat = Vec::with_capacity(set.len() * self.q.len());
        for &l in set {
            flat.extend_from_slice(&self.rows[l.point as usize]);
        }
        Ok(Mat::new(set.len(), self.q.len(), flat)?)
    }
    fn value_enclosure(&self, b: &[Interval]) -> Result<Option<Interval>, CertError> {
        let mut acc = Interval::point(0.0)?;
        for (&qj, &bj) in self.q.iter().zip(b) {
            acc = acc.add(Interval::point(qj)?.mul(bj)?)?;
        }
        Ok(Some(acc))
    }
    fn data_scale(&self) -> Result<f64, CertError> {
        Ok(self.data_scale)
    }
    fn constraint_enclosure(&self, b: &[Interval]) -> Result<Option<Vec<Interval>>, CertError> {
        let mut out = Vec::with_capacity(self.rows.len());
        for r in 0..self.rows.len() {
            let mut acc = Interval::point(-self.rhs[r])?;
            for (&a, &bj) in self.rows[r].iter().zip(b) {
                if a != 0.0 {
                    acc = acc.add(Interval::point(a)?.mul(bj)?)?;
                }
            }
            out.push(acc);
        }
        Ok(Some(out))
    }
    fn objective_gradient_enclosure(&self, _: &[Interval]) -> Result<Option<Vec<Interval>>, CertError> {
        let mut out = Vec::with_capacity(self.q.len());
        for &qj in &self.q {
            out.push(Interval::point(qj)?);
        }
        Ok(Some(out))
    }
    fn constraint_gradient_enclosure(
        &self,
        set: &[RowLabel],
        _: &[Interval],
    ) -> Result<Option<Vec<Interval>>, CertError> {
        let mut out = Vec::with_capacity(set.len() * self.q.len());
        for &l in set {
            for &a in &self.rows[l.point as usize] {
                out.push(Interval::point(a)?);
            }
        }
        Ok(Some(out))
    }
}

impl LinearisableProblem for GenericLinearLp {
    fn scales(&self) -> Vec<f64> {
        self.scales.clone()
    }
    fn objective(&self, p: &[f64]) -> Result<f64, CertError> {
        let mut viol = 0.0_f64;
        for r in 0..self.rows.len() {
            viol = total_max(viol, self.row_eval(r, p))?;
        }
        Ok(self.value(p)? + self.penalty * viol)
    }
    fn local_problem(&self, p: &[f64]) -> Result<(ConicProblem, f64), CertError> {
        let m0 = self.value(p)?;
        let b: Vec<f64> = (0..self.rows.len()).map(|r| -self.row_eval(r, p)).collect();
        let prob = ConicProblemBuilder::new(self.q.clone(), self.a_csc.clone(), b, vec![Cone::Nonneg(self.rows.len())])
            .build()
            .map_err(|_| CertError::Callback { reason: "conic" })?;
        Ok((prob, m0))
    }
    fn outer_region(&self) -> Option<Vec<(f64, f64)>> {
        self.region.clone()
    }
}

#[test]
fn seq_solve_wave1_multiscale_infeasible_and_box_escape_regressions() {
    use fid_solv::seq::SeqCause;

    // 1. Repro A5f-4: inactive big*x1 <= 2*big + active x0,x1 <= 1e-7 -> certifies Ok(-2e-7).
    // Tests both direct seq_lp (`1e5`, `1e6`) and Ruiz fallback (`1e7`).
    for &big in &[1e5_f64, 1e6, 1e7] {
        let prob = GenericLinearLp::new(
            vec![-1.0, -1.0],
            vec![vec![0.0, big], vec![1.0, 0.0], vec![0.0, 1.0], vec![-1.0, 0.0], vec![0.0, -1.0]],
            vec![2.0 * big, 1e-7, 1e-7, 1.0, 1.0],
            vec![1e-6, 1e-6],
            1.0,
            None,
        );
        let cfg = SeqConfig::new(CertKind::Tangential);
        let res = seq_solve(&prob, &[0.0, 0.0], &cfg);
        assert!(res.is_ok(), "A5f-4 big={big:e} must certify Ok(-2e-7), got {:?}", res.err());
        let out = res.unwrap();
        assert!((out.certified.value() + 2e-7).abs() <= 1e-16, "A5f-4 big={big:e}: val={:e}", out.certified.value());
        assert!((out.certified.params()[0] - 1e-7).abs() <= 1e-16);
        assert!((out.certified.params()[1] - 1e-7).abs() <= 1e-16);
    }

    // 2. Repro A5f-2: big*x1 <= big, x0 <= -1, -x0 <= -1 -> Err(SubproblemInfeasible).
    for &big in &[1e4_f64, 1e6, 1e13, 1e15] {
        let prob = GenericLinearLp::new(
            vec![1.0, 0.0],
            vec![vec![0.0, big], vec![1.0, 0.0], vec![-1.0, 0.0]],
            vec![big, -1.0, -1.0],
            vec![2.0, 2.0],
            big,
            None,
        );
        let cfg = SeqConfig::new(CertKind::Tangential);
        let err = seq_solve(&prob, &[0.0, 0.0], &cfg).expect_err("A5f-2 strictly infeasible LP must fail");
        assert_eq!(
            err.cause,
            SeqCause::SubproblemInfeasible,
            "A5f-2 big={big:e}: expected SubproblemInfeasible, got {err}"
        );
    }

    // 3. Repro A5f-3c: -big*x0 <= -100*big (x0 >= 100) in step box [-1, 1] -> Err(SubproblemInfeasible),
    // never escaping the trust-region step box.
    for &big in &[1e5_f64, 1e12] {
        let prob = GenericLinearLp::new(vec![1.0], vec![vec![-big]], vec![-100.0 * big], vec![1.0], 100.0 * big, None);
        let cfg = SeqConfig::new(CertKind::Tangential);
        let err = seq_solve(&prob, &[0.0], &cfg).expect_err("A5f-3c box-infeasible LP must fail");
        assert_eq!(
            err.cause,
            SeqCause::SubproblemInfeasible,
            "A5f-3c big={big:e}: expected SubproblemInfeasible, got {err}"
        );
    }

    // 4. Repro A5f-3b: -1e15*x0 <= -1e17 with outer_region = [-1, 1] -> Err(SubproblemInfeasible).
    let prob_3b =
        GenericLinearLp::new(vec![1.0], vec![vec![-1e15]], vec![-1e17], vec![1.0], 1e17, Some(vec![(-1.0, 1.0)]));
    let cfg = SeqConfig::new(CertKind::Tangential);
    let err_3b = seq_solve(&prob_3b, &[0.0], &cfg).expect_err("A5f-3b outer-region infeasible LP must fail");
    assert_eq!(err_3b.cause, SeqCause::SubproblemInfeasible, "A5f-3b: expected SubproblemInfeasible, got {err_3b}");
}

#[test]
fn seq_solve_wave2_asymmetric_outer_region_infeasible_regressions() {
    use fid_solv::seq::SeqCause;

    // Asymmetric outer_region = [(0.0, +inf)] with x_0 <= -v must reject infeasible subproblems
    // on iteration 0 under both default SeqConfig and radius_min = 1e-3 (never escaping lower=0.0
    // due to large upper = radius * scale).
    let iter0_cases = [(1e6_f64, 1e-7_f64), (1e8_f64, 1e-5_f64), (1e10_f64, 1e-6_f64), (1.0_f64, 1e-7_f64)];
    let default_cfg = SeqConfig::new(CertKind::Tangential);
    let mut rmin_cfg = SeqConfig::new(CertKind::Tangential);
    rmin_cfg.radius_min = 1e-3;

    for &(sc, v) in &iter0_cases {
        let prob = GenericLinearLp::new(
            vec![-1.0],
            vec![vec![1.0]],
            vec![-v],
            vec![sc],
            1.0,
            Some(vec![(0.0, f64::INFINITY)]),
        );
        for (label, cfg) in [("default", &default_cfg), ("radius_min=1e-3", &rmin_cfg)] {
            let err = seq_solve(&prob, &[0.0], cfg).expect_err("asymmetric outer_region infeasible LP must fail");
            assert_eq!(
                err.cause,
                SeqCause::SubproblemInfeasible,
                "sc={sc:e}, v={v:e} ({label}): expected SubproblemInfeasible, got {err}"
            );
            assert_eq!(err.iterations, 0, "sc={sc:e}, v={v:e} ({label}): expected 0 iterations, got {err}");
        }
    }

    // Unit-scale sub-Clarabel-tolerance violation (sc = 1.0, v = 1e-13): seq_lp itself rejects
    // (covered in seq_lp::tests) and delegates to Clarabel; seq::solve must never certify Ok.
    let unit_tiny = GenericLinearLp::new(
        vec![-1.0],
        vec![vec![1.0]],
        vec![-1e-13],
        vec![1.0],
        1.0,
        Some(vec![(0.0, f64::INFINITY)]),
    );
    for (label, cfg) in [("default", &default_cfg), ("radius_min=1e-3", &rmin_cfg)] {
        let err = seq_solve(&unit_tiny, &[0.0], cfg).expect_err("unit-scale infeasible LP must fail closed");
        assert!(
            matches!(
                err.cause,
                SeqCause::SubproblemInfeasible | SeqCause::OutsideOuterRegion | SeqCause::StepBoundCollapsed
            ),
            "unit-scale 1e-13 ({label}): unexpected cause {err}"
        );
    }

    // Shifted non-zero boundary outer_region = [(1.0, +inf)] starting at p = [1.0] with
    // x_0 <= 1.0 - 1e-5 and scale = 1e8.
    let shifted = GenericLinearLp::new(
        vec![-1.0],
        vec![vec![1.0]],
        vec![1.0 - 1e-5],
        vec![1e8],
        1.0,
        Some(vec![(1.0, f64::INFINITY)]),
    );
    for (label, cfg) in [("default", &default_cfg), ("radius_min=1e-3", &rmin_cfg)] {
        let err =
            seq_solve(&shifted, &[1.0], cfg).expect_err("shifted asymmetric outer_region infeasible LP must fail");
        assert_eq!(
            err.cause,
            SeqCause::SubproblemInfeasible,
            "shifted ({label}): expected SubproblemInfeasible, got {err}"
        );
        assert_eq!(err.iterations, 0, "shifted ({label}): expected 0 iterations, got {err}");
    }
}

#[test]
fn seq_solve_wave3_cancellation_regressions() {
    use fid_solv::seq::SeqCause;

    // 1. 3D C4b-FEAS: well-conditioned feasible 3D LP with moderate cancellation ratio (~8e7)
    // where x_0 - x_1 <= 1.0 and -x_0 + x_1 - 1e-3*x_2 <= -1.00005 force x_2 >= 0.05.
    // Must certify Ok at x* = [4e7, 4e7 - 1, 0.05], val* = -79,999,949.0 (NOT SubproblemInfeasible).
    let prob_3d = GenericLinearLp::new(
        vec![-1.0, -1.0, 1e3],
        vec![
            vec![1.0, -1.0, 0.0],
            vec![-1.0, 1.0, -1e-3],
            vec![0.0, 0.0, -1.0],
            vec![1.0, 0.0, 0.0],
            vec![-1.0, 0.0, 0.0],
            vec![0.0, 1.0, 0.0],
            vec![0.0, -1.0, 0.0],
            vec![0.0, 0.0, 1.0],
        ],
        vec![1.0, -1.00005, 0.0, 4e7, 4e7, 4e7, 4e7, 100.0],
        vec![4e7, 4e7, 1.0],
        4e7,
        None,
    );
    let cfg = SeqConfig::new(CertKind::Tangential);
    let out_3d =
        seq_solve(&prob_3d, &[0.0, 0.0, 1.0], &cfg).expect("3D C4b-FEAS well-conditioned feasible LP must certify Ok");
    assert!(
        (out_3d.certified.value() + 79_999_949.0).abs() <= 1e-1,
        "3D C4b-FEAS: expected val ~ -79,999,949.0, got {:e}",
        out_3d.certified.value()
    );
    assert!(
        (out_3d.certified.params()[2] - 0.05).abs() <= 1e-4,
        "3D C4b-FEAS: expected x_2 ~ 0.05, got {:?}",
        out_3d.certified.params()
    );

    // 2. C4b-INFEAS-SEQ: strictly infeasible 2D LP x_0 - x_1 <= 1.0, -x_0 + x_1 <= -1.00005
    // on [-4e7, 4e7]^2 must fail closed immediately with SubproblemInfeasible at iteration 0.
    let prob_infeas = GenericLinearLp::new(
        vec![-1.0, -1.0],
        vec![vec![1.0, -1.0], vec![-1.0, 1.0], vec![1.0, 0.0], vec![-1.0, 0.0], vec![0.0, 1.0], vec![0.0, -1.0]],
        vec![1.0, -1.00005, 4e7, 4e7, 4e7, 4e7],
        vec![4e7, 4e7],
        4e7,
        None,
    );
    let err_infeas =
        seq_solve(&prob_infeas, &[0.0, 0.0], &cfg).expect_err("C4b-INFEAS-SEQ strictly infeasible LP must fail");
    assert_eq!(
        err_infeas.cause,
        SeqCause::SubproblemInfeasible,
        "C4b-INFEAS-SEQ: expected SubproblemInfeasible, got {err_infeas}"
    );
    assert_eq!(err_infeas.iterations, 0, "C4b-INFEAS-SEQ: expected 0 iterations, got {err_infeas}");
}
