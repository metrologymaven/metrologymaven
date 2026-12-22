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

One solve gains about a factor of 50 to 250 here. These are the numbers of one panel; a strongly curved or coarsely meshed skin may settle more slowly.

## Options

| Option | For | Against |
|---|---|---|
| Keep 1e-6 m; name a tighter threshold in AC-1 | No result changes | The default still misses REQ-005 |
| Default 1e-9 m for surface sources | Meets REQ-005 with a margin of 5000 on this panel; two more solves | Two defaults, one for hits and one for surfaces |
| Default 1e-9 m for all sources | One rule; hits settle in one or two solves anyway | Changes recorded runs that rely on the default |

## Recommendation

The second option: 1e-9 m for surface sources, stated in REQ-003, with the iteration limit of 50 unchanged. On measured data the noise is far above either value, so the cost is two solves and no accuracy is claimed that the scan does not have. The leaf stays without `built_in` until this is decided; nothing in the code has changed.
