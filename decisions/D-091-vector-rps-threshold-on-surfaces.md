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

The default of 1e-6 m misses REQ-005 on the bracket too. On these panels q is larger for the strongly curved bracket than for the large panel, and hardly depends on where the clamps are. A run in which q is not below 1/2 shows it in its own history. The four panels are all made up; no scan of a real part was used.

## Options

| Option | For | Against |
|---|---|---|
| Keep 1e-6 m; name a tighter threshold in AC-1 | No result changes | The default still misses REQ-005 |
| Default 1e-9 m for surface sources | Meets REQ-005 whenever q is below 1/2, on all four panels by a factor of 700 or more; one or two more solves | Two defaults, one for hits and one for surfaces |
| Default 1e-9 m for all sources | One rule; hits settle in one or two solves anyway | Changes recorded runs that rely on the default |

## Recommendation

The second option: 1e-9 m for surface sources, stated in REQ-003, with the iteration limit of 50 unchanged. On measured data the noise is far above either value, so the cost is one or two solves and no accuracy is claimed that the scan does not have. The leaf stays without `built_in` until this is decided; nothing in the code has changed.
