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

The counts are from one run over all 12 cases; the test that stays in the repository runs one case of each family.

Measured with 50,000 points and the default tolerances of 1e-9, limit raised to 300:

| Case | RMS after 10 | after 100 | End |
|---|---|---|---|
| prismatic-0 | 52 µm | done | converged after 65 iterations, 14 s |
| cylinder-0 | 40 µm | 0.29 µm | converged after 252 iterations, 61 s |
| freeform-0 | 113 µm | 84 µm | not converged after 300, still 69 µm, 53 s |

(The first column is the state after 11 iterations. Times are for one thread at optimisation level 2, three cases side by side.)

So `ok` does not mean 1e-9 here. When a run shrinks its error by a factor q per iteration, a last step d leaves an error of about d q / (1 - q), several times the tolerance that stopped it. The translation errors of the 3 cases were below 6e-12 m.

## Options

| Option | For | Against |
|---|---|---|
| AC-2 asks for `not_converged`, or `ok` within 1e-9 m and 1e-8 rad | True to the method; what the code does now | Point to point stays weak on smooth parts |
| Also estimate q and stop only when d q / (1 - q) is within the tolerance | `ok` would mean what it says | A change to ALN.BFIT.STOP and to every recorded run |
| Accelerate it (for example Anderson acceleration, with a fallback step) | Would meet AC-2 on more cases | More state to certify and replay; no proof for the freeform case |
| Raise the default limit | Simple | Minutes per run, and freeform still fails |

## Recommendation

The first option now, the second as a change of ALN.BFIT.STOP, and to point people to point to plane: it should be what a person gets when no metric is named, and the `not_converged` message of point to point should suggest it. Acceleration can be its own leaf if a user needs the metric. Until this is decided the leaf stays without `built_in`.

AC-5 is met: the timing case with 1,000,000 points and triangles gives the same result with 1 and with 8 threads. It took 16 s on 4 cores that are not reference hardware, against the budget of 5 s, so REQ-007 stays unverified.
