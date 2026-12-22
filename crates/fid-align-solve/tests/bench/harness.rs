//! The best-fit benchmark harness (REQ-ALN.BFIT.BENCH-003, -004, -005).
//!
//! A [`BenchSolver`] returns, for one case and one cloud, the pose that maps the measured
//! cloud onto the reference. The harness compares it with the case's known pose:
//!
//! - translation error: the distance between the two poses' images of the measured cloud's
//!   centroid `c` (`|P c + t_P - (R c + t)|`), which does not depend on where the measured
//!   frame's origin is;
//! - rotation error: the angle of `R_P R^T`, `atan2(|skew| / 2, (trace - 1) / 2)`.
//!
//! Each error comes with an upper bound on the rounding of its own evaluation and, for the
//! rotation, on the poses' orthonormality defect (`*_bound`, derived in
//! [`translation_error`] and [`rotation_error`]); the noise-free gate passes a
//! case only when `error + bound <= 1e-9` (metres or radians), decided exactly (the sum is
//! formed with an error-free two-sum), so rounding can never pass a case. A solver failure
//! or a non-finite pose fails the case and is named with its code; nothing is dropped.
//!
//! Noisy cases are summarised per family (mean and maximum of both errors over the solved
//! cases, the failed cases listed) with no pass/fail field (REQ-004). The timing case is
//! timed with the wall clock; its 5 s gate is evaluated only when the caller claims
//! reference hardware, and then carries the `provisional` label because the claim is not
//! verified here (D-045); otherwise it is `not_run` with the reason.

use std::time::{Duration, Instant};

use super::corpus::{BenchCase, Corpus, Family, Pose};

type V3 = [f64; 3];

/// The noise-free recovery gate: translation, metres (REQ-003, `[unverified]`).
pub const TRANSLATION_TOL_M: f64 = 1e-9;
/// The noise-free recovery gate: rotation, radians (REQ-003, `[unverified]`).
pub const ROTATION_TOL_RAD: f64 = 1e-9;
/// The timing gate on reference hardware (REQ-005, `[unverified]`).
pub const TIMING_LIMIT: Duration = Duration::from_secs(5);
/// Unit roundoff of binary64.
pub const U: f64 = 1.0 / 9_007_199_254_740_992.0;

/// Which cloud of a case a solver is asked to align.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cloud {
    /// The noise-free measured cloud.
    Clean,
    /// The 10 µm noisy cloud.
    Noisy,
}

/// A solver's refusal, with its stable code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SolverFailure {
    pub code: String,
}

/// A best-fit method under test.
pub trait BenchSolver {
    /// The method's algorithm ID (`name@semver`), written to the results file.
    fn algorithm_id(&self) -> &str;
    /// What the timed call includes, written next to the wall time (for example
    /// `bvh+bestfit` when the reference index is built inside `solve`).
    fn timed_scope(&self) -> &str;
    /// The pose mapping the case's `cloud` onto its reference.
    fn solve(&mut self, case: &BenchCase, cloud: Cloud) -> Result<Pose, SolverFailure>;
}

/// The two errors of one solved case, each with the bound on its own rounding.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PoseError {
    pub translation_m: f64,
    pub translation_bound_m: f64,
    pub rotation_rad: f64,
    pub rotation_bound_rad: f64,
}

/// The outcome of one case: the errors, or why there are none.
#[derive(Debug, Clone, PartialEq)]
pub enum CaseOutcome {
    Solved(PoseError),
    /// The solver refused, or returned a non-finite pose (`non_finite_pose`).
    Failed {
        code: String,
    },
}

/// One case of a run.
#[derive(Debug, Clone, PartialEq)]
pub struct CaseResult {
    pub id: String,
    pub family: Family,
    pub outcome: CaseOutcome,
}

/// One gate failure: the case and every reason it failed, in a fixed order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateFailure {
    pub id: String,
    pub reasons: Vec<String>,
}

/// The noise-free gate (REQ-003).
#[derive(Debug, Clone, PartialEq)]
pub struct AccuracyGate {
    /// Cases checked.
    pub cases: u64,
    /// Individual comparisons made (two per solved case).
    pub checks: u64,
    pub failures: Vec<GateFailure>,
}

impl AccuracyGate {
    /// True only if at least one case was checked and none failed.
    pub fn passed(&self) -> bool {
        self.cases > 0 && self.failures.is_empty()
    }
}

/// The noisy-case statistics of one family (REQ-004). Deliberately no pass/fail field.
#[derive(Debug, Clone, PartialEq)]
pub struct FamilyStats {
    pub family: Family,
    pub cases: u64,
    pub solved: u64,
    /// The cases the solver did not solve, with their codes.
    pub solver_failures: Vec<(String, String)>,
    /// `None` when no case was solved.
    pub translation_mean_m: Option<f64>,
    pub translation_max_m: Option<f64>,
    pub rotation_mean_rad: Option<f64>,
    pub rotation_max_rad: Option<f64>,
}

/// The caller's statement about the machine the timing ran on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hardware {
    /// Not reference hardware (for example a CI runner): the gate is not run.
    Unqualified,
    /// The caller claims reference hardware `id` (`PLAT.HW`); not verified here.
    ClaimedReference { id: String },
}

/// The timing gate's verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TimingGate {
    /// Not evaluated, with the reason.
    NotRun {
        reason: &'static str,
    },
    /// Evaluated against [`TIMING_LIMIT`] on claimed reference hardware: provisional (D-045).
    Pass {
        hardware: String,
    },
    Fail {
        hardware: String,
    },
}

impl TimingGate {
    /// Every evaluated verdict rests on an unverified hardware claim.
    pub fn is_provisional(&self) -> bool {
        !matches!(self, TimingGate::NotRun { .. })
    }
}

/// The timing case's result (REQ-005).
#[derive(Debug, Clone, PartialEq)]
pub struct TimingResult {
    pub points: u64,
    pub triangles: u64,
    /// Measured wall time of the solver call.
    pub wall: Duration,
    /// What the timed call includes ([`BenchSolver::timed_scope`]).
    pub scope: String,
    pub outcome: CaseOutcome,
    pub gate: TimingGate,
}

/// One solver's run over the corpus. The results writer recomputes the gate from `clean`
/// ([`accuracy_gate`]), so `gate` here is informational and cannot override it.
#[derive(Debug, Clone, PartialEq)]
pub struct BenchRun {
    pub algorithm: String,
    pub clean: Vec<CaseResult>,
    pub gate: AccuracyGate,
    pub noisy: Vec<FamilyStats>,
    pub timing: Option<TimingResult>,
}

// ------------------------------------------------------------------ error measures

/// `gamma(n) = n u / (1 - n u)` (Higham's constant).
fn gamma(n: u32) -> f64 {
    let nu = f64::from(n) * U;
    nu / (1.0 - nu)
}

fn finite_pose(p: &Pose) -> bool {
    p.r.iter().flatten().chain(p.t.iter()).all(|x| x.is_finite())
}

/// `P c + t` per coordinate, in the corpus's fixed order.
fn apply(p: &Pose, c: &V3) -> V3 {
    let r = &p.r;
    [
        ((r[0][0] * c[0] + r[0][1] * c[1]) + r[0][2] * c[2]) + p.t[0],
        ((r[1][0] * c[0] + r[1][1] * c[1]) + r[1][2] * c[2]) + p.t[1],
        ((r[2][0] * c[0] + r[2][1] * c[1]) + r[2][2] * c[2]) + p.t[2],
    ]
}

/// The magnitude sum `sum_j |R_ij c_j| + |t_i|` that bounds the rounding of `apply`.
fn apply_magnitude(p: &Pose, c: &V3, i: usize) -> f64 {
    ((p.r[i][0] * c[0]).abs() + (p.r[i][1] * c[1]).abs() + (p.r[i][2] * c[2]).abs()) + p.t[i].abs()
}

/// Translation error at `c` and the bound on its rounding.
///
/// Each image coordinate is a 4-term sum of products, so its computed value is within
/// `gamma(4) M_i` of the exact one (`M_i` = [`apply_magnitude`]; Higham, Accuracy and
/// Stability, Lemma 3.1 / 3.4 [unverified citation]). The difference of the two images adds
/// one rounding, the squares, two sums and the square root at most `gamma(5)` relative,
/// so `|computed - exact| <= gamma(5) * computed + (1 + gamma(5)) * sum_i E_i` with
/// `E_i = gamma(5) (M_i(P) + M_i(T))`. The bound is evaluated in floating point and then
/// doubled, which covers the few roundings of evaluating it.
pub fn translation_error(est: &Pose, truth: &Pose, c: &V3) -> Result<(f64, f64), fid_num::NumError> {
    let a = apply(est, c);
    let b = apply(truth, c);
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let e = fid_num::f::sqrt((d[0] * d[0] + d[1] * d[1]) + d[2] * d[2])?;
    let g = gamma(5);
    let mut prop = 0.0;
    for i in 0..3 {
        prop += g * (apply_magnitude(est, c, i) + apply_magnitude(truth, c, i));
    }
    let bound = 2.0 * (g * e + (1.0 + g) * prop);
    Ok((e, bound))
}

/// Largest orthonormality defect `max |(R R^T - I)_ij|` the harness accepts in a pose:
/// `2^-40` `[unverified]`, far above the few-ulp defect of a rounded rotation and far below
/// the 1e-9 rad gate. A larger defect fails the case as `non_orthonormal_pose`.
pub const MAX_DEFECT: f64 = 1.0 / 1_099_511_627_776.0;
/// Largest angle the rotation bound covers.
pub const MAX_BOUNDED_ANGLE: f64 = 0.5;

/// `max |(R R^T - I)_ij|`, evaluated in floating point.
pub fn orthonormality_defect(r: &[[f64; 3]; 3]) -> f64 {
    let mut worst = 0.0;
    for i in 0..3 {
        for j in 0..3 {
            let dot = (r[i][0] * r[j][0] + r[i][1] * r[j][1]) + r[i][2] * r[j][2];
            let want = if i == j { 1.0 } else { 0.0 };
            let dev = (dot - want).abs();
            if dev > worst {
                worst = dev;
            }
        }
    }
    worst
}

/// Rotation error (radians) and the bound on its rounding and on the poses' defect.
///
/// Both rotations have orthonormality defect at most [`MAX_DEFECT`] (checked by
/// [`measure`]), so their entries are below 1.01 in magnitude and `D = R_P R^T` is within
/// `3 (dP + dT)` of a rotation entrywise (`dP`, `dT` the defects). Each entry of `D` is a
/// 3-term dot product, rounded by at most `gamma(3) * 3 * 1.01^2 < 4 gamma(3)`. The skew part
/// `s = |skew(D)| / 2` and `c = (trace - 1) / 2` then move by at most
/// `4 * (4 gamma(3) + 3 (dP + dT))` each, plus `gamma(5)` relative; `atan2` (vendored,
/// `fid-num`) adds a relative error of ulp scale [unverified: the vendored libm's documented
/// accuracy]. With `s^2 + c^2` within 1 % of 1 (true for the accepted defects) the angle moves
/// by at most `2 (|ds| + |dc|)`. The bound is `gamma(8) * angle + 16 * (16 gamma(3) +
/// 12 (dP + dT))`, evaluated and then doubled. Angles of [`MAX_BOUNDED_ANGLE`] or more fail
/// the case (`rotation_out_of_range`); no accepted pose comes near that.
pub fn rotation_error(est: &Pose, truth: &Pose) -> Result<(f64, f64), fid_num::NumError> {
    let (a, b) = (&est.r, &truth.r);
    let mut d = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            d[i][j] = (a[i][0] * b[j][0] + a[i][1] * b[j][1]) + a[i][2] * b[j][2];
        }
    }
    let (s0, s1, s2) = (d[2][1] - d[1][2], d[0][2] - d[2][0], d[1][0] - d[0][1]);
    let s = fid_num::f::sqrt((s0 * s0 + s1 * s1) + s2 * s2)? * 0.5;
    let c = (((d[0][0] + d[1][1]) + d[2][2]) - 1.0) * 0.5;
    let angle = fid_num::f::atan2(s, c)?;
    let defects = orthonormality_defect(a) + orthonormality_defect(b);
    let bound = 2.0 * (gamma(8) * angle + 16.0 * (16.0 * gamma(3) + 12.0 * defects));
    Ok((angle, bound))
}

/// `a + b <= limit`, decided exactly: the sum is formed by Knuth's two-sum (exact under
/// round-to-nearest without fused operations), so a sum that rounds down onto the limit
/// still fails.
pub fn sum_within(a: f64, b: f64, limit: f64) -> bool {
    let s = a + b;
    let bb = s - a;
    let err = (a - (s - bb)) + (b - bb);
    s < limit || (s == limit && err <= 0.0)
}

/// The centroid of a cloud, summed in order (fixed order, KNP-1).
pub fn centroid(pts: &[V3]) -> V3 {
    let mut acc = [0.0; 3];
    for p in pts {
        for ax in 0..3 {
            acc[ax] += p[ax];
        }
    }
    let n = pts.len().max(1) as f64;
    [acc[0] / n, acc[1] / n, acc[2] / n]
}

/// The errors of `est` on `case` (cloud centroid `c`), or why the case failed.
pub fn measure(est: &Pose, case: &BenchCase, c: &V3) -> CaseOutcome {
    if !finite_pose(est) {
        return CaseOutcome::Failed { code: "non_finite_pose".to_string() };
    }
    let truth = case.true_pose();
    if orthonormality_defect(&est.r) > MAX_DEFECT || orthonormality_defect(&truth.r) > MAX_DEFECT {
        return CaseOutcome::Failed { code: "non_orthonormal_pose".to_string() };
    }
    let t = translation_error(est, truth, c);
    let r = rotation_error(est, truth);
    match (t, r) {
        (Ok((te, tb)), Ok((re, rb))) => {
            if re >= MAX_BOUNDED_ANGLE {
                return CaseOutcome::Failed { code: "rotation_out_of_range".to_string() };
            }
            CaseOutcome::Solved(PoseError {
                translation_m: te,
                translation_bound_m: tb,
                rotation_rad: re,
                rotation_bound_rad: rb,
            })
        }
        (Err(e), _) | (_, Err(e)) => CaseOutcome::Failed { code: format!("numeric:{e}") },
    }
}

fn solve_case(solver: &mut dyn BenchSolver, case: &BenchCase, cloud: Cloud) -> CaseOutcome {
    let pts = match cloud {
        Cloud::Clean => case.measured(),
        Cloud::Noisy => case.noisy(),
    };
    match solver.solve(case, cloud) {
        Ok(p) => measure(&p, case, &centroid(pts)),
        Err(f) => CaseOutcome::Failed { code: f.code },
    }
}

/// The gate over the noise-free results (REQ-003).
pub fn accuracy_gate(results: &[CaseResult]) -> AccuracyGate {
    let mut checks = 0;
    let mut failures = Vec::new();
    for r in results {
        let mut reasons = Vec::new();
        match &r.outcome {
            CaseOutcome::Solved(e) => {
                checks += 2;
                if !sum_within(e.translation_m, e.translation_bound_m, TRANSLATION_TOL_M) {
                    reasons.push("translation".to_string());
                }
                if !sum_within(e.rotation_rad, e.rotation_bound_rad, ROTATION_TOL_RAD) {
                    reasons.push("rotation".to_string());
                }
            }
            CaseOutcome::Failed { code } => reasons.push(format!("solver_failed:{code}")),
        }
        if !reasons.is_empty() {
            failures.push(GateFailure { id: r.id.clone(), reasons });
        }
    }
    AccuracyGate { cases: results.len() as u64, checks, failures }
}

/// Mean and maximum of `xs` (summed in order); `None` when empty.
fn mean_max(xs: &[f64]) -> (Option<f64>, Option<f64>) {
    let Some(&first) = xs.first() else { return (None, None) };
    let mut sum = 0.0;
    let mut max = first;
    for &x in xs {
        sum += x;
        if x > max {
            max = x;
        }
    }
    (Some(sum / xs.len() as f64), Some(max))
}

/// The per-family statistics of the noisy results (REQ-004).
pub fn family_stats(results: &[CaseResult]) -> Vec<FamilyStats> {
    Family::ALL
        .iter()
        .map(|&family| {
            let mine: Vec<&CaseResult> = results.iter().filter(|r| r.family == family).collect();
            let mut te = Vec::new();
            let mut re = Vec::new();
            let mut solver_failures = Vec::new();
            for r in &mine {
                match &r.outcome {
                    CaseOutcome::Solved(e) => {
                        te.push(e.translation_m);
                        re.push(e.rotation_rad);
                    }
                    CaseOutcome::Failed { code } => solver_failures.push((r.id.clone(), code.clone())),
                }
            }
            let (tmean, tmax) = mean_max(&te);
            let (rmean, rmax) = mean_max(&re);
            FamilyStats {
                family,
                cases: mine.len() as u64,
                solved: te.len() as u64,
                solver_failures,
                translation_mean_m: tmean,
                translation_max_m: tmax,
                rotation_mean_rad: rmean,
                rotation_max_rad: rmax,
            }
        })
        .collect()
}

/// The timing gate (REQ-005): `wall <= 5 s` passes, anything longer fails; evaluated only on
/// claimed reference hardware.
pub fn timing_gate(wall: Duration, hardware: &Hardware) -> TimingGate {
    match hardware {
        Hardware::Unqualified => TimingGate::NotRun { reason: "hardware_not_reference" },
        Hardware::ClaimedReference { id } => {
            if wall <= TIMING_LIMIT {
                TimingGate::Pass { hardware: id.clone() }
            } else {
                TimingGate::Fail { hardware: id.clone() }
            }
        }
    }
}

/// Times one solve of the timing case (REQ-005). The measured cloud is the case's
/// noise-free cloud.
pub fn run_timing(solver: &mut dyn BenchSolver, case: &BenchCase, hardware: &Hardware) -> TimingResult {
    let start = Instant::now();
    let solved = solver.solve(case, Cloud::Clean);
    let wall = start.elapsed();
    let outcome = match solved {
        Ok(p) => measure(&p, case, &centroid(case.measured())),
        Err(f) => CaseOutcome::Failed { code: f.code },
    };
    TimingResult {
        points: case.measured().len() as u64,
        triangles: case.triangles().len() as u64,
        wall,
        scope: solver.timed_scope().to_string(),
        outcome,
        gate: timing_gate(wall, hardware),
    }
}

/// Runs `solver` over the corpus: every case, clean then noisy, and the timing case if given.
pub fn run(solver: &mut dyn BenchSolver, corpus: &Corpus, timing: Option<(&BenchCase, &Hardware)>) -> BenchRun {
    run_cases(solver, corpus.cases(), timing)
}

/// Runs `solver` over `cases` (the whole corpus, or a named subset of it).
pub fn run_cases(
    solver: &mut dyn BenchSolver,
    cases: &[BenchCase],
    timing: Option<(&BenchCase, &Hardware)>,
) -> BenchRun {
    let mut clean = Vec::new();
    let mut noisy = Vec::new();
    for case in cases {
        clean.push(CaseResult {
            id: case.id().to_string(),
            family: case.family(),
            outcome: solve_case(solver, case, Cloud::Clean),
        });
        noisy.push(CaseResult {
            id: case.id().to_string(),
            family: case.family(),
            outcome: solve_case(solver, case, Cloud::Noisy),
        });
    }
    let gate = accuracy_gate(&clean);
    BenchRun {
        algorithm: solver.algorithm_id().to_string(),
        clean,
        gate,
        noisy: family_stats(&noisy),
        timing: timing.map(|(case, hw)| run_timing(solver, case, hw)),
    }
}

// ------------------------------------------------------------------ stub solvers

/// Returns the known pose exactly, optionally with a translation bias along +x (AC-2).
pub struct StubSolver {
    pub bias_m: f64,
}

impl BenchSolver for StubSolver {
    fn algorithm_id(&self) -> &str {
        if self.bias_m == 0.0 {
            "bench.stub.exact@1.0.0"
        } else {
            "bench.stub.biased@1.0.0"
        }
    }

    fn timed_scope(&self) -> &str {
        "stub_return"
    }

    fn solve(&mut self, case: &BenchCase, _cloud: Cloud) -> Result<Pose, SolverFailure> {
        let mut p = *case.true_pose();
        p.t[0] += self.bias_m;
        Ok(p)
    }
}

// ------------------------------------------------------------------ the real solver

/// The surface best-fit R1 entry (`ALN.BFIT.ICP.LOOP`, [`fid_align_solve::bestfit`]) as a
/// bench solver: global scope, no locks, uniform weights, no outlier policy, identity start
/// (every known pose is inside the basin, REQ-002), the given metric and stopping criteria.
/// Only a converged run gives a pose; a stopped run is `not_converged`, never a result.
pub struct BestfitSolver {
    pub metric: fid_align_solve::Metric,
    pub stop: fid_align_solve::StopCriteria,
    pub threads: usize,
}

fn failure(code: &str) -> SolverFailure {
    SolverFailure { code: code.to_string() }
}

impl BenchSolver for BestfitSolver {
    fn algorithm_id(&self) -> &str {
        self.metric.algorithm_id()
    }

    /// The timed call builds the reference BVH and sign target, then runs `bestfit`.
    fn timed_scope(&self) -> &str {
        "bvh+bestfit"
    }

    fn solve(&mut self, case: &BenchCase, cloud: Cloud) -> Result<Pose, SolverFailure> {
        let pts = match cloud {
            Cloud::Clean => case.measured(),
            Cloud::Noisy => case.noisy(),
        };
        let out = self.fit(case, pts)?;
        let pose = out.final_pose().ok_or_else(|| failure("not_converged"))?.pose();
        Ok(Pose { r: pose.r(), t: pose.t() })
    }
}

impl BestfitSolver {
    /// The fit of the points `pts` to the reference of `case`, with its history.
    pub fn fit(&self, case: &BenchCase, pts: &[V3]) -> Result<fid_align_solve::BestfitOutput, SolverFailure> {
        use core::sync::atomic::AtomicBool;
        use fid_align_solve::{
            bestfit, validate, BestfitParams, DofLocks, FrameContext, LockFrameRef, Reference, Scope, Threshold,
            WeightSpec,
        };
        use fid_geo_dist::{MeshTarget, SignTarget};
        use fid_geo_frame::{FrameId, FrameTree, Rigid};
        use fid_geo_index::PrimitiveBvh;
        use fid_geo_types::PointSet;

        let mesh = case.reference();
        let payload: Vec<u64> = (0..mesh.triangle_count()).collect();
        let bvh = PrimitiveBvh::build(mesh, &payload, self.threads).map_err(|_| failure("bvh_refused"))?;
        let target = MeshTarget::new(mesh, &bvh).map_err(|_| failure("mesh_target_refused"))?;
        let signed = SignTarget::new(target).map_err(|_| failure("sign_target_refused"))?;
        let measured = PointSet::from_points(super::corpus::FRAME, pts).map_err(|_| failure("points_refused"))?;
        let tree = FrameTree::new();
        let ctx = FrameContext { tree: &tree, parent: FrameId::WORLD };
        let cs =
            validate(DofLocks::NONE, LockFrameRef::Parent, &ctx, &Rigid::IDENTITY, &WeightSpec::default(), pts.len())
                .map_err(|_| failure("constraints_refused"))?;
        let params = BestfitParams {
            frame: super::corpus::FRAME,
            scope: Scope::GLOBAL,
            metric: self.metric,
            constraints: &cs,
            outlier: None,
            stop: self.stop,
            max_corr_distance: None,
            threads: self.threads,
            cond_threshold: Threshold::DEFAULT,
        };
        bestfit(&measured, Reference::Mesh(&signed), &params, &AtomicBool::new(false)).map_err(|e| failure(e.code()))
    }
}
