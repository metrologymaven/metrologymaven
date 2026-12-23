---
id: KRN.LSQ.CURVE.POLY
title: Least-squares polyline with a given vertex count
level: 4
parent: KRN.LSQ.CURVE
kind: feature
status: leaf
phase: P1b
size: M
owners: []
claimed_by:
satisfies: [REQ-KRN.LSQ.CURVE-002, REQ-KRN.LSQ.CURVE-004, REQ-KRN.LSQ.CURVE-005]
covers: [GOM.CON.18, PW.CON.03]
depends_on: [KRN.LSQ.TRAIT, KRN.LSQ.LIN, KRN.SOLV.NLLS, KRN.MAN.CARD]
side_effect: W2
determinism: D0
cli: [fid fit ls-polyline]
mcp: [fit_ls_polyline]
journal: [fit.ls_polyline@1]
updated: 2026-11-17
---

# KRN.LSQ.CURVE.POLY: Least-squares polyline with a given vertex count

## Purpose

Fits a polyline with a caller-given number of vertices to points ordered along a curve, by minimising the squared orthogonal distance of each point to its nearest segment. It turns a measured profile (a section edge, a probed contour) into a compact chain of straight segments, in a plane or in 3D.

## Scope

**In:** algorithm `fit.polyline.ls@1.0.0`; inputs ordered points (order taken as given), vertex count k (2 to 1 024), optional fixed end vertices, optional projection plane; start by splitting the points into k-1 runs of equal arc length and fitting a line per run (`KRN.LSQ.LIN`); vertex positions refined by nonlinear least squares with deterministic point-to-segment assignment (nearest segment, ties by lower segment index) updated after each accepted step; an ordering check; the command; a spec card.
**Out:** smoothing splines (`KRN.LSQ.CURVE.SPLINE`); automatic choice of vertex count (a later version); section extraction (`KRN.CONS.DERIV.SECT`, `SCAN`).

## Requirements

- **REQ-KRN.LSQ.CURVE.POLY-001** The module shall fit a polyline with exactly the given vertex count to ordered points, minimising the sum of squared distances from each point to its assigned segment.
- **REQ-KRN.LSQ.CURVE.POLY-002** Point-to-segment assignment shall be a deterministic function of the current vertices (nearest segment, ties by lower index), and the final assignment shall be returned.
- **REQ-KRN.LSQ.CURVE.POLY-003** If the points are not ordered along the curve (the projection of consecutive points onto the start polyline goes backward by more than the configured `order_tol_m`), then the fit shall return `NotOrdered{index}`.
- **REQ-KRN.LSQ.CURVE.POLY-004** If any segment is assigned fewer than 2 points, then the fit shall return `UnderSampled{segment}`.
- **REQ-KRN.LSQ.CURVE.POLY-005** When the command is committed, the system shall journal one `fit.ls_polyline@1` event with algorithm ID, parameter digest, input digest, seed (null) and output digest; a dry run shall return the R1 result and journal nothing.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/fit/poly-v1` (seeded zig-zag profiles with 3 to 50 known vertices and 2 micrometre noise), when `fid fit ls-polyline --vertices <k> --json` runs with the true k, then every vertex is within 3 sigma of the generator's propagated noise [unverified bound].
- **AC-2** Given the same profile with two points swapped far apart, then the fit returns `NotOrdered{index}` and journals nothing.
- **AC-3** Given k larger than half the point count, then the fit returns `UnderSampled{segment}`.
- **AC-4** Given AC-1 on x86-64, ARM64 and wasm32, then output digests are identical; replay in exact mode is `IDENTICAL`.

## Design

- **Registry command(s):** `fit.ls_polyline@1`, W2 (dry-run R1). Params: point-set handle (`PointsView`, order as stored), `vertices: u32`, optional fixed ends, optional projection plane, `order_tol_m`, `NllsConfig`. Result: `FittedFeature::Polyline { vertices }`, assignment, per-segment residual statistics, diagnostics.
- **Algorithm:** equal-arc-length runs; per-run line fits; vertices at intersections of consecutive run lines (or run ends when near-parallel); LM over vertex coordinates with reassignment after each accepted step and a cap of 20 reassignment rounds.
- **Errors:** `TooFewPoints`, `NotOrdered`, `UnderSampled`, `NotConverged`, `Solver`.
- **Determinism:** D0.
- **Performance budget:** 100 000 points, 100 vertices < 300 ms [unverified until measured].
- **Crate:** `fid-fit` (module `ls_poly`).

## Test fixtures

`fixtures/fit/poly-v1`: seeded generator, CC-BY-4.0.

## Build prompt

> In crate `fid-fit` (pure Rust, f64, no I/O, no `unsafe`; depends on `fid-num` and `fid-solv`), add module `ls_poly` implementing the `Fit` trait for `fit.polyline.ls@1.0.0`: ordered input points, required vertex count (2..=1024), optional fixed ends and projection plane; start from equal-arc-length runs with per-run least-squares lines; refine vertices with `fid_solv::nlls` using deterministic nearest-segment assignment (ties by lower index), reassigned after each accepted step (max 20 rounds); return `NotOrdered{index}` beyond `order_tol_m` and `UnderSampled{segment}` for segments with fewer than 2 points; return the final assignment. Add the registry data row `fit.ls_polyline@1` (W2, dry-run R1, D0; CLI `fid fit ls-polyline`; MCP `fit_ls_polyline`; one journal event with algorithm ID, parameter digest, input digest, seed, output digest) and a spec card. Tests: `fixtures/fit/poly-v1`, swapped-order error, under-sampled error, cross-target digests on x86-64/ARM64/wasm32, exact replay IDENTICAL. KNP-1: no FMA, transcendentals via `fid_num::f`, no `f64::min`/`max`, no HashMap/HashSet, no SIMD dispatch; deny `unwrap`/`expect`/`panic`. Acceptance: AC-1..AC-4 of spec node KRN.LSQ.CURVE.POLY.

## Open questions

- **Built, not flagged (2026-12-22).** `fid-fit` module `ls_poly` with the command `fit.ls_polyline@1`. AC-1 to AC-3 have tests (`tests/ls_poly.rs`, `fid-compose/tests/fit_more.rs`) against a reference made in 60-digit Decimal; of AC-4 the digests are pinned and the replay in exact mode is open (`TRUST.REPLAY.RUN`).
- **Other starts and another solver than the Design names.** Runs of equal length alone fail for segments of different lengths. The cuts with the least sum about the lines of the runs are searched, over all of them for up to 512 points and beyond that between some short runs; runs made by joining neighbours are a second start. The solver is a Levenberg-Marquardt of its own with block tridiagonal equations: `fid_solv::nlls` is dense, and its time grows with the square of the vertices for each point. There is no cap of 20 reassignment rounds, only `max_iter`.
- **Free ends.** The sum of squares does not tell where an end lies along its segment. It is put to the foot of the outermost point.
- **Order (REQ-003)** is judged on the result and, where the solver fails, on its start: on a rough start good points can seem out of order. A point must not fall behind the farthest one before it, which is stricter than the requirement's consecutive points: many small steps back are one long one. Where a tenth of the points falls behind on the start nothing is solved. Each point is taken to its nearest segment, so a curve that crosses itself at a point is refused too. The default `order_tol` of 0.1 mm is a choice of this project [unverified]. A closed outline whose last point comes back to the first segment is refused as `not_ordered`.
- A bend that is too slight for the noise does not hold its vertex and is refused (`ill_conditioned`, measure `vertex`); the leaf does not name this case. The limit, a quarter of the shorter segment, is a choice of this project [unverified].
- Measured on x86-64: 100 000 points and 100 vertices 0.67 s, a million points 1.1 s, 100 000 points and 1 024 vertices 0.86 s; the budget of 0.3 s is missed since the best cuts are searched, without which uneven profiles came out wrong. A cloud without any order takes minutes with a very large `order_tol`; the fit asks at every step whether it is still wanted.

## Children

_Leaf: none._
