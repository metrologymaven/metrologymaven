---
id: ALN.RPS.VECTOR.SURF
title: Measured-surface deviation provider for vector points
level: 4
parent: ALN.RPS.VECTOR
kind: task
status: leaf
phase: P1b
size: S
owners: []
claimed_by:
satisfies: [REQ-ALN.RPS.VECTOR-001, REQ-ALN.RPS.VECTOR-002]
covers: []
depends_on: [ALN.RPS.VECTOR.LOOP, GEO.DIST, GEO.TYPES.MESH, GEO.FRAME.XFORM]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-11-17
---

# ALN.RPS.VECTOR.SURF: Measured-surface deviation provider for vector points

## Purpose

The `DeviationProvider` for scan data: under the current pose, each vector point's nominal line (nominal position plus s times nominal vector) is carried into the measured frame and intersected with the measured mesh; the intersection is the point's measured counterpart for this iteration.

## Scope

**In:** line-mesh intersection along the nominal vector through GEO.DIST.BATCH's directional projection; the search length; exclusion of points with no intersection; the pose-dependent re-evaluation each iteration.
**Out:** the loop and solve (`ALN.RPS.VECTOR.LOOP`); ray and projection arithmetic (`GEO.DIST`); meshing of raw clouds (`SCAN`).

## Requirements

- **REQ-ALN.RPS.VECTOR.SURF-001** For each point i and pose T, the provider shall intersect the line through T^-1 n_i with direction T^-1 d_i with the measured mesh, taking the intersection nearest along the line (either sign) within the search length (default 5 mm [unverified]), and return it as the counterpart.
- **REQ-ALN.RPS.VECTOR.SURF-002** If no intersection lies within the search length, then the provider shall return `Excluded(no_intersection)` for that point.
- **REQ-ALN.RPS.VECTOR.SURF-003** If the measured source is a point cloud rather than a mesh, then the provider shall fail at construction with `surface_source_requires_mesh`.
- **REQ-ALN.RPS.VECTOR.SURF-004** When two intersections are equally near, the provider shall use the one GEO.DIST reports (lowest triangle index).
- **REQ-ALN.RPS.VECTOR.SURF-005** The provider shall be D0 and byte-identical for any thread count.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/aln/rps/vector/panel_mesh.json` (analytic panel mesh, 10 vector points, known transform), when `solve_vector_points` runs with this provider, then locked deviations converge to at most 1e-9 m against the analytic surface tessellated finely enough [unverified: tessellation error budget].
- **AC-2** Given a point whose line misses the mesh by 6 mm, then it is excluded with `no_intersection`.
- **AC-3** (error path) Given a point-cloud source, then construction fails with `surface_source_requires_mesh`.
- **AC-4** Given 1 and 8 threads, then the outputs are byte-identical.

## Design

- **Registry command(s):** none; `SurfaceProvider::new(mesh: &Mesh, points: &[VectorPoint], search_length: f64) -> Result<SurfaceProvider, SurfError>` implementing `DeviationProvider`.
- **Algorithm:** batch directional projection (GEO.DIST.BATCH, `direction` option, `max_distance` = search length) once per outer iteration for all points.
- **Errors:** `surface_source_requires_mesh`, `invalid_search_length`, `frame_mismatch`.
- **Determinism:** D0.
- **Performance budget:** 500 points against a 1,000,000-triangle mesh in under 20 ms per iteration [unverified until measured].
- **Crate:** `fid-align-solve` (kernel layer; provisional name).

## Test fixtures

`panel_mesh.json` (analytic panel tessellated in-repo, CC0).

## Build prompt

> In crate `fid-align-solve` (pure Rust, f64, kernel layer, KNP-1), implement `SurfaceProvider` for the `DeviationProvider` trait (ALN.RPS.VECTOR.LOOP). For pose T, carry each nominal line (n_i, d_i) into the measured frame with T^-1 and intersect it with the measured mesh by GEO's batch directional projection (`fid-geo-dist`, `direction` and `max_distance` options), taking the nearest intersection within the search length (default 5 mm); none → `Excluded(no_intersection)`. Reject point-cloud sources with `surface_source_requires_mesh`. Byte-identical for any thread count. Tests: AC-1..AC-4. Constraints: CONSTITUTION §8 (no `unwrap`/`expect`/`panic`/`unsafe`), KNP-1.

## Open questions

- REQ-ALN.RPS.VECTOR-002 says "first intersection"; this leaf reads it as nearest along the line (either sign), which is what GEO.DIST.BATCH offers. Phase P1b follows GEO.DIST.BATCH and scan-to-CAD (P1b).
- **Build status (partial, `built_in` not set):** the provider is built in `fid-align-solve` (`rps_surface`, PR 701). AC-2, AC-3 and AC-4 are met. AC-1 is open: AC-1 names no change threshold, so it applies with the loop's defaults (1e-6 m), and at the defaults the fixture run stops `converged` after three solves with point s4's locked deviation at about -2.14e-9 m, above 1e-9 m (pinned by `ac1_gap_at_default_threshold_is_pinned`). With a caller-tightened threshold of 1e-13 m the same run meets 1e-9 m (`ac1_panel_converges_with_a_tightened_threshold`). The conflict between REQ-ALN.RPS.VECTOR-003's default and REQ-ALN.RPS.VECTOR-005 is recorded in ALN.RPS.VECTOR's Open questions; AC-1 closes when the spec names the threshold or tightens the default.
- Build notes (fid-align-solve `rps_surface`, deviations from the Design stated here):
  - The constructor is `SurfaceProvider::new(source: MeasuredSource, data_frame: FrameRef, points, params: &SurfaceParams)`. `MeasuredSource` is `Mesh(&SignTarget)` or `Cloud(&PointSet)`, so REQ-003 can be refused at construction. `data_frame` is what `frame_mismatch` is checked against. `SurfaceParams` holds the search length (default 5 mm, recorded as `default_unverified` and listed by `provisional()`, D-045) and the thread count of REQ-005.
  - GEO.DIST.BATCH's `project_batch` takes one direction for all points, but every vector point has its own. The provider therefore calls the mesh target's per-line directional projection, the same pinned rule 4, from its own deterministic block queue, once per distinct pose. It adds an additive `SignTarget::project_along_ties` to fid-geo-dist, so the number of exact ties broken by the lowest-index rule (REQ-004) is reported per hit (`SurfaceHit::ties`, `last_evaluation()`).
  - "Within the search length" is inclusive: a nearest intersection exactly at the search length is a hit.
  - Added refusals (none displaces a listed one): `empty_mesh`, `no_points`, `input_limit`, `invalid_surface_source` (`not_a_surface`, `mixed_surfaces`: one provider serves one surface ID), `nan_input`, `zero_vector`, `search_length_below_resolution` (below the larger of 1e-15 m and 2^-44 times the largest nominal or vertex coordinate magnitude, the loop's floors; 2^-44 is [unverified]) and `invalid_threads`. Run-time refusals go to the loop as provider errors attributed to their point: `line_not_finite`, GEO.DIST's own codes (for example `query_out_of_range`), `point_out_of_range`.
  - Proposal for AC-1: state the change threshold (or tighten the default for surface sources). With the default 1e-6 m the loop stops with locked deviations above 1e-9 m, because counterparts on a tessellated curved skin slide along the facets and settle geometrically, not in one step.
  - AC-1 tessellation budget: the fixture (`fixtures/aln/rps/vector/panel_mesh.json`, `make_panel_mesh.py`) puts the locked skin points on mesh vertices, so the tessellation error is zero at those points. An unlocked point inside a skin facet shows the chord offset (1/2048 m) as its deviation.
  - Untested, unreachable paths: `empty_mesh` (the hierarchy, and so a `SignTarget`, cannot be built for a mesh with no triangles); `numeric` (vertices and nominal positions are finite by then); `worker_failed` (no worker can panic or poison the queue lock); `allocation_failed`; `internal` (the `no_intersection` reason is always valid); `point_out_of_range` inside a batch (slots match the points).
  - The performance budget is not measured [unverified].

## Children

_Leaf: none._
