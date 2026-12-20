---
id: D-067
title: Curvature spacing at the requested output scale
status: accepted
raised_by: SCAN.CLOUD.SUBS acceptance testing on PR 931
blocks: []
decide_by: 2026-12-20
updated: 2026-12-20
---

# D-067: Curvature spacing at the requested output scale

## Question

How should a fixed number of nearby points predict the spacing needed to preserve a curved surface when the input is much denser than the requested output?

## Context

For [SCAN.CLOUD.SUBS](../spec/scan/cloud/subs/NODE.md), AC-4 requires at least four times as many retained points per unit area on a 2 mm fillet as on the adjacent planes. It also requires every retained pair to respect both local spacings. The seed-5 case uses 16 neighbours and a 0.5 to 4 mm spacing interval.

On a smooth surface, doubling the width of a small patch approximately quadruples the departure from its tangent plane. The smallest covariance eigenvalue then grows as the fourth power of width, while the trace grows as its square. The raw variation (smallest eigenvalue divided by the trace) therefore shrinks as input samples get closer, even on a surface of constant curvature. In the test on PR 931, linear interpolation from raw variation kept 5 fillet points and 39 flat points. Their density ratio was only 1.31.

## Options

| Option | For | Against |
|---|---|---|
| Use raw variation | Simple and local | Misses AC-4 as dense inputs approach a plane at the neighbourhood scale |
| Stretch the observed range to fill the interval | Increases contrast | A distant outlier changes other points' radii and near-planar noise can set the minimum spacing |
| Account for local sample spread at the maximum requested spacing | Uses a local dimensionless ratio and preserves the spacing bounds | Can also amplify noise in a densely sampled patch |

## Decision

Under [D-052](D-052-autonomous-zero-human-bottlenecks.md), adopt the third option on 2026-12-20 for the initial implementation of `cloud.subsample_curvature@1`. Keep the fixture, thresholds, command arguments and determinism class unchanged.

Let `T` be the trace of the **population** covariance of the available neighbours, excluding the point itself. Let `v = max(0, λ_min)/T`. Use the fraction

```text
f = clamp(3 v max(1, s_max² / T), 0, 1)
s = s_min + (s_max − s_min) (1 − f)
```

The RMS distance from the local mean is `sqrt(T)`. The multiplier estimates variation at the requested coarse spacing when that exceeds the neighbourhood spread. It never attenuates observed variation. A degenerate neighbourhood or zero variation gives `f = 0`. This is a sampling heuristic. It does not estimate a measured radius or remove noise.

Visit points by descending **adjusted** fraction, with input index breaking ties. A candidate has spacing at least as large as every previous one. Reject it if an accepted point is strictly closer than its spacing. This enforces the larger of both spacings even where raw variation would order the points differently. Return the retained indices in input order.

An independent numerical calculation on the same 7,168 source points predicted 33 retained fillet points and 35 flat points, a density ratio of 9.60. The kernel test must compute local radii independently, check every retained pair and enforce the original 4× threshold. The measured ratio on this fixture is not a guarantee for arbitrary surfaces or noise levels.
