---
id: SCAN.CMP.DEV.PRIM
title: Signed deviation primitive and its batch form
level: 4
parent: SCAN.CMP.DEV
kind: task
status: leaf
phase: P1b
size: M
owners: []
claimed_by:
satisfies: [REQ-SCAN.CMP.DEV-001, REQ-SCAN.CMP.DEV-002, REQ-SCAN.CMP.DEV-005, REQ-SCAN.CMP.DEV-006]
covers: []
depends_on: [SCAN.CMP.DEV.FIELD, GEO.DIST.BATCH, GEO.DIST.MESH, GEO.DIST.SIGN, GEO.DIST.FACE.BODY, GEO.DIST.FACE.INCID, KRN.NUM]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-14
built_in: [fid-scan-cmp]
built_pr: 827
---

# SCAN.CMP.DEV.PRIM: Signed deviation primitive and its batch form

## Purpose

The single definition of "signed deviation" in SCAN: one actual point (with an optional normal) against a nominal surface, by method `normal` or `shortest`, with a maximum search distance, an angle cutoff and the material-outside sign rule. The batch form fills a `FieldBuilder` and is the only kernel path that may do so. SCAN.CMP.ACT, SCAN.SECT, SCAN.EDGE and SCAN.THK call it instead of redefining deviation.

## Scope

**In:**
- `NominalRef` with variants `Cad` (face set or body) and `Mesh`; further variants are added by consumers (`OrientedCloud` by `SCAN.CMP.ACT`, `PlanarCurve` by `SCAN.SECT.WHISK`)
- `deviation(point, normal?, nominal, params) -> DevResult`
- `deviation_batch(points with their normals, nominal, provenance, threads and block size, cancel) -> FieldBuilder`, and `deviation_field`, which also finishes the field
- Exact meaning of methods `normal` and `shortest` (resolves the parent's open question)

**Out** (and which node owns it instead):
- Closest-point projection and pseudo-normals (owned by `GEO.DIST`)
- Field storage and digest (owned by `SCAN.CMP.DEV.FIELD`)
- Streaming, alignment and selections (owned by `SCAN.CMP.DEV.SURFCAD`)

## Requirements

- **REQ-SCAN.CMP.DEV.PRIM-001** For method `shortest`, the primitive shall return the Euclidean distance from the point to its closest point f on the nominal within the search distance, signed positive when the point lies on the material-outside side as decided by GEO.DIST.SIGN (pseudo-normal at edges and vertices).
- **REQ-SCAN.CMP.DEV.PRIM-002** For method `normal`, the primitive shall return (a − f)·n_f, where f is the closest point and n_f the outward nominal normal at f, and shall return `NO_MATCH` when f lies on an open boundary of the nominal (face-set border or mesh free edge), so that points beyond the nominal's edge get no value.
- **REQ-SCAN.CMP.DEV.PRIM-003** If no nominal point lies within the maximum search distance s, then the primitive shall return `NO_MATCH` with no value.
- **REQ-SCAN.CMP.DEV.PRIM-004** If the actual point has a normal and the angle between it and n_f exceeds the cutoff θ (radians, in [0, π]), then the primitive shall return `NO_MATCH`; points without a normal shall skip this test.
- **REQ-SCAN.CMP.DEV.PRIM-005** The batch form shall write one result per input index into a `FieldBuilder`, compute every value on the CPU in f64, and give bit-identical results for any thread count and block size.
- **REQ-SCAN.CMP.DEV.PRIM-006** Edge and vertex foot points shall be tested exhaustively: on fixture `dev_cube_edges`, every point's value shall match an analytic oracle within 1e-12 m.
- **REQ-SCAN.CMP.DEV.PRIM-007** If the nominal's outward side at f is undefined for another reason than an open boundary (a non-manifold or misoriented mesh, a degenerate triangle, a cone apex), then the primitive shall return `NO_MATCH`.
- **REQ-SCAN.CMP.DEV.PRIM-009** If, for method `shortest`, rounding could change the sign at f and the distance exceeds 1e-8 m, then the primitive shall return `NO_MATCH`.
- **REQ-SCAN.CMP.DEV.PRIM-008** When f lies on an open boundary of the nominal, method `shortest` shall return the distance without a sign.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/scan/cmp/dev_sphere` (CAD sphere r = 50 mm, points at radii 49.9 to 50.1 mm), then both methods return r − 50 mm within 1e-12 m with positive outside.
- **AC-2** Given fixture `fixtures/scan/cmp/dev_cube_edges` (points around edges and corners of a 20 mm cube), then `shortest` matches the analytic distance and sign within 1e-12 m everywhere, and `normal` matches inside face regions.
- **AC-3** Given fixture `fixtures/scan/cmp/dev_open_plate` (open 50 mm plate, points beyond its border), then `normal` returns `NO_MATCH` beyond the border and `shortest` returns the distance to the border.
- **AC-4** Given s = 1 mm and a point 2 mm away, the result is `NO_MATCH`; given θ = 30° and an actual normal at 45° to n_f, the result is `NO_MATCH`.
- **AC-5** Given 10⁶ points with 1, 3 and 16 threads and block sizes 64 and 4 096, the resulting field digests are identical.
- **AC-6** Given a misoriented mesh, a mesh with three triangles on one edge, and a point whose closest point is the apex of a CAD cone, then both methods return `NO_MATCH`.
- **AC-7** Given two adjacent faces of a cube as the nominal, then their common edge gives values by both methods, and at the other edges `normal` returns `NO_MATCH` and `shortest` a distance that is never negative.

## Design

- **API** (`fid-scan-cmp::dev`): `enum Method { Normal, Shortest }`; `DevParams { method, max_distance: f64, max_angle: f64 }`; `enum DevResult { Valid(f64), NoMatch(NoMatchReason), Excluded }`; `enum NominalRef { Cad(&FaceSetTarget), Mesh(&SignTarget) }`, open for more variants; `fn deviation(p, n: Option<[f64;3]>, nominal, params) -> Result<DevResult, DevError>`; `pub(crate) fn deviation_batch(..) -> Result<FieldBuilder, DevError>`; `fn deviation_field(..) -> Result<DeviationField, DevError>`.
- **Algorithm:** closest point within s from GEO.DIST.MESH or GEO.DIST.FACE.BODY; sign and normal at the foot from GEO.DIST.SIGN (mesh) or GEO.DIST.FACE.INCID (CAD); open-boundary test from the foot's feature (edge or vertex) and its faces; angle via clamped dot product and `fid-num` `acos`; dot products written without FMA. The block loop is `map_indexed` of GEO.DIST.BATCH, the loop of `project_batch`, which is not called itself: its result has neither the normal nor the feature of the foot.
- **Border of a face set:** an edge or vertex that also touches a face outside the set is an open boundary. The body's own sign rule is not used there: it is proved for the closest point of the whole body, and beside the body it would give a point outside a negative value.
- **No side (REQ-007, REQ-009):** non-manifold or misoriented meshes, degenerate triangles, cone apexes. Also, for `shortest` only, a distance above 1e-8 m whose sign rounding could change (GEO.DIST.SIGN `Undecidable`); `normal` uses `(a - f) . n_f` and needs no sign query. Ahead of a knife (two faces of a body that meet at angle 0) the side is known but no n_f exists: `shortest` gives the distance, `normal` gives `NO_MATCH`, and the angle passes when it fits the normal of either face. Up to 1e-8 m the computed sign counts, so that points on a CAD face, whose foot is known to 1e-9 m, keep their value.
- **What the sign means:** the local side of the selected faces at f, not whether the point is inside the body. Under an overhang of a non-convex body, a point outside it can be below a selected face and get a negative value.
- **Point exactly above a rim:** whether f counts as on the border is GEO.DIST's answer: yes for a mesh; for CAD the foot stays inside the face for points up to about 1e-12 m beyond the rim (the side band of GEO.DIST.FACE.ONE).
- **Provenance:** method, s and θ of a field are read from its `FieldProvenance`; a nominal kind or an algorithm ID (`scan.cmp_dev.normal@1.0.5`, `scan.cmp_dev.shortest@1.0.5`; 1.0.0 took the wrong side of a CAD torus whose seam is cut away in part, 1.0.1 a wrong side beside an edge that lies off its faces, 1.0.3 a border where a file splits the surface of a mesh) that does not fit is refused. A field cannot record another method, distance, angle, nominal kind or algorithm than it was computed with; its digests and alignment are the caller's to get right.
- **Errors:** `scan.cmp.invalid_parameter` (s ≤ 0, θ outside [0, π], threads, block size, provenance), `geo.frame.mismatch`, `scan.cmp.cancelled`, `scan.cmp.non_finite`, `scan.cmp.query_out_of_range`, `scan.cmp.invalid_normal`, `scan.cmp.projection_failed` with the lowest failing point, `scan.cmp.allocation_failed`, `scan.cmp.worker_failed`.
- **Determinism:** D0.
- **Crate:** `fid-scan-cmp` (kernel tier, KNP-1).

## Test fixtures

`dev_sphere`, `dev_cube_edges` and `dev_open_plate` (TSV, CC0) with closed-form oracles in exact fractions, written by `fixtures/scan/cmp/make_dev_prim_fixtures.py`. The cube grid has 1 000 points and reaches all 6 faces, 12 edges and 8 corners from outside.

## Build prompt

> In the Rust crate `fid-scan-cmp`, module `dev`, implement the deviation primitive. `deviation(p, normal?, nominal: NominalRef, params)`: project p onto the nominal within `max_distance` s (GEO.DIST.MESH for meshes, GEO.DIST.FACE.BODY for CAD face sets; the block loop is GEO.DIST.BATCH `map_indexed`); none → `NoMatch(beyond_distance)`. Normal at the foot: face normal inside, GEO.DIST.SIGN pseudo-normal at mesh edges and vertices, GEO.DIST.FACE.INCID for CAD. If the actual normal is present and angle(n_a, n_f) > θ → `NoMatch(angle)`. Method `shortest`: signed Euclidean distance (sign from GEO.DIST.SIGN, positive material-outside). Method `normal`: (a − f)·n_f, but `NoMatch(off_edge)` when the foot lies on an open boundary of the nominal (for a face set also an edge or vertex touching a face outside the set). Where the side is undefined → `NoMatch(no_side)`; `shortest` on an open boundary is unsigned. `deviation_batch` processes fixed blocks in parallel writing by index into the crate-private `FieldBuilder` (module `field`); results must be bit-identical for any thread count or block size. Leave `NominalRef` open for added variants (`OrientedCloud`, `PlanarCurve`).
>
> Constraints: C2 (CPU only), CONSTITUTION §8, KNP-1 (no FMA, `fid-num` acos/sqrt, fixed-order reductions, no std HashMap/HashSet). Tests: AC-1..AC-7.

## Open questions

- The `normal` method definition (closest-point foot, off-edge points rejected) is chosen to match common incumbent behaviour [unverified]; record any difference users report against it.

## Children

_Leaf: none._
