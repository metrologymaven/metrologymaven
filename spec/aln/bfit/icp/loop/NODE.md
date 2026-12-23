---
id: ALN.BFIT.ICP.LOOP
title: Surface best-fit iteration loop and R1 entry point
level: 4
parent: ALN.BFIT.ICP
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-ALN.BFIT.ICP-001, REQ-ALN.BFIT.ICP-004, REQ-ALN.BFIT.ICP-005, REQ-ALN.BFIT.ICP-006, REQ-ALN.BFIT.ICP-007]
covers: []
depends_on: [ALN.BFIT.ICP.CORR, ALN.BFIT.ICP.METRIC, ALN.BFIT.CONSTR, ALN.BFIT.STOP, ALN.QA.REPORT, ALN.QA.HIST, ALN.QA.COND, KRN.OUT.POL, KRN.NUM]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-11-17
---

# ALN.BFIT.ICP.LOOP: Surface best-fit iteration loop and R1 entry point

## Purpose

The pure function `bestfit(measured, reference, params) -> BestfitOutput` that SCAN, GDT, CMM, `ALN.PRE.GLOBAL` and the command call: it iterates correspondence, outlier masking, residual rows, a QR step and the pose update until `ALN.BFIT.STOP` says stop, and returns the pose with its residual report, history, diagnostics and exclusion record.

## Scope

**In:** the iteration; the linear step by Householder QR on the reduced system; pose update through `ALN.BFIT.CONSTR`; the per-iteration outlier hook (KRN.OUT policy applied to correspondence distances); best-pose tracking; output assembly.
**Out:** correspondences (`ALN.BFIT.ICP.CORR`); rows (`ALN.BFIT.ICP.METRIC`); scope resolution against the document (`ALN.BFIT.LOCAL`, called by the command); stopping rules (`ALN.BFIT.STOP`); the command and element wrapping (`ALN.BFIT.ICP.CMD`); the benchmark corpus (`ALN.BFIT.BENCH`).

## Requirements

- **REQ-ALN.BFIT.ICP.LOOP-001** Each iteration shall move the in-scope measured points by the current pose, compute correspondences, apply the outlier policy if set, build rows for the chosen metric, solve the reduced weighted linear least-squares step by Householder QR, and update the pose.
- **REQ-ALN.BFIT.ICP.LOOP-002** With scope `global` and no outlier policy, every point with a correspondence and non-zero weight shall contribute to every iteration.
- **REQ-ALN.BFIT.ICP.LOOP-003** When an outlier policy is set, it shall be applied every iteration to the current correspondence distances, and the output shall record the policy's algorithm ID, its parameters and the SHA-256 digest of the final excluded index set.
- **REQ-ALN.BFIT.ICP.LOOP-004** The loop shall feed translation and rotation increments and the objective (weighted sum of squared rows) to `StopMonitor`, append one history row per iteration, and on `stopped` return the lowest-objective pose with status `not_converged`.
- **REQ-ALN.BFIT.ICP.LOOP-005** Given `ALN.BFIT.BENCH` noise-free cases started inside the basin, both metrics shall recover translation within 1e-9 m and rotation within 1e-9 rad [unverified].
- **REQ-ALN.BFIT.ICP.LOOP-006** The output shall be bit-identical for any thread count, and the function shall declare class D0.
- **REQ-ALN.BFIT.ICP.LOOP-007** On the `ALN.BFIT.BENCH` timing case (1,000,000 points, 1,000,000 triangles, prealigned start), the function shall finish in under 5 s on reference hardware [unverified].
- **REQ-ALN.BFIT.ICP.LOOP-009** When an ordinary step of `point_to_point` leaves more than a quarter of the objective, the function shall from then on try steps with the same gradient of the sum of squared distances and less or no pull along the surface, and shall take the ordinary step instead of any that raises the objective by more than rounding, leaves a free direction open or fails.
- **REQ-ALN.BFIT.ICP.LOOP-011** When the monitor has asked for the step of Newton (REQ-ALN.BFIT.STOP-010) and the run does not end with it, the function shall take that step as the next one, unless it raises the objective by more than rounding or fails; after a failure it shall take ordinary steps and not calculate it again for 2, 4, 8 and so on iterations, except at the end.
- **REQ-ALN.BFIT.ICP.LOOP-012** With `point_to_plane`, where the foot of a point is on an edge or a corner at which searched faces meet at an angle, the row of the point shall have the distance to the foot as its value and the direction to it in place of the normal. The report shall give the same distance, with the sign of the side.
- **REQ-ALN.BFIT.ICP.LOOP-013** When an ordinary step of `point_to_plane` raises the objective by more than rounding while the foot of a point is on an edge or a corner, the function shall take in its place the step that pulls every point towards its foot in all three directions, which has the same gradient and does not raise the objective.
- **REQ-ALN.BFIT.ICP.LOOP-010** The output shall give the parameters in the lock frame as the solver held them, a locked one exactly 0.
- **REQ-ALN.BFIT.ICP.LOOP-008** If fewer than 6 rows remain after correspondence and outlier masking in any iteration, then the function shall fail with `insufficient_correspondences` stating the count.

## Acceptance criteria

- **AC-1** Given `ALN.BFIT.BENCH` noise-free cases, when `bestfit` runs with `point_to_plane`, then every case meets 1e-9 m and 1e-9 rad.
- **AC-2** Given the same cases with `point_to_point`, then every case meets the same bounds.
- **AC-3** Given fixture `fixtures/aln/bfit/icp/plate_outliers.json` (2 % outliers at 5 mm) and policy `NominalGate{max_distance_m: 1e-3}`, then the excluded set equals the planted outliers and its digest is recorded.
- **AC-4** Given `max_iterations: 2` from a 5-degree start, then status is `not_converged` with reason `max_iterations` and the returned pose has the lowest objective seen.
- **AC-6** Given a box scanned as a grid on every side, so that rows of points lie on its edges and points on its corners, without noise and with 3 nm to 100 µm, or points on the rim of a CAD shaft, and either metric, then every run ends `ok` where the vectors to the feet and their moments add up to 0.
- **AC-8** Given a box of 100 x 60 x 40 mm and a scan of it with n x n squares on each side, n = 1, 2, 3, 4 and 20, turned by 0.004 rad and moved by 0.54 mm, both with the single precision of a binary STL in millimetres, and either metric, then the run ends `ok` after 12 iterations or fewer and every point is within 1.5e-8 m of its place.
- **AC-7** Given a fit to the top and one side of a box and points of the top 5 mm beyond another border of it, then these do not move the part sideways.
- **AC-5** Given the bench timing case with 1 and 8 threads, then outputs are bit-identical; the 8-thread run is timed against REQ-007.

## Design

- **Registry command(s):** none; R1 library entry `bestfit(measured: &PointView, reference: &dyn ProjectionTarget, params: &BestfitParams, start: &Rigid, cancel) -> Result<BestfitOutput, BestfitError>`.
- **Data structures:** `BestfitParams { scope: ResolvedScope, metric: Metric, constraints: ConstraintSet, outlier: Option<OutlierPolicy>, stop: StopCriteria, max_corr_distance: Option<f64> }`; `BestfitOutput { pose, status, stop_reason, algorithm_id, report: ResidualReport, history: ConvergenceHistory, diagnostics: AlignmentDiagnostics, exclusion: Option<{ policy_id, params, excluded_digest, n_excluded }> }`.
- **Algorithm:** pose_k; moved = pose_k(points in scope); corr = correspond(...); mask = policy(dist) if set; rows = build_rows(...); delta = QR solve (KRN.NUM) of min ||J delta + r||; pose_{k+1} = pose_from_params(...); monitor. The report holds per-point signed distance along the normal at the final pose.
- **Errors:** `insufficient_correspondences`, `nan_in_iteration`, `lock_parameterisation_singular`, `cancelled`, policy errors (`too_few_remaining`, `excessive_exclusion`) passed through.
- **Determinism:** D0; parallel work only inside GEO.DIST.BATCH (thread-independent), reductions fixed-order.
- **Performance budget:** REQ-007.
- **Crate:** `fid-align-solve` (kernel layer; provisional name).

## Test fixtures

`ALN.BFIT.BENCH` corpus; `plate_outliers.json` (seeded, CC0).

## Build prompt

> In crate `fid-align-solve` (pure Rust, f64, kernel layer, KNP-1), implement `bestfit(measured, reference, params, start, cancel) -> Result<BestfitOutput, BestfitError>`. Loop: move in-scope points by the current pose; `correspond` (ALN.BFIT.ICP.CORR); if an outlier policy is set, apply the KRN.OUT policy (`fid-filter`) to correspondence distances; `build_rows` (ALN.BFIT.ICP.METRIC); if fewer than 6 rows, fail `insufficient_correspondences`; solve the reduced step by Householder QR (KRN.NUM, never normal equations); update via `pose_from_params` (ALN.BFIT.CONSTR); feed `StopMonitor` (ALN.BFIT.STOP); append a `ConvergenceHistory` row (ALN.QA.HIST). On `stopped`, return the lowest-objective pose, status `not_converged`. Finish with a `ResidualReport` (ALN.QA.REPORT), `diagnose` (ALN.QA.COND) on the final reduced Jacobian, and the exclusion record (policy ID, parameters, SHA-256 of the excluded index set). Output must be bit-identical for any thread count (D0). Tests: AC-1..AC-5 and the bench corpus. Constraints: CONSTITUTION §8 (no `unwrap`/`expect`/`panic`/`unsafe`), KNP-1 (no FMA, `fid-num`, fixed-order reductions, no std `HashMap`/`HashSet`, NaN is an error).

## Open questions

- KRN.OUT.POL is tagged P1b while this leaf is P1a. It has landed (`fid-filter`, #571), so the built loop applies it; `outlier_policy_unavailable` is not needed. RANSAC (not built, and its consensus fits the target primitive) is refused with `outlier_policy_unsupported`.
- **Build status (partial, `built_in` not set):** the loop is built in `fid-align-solve` (`icp::bestfit`). AC-1, AC-3 and AC-4 are met; AC-1 on all 12 cases of `ALN.BFIT.BENCH`. AC-5 is met: the timing case gives the same result with 1 and with 8 threads. It took 16 to 20 s on 4 cores that are not reference hardware, so REQ-007 stays unverified. AC-2 is met since the faster step of REQ-009 ([D-092](../../../../../decisions/D-092-point-to-point-best-fit-accuracy.md)), tested with 1,000 points of every case.
- **Build notes (fid-align-solve `icp::bestfit`, choices made while building):**
  - Signature: `bestfit(measured: &PointSet, reference: Reference, params: &BestfitParams, cancel: &AtomicBool) -> Result<BestfitOutput, BestfitError>`. The Design's separate `start: &Rigid` is dropped: the start pose is the one the `ConstraintSet` was validated with (a second start could disagree with the certified one). `reference` is CORR's `Reference` (mesh or CAD), not `&dyn ProjectionTarget` (that trait gives no normal). `BestfitParams` adds `frame` (the parent frame, where the reference must be), `threads` (correspondence workers, never changes the output) and `cond_threshold`; `scope` is `Scope { measured: Option<&[u64]>, patches: Option<&[u64]> }`, the shape of LOCAL's `ResolvedScope` (LOCAL is not built); `outlier` is a full `PolicySpec` (the envelope `max_excluded_fraction` and `target` have no default in KRN.OUT.POL).
  - Iteration order: the state of a pose (moved points, correspondences, mask, rows, objective) is computed once; iteration `k` steps from the state of pose `k - 1`, then evaluates pose `k`, so `StopMonitor` gets the objective of the pose each step produced and `f_0` is the start pose's.
  - The step: METRIC's twist columns (built unlocked, in the lock frame) are mapped onto the CONSTR parameters by the exact chain rule at the current parameters, then reduced to the free columns, so Gauss-Newton runs on the CONSTR parameters (locked ones are never unknowns; every pose is certified). It is solved by a fixed-block Householder QR of `[J | r]` (as ALN.QA.COND blocks its rows), never normal equations.
  - Before each step the free-parameter Jacobian goes through ALN.QA.COND `diagnose_reduced`; `unobservable_dof` refuses the step (`unobservable_step`, with the weakest motion); `ill_conditioned` is reported in that iteration's status. An exactly zero pivot is `singular_step`.
  - Increments: `dt` is the norm of the change of the translation parameters; `dr` is the rotation angle between successive poses (`atan2` of the skew part over the trace), both true quantities.
  - Outlier policy: applied every iteration to the eligible points with the signed correspondence distance (`dist`, signed by `n · (y - q)`) as residuals and nominal distances; the `fit` argument of `policy::apply` is an unread placeholder point (gate and statistics methods do not read it). The loop's record is `LoopExclusion` (algorithm ID, canonical parameters, excluded measured indices, the KRN.OUT.POL mask digest over all measured points, method status). It is not a KRN.OUT.DISC `ExclusionRecord`: the DISC impact disclosure (the pose and statistics with and without the exclusion, and their differences) is **not provided**, because a pose is not a `FittedFeature` and DISC cannot hold it. Owner: a follow-up leaf (pose impact disclosure for best-fit exclusions).
  - Resolution floor: `max_corr_distance`, a nominal gate and tolerance-band limits must be at least `total_max(1e-9 m, 2^-44 * max |moved coordinate|)` (`[unverified]` relative part), checked before the run and every iteration; refused, never clamped.
  - Result: `final_pose()` is `Some` only for a converged run; a stopped run's lowest-objective pose is only readable as `not_converged_pose()`. One `IterationStatus` per iteration (0 = start): verdict, objective, increments, parameters, correspondence counts and notes, exclusions and method status, used points and rows, best-pose ties and the step's conditioning warning. A converged pose strictly above the lowest objective seen gets `converged_above_best` (STOP's open question; an equal objective is a tie, flagged in the status). A converged run whose final state's Jacobian is unobservable (that state is never stepped from, so the step check cannot refuse it) gets `final_state_unobservable` with the count and weakest motion, so it is not visible in the diagnostics alone. `provisional()` names the `[unverified]` rules the result rests on (D-045).
  - Report: one entry per measured point; non-contributing points are rejected with `out_of_scope`, the CORR reason (`no_hit`, `beyond_max_distance`, `normal_undefined`, residual placeholder 0 without a vector), `zero_weight` or `outlier`. The report carries weights only when every combined weight is positive (ALN.QA.REPORT refuses a zero weight).
  - Extra refusals, all fail closed: `point_count_mismatch`, `invalid_scope`, `invalid_threads`, `invalid_max_distance`, `invalid_outlier_gate`, `policy_point_limit` (more than 2^24 points for a mask), `outlier_policy_unsupported`, `unobservable_step`, `singular_step`, `non_finite`; upstream refusals keep their own codes, with the iteration (`None` for checks before the run, such as `invalid_stop_criteria`).

## Children

_Leaf: none._
