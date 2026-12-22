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
| Stop only when `d q / (1 - q)` is within the tolerance | `ok` means what it says: AC-2 holds for the rotation of every case that ends `ok`, and for the translation if the estimate is made at the centre of the part | A change to ALN.BFIT.STOP; recorded runs with the default criteria get another result, so it needs a new algorithm version |
| Accelerate it (for example Anderson acceleration, with a fallback step) | Would meet AC-2 on more cases | More state to certify and replay; no proof for the freeform case |
| Raise the default limit | Simple | Minutes per run, and freeform still fails |

## Decision

_Open._ The second option was accepted on 2026-12-22 under conditions, and that was withdrawn the same day after a counterexample: with two modes (q 0.5 and 0.999) an estimate from successive ratios gave `ok` with 3e-8 left. The code has what follows; it is to be replaced by a rule that confirms the end pose.

1. **ALN.BFIT.STOP** ends `ok` only when the last step and the *estimated rest* are within the tolerances (REQ-002, REQ-007). The estimate is `2 d q / (1 - q)`, q the largest of the last three ratios of successive steps. The factor 2 covers a q that still rises half way to 1. Steps that do not shrink, or shrink more slowly each time, give no estimate and so no `ok`. The output states the estimate for shift and rotation and says that it is no proven bound.
2. **A run without `ok`** gives the best pose so far, `not_converged`, and what would help.
3. **Point to point takes a faster step** once the ordinary one is slow (ALN.BFIT.ICP.LOOP REQ-009). It is the step of Gauss and Newton on the distances. **The objective stays the same:** where the foot of a point is inside a smooth face, the vector to it is along the normal, so its squared length is the squared distance along the normal, and the gradients of both forms with respect to the pose are equal. At an edge or a corner the row is taken along the distance instead. A step that raises the objective is not taken.
4. Both metrics, the feature fit and the element alignment get a new algorithm version, 1.1.0, because runs with the same input can take more steps than before.
5. Point to plane stays what a person gets when no metric is named.

## Measured after the change

All 12 cases with 1,000 points each, default limit and tolerances, clean and with 10 µm of noise: 48 runs of both metrics end `ok` after 4 to 6 iterations. Point to point needed 65 iterations and more before, or did not end. On the noisy clouds both metrics end at the same objective.

**Against the independent answers** (suite `ors-aln` 0.3.0, test not yet in the repository), default limit and tolerances: all runs end `ok` and within 1e-8 m and 1e-8 rad. The table gives the true rest divided by the estimated one. It may never be above 1:

| Case | Plane: steps | shift | turn | Point: steps | shift | turn |
|---|---|---|---|---|---|---|
| bestfit.block | 4 | 0.002 | 0.01 | 6 | 4e-06 | 3e-05 |
| bestfit.cylinder | 4 | 0.003 | 0.01 | 6 | 0.005 | 0.07 |
| bestfit.freeform | 4 | 0.009 | 0.01 | 6 | 0.004 | 0.005 |
| bestfit.spheres | 5 | 7e-05 | 0.0002 | 8 | 0.01 | 0.01 |
| bestfit_constrained.all_rotations | 3 | 0.006 | 0.006 | 4 | 0.01 | 0.006 |
| bestfit_constrained.one_rotation | 4 | 0.01 | 0.03 | 6 | 0.05 | 0.17 |
| bestfit_constrained.one_translation | 5 | 0.07 | 0.46 | 6 | 0.04 | 0.29 |
| bestfit_constrained.translation_plane | 5 | 0.16 | 0.48 | 6 | 0.16 | 0.48 |
| bestfit_constrained.weighted_regions | 4 | 0.0006 | 0.003 | 9 | 0.008 | 0.04 |

The two highest are cases with locked degrees of freedom. The first version of the estimate failed on `bestfit_constrained.translation_plane`: the true shift was 18 times the estimate, because the estimate held only for the origin of the lock frame, not for the rest of the part. So the estimate for the shift now also contains the estimated turn times the largest distance of the data from that origin. The margin on these nine cases is a factor of 2, and it is a measurement, not a guarantee.

The large surface case of the suite ends `ok` too: 4 iterations and 178 s with point to plane, 6 iterations and 226 s with point to point (2 threads, before the last change of the stopping rule, which only ends hopeless runs earlier). The large feature case takes 4 iterations and 4 s.

**The estimate is never below the rounding of the data**, about 1.4e-14 m and rad for a part of 1 m. A run that asks for less ends `stopped(stalled)` with an advice that says so. Two North Star fits asked for 1e-14 and now ask for 1e-12; the limits that they check the results against are unchanged.

AC-5 is met: the timing case with 1,000,000 points and triangles gives the same result with 1 and with 8 threads. It took 16 to 20 s on 4 cores that are not reference hardware, against the budget of 5 s, so REQ-007 stays unverified.
