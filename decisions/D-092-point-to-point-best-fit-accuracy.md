---
id: D-092
title: Point-to-point best-fit and the accuracy criterion
status: open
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

**From stopping early.** An iteration shrinks the error by a factor q. After a last step d the error that is left is `d q / (1 - q)`. With q taken from the last two steps of the run's own history this predicts the rotation error within 2 % on every case that ends `ok`. The test `what_point_to_point_leaves_follows_from_its_history` runs all 12 cases with 1,000 of their points, and two of them with a higher limit. The table is from these; with so few points prismatic-3 ends `ok` too, after exactly 100 iterations. The translation error agrees with its estimate only in size (up to 11 % more), because the steps are measured at another origin. In one run with the full clouds the three cases that end `ok` at the default limit agreed as well:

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

## Recommendation

Refuse a fixed bound, for the reason above. Take the second option: ALN.BFIT.STOP estimates q from the last steps and ends `ok` only when what is left is within the tolerances. AC-2 then asks for `not_converged`, or `ok` within 1e-9 m and 1e-9 rad. Until that is built the leaf stays without `built_in`, and nothing says that point to point is accurate to 1e-9.

Apart from that, point people to point to plane: it should be what a person gets when no metric is named, and the `not_converged` message of point to point should suggest it. Acceleration can be its own leaf if a user needs the metric.

AC-5 is met: the timing case with 1,000,000 points and triangles gives the same result with 1 and with 8 threads. It took 16 s on 4 cores that are not reference hardware, against the budget of 5 s, so REQ-007 stays unverified.
