---
id: ALN.BFIT.STOP
title: Best-fit stopping criteria and non-convergence handling
level: 3
parent: ALN.BFIT
kind: task
status: leaf
phase: P1a
size: S
owners: []
claimed_by:
built_in: [fid-align-solve]
built_pr: 570
satisfies: [REQ-ALN.BFIT-005, REQ-ALN.BFIT-007]
covers: []
depends_on: [KRN.NUM]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# ALN.BFIT.STOP: Best-fit stopping criteria and non-convergence handling

## Purpose

One stopping-rule object for every iterative best-fit: user-settable criteria with documented defaults, a per-iteration check that names the criterion that fired, divergence detection, and the rule that a fit which does not converge still yields an alignment marked `not_converged` (which blocks release through `ALN.MODEL.ADOPT`'s release-block query). The criteria are declared in the registry manifest so `ALN.QA.HIST` can publish them.

## Scope

**In:**
- `StopCriteria` with defaults and validation
- `StopMonitor`: per-iteration update and verdict
- Mapping of verdicts to alignment status
- The registry-manifest declaration of the criteria and defaults

**Out** (and which node owns it instead):
- Iteration history storage and published documentation (`ALN.QA.HIST`)
- Release blocking (`ALN.MODEL.ADOPT`)
- Solver-internal iteration limits of KRN.SOLV (`KRN.SOLV`)

## Requirements

- **REQ-ALN.BFIT.STOP-001** `StopCriteria` shall hold `max_iterations` (default 100), `translation_tol` (default 1e-9 m), `rotation_tol` (default 1e-9 rad), `objective_rel_tol` (default 1e-12) and `divergence_window` (default 5), all user-settable [defaults unverified].
- **REQ-ALN.BFIT.STOP-002** The monitor shall return `converged(increment)` when, for the translation and for the rotation, both the increment and the estimated rest are at or below the tolerance, the rest by REQ-010 where the caller knows the step of Newton and by REQ-007 elsewhere ([D-092](../../../../decisions/D-092-point-to-point-best-fit-accuracy.md)).
- **REQ-ALN.BFIT.STOP-003** The monitor shall return `stopped(max_iterations)` when the iteration count reaches `max_iterations` without convergence, and `stopped(diverged)` when the objective increases on `divergence_window` consecutive iterations.
- **REQ-ALN.BFIT.STOP-004** When the verdict is `stopped`, the caller shall still create the alignment with status `not_converged` and the stopping reason, using the pose with the lowest objective seen.
- **REQ-ALN.BFIT.STOP-005** If a criterion is negative, NaN, or `max_iterations` is 0 or above 100,000, then validation shall fail with `invalid_stop_criteria` naming the field.
- **REQ-ALN.BFIT.STOP-006** Every iterative best-fit command shall declare its criteria names, units and defaults in its registry manifest entry.
- **REQ-ALN.BFIT.STOP-007** Without a step of Newton the monitor shall estimate, for translation and rotation each, the rest between the last pose and the one the run is heading for as `2 s q / (1 - q)`, with `s` the last increment and `q` the largest ratio of successive increments over the last three, and give no estimate when fewer than two ratios are known, when `q` is 1 or more, or when the newest ratio is above an earlier one by more than `(1 - q) / 2`.
- **REQ-ALN.BFIT.STOP-008** When the relative objective change is at or below `objective_rel_tol` on two consecutive iterations, three ratios are known, there is no estimate, and neither kind of increment has become shorter over the last four, in pairs, or when the last two increments of both kinds are rounding and the estimated rest is above a tolerance, the monitor shall return `stopped(stalled)`.
- **REQ-ALN.BFIT.STOP-009** The outcome of a run shall give the estimated rest, or say that there is none, and for a stopped run what would help.
- **REQ-ALN.BFIT.STOP-010** When the increments are within the tolerances, or shrink by less than half, the monitor shall ask a caller that can calculate it for the step of Newton from the pose just reached, that is the step with the curvature of the distances in it, and shall take twice that step as the estimated rest; when there is none because nothing holds the part there, it shall not return `converged(increment)`.
- **REQ-ALN.BFIT.STOP-012** Where the caller says that its curvature has to be checked, the monitor shall return `converged(increment)` only when the last increment was a step of Newton too, `n0`, or the new one, `n1`, is rounding, and shall take `2 n1 / (1 - n1 / n0)` as the estimated rest.
- **REQ-ALN.BFIT.STOP-011** When a caller can show only its next step and not the way to the minimum, the monitor shall count the ratio of that step to the last increment as the newest one of REQ-007 and take the sum of twice that step and the estimate after it as the rest.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/aln/bfit/stop-traces.json` (scripted sequences of increments and objectives), when each trace is fed to the monitor with default criteria, then the verdicts and iteration numbers equal the expected values in the fixture.
- **AC-2** Given a trace whose objective rises for 5 iterations, then the verdict is `stopped(diverged)` at iteration 5 and the best pose is the one at the lowest objective.
- **AC-3** Given a trace that never converges, then at iteration 100 the verdict is `stopped(max_iterations)` and the caller's status is `not_converged`.
- **AC-4** (error path) Given `translation_tol = -1`, then validation fails with `invalid_stop_criteria` naming `translation_tol`.
- **AC-6** Given increments that shrink by a constant factor of 0.97, when the increment reaches 1e-9, then the verdict is `continue` until the estimated rest is at or below 1e-9.
- **AC-7** Given increments that stop to shrink while the objective stays the same, then the verdict is `stopped(stalled)` and never `converged`.
- **AC-8** Given the 12 cases of `ALN.BFIT.BENCH` and either metric, then the true error of every run that ends `ok` is at or below its estimated rest plus the rounding of the coordinates.
- **AC-9** Given a shaft whose points cover a narrow arc and are scanned too large or too small, with the height locked, so that only the curvature holds it sideways, then every run that ends `ok` is within its estimated rest of a minimum.
- **AC-10** Given a flat part on a flat face without locks and the metric point to point, then the run ends `not_converged`; with the open directions locked it ends `ok`.
- **AC-11** Given a box whose top has a ridge between faces that are 0.001 to 0.02 rad out of one plane, or points beyond the edges of a box, and the metric point to point, then every run that ends `ok` is within the tolerance and its estimated rest of the minimum that an independent method finds.
- **AC-12** Given the shaft of AC-9 with points on its end face too, so that the length and the tilt settle in two steps and the shift to the side takes 1 to 10 % of its way per step, then every run that ends `ok` is within the tolerance and its estimated rest of the middle.
- **AC-13** Given two sections of a shaft that find their middle at different rates (a step of the ordinary fit makes 20 to 70 % of the way in one and 0.1 to 10 % in the other), either metric and tolerances of 1e-9 and 1e-7, then every run ends `ok` within the default limit, within the tolerance and its estimated rest of the middle.
- **AC-14** Given the shaft of AC-9 scanned too small on a narrow arc, where the part tips to one side and could twist on from there, then a run that comes to rest there ends `not_converged` and says that nothing holds the part.
- **AC-15** Given a box scanned with 20 µm of noise with coordinates of up to 100 m and a tolerance of 1e-9, or up to 300 m and 1e-6, or points that are as near to one face as to the next by 1e-7 m, and the metric point to point, then every run ends `ok` within the tolerance and its estimated rest of the minimum that an independent method finds.
- **AC-16** Given a shaft whose only free direction is held by the curvature, with 9,000 points in no order, with two passes that take turns point by point and of which one is 60 µm off, or with one point of weight 1,000,000 among 9,000 of weight 1, and either metric, then every run ends `ok` within the tolerance and its estimated rest of the middle.
- **AC-17** Given points 5e-8 m before an edge beyond which they would hold the part, and either metric, then the run ends `ok` within 1e-15 m of the answer.
- **AC-18** Given a feature best-fit of a single point with the turns locked, or of two planes and two points in a row that hold all six directions, then the run ends `ok`.
- **AC-19** Given the inner corners of a mesh as the points, with 9 points or more, and either metric, then every run that ends `ok` is within the tolerance, and all but one of 60 end `ok`.
- **AC-5** Given the registry manifest of `align.run_bestfit@1`, then it lists the five criteria with units and defaults.

## Design

- **Functions:** `StopCriteria::validate`, `StopMonitor::new(criteria)`, `StopMonitor::update(iter, dt, dr, objective) -> Verdict`, `StopMonitor::best() -> (iteration, objective)`. R1, no command.
- **Data structures:** `Verdict = Continue | Converged(Increment | Objective) | Stopped(MaxIterations | Diverged | Stalled)`. `Converged(Objective)` is in records of before D-092, and in those of a registration that came to rest where a direction is open (SCAN.CLOUD.REG.PAIR REQ-004); no run of a `StopMonitor` ends with it.
- **Rounding:** an increment is taken for rounding below 64 units of roundoff times the largest coordinate, times the ratio of the largest coordinate to the size of the data when that is above 1 (`StopMonitor::with_extent`): far from the origin a turn is less well known, and it moves the origin by that times the distance. When two in a row are, the run is at rounding and the rest is `2 s / (1 - q)`, s the longer of the two and the ratios from before. Ratios from before a step that was 1000 times shorter than the last one do not count: a slow motion does not end at once. A single ratio is enough when the increment is at rounding. No estimate is below twice 8 units of roundoff times the same numbers. The part of the turn in the shift comes in by the lever only.
- **Lever:** the increments of the translation are those of one point, and a turn that is still to come moves the others by more. The caller gives the largest distance of the data from that point; the estimated rest of the translation contains that distance times the rest of the rotation, so that it holds for every point of the data and for the translation of the pose.
- **Step of Newton:** `StopMonitor::update_with` takes a function that gives the step of Newton (`Next::Whole`, or `Next::Checked` for REQ-012), or the next step of a run that has no such step (`Next::Part`), or nothing. A Gauss-Newton step leaves out the curvature times the distances, so that it is too short in a flat valley, and a slow part of the motion can hide behind faster ones.
  - **Feature fits** measure the curvature (`newton.rs`): the fit is moved by 1e-5 of the size of the data to both sides along each free direction, and the differences of the gradients are taken, or by 1e-7 where the first is not positive definite.
  - **The surface fit** puts it together from every point (`icp/curve.rs`): each point is moved by 1e-7 of the size of the data along two directions across the vector to its foot, and the foot is searched again. That is two searches for any number of directions. Points next to an edge or a corner are also moved the other way, and the mean counts, because the pull has a kink there. When a step of Newton is not taken, or the next one is more than half as long, the kinks are closer than the move, and from then on it is 32 times smaller, down to 10,000 times the rounding of a coordinate. A sample of the points will not do: in a flat valley two large parts cancel to a small rest, and a sample gets that wrong. A point that goes over to another face within the small step counts as on a plane, and other points can change their face on the way to the minimum. So this curvature is checked (REQ-012).
  - Where the curvature is not positive definite, or a direction is held by no more than the rounding of the coordinates, there is no step: the pose is on a saddle, or a direction is open. With a limit on the distance or an outlier policy the points that take part at that pose do.
- **Without it:** `solve_elements` shows its next step where fewer directions are held than free, or where one is held by too little to show in the curvature (`near_rank_threshold`), and looks for a better place around the end. `StopMonitor::update` is for callers without any such step; nothing confirms their end.
- **Change of method:** `StopMonitor::restart` forgets the increments, because those of another way to step say nothing about the next.
- **Algorithm:** relative change = |f_k - f_{k-1}| / max(|f_{k-1}|, 1e-300); comparisons in total order; NaN in any input is an error `nan_in_iteration`.
- **Errors:** `invalid_stop_criteria`, `nan_in_iteration`.
- **Determinism:** D0.
- **Performance budget:** negligible (constant time per update).
- **Crate:** `fid-align-solve` (kernel layer; provisional name).

## Test fixtures

`fixtures/aln/bfit/stop-traces.json`: hand-written traces (converging by increment, stalled, diverging, plateauing, oscillating) with expected verdicts. Project-authored, CC-BY-4.0.

## Build prompt

> In the kernel crate `fid-align-solve`, implement `StopCriteria` and `StopMonitor` for iterative best-fit.
> Requirements: criteria `max_iterations` (default 100), `translation_tol` (1e-9 m), `rotation_tol` (1e-9 rad), `objective_rel_tol` (1e-12), `divergence_window` (5), all settable; validation rejects negatives, NaN, `max_iterations` of 0 or above 100,000 with `invalid_stop_criteria` naming the field. Verdicts: converged by increment (both increments and both estimated rests within tolerance, REQ-002 and REQ-007), stalled (REQ-008), stopped at max iterations, stopped on divergence (objective rising for `divergence_window` iterations). Track the best (lowest objective) iteration; on a `stopped` verdict, callers create the alignment with status `not_converged`, the reason and the best pose. Declare criteria names, units and defaults in each iterative command's registry manifest.
> Acceptance: fixture `fixtures/aln/bfit/stop-traces.json`; tests for each verdict path and iteration number, best-pose tracking on divergence, invalid criteria, manifest listing.
> Constraints: KNP-1 (total-order comparisons, NaN is an error); no panic, no unwrap/expect, no unsafe; determinism D0.

## Open questions

- **Why the safety factor is 2:** near the minimum the step of Newton is the whole way, and what it leaves out goes with the square of the distance. The factor covers a curvature that changes by half on the way. For REQ-007 it covers a `q` that still rises half way to 1, and there is no estimate when the ratios of the run itself rise by more than that. Both are estimates and no proven bounds: what they cannot see is listed in D-092.
- **The estimate is about the iteration, not about the rounding of the data.** Where little holds the part, the rounding of the points is worth more than the estimate says. In the tests that was up to 4e-14 m, against an estimate of 5e-15 m.
- **Points on the corners of a mesh, `point_to_point`:** the pull has a kink at the solution in every direction, and the estimate can be too small. Of 1,500 runs each with 9 to 25 such points and nothing else, up to 10 were further off than stated, by up to 4 times, and none by more than the tolerance (1e-9 to 1e-6). With 4 points, which hardly hold a part, 12 of 1,500 runs ended `ok` and 2 of these were 3.5e-6 m off at a tolerance of 1e-6. `point_to_plane` was within its estimate in all of them.
- **A tolerance below the rounding of the data**, 0 for instance, can no longer be met. The run ends `stopped(stalled)` as soon as only rounding is left, and the advice says why. The two North Star fits asked for 1e-14 and now ask for 1e-12, which is what they check the result against.
- `cloud.register_global@1` (`fid-scan-cloud`) uses the same monitor and so the same rule. It got version 1.1.0 of its algorithm for that. It has no full step to confirm its end (REQ-010), so it can end too early behind a fast part of the motion, does not state the estimated rest yet, and assumes coordinates of up to 1 m.
- **AC-5 obligation on ALN.BFIT.ICP.CMD (REQ-ALN.BFIT.ICP.CMD-006):** the command `align.run_bestfit@1` does not exist yet. When it is built, its registry manifest entry must emit `fid_align_solve::STOP_CRITERIA_DECL` as its `convergence` block (with `iterative: true`), and CI must then run `cargo xtask convergence-check` on the real exported manifest. Until then AC-5 is checked against the reference manifest `fixtures/aln/bfit/stop-manifest.json`.
- **As built (#570):** module `fid_align_solve::stop`.
  - `StopMonitor::new(criteria, start_objective)`: the start pose's objective is iteration 0, so iteration 1 can be a rise (AC-2's divergence at iteration 5) and the start pose can be the lowest-objective pose (REQ-004). `new` stores `-0.0` tolerances as `+0.0`.
  - Rule order when several rules fire in one iteration: `stopped(diverged)`, then `converged(increment)`, then `converged(objective)`, then `stopped(max_iterations)`. A run whose objective rose `divergence_window` times is never reported converged; a run converging on its last allowed iteration is converged.
  - Error codes beyond `invalid_stop_criteria` and `nan_in_iteration`: `invalid_iteration_value` (an infinite input or a negative increment), `stop_bad_iteration` (iterations must run 1, 2, 3, ...), `stop_monitor_finished` (no update after a terminal verdict), `unknown_stop_criterion` and `duplicate_stop_criterion` (`StopCriteria::from_settings`). Infinite tolerances and a `divergence_window` of 0 are also `invalid_stop_criteria`.
  - `max_iterations` and `divergence_window` are `u64` in `1..=100_000`; a negative or non-integral value is refused by `from_settings`, which takes the values as `f64` the way the command receives them.
- **History criterion names (maintainer decision, #570 review):** the stopping criterion recorded in the ALN.QA.HIST history is always a declared criterion name: `converged(translation_tol)` for the increment rule (which uses both increment tolerances), `converged(objective_rel_tol)`, `limit(max_iterations)`, `diverged(divergence_window)`. The verdict texts of REQ-002 and REQ-003 (`converged(increment)`, ...) are unchanged; only the history name is the declared criterion. Renamed before any history is stored.
- **Rule order after D-092** (the notes above that name `converged(objective)` are of before it; no run ends with that any more): `stopped(diverged)`, `converged(increment)`, `stopped(stalled)`, `stopped(max_iterations)`. The history name of `stopped(stalled)` is `limit(objective_rel_tol)`.
- **Converged pose worse than the start:** a converged run uses its last pose (REQ-004 applies the lowest-objective pose only to `stopped`), and that pose can have a higher objective than the start pose (for example after a rise run shorter than `divergence_window`). ALN.BFIT.ICP.LOOP and ALN.BFIT.FEAT.SOLVE decide whether to warn on it; `StopMonitor::best()` gives the lowest-objective iteration for the comparison.

## Change log

- 2026-11-24 (review of #570, maintainer decision): history criterion names renamed from `converged(increment)` / `converged(objective)` to `converged(translation_tol)` / `converged(objective_rel_tol)`, so every name is a declared criterion; the ALN.QA.HIST AC-2 example follows (maintainer waiver: cross-leaf). No REQ ID was renumbered.

## Children

_Leaf: none._
