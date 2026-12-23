---
id: GEO.CAD.TESS.BODY
title: Body tessellation driver and watertight assembly
level: 4
parent: GEO.CAD.TESS
kind: task
status: leaf
phase: P1b
size: M
owners: []
claimed_by:
satisfies: [REQ-GEO.CAD.TESS-002, REQ-GEO.CAD.TESS-003, REQ-GEO.CAD.TESS-005, REQ-GEO.CAD.TESS-006]
covers: []
depends_on: [GEO.CAD.TESS.EDGE, GEO.CAD.TESS.FACE, GEO.CAD.TESS.REFINE, GEO.TYPES.MESH]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-23
---

# GEO.CAD.TESS.BODY: Body tessellation driver and watertight assembly

## Purpose

The `Tessellator` entry point: samples all edges once, meshes and refines faces in parallel, and assembles one GEO.TYPES `Mesh` with shared boundary vertices and a per-triangle face ID table, in a fixed order so the output does not depend on the thread count. Faces that fail are listed and skipped rather than failing the body.

## Scope

**In:**
- `tessellate(body, TessTolerance, threads) -> Tessellation { mesh, face_of_triangle, failed_faces, edge_reports, achieved }`
- Parallel face meshing and refinement with results stored by face index, then assembly in ascending face ID order
- Vertex numbering: shared edge vertices first (GEO.CAD.TESS.EDGE order), then interior vertices face by face
- Watertightness check through GEO.TYPES.MESH topology facts
- Tolerance validation: chordal in [1e-7 m, 1e-1 m], angular in [0.01 rad, 1.0 rad] [unverified ranges]
- Instance bodies: tessellated in the definition frame; the mesh carries the instance's frame reference

**Out** (and which node owns it instead):
- Commands, journaling and dependents (owned by `GEO.CAD.TESS.CMD`)
- GPU display (owned by `VIZ`)
- Mesh BVH (owned by `GEO.INDEX.BVH`)

## Requirements

- **REQ-GEO.CAD.TESS.BODY-001** When a valid closed body (empty GEO.CAD.TOPO.VALID report) is tessellated and no face fails, the output mesh shall report `closed = true` and `oriented = true` in GEO.TYPES.MESH topology facts.
- **REQ-GEO.CAD.TESS.BODY-002** Every output triangle shall have an entry in `face_of_triangle` naming its source face's `TopologyId`.
- **REQ-GEO.CAD.TESS.BODY-003** The output shall be bit-identical for any thread count from 1 to 64 and on every Tier 1 platform (class D1 required by the parent; the design targets D0).
- **REQ-GEO.CAD.TESS.BODY-004** If faces fail (`FaceFailed` or `FaceTolerance`), then the driver shall list them with reasons in `failed_faces` or `achieved`, include all other faces, and still return a mesh.
- **REQ-GEO.CAD.TESS.BODY-005** If the tolerance pair is outside the allowed ranges or the result would exceed 5 × 10⁷ triangles, then the driver shall fail with `BadTolerance` or `TooManyTriangles` before producing output [unverified limit].
- **REQ-GEO.CAD.TESS.BODY-006** The crate shall build and pass its tests for `wasm32-unknown-unknown`, so the web viewer tessellates locally (D-024 option C).
- **REQ-GEO.CAD.TESS.BODY-007** If two faces share two boundary points and both have a triangle edge between these inside, then the driver shall split all but one of these edges, so that no edge of the mesh has more than two triangles.
- **REQ-GEO.CAD.TESS.BODY-009** The driver shall count the largest error of a face's edges in the surface of the face, in what it reports as achieved for the face and for the body.
- **REQ-GEO.CAD.TESS.BODY-010** While a face failed, the result shall not report itself as closed.
- **REQ-GEO.CAD.TESS.BODY-008** When the caller asks to stop, the driver shall stop before the next inserted point of the refinement and return `Cancelled`.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/geo/cad/tess/analytic_set` at t = 1e-5 m, a = 0.2 rad, when tessellated, then each mesh reports `closed = true`, `oriented = true`, `boundary_edges = 0`, and every triangle has a face ID.
- **AC-2** Given the same input with 1, 2, 8 and 64 threads, then mesh digests (GEO.TYPES.DIGEST) are identical, and identical on Linux, Windows, macOS and wasm32 CI.
- **AC-3** Given fixture `fixtures/geo/cad/tess/one_bad_face.json` (a cube with one bow-tie loop), then five faces are meshed, the bad face is in `failed_faces`, and `closed = false`.
- **AC-4** (error path) Given t = 0, then `BadTolerance`.
- **AC-5** Given fixture `fixtures/geo/cad/tess/step_sample` (a real-world body converted from a public STEP sample from IO.CORP [unverified availability]), then tessellation completes and the dense check of GEO.CAD.TESS.REFINE AC-1 passes on non-failed faces.
- **AC-6** Given a shallow lens (a disc of radius 10 mm under a ball cap with a rim slope of 0.02 to 0.15) at t = 1e-3 m and a = 1 rad, then the mesh reports `closed = true` and `oriented = true`.
- **AC-7** Given a block with one side of 4 to 16 waves of 2 mm as a cubic spline, at t = 1e-5 m and 1e-4 m, then each point of the spline is within the reported error of the rim of the plane face on top, and that is at most t.
- **AC-8** Given a block whose top is cut in two plane faces by a curve that crosses the straight line between its ends at 1/4, 1/2 and 3/4, then the areas of both faces are within the length of the curve times t of the exact ones.
- **AC-9** Given a ring whose wall is thinner than t, down to 2e-6 m, then no face fails and the mesh is closed.
- **AC-10** Given a block whose vertices lie up to 9e-8 m beside the ends of their curves, then no face fails; at 2e-5 m and t = 1e-5 m every face is reported, coarse or failed.

## Design

- **Registry command(s):** none; library leaf.
- **Data structures:** `TessTolerance { chordal_m, angular_rad }`, `Tessellation` as in Scope, `FaceIssue { face, reason, achieved_chordal_m?, achieved_angular_rad? }`.
- **Algorithm:** EDGE once (sequential, D0); faces as independent jobs in a work queue writing into pre-allocated slots by face index; assemble by ascending face ID; renumber interior vertices by (face order, local index); compute topology facts.
- **Errors:** `BadTolerance`, `TooManyTriangles`, `Cancelled`.
- **Determinism:** D0 by design (D1 required): scheduling affects only which thread fills a slot.
- **Performance budget:** a 10⁴-face body with 10⁶ output triangles under 5 s on 8 threads [unverified].
- **Crate:** `fid-geo-cad` (L0, KNP-1 applies; the cancellation token is a plain atomic flag from the caller).

## Test fixtures

- `analytic_set`, `one_bad_face.json` (hand-written), `step_sample` (converted from an IO.CORP public STEP file under its source licence). CC-BY-4.0 for hand-written fixtures.

## Build prompt

> In crate `fid-geo-cad` (L0, no I/O, KNP-1, wasm32-buildable), add module `tess::body` with `tessellate(&Body, TessTolerance, threads, cancel) -> Result<Tessellation, TessError>`. Validate tolerances (chordal 1e-7..1e-1 m, angular 0.01..1.0 rad). Run `tess::edge` once, then `tess::face` plus `tess::refine` per face in parallel writing into slots by face index; assemble in ascending face ID order (shared edge vertices first, then interior vertices per face) into a `fid-geo-types` `Mesh` with `face_of_triangle`; collect `FaceFailed`/`FaceTolerance` into the report and continue; fail with `TooManyTriangles` above 5 × 10⁷. Acceptance: AC-1 closed and oriented meshes with face IDs; AC-2 identical digests for 1/2/8/64 threads and on Linux, Windows, macOS, wasm32; AC-3 one bad face skipped; AC-4 `BadTolerance`; AC-5 real STEP sample. Constraints: CONSTITUTION §8 (no panic, no `unsafe`), KNP-1, C2 (CPU only). Files: `crates/fid-geo-cad/src/tess/body.rs`, `tests/tess_body.rs`, `fixtures/geo/cad/tess/`.

## Open questions

- **State.** The code is `tess::body` in `fid-geo-cad`. AC-1 to AC-4 pass on Linux, with pinned digests for AC-2. AC-2 on the other systems and AC-5 (a STEP sample, which needs IO.CAD.STEP.BREP) are open, so `built_in` is not set. The edges get half of the chordal tolerance. A face is as far off as `sqrt(h^2 + e^2)`, with `h` of its refined triangles and `e` of its edges in its surface; above t it is refined further to what `e` leaves, and `ToleranceCause::Edge` says when only the edge is the cause. `tests/tess_body_edges.rs` and `tests/tess_body.rs` hold AC-7 to AC-10.
- **Limits of GEO.CAD.TESS.FACE** show here as missing faces, with the reason. Its node lists them. The two sides of a cut are joined, so a ball without a seam is one closed mesh.
- **Real files (2026-12-23).** The 33 public NIST MBE files at t = 1e-4 m and a = 0.5 rad: 32 hold bodies, and 30 of these mesh without a refused face; it was 15 before these changes. Two refuse 15 faces: `ftc_11` (AP242 e2) 14 whose edges lie off their surface by the file (`BoundaryNotConforming`), `ctc_05_rd` one (`FarFromSurface`). Faces that miss a tolerance are listed as coarse.
- **Stopping.** The derivation of the trim curves, the sampling of the edges and the first mesh of a face cannot be stopped inside.
- The STEP sample in AC-5 depends on IO.CORP publishing a corpus and on IO.CAD.STEP building bodies; until then AC-5 uses a body description committed by hand.

## Children

_Leaf: none._
