---
id: GEO.CAD.TESS.FACE
title: Constrained parameter-space meshing of trimmed faces
level: 4
parent: GEO.CAD.TESS
kind: task
status: leaf
phase: P1b
size: M
owners: []
claimed_by:
satisfies: [REQ-GEO.CAD.TESS-001, REQ-GEO.CAD.TESS-005, REQ-GEO.CAD.TESS-006]
covers: []
depends_on: [GEO.CAD.TESS.EDGE, GEO.CAD.TOPO.TRIM, GEO.NURBS.EVAL]
uses_artifacts: [GEO.CAD.TESS.SPIKE]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-23
---

# GEO.CAD.TESS.FACE: Constrained parameter-space meshing of trimmed faces

## Purpose

Meshes one trimmed face: its loops, already discretised by GEO.CAD.TESS.EDGE, become constrained boundaries in the face's parameter chart; a constrained Delaunay triangulation fills the region between them, seeded with interior points spaced by the surface's curvature; every interior vertex is evaluated on the exact surface. The result is a conforming initial mesh that GEO.CAD.TESS.REFINE then refines to tolerance.

## Scope

**In:**
- Boundary polygon per loop from `CoedgeUv`, using the shared vertex indices
- Constrained Delaunay triangulation in a metric-scaled uv chart (scale factors from the surface's first fundamental form at the chart centre, to avoid slivers on stretched parametrisations)
- Interior seed points on a grid whose spacing follows the curvature bound for chordal tolerance t
- Exact robust orientation and in-circle predicates (adaptive-precision, after Shewchuk 1997 [unverified reference details])
- Triangle orientation from the face sense, so outward normals agree across the body
- Per-face failure result instead of a partial mesh

**Out** (and which node owns it instead):
- Edge sampling (owned by `GEO.CAD.TESS.EDGE`)
- Tolerance-driven refinement (owned by `GEO.CAD.TESS.REFINE`)
- Assembling the body mesh (owned by `GEO.CAD.TESS.BODY`)

## Requirements

- **REQ-GEO.CAD.TESS.FACE-001** Every interior vertex the face mesher creates shall be S(u, v) evaluated at its own parameters, so it lies on the exact surface within 1e-9 m [unverified].
- **REQ-GEO.CAD.TESS.FACE-002** The face mesh shall contain every boundary segment from GEO.CAD.TESS.EDGE as a triangle edge and shall not insert vertices on boundary segments.
- **REQ-GEO.CAD.TESS.FACE-003** Every triangle shall have its centroid classified `Inside` by GEO.CAD.TOPO.TRIM and shall be oriented so its normal agrees in sign with the face's outward normal at the centroid.
- **REQ-GEO.CAD.TESS.FACE-004** Each produced triangle shall carry the source face's `TopologyId`.
- **REQ-GEO.CAD.TESS.FACE-005** If the boundary polygons self-intersect, a loop has fewer than three distinct vertices or triangulation fails, then the mesher shall return `FaceFailed { face, reason }` and no triangles for that face.
- **REQ-GEO.CAD.TESS.FACE-006** Meshing shall be deterministic class D0: point insertion in fixed order and exact predicates, so the same face and parameters give a bit-identical triangle list.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/geo/cad/tess/analytic_set`, when every face is meshed at t = 1e-5 m, then every interior vertex is within 1e-9 m of its surface, every boundary segment appears exactly once as a triangle edge, and all centroids are `Inside`.
- **AC-2** Given the cylinder-with-hole's planar end faces, then the hole region contains no triangle.
- **AC-3** Given fixture `fixtures/geo/cad/tess/stretched_patch.json` (a NURBS patch with a 1:1000 parametrisation aspect), then no triangle has a 3D minimum angle below 5° [unverified threshold].
- **AC-4** (error path) Given fixture `fixtures/geo/cad/tess/bowtie_loop.json`, then `FaceFailed { reason: SelfIntersectingBoundary }`.
- **AC-5** Given AC-1 on three OSes, then triangle lists are bit-identical.

## Design

- **Registry command(s):** none; library leaf.
- **Data structures:** `FaceMesh { face: TopologyId, verts: Vec<VertexRef>, tris: Vec<[u64; 3]> }` where `VertexRef` is a shared boundary index or a new interior point with (u, v, xyz); `FaceFailed { face, reason }`.
- **Algorithm:** build boundary polygons; constrained Delaunay by incremental insertion (boundary vertices in index order, then interior seeds in row-major grid order) with constraint recovery by edge flips; remove triangles outside the trimmed region by flood fill from constrained edges; orient by face sense.
- **Errors:** `FaceFailed` (reported per face).
- **Determinism:** D0.
- **Performance budget:** 10⁵ triangles per second per thread [unverified].
- **Crate:** `fid-geo-cad` (L0, KNP-1 applies; buildable for wasm32).

## Test fixtures

- `analytic_set` (from GEO.CAD.TESS.EDGE), `stretched_patch.json` (seed 17), `bowtie_loop.json` (hand-written). CC-BY-4.0.

## Build prompt

> In crate `fid-geo-cad` (L0, no I/O, KNP-1, wasm32-buildable), add module `tess::face` with `mesh_face(&Body, face, &EdgeTessellation, params) -> Result<FaceMesh, FaceFailed>`. Read `docs/spikes/geo-cad-tess-base.md` first. Build boundary polygons from `tess::edge` coedge uv samples (shared vertex indices), triangulate with constrained Delaunay in a metric-scaled uv chart using exact adaptive orientation and in-circle predicates, insert curvature-spaced interior seeds in row-major order, keep only triangles whose centroid `topo::trim` classifies `Inside`, never split boundary segments, orient by face sense, evaluate interior vertices on the exact surface, tag triangles with the face ID. Failures return `FaceFailed { face, reason }`. Acceptance: AC-1 vertices on surface, boundary conformity, centroids inside; AC-2 holes empty; AC-3 no slivers on a stretched patch; AC-4 bow-tie failure; AC-5 bit-identical on three OSes. Constraints: CONSTITUTION §8 (no panic, no `unsafe`), KNP-1 (no FMA; exact predicates with fixed operation order). Files: `crates/fid-geo-cad/src/tess/face.rs`, `src/tess/predicates.rs`, `tests/tess_face.rs`, `fixtures/geo/cad/tess/`.

## Open questions

- Whether the exact predicates are written from the paper or borrowed from an allowlisted crate depends on the spike report and the ECO.RULES allowlist. Build answer: written in-crate. The orientation test is GEO.CAD.TOPO.TRIM's exact `orient` and a new exact `incircle` was added next to it (`topo::trim::exact`, a Shewchuk stage-A filter, then sign-magnitude integers); `tess::predicates` wraps both. No third-party crate. The spike report `docs/spikes/geo-cad-tess-base.md` does not exist yet (GEO.CAD.TESS.SPIKE is not built), so this build did not read it.
- **Build status (partial, `built_in` not set):** `mesh_face` is built in `fid-geo-cad` (`tess::face`, `tess::predicates`). AC-2, AC-3 and AC-4 are met (`tests/tess_face.rs`). AC-1 is met on every face of `analytic_set` except one, which fails closed with `FaceFailed { reason: Trim }`, as REQ-003 and the TRIM rules require. `plate_offset.json` (written for TESS.EDGE AC-5) fails because its hole circle lies 1e-6 m off the plane and GEO.CAD.TOPO.PCURVE fails that coedge at 1e-8 m (`PcurveFailed`). AC-5 is met by a regression pin, not an oracle. `ac5_deterministic_and_canonical` asserts the FNV-1a 64 digests of four canonical meshes against values committed in `face_expected.json`, on every CI target: Linux x86-64, macOS ARM64, Windows x86-64 and wasm32. The values were recorded from this code's output, because no independent value can be produced without a bit-exact model of PCURVE, EDGE, the mesher and GEO.NURBS. The pin shows the bytes agree across targets. AC-1 to AC-4 check correctness.
- Proposed AC-1 change: `plate_offset` is an EDGE defect fixture and should not be in AC-1's set.
- AC-5 rests on a regression pin taken from the Rust output (labelled as such in `face_expected.json` and its script). A bit-exact independent reference model would make it an oracle check.
- Design decision (D-052, 2026-12-22): a face that no polygon of its chart bounds is cut open. That is a loop that winds a period (a band, a ball cut by one circle), a torus with windows and no other edge, or a hole written in another chart copy than its outer loop. Cuts are straight chart lines between the loops and to the poles inside the face, the shortest first, and on a torus two more, one each way round. A window is not cut to: it becomes a hole of the opened polygon, and where all loops are windows one of them starts the cuts (torus) or a meridian that none of them reaches is the cut (ball). A sphere face without loops is cut open from pole to pole. The part of a cut beside a pole is one seed spacing long, measured on the surface. Their points are new points `S(u, v)`, once per side, and `FaceMesh::twins` lists the pairs, so TESS.BODY must join twins as it joins shared boundary indices. A loop through a pole or an apex goes on along that point's chart line on the material side. A slit is one row of vertices with the face on both sides. A cone up to its apex gets no interior seeds, because two points on one ruling and the apex are collinear; its triangles fan from the apex. A sphere whose mesh fails a check, because its boundary passes close by a pole, is meshed once more about the one of twelve other axes that keeps farthest from the boundary (`FaceNote::ChartTurned`). `tests/tess_cut.rs` joins the meshes and compares volume or area with closed form.
- Faces this build still refuses, with a reason and no triangles: a face without loops on any other surface than a sphere (`NoLoops`); a loop or slit with fewer than three distinct points (`DegenerateLoop`); a pointed cone with another boundary segment along a ruling, such as a slot (`OrientationMismatch`), with a slit that ends inside it (`BoundaryNotConforming`), or with any other point of the boundary between rim and apex, such as a window or a seam in two pieces (`FarFromSurface`, because there are no interior seeds); a loop that no straight cut reaches, and the endless outside of a cone (`Cut`).
- Design decision (D-052, 2026-12-22): distance from the surface. On a NURBS surface the distance of every triangle from the untrimmed surface is a bound that follows from the control points (`tess::hull`), so no detail is too narrow to count. On an analytic surface it is the largest of four samples per triangle, the centroid and the side midpoints; details between them are not seen. `FaceMesh::deviation_m` gives the largest value, and GEO.CAD.TESS.REFINE uses the same bound. More than 8 chordal tolerances (plus twice the distance of the sampled boundary's own chords, and as many sagittas of the spacing used where `max_seeds` widened it) is too far. The face is then meshed again with closer seeds (`FaceNote::SeedsCloser`), which is what a fat torus needs because its chart stretches; where that does not help it is refused with `FarFromSurface`. The factors are project choices [unverified]. On an analytic surface the distance between the four points is not measured, so 8 tolerances are not a guaranteed bound there. A face with so few points that two triangles share the same two corners is meshed again with closer seeds as well. A REQ for this rule should be added when the node is next revised.
- Design decision (D-052, 2026-12-23): samples of one vertex are one point when they are within the distance that the trimming allows (metres), because files round vertices and curves apart. The middle of a triangle may lie outside of the trim by as much as the edges of the face bend, and only where that is more than the tolerance of the trimming.
- Design decision (D-052, 2026-12-23): the first mesh of a spline face that is farther off than 8 chords, or that has a triangle turned over, is not refused where the caller refines it (`tess::body`). GEO.CAD.TESS.REFINE then has to bring every triangle within t and less than a right angle from the surface, or the face is refused.
- Design decision (D-052, 2026-12-23): two loops of a face may touch at a vertex, as a hole does that just reaches the foot of a rib. GEO.CAD.TESS.EDGE gives such a place one vertex index, and the triangulation has one point there. A loop that passes one point twice by itself is still `SelfIntersectingBoundary`, and so are loops that touch where one of them has no vertex, unless their samples do not meet.
- Design decision (D-052, 2026-12-23): `max_work` holds for a face of up to 1,023 loops and counts once more for every 1,024 loops, because a perforated sheet is a real part. The work stays bounded by the size of the input. The factor is a project choice [unverified].
- What `deviation_m` says is the height over the triangles' own planes, and on a spline face a bound. That no part of the face lies beside all triangles is not proven. It rests on two assumptions: the triangles cover the trimmed part of the chart, which is checked, and none is turned by a right angle or more. `tests/tess_uneven.rs` measures the distance in space from points all over the face to the nearest triangle, with crowded lines, heavy points, sliding points, a narrow fold and a rim that bends in the chart.
- Refusals that remain (2026-12-23): a torus whose own seam is cut away in part, because GEO.CAD.TOPO.TRIM takes the wrong side there (`CentroidNotInside`, `Cut`); a hollow torus of the review (`Cut`); a rational spline edge with weights 100 to 1 beside the others (`Trim(Budget)`; the face is named, and only another export of the edge, as a spline without weights, helps [unverified]); and, from the review and not measured again, a bore within 1e-5 mm of an outer edge; two bores 1 um apart; bores of 0.005 mm in a face of 1 m, which run out of `max_work`; a cone up to its apex with a window.
- Interface choices, not REQ changes. `mesh_face(&Body, &Pcurves, &EdgeTess, FaceIx, &FaceMeshParams)` also takes the pcurves, because REQ-003's TRIM index is built from them. `FaceFailed` carries the `FaceIx`, the face's `TopologyId` when the face exists, and the reason. `FaceMesh` fields are private, with accessors. The centroid band `trim_tol_m` defaults to TRIM's `DEFAULT_TOL_M` (1e-8 m). Seeds whose metric distance to a boundary segment is under half the seed spacing are dropped, so REQ-002's "no vertices on boundary segments" holds by construction and is then checked. Triangles with two corners on one shared vertex index (sphere poles) have zero area and are dropped, with a note. The REQ-002 check refuses the face if a dropped triangle held a TESS.EDGE segment.
- Untested paths (`tests/tess_face.rs` tests every other error and note). `MetricDegenerate` and `SurfaceEval` need a surface whose `S_u` or `S_v` vanishes, overflows or fails to evaluate at the chart centre or at an interior seed, and every such fixture fails PCURVE or TRIM first. `Triangulation` is an internal invariant (a lost neighbour, a walk off the box, an empty result) that valid inputs cannot reach. `Undecidable::SeamCoincident`, `ChartExtent` and `NonFinite` from the polygon builder repeat TRIM decisions that TRIM already refused. `CurvatureSamplesSkipped` is reached only when the curvature grid hits a degenerate point (a cone apex), and every such fixture here then fails the orientation check, so the note is never seen on a returned mesh.
- The seed spacing heuristic `h = sqrt(8 t / kappa)`, the 9 x 9 curvature grid, the seed clearance of 0.5 spacing, `JOIN_REL = 2^-32`, `ORIENT_MARGIN = 2^-40`, `REG_PER_CELL = 8` (the seed-clearance buckets hold at most `4 * 8 * max_seeds` entries of 16 bytes, so 32 MiB at the default; but never fewer than `REG_LEAST` = 65,536 are accepted, because a face that is small against the chord has few cells; a comb boundary fails with `Budget { buckets }`) and the default bounds (2^16 seeds, 2^27 work units) are project choices [unverified]. `t` only sets the seed spacing; REFINE, not this leaf, makes triangles meet the chordal tolerance. The metric uses only |S_u| and |S_v| at the chart centre (as powers of two) and ignores shear.

## Children

_Leaf: none._
