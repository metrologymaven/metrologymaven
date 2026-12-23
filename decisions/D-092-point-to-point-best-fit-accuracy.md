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

_Open._ The second option was accepted on 2026-12-22 under conditions, and that was withdrawn the same day after a counterexample: with two modes (q 0.5 and 0.999) an estimate from successive ratios gave `ok` with 3e-8 left. Three reviews found more (below). The rule built after them, that the step of Gauss and Newton from the final pose has to confirm the end, was accepted in substance the same day. The third review then showed that this step can be too short itself, so it is the step of Newton now. What follows is the proposal as it is built.

1. **ALN.BFIT.STOP** ends `ok` only when both hold (REQ-002, -010):
   - **The last step is within the tolerances,** for shift and rotation.
   - **What is left is within them too.** From the pose just reached the fit calculates the step of Newton. It has the curvature of the distances in it, so that near a minimum it is the whole way and not a part of it. For features, twice that step is the estimated rest. The surface fit takes the step first and calculates the next one, n1 after n0. If the curvature is right that is far shorter, and by how much says what is left: `2 n1 / (1 - n1 / n0)`. A step that is rounding needs no check. If there is no such step, because the pose is on a saddle or a direction is open, there is no `ok`.
   - The curvature is put together from every point of a scan, with two more searches for the feet, and two for the points next to an edge. For features the fit is moved a little to both sides along each free direction.
   - **The step is also taken.** When the ordinary steps shrink by less than half, or the end is not confirmed, it is the next step, unless it raises the objective. So a flat valley no longer takes hundreds of steps.
   - **Without such a step** the ratio q of successive steps has to do: `2 s q / (1 - q)`, s the last step and q the largest of the last three ratios. There is no estimate, and so no `ok`, when q is 1 or more, when the newest ratio is above an earlier one by more than `(1 - q) / 2`, or with fewer than two ratios. This holds for `scan.reg.global_p2plane`, and for feature fits of which a direction is not held (REQ-007, -011).
2. **`converged(objective)` is gone.** It ended a run when the objective did not change, without a look at the steps. No run ends with it any more; it is only read from older records.
3. **Steps at the rounding of the data** are not taken for 0. When two in a row are at rounding, the run is at rest and the estimate is `2 s / (1 - q)`. So a scan that is aligned already ends `ok` after 2 to 4 steps, and not `not_converged` for want of ratios. No estimate is below twice 8 units of roundoff of the coordinates, 1.8e-15 for a part of 1 m at the origin. Far from the origin it grows with the square of the distance divided by the size of the part: 2.9e-10 m for a part of 1 m at 300 m along each axis, where the true error was 9.2e-12 m.
4. **REQ-ALN.BFIT.STOP-002 changes:** it asked for an increment or an objective that is small enough.
5. **A run without `ok`** gives the best pose so far, `not_converged`, and what would help. The output states the estimated rest for shift and rotation, and says that it is an estimate and no proven bound.
6. **Point to point takes faster steps** (ALN.BFIT.ICP.LOOP REQ-009) once the ordinary one is slow. **The objective stays the same,** the sum of the squared distances, and so does its gradient. The squared distance to the nearest point has the gradient `2 (y - q)`, inside a face, at an edge and at a corner alike, and every one of these steps uses exactly that. They differ only in how much they hold a point back along the surface. A step that raises the objective by more than the rounding of the coordinates explains, or fails in any way is not taken; the ordinary step is, which never raises it.
7. All best-fits get a new algorithm version, 1.1.0, because runs with the same input can take other steps than before. So do `align.prealign.global`, which refines its candidates with the best-fit, and `scan.reg.global_p2plane`, which uses the same monitor. The latter has no step of Newton yet. A definition that was saved from an older version is refused when it is recalled (`method_unavailable`), as ALN.MODEL.LIB demands, and says to run the method again. Residuals of an older best-fit are not calculated again (`algorithm_changed`).
8. Point to plane is what a person gets when no metric is named.

## What the review of the first code found

| Finding | Now |
|---|---|
| **The faster step had another objective at shallow edges.** It took a vector up to 1.4e-3 rad off the normal for the normal. On a box with a ridge of 1e-3 rad two of five runs ended `ok`, 5.8e-6 rad off | The gradient is exact everywhere. All 20 runs on such ridges are at the minimum that an independent method finds |
| **`ok` too early:** on a smooth part with 10 µm of noise and a tolerance of 1e-5, 7.9e-3 rad off with an estimate of 2.5e-7 | In 1,800 runs on boxes and in the 356 `ok` runs on curved faces that have a known answer, tolerances 1e-4 to 1e-9, none is further off than its estimate. The largest ratio is 0.56 |
| **Points beyond sharp edges** went round in circles: 15 of 60 runs `ok`, where the version before had 59, though many of those were up to 3e-8 rad off | 60 of 60, after about 7 steps |
| **An error in a try of the faster step ended the run** | The ordinary step is taken |
| **Exact parts far from the origin** ended `not_converged` with point to plane | They are `ok` again up to 1000 m for a part of 4 m |
| Second review: **a slow part behind a fast one,** `ok` with 9e-9 m left and 6e-10 m stated | All 120 runs of that grid end `ok` in the middle |
| Third review: **two sections with their own rates,** `ok` with up to 1.03e-8 m left and 5e-10 m stated. The step of Gauss and Newton leaves out the curvature times the distances and is too short by the factor `1 - q` | All 2,880 runs of its grid, tolerance 1e-9, and all 800 with coarser tolerances end `ok`, none is off by more than the tolerance |
| Third review: **far from the origin** point to point ended `not_converged` too often: 100 m from the origin 44 of 60 runs were `ok` | 60 of 60 with coordinates of up to 100 m and 1e-9, or of up to 300 m and 1e-6. At 300 m and 1e-9 the rounding is above the tolerance, and all 60 say so |
| Fourth review: **the curvature came from 4096 points at most.** With more points, 2 of the 12 benchmark clouds with 50,000 points and most runs on a shaft with 9,000 points ended `not_converged`, point to point; others ended `ok` up to 1.8e-5 m off with 1e-6 m stated | Every point counts. All 12 clouds and all these runs end `ok`, and the runs that were off are within the tolerance and the estimate |
| Fourth review: **points just before an edge** counted as if they were beyond it, `ok` with 4e-8 m left and 1e-10 m stated | The small step is 100 times smaller, and the check by the next step is new. Off by less than 1e-17 m |
| Fourth review: **a single feature, or features in a row,** ended `not_converged` | They end `ok` |
| A walk with a STEP part, 2026-12-22: **scan points on sharp edges,** point to plane went back and forth between two poses. The distance along the normal jumps when a foot comes from a face to an edge. On a box with rows of points on its edges and noise 0 to 11 of 20 runs were `ok` | At an edge or a corner the distance is that to the edge or the corner. All 480 runs of both metrics end `ok`. With 7 to 30 points at random near edges point to plane ends `ok` in 71 of 80 runs, where it was 40 |
| The same with an STL scan of a box, 2026-12-22, whose points are off by the 4 nm of single precision: point to plane did not settle within 100 steps, and point to point took up to 42 | The small step gets smaller where the kinks are closer than that, and a step that raises the objective is not taken next to edges. Both metrics settle in at most 12 steps, and on the box above with 0.1 nm to 1 mm of noise in all 720 runs |
| Sixth review: **a body whose faces miss an edge** by more than 1 µm, as exchanged files have, was refused as soon as a point was next to that edge | The edge counts with the distance to it, and its normal comes from a face that has one there |
| Fifth review: **points exactly on the corners of a coarse mesh** ended `not_converged` in up to 92 of 400 runs, at the answer | Points next to an edge are moved to both sides for the curvature. All 2,000 runs with point to plane end `ok`, and 1,997 of 2,000 with point to point |
| Third review: **wrong advice,** "a direction is open" where none was | It is given only where nothing holds the part |

The tests are in `tests/bfit_edges.rs` and `tests/bfit_valley.rs` of `fid-align-solve`.

## What it cannot see

Tried in `tests/bfit_valley.rs`, `tests/icp_loop.rs` and `tests/stop.rs`:

| Attempt | What happens |
|---|---|
| **Sliding part:** a flat part on a flat face, point to point, no locks | The pulls come to rest after a few steps. There is no step of Newton, because two shifts and a turn are open. The run is `not_converged`; with the open directions locked it is `ok` |
| **Flat valley:** a shaft scanned 10 to 50 µm too large or too small, on arcs of 1 to 29 degrees to each side of the top, height locked. Only the curvature holds it sideways | Of 140 runs 114 end `ok`, all at a minimum, within 1e-9 m and the estimate |
| **Saddle:** the same shaft scanned too small on a narrow arc. The middle is no minimum, and the part tips to one side | It could twist on from there, which the version before did not see and called `ok`. These 26 runs end `not_converged`; those that come to rest say that nothing holds the part. In the two runs where the part does rest on one side, nothing tells that the other side is as good |
| **Rounding of the points,** where little holds the part | The estimate is about the iteration. The points themselves are rounded, and in a flat valley that is worth up to 4e-14 m, with 5e-15 m stated |
| **A minimum that is only one in a small neighbourhood,** below 1e-7 of the size of the part | Counts as a minimum. A few points change to another face next to it |
| **A curvature that is wrong in one direction by a large factor,** while another direction still shrinks | The check by the next step sees the longer of the two. It was found with points on the corners of a mesh only, see ALN.BFIT.STOP |
| **Point to plane at the edges of a coarse mesh** | A few points change their face from step to step, and the run goes back and forth between two poses, 8e-6 rad apart on a shaft with 24 facets. This is as before; such a run ends `not_converged`: 6 of 30 at worst (counted before the step of Newton) |

So `ok` says that the run came to rest at a minimum near the start, as far as its own steps can tell. It does not say that this is the lowest minimum, nor that the points are enough to hold the part: that is the condition number of [ALN.QA.COND](../spec/aln/qa/cond/NODE.md).

## Measured after the change

All 12 cases with 1,000 points each, default limit and tolerances, clean and with 10 µm of noise: 48 runs of both metrics end `ok` after 4 to 6 iterations. Point to point needed 65 iterations and more before, or did not end. On the noisy clouds both metrics end at the same objective.

**402 random scans** (2026-12-22): a box of 60 x 40 x 20 mm, a stepped turned part with 64 facets (its turn about the axis locked) and a plate of 100 x 60 x 1.5 mm, meshes as the reference, about 1,000 to 200,000 points on a grid that reaches the edges and corners or at random, 0 to 20 µm of noise, every third with a bump of 0.3 mm, turned by up to 0.01 rad and moved by up to 0.5 mm, single precision as in an STL file, default limit and tolerances. All 771 fits end `ok`, after 14 steps at most, 6 on average. The largest distance of a point from its true place, scans without a bump: 0.9 nm without noise, 0.6 µm with 1 µm, 1.7 µm with 5 µm and 5.1 µm with 20 µm; the turned part, whose facets cannot follow the locked turn, 0.55 µm without noise. With the bump, which pulls the fit, 7.7 µm. The scans are made up, not measured.

**504 more with a bump of 0.02 to 0.45 mm** on each, 4 or 10 mm in radius, the parts turned by 0.5 degrees and moved by up to 0.6 mm, because the solver before this decision ended `not_converged` on such a block: all 966 fits end `ok`, after 13 steps at most. The bump pulls a place by up to 39 µm.

**Against the independent answers** (suite `ors-aln` 0.3.0, test not yet in the repository), default limit and tolerances: all 18 runs end `ok`. The suite allows 1e-8, and the errors are below a hundred-thousandth of that:

| Case | Plane: steps | shift (m) | turn (rad) | Point: steps | shift (m) | turn (rad) |
|---|---|---|---|---|---|---|
| bestfit.block | 4 | 6e-17 | 3e-16 | 7 | 9e-17 | 2e-16 |
| bestfit.cylinder | 5 | 6e-17 | 4e-16 | 6 | 8e-17 | 3e-16 |
| bestfit.freeform | 4 | 1e-15 | 2e-15 | 6 | 5e-14 | 7e-14 |
| bestfit.spheres | 6 | 7e-16 | 3e-16 | 6 | 7e-16 | 3e-16 |
| bestfit_constrained.all_rotations | 4 | 6e-16 | 9e-17 | 4 | 4e-15 | 9e-17 |
| bestfit_constrained.one_rotation | 5 | 3e-16 | 7e-16 | 8 | 6e-16 | 1e-15 |
| bestfit_constrained.one_translation | 6 | 4e-16 | 8e-16 | 7 | 4e-16 | 1e-15 |
| bestfit_constrained.translation_plane | 6 | 1e-16 | 6e-16 | 7 | 6e-16 | 3e-15 |
| bestfit_constrained.weighted_regions | 4 | 3e-16 | 9e-16 | 7 | 9e-16 | 1e-15 |

The true error is at most 0.65 of the stated rest. The exception is `bestfit.freeform` with point to point: 5e-14 m with 4e-15 m stated. That is rounding, as above. The estimate for the shift contains the estimated turn times the largest distance of the data from the origin of the lock frame, so that it holds for the whole part.

The large surface case of the suite ends `ok` too, off by 6e-17 m and 3e-16 rad: 4 iterations with point to plane, 6 with point to point. It took 172 s and 378 s while other tests ran on the same 4 cores, so these times are no measurement. The large feature case takes 4 iterations and 4 s.

A run that asks for less than the rounding allows ends `stopped(stalled)` with an advice that says so. Two North Star fits asked for 1e-14 and now ask for 1e-12; the limits that they check the results against are unchanged.

AC-5 is met: the timing case with 1,000,000 points and triangles gives the same result with 1 and with 8 threads. It took 16 to 20 s on 4 cores that are not reference hardware, against the budget of 5 s, so REQ-007 stays unverified.
