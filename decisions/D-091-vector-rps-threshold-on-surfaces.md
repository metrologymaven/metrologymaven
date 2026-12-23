---
id: D-091
title: Change threshold of the vector RPS loop on surface data
status: accepted
raised_by: ALN.RPS.VECTOR.SURF AC-1
blocks: [ALN.RPS.VECTOR.SURF]
decide_by: 2027-01-31
updated: 2026-12-22
---

# D-091: Change threshold of the vector RPS loop on surface data

## Question

Which change threshold applies when [ALN.RPS.VECTOR.SURF](../spec/aln/rps/vector/surf/NODE.md) AC-1 asks for locked deviations of at most 1e-9 m?

## Context

REQ-ALN.RPS.VECTOR-003 stops the loop when no locked deviation changes by more than a threshold, 1e-6 m by default. REQ-ALN.RPS.VECTOR-005 asks for 1e-9 m on noise-free data. On a tessellated curved skin the measured counterparts slide along the facets, so the deviations settle by a factor per solve and not in one step. A change below 1e-6 m does not mean a deviation below 1e-9 m.

Measured on the fixture `panel_mesh.json`, start at identity (test `a_tighter_threshold_costs_few_solves`):

| Threshold (m) | Solves | Largest locked deviation (m) |
|---|---|---|
| 1e-6, 1e-7 | 3 | 2.1e-9 |
| 1e-8 | 4 | 4.5e-11 |
| 1e-9, 1e-10 | 5 | 1.8e-13 |
| 1e-11, 1e-12 | 6 | 4.0e-15 |
| 1e-13 | 7 | 1.1e-16 |

One solve gains about a factor of 50 to 250 here.

## Why a threshold on the change bounds the deviation

When every solve shrinks the deviations at least by the factor q, a solve that changed them by `d` leaves at most `d q / (1 - q)`. So a change of at most T leaves at most `T q / (1 - q)`, and less than T for every q below 1/2. The threshold that REQ-005 asks for is therefore 1e-9 m itself, not a number read from one panel. What has to be measured is only that q stays below 1/2.

Measured on three more panels, made in the test `the_change_threshold_bounds_the_deviation_on_other_panels`, about 0.1 degree and 1 mm off at the start. The factor differs from solve to solve; with the largest q of the run the formula bounds the deviation in every one of these runs:

| Panel | Largest q | Solves at 1e-6 / 1e-9 m | Largest locked deviation at 1e-6 / 1e-9 m |
|---|---|---|---|
| Bracket 120 x 80 mm, radius 80 mm, 8 x 8 cells, clamped near the middle | 0.08 | 4 / 6 | 1.6e-9 / 1.4e-12 m |
| Panel 2.4 x 1.4 m, radius 9 m, 24 x 24 cells, clamped at the corners | 0.005 | 3 / 4 | 5.0e-12 / 3.6e-15 m |
| The same, all clamps on one side | 0.003 | 3 / 4 | 3.6e-12 / 3.8e-15 m |

The default of 1e-6 m misses REQ-005 on the bracket too. The four panels are all made up; no scan of a real part was used.

**But q is an assumption.** Nothing in the loop checks it: it looks at the last change alone. On a made-up surface that slides more, a threshold of 1e-9 m gives `converged` with 2.4e-9 m left at q = 0.75 (limit 50) and with 3.2e-8 m left at q = 0.97 (limit 1000), as the review of 2026-12-22 found. So a tighter threshold alone is not enough.

## Noisy meshes

A line can meet another facet from solve to solve. Does the loop settle to 1e-9 m at all then? Measured on closed meshes whose vertices are moved at random by up to the noise along each axis, 20 seeds each, threshold 1e-9 m, limit 50:

| Mesh | Noise | Not settled | Most solves | Largest q |
|---|---|---|---|---|
| Bracket, cells of 15 mm | 0 / 10 / 50 / 200 µm | 0 of 80 | 6 / 6 / 6 / 6 | 0.08 / 0.08 / 0.08 / 0.09 |
| Bracket, cells of 1.9 mm | 0 / 10 / 50 / 200 µm | 0 of 80 | 4 / 5 / 7 / 14 | 0.01 / 0.02 / 0.12 / 0.57 |
| Panel, cells of 100 mm | 0 / 10 / 50 / 200 µm | 0 of 80 | 4 / 4 / 4 / 5 | 0.003 / 0.02 / 0.02 / 0.02 |
| Panel, cells of 20 mm | 0 / 10 / 50 / 200 µm | 0 of 80 | 3 / 4 / 4 / 6 | 0.001 / 0.01 / 0.02 / 0.09 |

All 320 runs settle. On a closed mesh the place where a line meets it moves without a jump, so a change of facet does not make the loop hop; q grows with the slope of the facets against the locked direction. The test `noisy_meshes_settle_as_well` keeps a part of this. Where the mesh has a hole or a step, the counterpart does jump; see the next section.

## Holes and steps next to a lock

Measured with the rule below, threshold 1e-9 m, limit 50, 20 µm of noise. The edge of a hole or a step is moved across the first lock from -1.5 to 1.5 mm in 121 places, with 3 seeds each: 363 runs per cell. The number is the most solves that a run took.

| Mesh | Plain | Hole 8 mm | Hole 20 mm | Step 0.2 mm, gap / wall | Step 1 mm, gap / wall |
|---|---|---|---|---|---|
| Bracket, cells of 15 mm | 6 | 6 | 6 | 7 / 20 | 8 / 36 |
| Bracket, cells of 1.9 mm | 5 | 6 | 6 | 6 / 14 | 7 / 25 |
| Sheet 0.6 x 0.4 m, cells of 5 mm | 4 | 4 | 4 | 5 / 5 | 5 / 5 |
| Panel, cells of 20 mm | 4 | 4 | 4, **4 runs did not settle** | 4 / 4 | 5 / 6 |

10,160 of 10,164 runs settle. In the four others the lock is 0.025 to 0.05 mm from the edge of a hole. It finds the surface at one pose and loses it at the next, so the run goes back and forth. It ends `not_converged`, names this lock and says to move or unlock it. A hole smaller than the cells of the mesh is not in the mesh (the hole of 8 mm in cells of 15 and 20 mm).

About half of the runs beside a hole end with that lock in the hole. It is excluded then, as before, and the seven others hold the part: `converged`, with the lock in the list `excluded`. A wall takes up to 36 solves, because on it the counterpart slides along its height.

All of these meshes are made up. No scan of a real part was used.

## Options

| Option | For | Against |
|---|---|---|
| Keep 1e-6 m; name a tighter threshold in AC-1 | No result changes | The default still misses REQ-005, and q stays unchecked |
| 1e-9 m for surface sources, looking at the last change alone | One or two more solves | `converged` with more than 1e-9 m left when q is above 1/2 |
| 1e-9 m for surface sources, and `converged` only when what is left is checked too | `converged` means what it says as far as a run can tell | New algorithm version; see below for what it cannot see |

## Recommendation

The third option. `converged` needs all of these:

1. The largest change is below the threshold and the excluded points are the same as before, as now.
2. **With exactly six locks,** every locked deviation itself is at most the threshold. Six locks can always be met, so a deviation that is left is an error that is left. This needs no estimate and does not depend on q.
3. **With more than six locks,** the deviations do not go to zero, so the estimated rest `2 c q / (1 - q)` has to be at most the threshold, by the rule of [D-092](D-092-point-to-point-best-fit-accuracy.md): c the last change, q the largest of the last three ratios, no estimate when the changes grow or shrink irregularly.

The defaults are 1e-9 m when a point has a surface source and 1e-6 m for hits, whose counterparts do not move. The limit stays 50. The result states the rest and that it is an estimate.

**What rule 3 cannot see:** a slow part of the motion that is still hidden behind a fast one. The decision below adds a check for that. The output therefore says `estimate` and never `bound`.

**Older projects.** A run of this command is opened by solving it again. So version 1.0.0 of the algorithm stays in the code with its rule and its default, and an event that names it is opened with it. New runs get 1.1.0.

## Decision

Accepted on 2026-12-22 by the coordinating session: the third option, under the condition that meshes with holes and steps are measured before the code goes in, and that a run that does not settle ends `not_converged` with the best pose marked as such and with what would help, never with a larger threshold taken silently. The measurement is above.

In the code the third rule also counts the change of the next solve. It is calculated with the counterparts held and not taken. When the counterparts slide by the part q, a solve gets 1 - q of the way, and all that follow get the whole, which is that change. That holds when all locks slide by the same part. When some slide and others do not, more can be left. But a slow part shows in this change long before it shows in the changes of the solves, so the rate q at which this change shrinks is that of the slowest part. The rest is twice the largest of: this change, `s q / (1 - q)` with s the last change of a deviation, and the estimate from the ratios of the changes themselves. There is none while q still rises. Tried with 7 to 10 locks of which some slide by 0.9 or 0.99 and the others not at all, thresholds 1e-6 and 1e-9, 1,419 converged runs: none had more left than stated, at most 0.58 of it. That number holds for these cases only: with others a reviewer saw up to 0.90. The second version left this out and was off by up to 2.2e-6 m with 8.5e-7 m stated. The first version took the ratio of that change to the last one, which is above 1 as soon as q is above 1/2, and needed twice as many solves as with six locks (review of 2026-12-22). The table above is the same with both.

A definition that was saved from a run of version 1.0.0 is refused when it is recalled, as in D-092, and says to run the method again.

With six locks the rule bounds the deviations that REQ-005 speaks of. The pose can be further off than that by the condition number of the locks.
