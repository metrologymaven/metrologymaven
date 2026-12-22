---
id: D-091
title: Change threshold of the vector RPS loop on surface data
status: open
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

All 320 runs settle. On a closed mesh the place where a line meets it moves without a jump, so a change of facet does not make the loop hop; q grows with the slope of the facets against the locked direction. The test `noisy_meshes_settle_as_well` keeps a part of this. **Not covered:** meshes with holes or steps, where the counterpart does jump. There a run can end `not_converged` at the limit, which is the right answer.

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

**What rule 3 cannot see:** a slow part of the motion that is still hidden behind a fast one. D-092 checks for that with a step of point to plane. That does not carry over: such a step ends where the squared distances along the *facet normals* are smallest, and this loop where those along the *nominal vectors* are, which is another pose as soon as deviations are left. The output therefore says `estimate` and never `bound`.

**Older projects.** A run of this command is opened by solving it again. So version 1.0.0 of the algorithm stays in the code with its rule and its default, and an event that names it is opened with it. New runs get 1.1.0.

The leaf stays without `built_in` until this is decided.

## Decision

_Open._
