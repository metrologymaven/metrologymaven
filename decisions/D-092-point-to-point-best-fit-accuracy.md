---
id: D-092
title: Point-to-point best-fit and the accuracy criterion
status: proposed
raised_by: ALN.BFIT.ICP.LOOP AC-2 on the benchmark corpus
blocks: [ALN.BFIT.ICP.LOOP]
decide_by: 2027-01-31
updated: 2026-12-22
---

# D-092: Point-to-point best-fit and the accuracy criterion

## Question

[ALN.BFIT.ICP.LOOP](../spec/aln/bfit/icp/loop/NODE.md) AC-2 asks that point-to-point best-fit recover every noise-free benchmark case within 1e-9 m and 1e-9 rad. Is that the right demand?

## Context

Point to plane meets it: all 12 cases, at tight and at the default stopping criteria, 8 to 10 s for the corpus with its noisy copies on 4 cores. Point to point does not: at the default criteria (limit 100, tolerances 1e-9) 9 of the 12 cases end `not_converged`. The other 3, all prismatic, end `ok` with a rotation error of 3.5e-9 to 4.4e-9 rad, above the 1e-9 rad of AC-2. With tolerances of 1e-13 none of the 12 is done after 100. It is not stuck. It gains a constant factor per iteration, because each step only pulls the points towards their present foot points and sliding along the surface costs it nothing to leave undone.

Measured with 50,000 points and the default tolerances of 1e-9, limit raised to 300:

| Case | RMS after 10 | after 100 | End |
|---|---|---|---|
| prismatic-0 | 52 µm | done | converged after 65 iterations, 14 s |
| cylinder-0 | 40 µm | 0.29 µm | converged after 252 iterations, 61 s |
| freeform-0 | 113 µm | 84 µm | not converged after 300, still 69 µm, 53 s |

(The first column is the state after 11 iterations. Times are for one thread at optimisation level 2, three cases side by side.)

## Where the error comes from

**Not from the number format.** A coordinate of 0.2 m is rounded by at most 1.4e-17 m, which over the size of these parts (0.03 m and more) is below 1e-15 rad. Point to plane shows it: it ends within 1e-12. So no bound near 1e-9 or 1e-8 follows from the format, the size of the coordinates and the condition of the point set.

**From stopping early.** An iteration shrinks the error by a factor q. After a last step d the error that is left is `d q / (1 - q)`. With q taken from the last two steps of the run's own history this predicts the rotation error within 2 % on every case that ends `ok`. The table is from runs with 1,000 points of each of the 12 cases, two of them with a higher limit, made before the change below; with so few points prismatic-3 ends `ok` too, after exactly 100 iterations. The translation error agrees with its estimate only in size (up to 11 % more), because the steps are measured at another origin. In one run with the full clouds the three cases that end `ok` at the default limit agreed as well:

| Case | q | Last step (rad) | Predicted (rad) | True error (rad) |
|---|---|---|---|---|
| prismatic-1 | 0.834 | 8.8e-10 | 4.4e-9 | 4.4e-9 |
| prismatic-3 | 0.863 | 8.9e-10 | 5.6e-9 | 5.6e-9 |
| cylinder-0, limit 500 | 0.947 | 9.7e-10 | 1.8e-8 | 1.8e-8 |
| freeform-2, limit 500 | 0.971 | 9.9e-10 | 3.3e-8 | 3.3e-8 |

Reference cases that were calculated independently (suite `ors-aln` 0.3.0 of UNC.ORS.ALN, compared on 2026-12-22, test not yet in the repository) show the same: with the limit raised to 5000, point to point ends `ok` on `run_bestfit.block` 1.2e-7 rad and on `run_bestfit.cylinder` 1.1e-7 rad away from the answer. Point to plane is within 2e-12 rad on all nine surface cases.

So a run that stops at a tolerance of 1e-9 is off by `q / (1 - q)` times that. On a smooth part q comes near 1 (0.997 and more on three freeform cases, which are not done after 1000 iterations), and **no fixed number bounds the error**. The 1e-8 rad that this decision proposed first was fitted to three cases and is wrong: the last two rows are above it.

## Options

| Option | For | Against |
|---|---|---|
| AC-2 asks for `not_converged`, or `ok` with an error of at most `d q / (1 - q)` from the history | Derived, and what the code does now | `ok` is still up to 30 times the tolerance off, and only who reads the history knows |
| Stop only when `d q / (1 - q)` is within the tolerance | `ok` says more than that the last step was small. On the cases above AC-2 holds for the rotation; the shift can still be 1.7e-8 m off, unless the estimate covers the lever of the part | A change to ALN.BFIT.STOP; recorded runs with the default criteria get another result, so it needs a new algorithm version |
| Accelerate it (for example Anderson acceleration, with a fallback step) | Would meet AC-2 on more cases | More state to certify and replay; no proof for the freeform case |
| Raise the default limit | Simple | Minutes per run, and freeform still fails |

## Decision

_Open._ The second option was accepted on 2026-12-22 under conditions, and that was withdrawn the same day after a counterexample: with two modes (q 0.5 and 0.999) an estimate from successive ratios gave `ok` with 3e-8 left. A review of the first code found more (below). What follows is the proposal as it is built now.

1. **ALN.BFIT.STOP** ends `ok` only when all three hold (REQ-002, -007, -010):
   - **The last step is within the tolerances,** for shift and rotation.
   - **The estimated rest is within them too.** It is `2 s q / (1 - q)`, s the last step and q the largest of the last three ratios of successive steps. The factor 2 is the safety factor. It covers a q that still rises half way to 1. There is no estimate, and so no `ok`, when q is 1 or more, when the newest ratio is above an earlier one by more than `(1 - q) / 2`, or with fewer than two ratios.
   - **The full step from the final pose confirms it.** That is the step of point to plane, or of Gauss and Newton on the distances: it goes in all free directions at once to where the linearised distances are smallest. It is calculated and not taken, which needs no new correspondences. Its ratio to the last step counts as the newest one, and with that the same estimate is made again: `2 n + 2 n q / (1 - q)`, n the full step. That has to be within the tolerances. It catches what the steps before cannot show: a slow direction behind a fast one, and a step that is short by chance. Where there is no such step because a direction is open, there is no `ok`.
2. **`converged(objective)` is gone.** It ended a run when the objective did not change, without a look at the steps. No run ends with it any more; it is only read from older records.
3. **Steps at the rounding of the data** are not taken for 0. When two in a row are at rounding, the run is at rest and the estimate is `2 s / (1 - q)`. So a scan that is aligned already ends `ok` after 2 to 4 steps, and not `not_converged` for want of ratios. No estimate is below twice 8 units of roundoff of the coordinates, 1.8e-15 for a part of 1 m at the origin. Far from the origin it grows with the square of the distance divided by the size of the part: 2.9e-10 m for a part of 1 m at 300 m along each axis, where the true error was 9.2e-12 m.
4. **REQ-ALN.BFIT.STOP-002 changes:** it asked for an increment or an objective that is small enough.
5. **A run without `ok`** gives the best pose so far, `not_converged`, and what would help. The output states the estimated rest for shift and rotation, which covers the confirming step, and says that it is an estimate and no proven bound.
6. **Point to point takes faster steps** (ALN.BFIT.ICP.LOOP REQ-009) once the ordinary one is slow. **The objective stays the same,** the sum of the squared distances, and so does its gradient. The squared distance to the nearest point has the gradient `2 (y - q)`, inside a face, at an edge and at a corner alike, and every one of these steps uses exactly that. They differ only in how much they hold a point back along the surface. A step that raises the objective by more than the rounding of the coordinates explains, or fails in any way is not taken; the ordinary step is, which never raises it.
7. All best-fits get a new algorithm version, 1.1.0, because runs with the same input can take other steps than before. So do `align.prealign.global`, which refines its candidates with the best-fit, and `scan.reg.global_p2plane`, which uses the same monitor. The latter has no confirming step yet. A definition that was saved from an older version is refused when it is recalled (`method_unavailable`), as ALN.MODEL.LIB demands, and says to run the method again. Residuals of an older best-fit are not calculated again (`algorithm_changed`).
8. Point to plane is what a person gets when no metric is named.

## What the review of the first code found

| Finding | Now |
|---|---|
| **The faster step had another objective at shallow edges.** It took a vector up to 1.4e-3 rad off the normal for the normal. On a box with a ridge of 1e-3 rad two of five runs ended `ok`, 5.8e-6 rad off | The gradient is exact everywhere. All 20 runs on such ridges are at the minimum that an independent method finds |
| **`ok` too early:** on a smooth part with 10 µm of noise and a tolerance of 1e-5, 7.9e-3 rad off with an estimate of 2.5e-7 | In 1,800 runs on boxes and in the 356 `ok` runs on curved faces that have a known answer, tolerances 1e-4 to 1e-9, none is further off than its estimate. The largest ratio is 0.56 |
| **Points beyond sharp edges** went round in circles: 15 of 60 runs `ok`, where the version before had 59, though many of those were up to 3e-8 rad off | 60 of 60, after about 7 steps |
| **An error in a try of the faster step ended the run** | The ordinary step is taken |
| **Exact parts far from the origin** ended `not_converged` with point to plane | They are `ok` again up to 1000 m for a part of 4 m |

The tests are in `tests/bfit_edges.rs` of `fid-align-solve`. All three fail on the first code.

## What it cannot see

Tried in `tests/bfit_valley.rs`, `tests/icp_loop.rs` and `tests/stop.rs`:

| Attempt | What happens |
|---|---|
| **Sliding part:** a flat part on a flat face, point to point, no locks | The pulls come to rest after a few steps. No full step exists, because two shifts and a turn are open. The run is `not_converged`; with the open directions locked it is `ok` |
| **Flat valley:** a shaft scanned 10 to 50 µm too large or too small, on arcs of 1 to 29 degrees to each side of the top, height locked. Only the curvature holds it sideways | In 140 runs none ends `ok` further from a minimum than it says. Where the valley is too flat the run ends `not_converged` |
| **Two minima:** the same shaft scanned too small on a narrow arc | The middle is no minimum. The part tips to one side, `ok`, and nothing tells that the other side is as good |
| **A slow part behind a fast one:** the shaft scanned too small, with points on its end face. Length and tilt settle in two steps, sideways a step makes 1 to 10 % of the way | The second review found this: `ok` with 9e-9 m left and 6e-10 m stated, because only the length of the full step counted and not its ratio. Now none of 933 `ok` runs of its grid is off by more than the tolerance. Many need more steps, and those that do not get there within 100 end `not_converged` |
| **Two modes that both last, in the full steps too** (0.5 and 0.999, made-up numbers) | `ok` with 3e-8 left. The step of Gauss and Newton leaves out the curvature times the distances, and where that is large the step is too short by the factor `1 - q`. The run sees that as soon as the slow part is most of a step, but not before. In the fits tried, the fast directions are done after two or three steps |
| **Point to plane at the edges of a coarse mesh** | A few points change their face from step to step, and the run goes back and forth between two poses, 8e-6 rad apart on a shaft with 24 facets. This is as before; such a run ends `not_converged`: 6 of 30 at worst |

So `ok` says that the run came to rest at a minimum near the start, as far as its own steps can tell. It does not say that this is the lowest minimum, nor that the points are enough to hold the part: that is the condition number of [ALN.QA.COND](../spec/aln/qa/cond/NODE.md).

## Measured after the change

All 12 cases with 1,000 points each, default limit and tolerances, clean and with 10 µm of noise: 48 runs of both metrics end `ok` after 4 to 6 iterations. Point to point needed 65 iterations and more before, or did not end. On the noisy clouds both metrics end at the same objective.

**Against the independent answers** (suite `ors-aln` 0.3.0, test not yet in the repository), default limit and tolerances: all runs end `ok` and within 1e-8 m and 1e-8 rad. The table gives the true rest divided by the estimated one. It may never be above 1:

| Case | Plane: steps | shift | turn | Point: steps | shift | turn |
|---|---|---|---|---|---|---|
| bestfit.block | 4 | 0.008 | 0.05 | 7 | 0.01 | 0.16 |
| bestfit.cylinder | 4 | 0.004 | 0.01 | 6 | 0.02 | 0.11 |
| bestfit.freeform | 4 | 0.01 | 0.01 | 6 | 0.16 | 0.15 |
| bestfit.spheres | 5 | 9e-05 | 0.0002 | 6 | 0.005 | 0.008 |
| bestfit_constrained.all_rotations | 3 | 0.006 | 0.04 | 4 | 0.01 | 0.04 |
| bestfit_constrained.one_rotation | 4 | 0.01 | 0.03 | 7 | 0.08 | 0.15 |
| bestfit_constrained.one_translation | 5 | 0.11 | 0.46 | 6 | 0.05 | 0.23 |
| bestfit_constrained.translation_plane | 5 | 0.25 | 0.48 | 6 | 0.25 | 0.48 |
| bestfit_constrained.weighted_regions | 4 | 0.0008 | 0.003 | 7 | 0.06 | 0.19 |

The first version of the estimate failed on `bestfit_constrained.translation_plane`: the true shift was 18 times the estimate, because the estimate held only for the origin of the lock frame, not for the rest of the part. So the estimate for the shift now also contains the estimated turn times the largest distance of the data from that origin. The margin on these nine cases is a factor of 2, and it is a measurement, not a guarantee. A ratio near 0.5 is what the confirming step gives when it is exact, because the estimate is at least twice that step.

The large surface case of the suite ends `ok` too, with ratios of at most 0.14: 4 iterations and 135 s with point to plane, 6 iterations and 288 s with point to point (2 threads). The large feature case takes 4 iterations and 4 s.

A run that asks for less than the rounding allows ends `stopped(stalled)` with an advice that says so. Two North Star fits asked for 1e-14 and now ask for 1e-12; the limits that they check the results against are unchanged.

AC-5 is met: the timing case with 1,000,000 points and triangles gives the same result with 1 and with 8 threads. It took 16 to 20 s on 4 cores that are not reference hardware, against the budget of 5 s, so REQ-007 stays unverified.
