---
id: GEO.CAD.TOPO.TRIM
title: Trimmed-face point classification
level: 4
parent: GEO.CAD.TOPO
kind: task
status: leaf
phase: P1b
size: M
owners: []
claimed_by:
satisfies: [REQ-GEO.CAD.TOPO-003]
covers: []
depends_on: [GEO.CAD.TOPO.MODEL, GEO.CAD.TOPO.PCURVE, GEO.NURBS.EVAL]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-22
built_in: [fid-geo-cad]
---

# GEO.CAD.TOPO.TRIM: Trimmed-face point classification

## Purpose

Decides whether a surface parameter (u, v) lies inside, outside or on the boundary of a trimmed face. Projection (GEO.DIST.FACE), recognition sampling (GEO.CAD.NOMINAL) and tessellation (GEO.CAD.TESS) all ask this question, and it feeds values of record, so it is exact in its decisions and stated in metres.

## Scope

**In:**
- `TrimIndex` per face: loop trimming curves (from GEO.CAD.TOPO.PCURVE) split into monotone segments with bounding boxes in the face chart
- `classify_uv(face, u, v, tol_m) -> TrimClass { Inside, Outside, OnBoundary }`
- `inside_uv(face, u, v) -> bool` for a caller that has the boundary already and does not ask how near it is
- Crossing-number test with a horizontal ray in the face chart, half-open segment rule, and periodic charts
- Boundary band: a point is `OnBoundary` when its surface image is within `tol_m` of the boundary's surface image
- Faces with no loops (the whole surface domain) and multiple inner loops

**Out** (and which node owns it instead):
- Producing pcurves (owned by `GEO.CAD.TOPO.PCURVE`)
- Reporting loop defects (owned by `GEO.CAD.TOPO.VALID`)

## Requirements

- **REQ-GEO.CAD.TOPO.TRIM-001** When asked to classify (u, v) on a face, the system shall return `Inside`, `Outside` or `OnBoundary` using the face's trimming curves in its parameter chart.
- **REQ-GEO.CAD.TOPO.TRIM-002** The system shall return `OnBoundary` exactly when the 3D distance from S(u, v) to the nearest boundary point, evaluated through the surface, is at most `tol_m`; for other points the result shall agree with the even-odd rule over all loops.
- **REQ-GEO.CAD.TOPO.TRIM-003** If `tol_m` is not finite or not positive, or (u, v) is outside the surface domain, then the system shall return `BadTolerance` or `OutsideDomain`.
- **REQ-GEO.CAD.TOPO.TRIM-004** Classification shall be deterministic class D0: the same face, point and tolerance give the same result on every platform and thread count.
- **REQ-GEO.CAD.TOPO.TRIM-005** A point whose u differs by a whole period on a periodic surface shall classify identically.
- **REQ-GEO.CAD.TOPO.TRIM-006** When asked only on which side of the trimming curves (u, v) lies, the system shall answer inside or outside without measuring the distance to the boundary; within the flattening tolerance of the boundary either answer is right, and everywhere else it shall be that of `classify_uv`.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/geo/cad/topo/plate_with_hole.json` and 10 000 seeded (seed 11) uv points, when classified with `tol_m = 1e-7`, then every result matches the analytic answer (inside the square, outside the circle, band of 1e-7 m).
- **AC-2** Given fixture `fixtures/geo/cad/topo/cylinder_window.json` (a cylindrical face with a rectangular window crossing the seam), when points at u and u + 2π are classified, then results are equal and match the analytic answer.
- **AC-3** Given points exactly on loop vertices and on horizontal segments, then each returns `OnBoundary` and never an inconsistent `Inside`/`Outside`.
- **AC-4** (error path) Given `tol_m = 0`, then `BadTolerance`.
- **AC-5** Given AC-1 run on three OSes, then the result vectors are identical.
- **AC-6** Given the points of AC-1 and AC-2 and those on the closed surfaces of the test files, then `inside_uv` agrees with `classify_uv` wherever that says `Inside` or `Outside`.

## Design

- **Registry command(s):** none; library leaf.
- **Data structures:** `TrimIndex { segments: Vec<TrimSeg { a: [f64; 2], b: [f64; 2], loop_ix, coedge_ix, bbox }>, chart: FaceChart }`; `TrimClass`.
- **Algorithm:** flatten each trimming curve to a uv polyline whose surface image is within tol/4 of the curve (imported pcurves are flattened by fixed bisection; derived ones are already polylines); boundary band check first (candidate segments by bbox inflated by a uv bound derived from the surface's maximum first-derivative norm over the segment box, then exact 3D point-to-segment-image distance by GEO.NURBS.EVAL at a fixed sample count, refined by bisection); otherwise crossing number with half-open rule (count a segment when exactly one endpoint has v ≥ query v).
- **Amendment (maintainer decisions on the review of PR 295, 2026-11-20).** These rules replace the parts of the Algorithm above that they cover. `crates/fid-geo-cad/src/topo/trim.rs` holds the full pinned text.
  - *Chart points* are exact `x + k·P`: binary64 `x` plus whole periods `k`. Periods are never added in floating point.
  - *Seams.* An edge used by exactly two coedges of the same face is a seam only if the face has a periodic direction and the two uses lie `k ≠ 0` periods apart. Otherwise both uses are ordinary boundary, as for a bridge or slit on a plane. If the two uses coincide (`k = 0`, for example a sphere's meridian seam), the second use is lifted one period to the side where the material lies: the left of the first use for a `Same` face, the right for `Reversed`. A connector next to a seam (a pole connector) is not boundary. On a sphere, vertices within 2⁻⁴⁰ of ±π/2 are put on the pole.
  - *Inside and outside on a face with exactly one periodic direction.* Cast the ray in the non-periodic direction and count the crossings above q of the lifted loop curves (all chart copies), with the half-open rule in the periodic direction. Material lies on the left of every loop (on the right for a `Reversed` face). The far end of the ray (band top or pole) is material when the topmost curve has material above it. A segment at the greatest height decides this directly; otherwise the turn at the topmost vertex does. q is inside when far end XOR odd count. A point exactly on a seam or pole connector is inside. This classifies winding loops (bands, caps), seam faces and closed faces.
  - *Other faces.* With no periodic direction, use the even-odd ray `+u`. With two periodic directions, use even-odd over chart copies; a winding loop or seam there is `Undecidable`.
  - *Undecidable.* A face whose pcurves failed, whose loop is incomplete, whose NURBS pcurve does not flatten, or which is otherwise undecidable returns a typed `Undecidable` error and never a guess.
  - *Flattening.* Imported NURBS pcurves are flattened at `tol_m / 4` for each query tolerance.
  - *Band.* The band is a branch and bound with per-surface Lipschitz bounds. On a NURBS surface the bound takes each difference of neighbouring control points with only the control points that count where it does, not the size of the whole net. Its guard is a stated forward-error bound on evaluation, distance, uv rounding and period drift. Every point within `tol_m` is `OnBoundary`, and the band is closed outward by at most `tol_m·2⁻¹³` plus the guard.
  - *Copy limit.* A periodic coordinate more than 2²⁰ periods from the chart is `OutsideDomain`.
- **Amendment (corrections after the D-075 cross-check, 2026-12-22).** These rules replace the parts of the amendment above that they cover.
  - *Far end.* It is decided by the whole boundary, not by its topmost vertex, whose neighbourhood is decided by rounding: by the net winding of the loops where that is not zero, otherwise by the sign of the signed area. When the area is no larger than the error that curves off by their tolerance can cause, the face is refused (`FarEnd`).
  - *Two uses of an edge.* They are compared at all their vertices, not at their ends only. They must run a constant whole number of periods apart from end to end; otherwise the face is refused (`SeamCoincident`).
  - *Slits.* An edge used twice whose uses coincide and that is no period line has the face on both sides. Its two uses are left out of the count and stay boundary for the band.
  - *No loops.* A sphere without loops, or with slits only, is the whole sphere. Any other surface without loops is refused.
  - *Two periodic directions.* Crossings are counted over all chart copies together, so the copy in which a loop is written does not matter. The signed area says whether the loops enclose the material or the windows in it.
  - *Two periodic directions with a seam or a winding loop.* The point is compared with a reference point whose side follows from the direction of the curves next to it: a path between them that crosses the boundary an odd number of times changes sides. The reference lies in the middle of the widest gaps between the curves. A face whose curves lie closer together than their tolerance allows is refused (`FarEnd`), and so is one whose windings do not add up to zero (`Winding`).
  - *Half turns.* At a pole or an apex a loop can go on down the opposite side, half a period away. Such a step goes to the side where the material lies, not to the side that rounding picks. With one periodic direction the winding is that of this chain, closing step included.
  - *Seam lift.* Coincident uses on a period line are a seam only when the loop passes a pole or an apex between them; otherwise they are a slit. The period added at a seam is carried along the loop as far as the pole or apex where it is taken back.
- **Amendment (sides of faces on closed surfaces, 2026-12-23).** Found with bodies cut from tori and balls by an independent program.
  - *Pieces of the boundary.* Where the two uses of a seam are left out of the counted boundary, the rest falls into pieces, each in the chart copy of its coedges. With two periodic directions the pieces are first joined into closed curves, each piece moved by the whole periods that let it begin where the one before it ends. Counted piece by piece, a torus whose seam is cut away in part had points of the material outside and points of the missing part inside.
  - *Loops far apart.* With one periodic direction the loops of a sound face can be written so many periods apart that the face is wider than the limit of two periods. They are then moved by whole periods next to the widest of them, not refused (`ChartExtent`).
  - *Loops that contradict each other.* On a surface that is closed by itself (a sphere, a torus, a NURBS surface that ends in points or in itself) nothing but the direction of the loops says which side is the face. Along a line through a loop the boundary must enter and leave the material by turns. If it does not, the face is refused (`LoopsDisagree`, with the loop) and no side is guessed, above all not the smaller one. Loops so close together that their curve tolerance hides the order of the crossings are not compared; then the rule of the far end and its refusal (`FarEnd`) stand alone. On an open surface the material has an end, so the count alone decides, as before.
  - *Spline surfaces without edges.* A face without loops on a NURBS surface is the whole surface, closed or not.
- **Errors:** `BadTolerance`, `OutsideDomain`, `Undecidable`.
- **Determinism:** D0.
- **Performance budget:** median 2 µs per classification on a face with 200 boundary segments [unverified].
- **Crate:** `fid-geo-cad` (L0, KNP-1 applies).

## Test fixtures

- `plate_with_hole.json`, `cylinder_window.json`, `trim_polygons.json`, `sphere_seam_closed.json`, `sphere_cap.json` (with PCURVE's `cylinder_band.json` and `cylinder_capped.json`): analytic faces with exact-rational or closed-form answers from `make_trim_fixtures.py`. CC-BY-4.0.
- `sides.json` from `make_side_fixtures.py`: 33 own shapes with faces on balls, tori, cylinders and cones, and the seven tori of `tools/real-parts/tori`, cut and measured by an independent program (Open CASCADE, a tool, never linked). `tests/topo_side.rs` holds the areas that TRIM gives against its areas. `tests/topo_trim_notch.rs` holds TRIM against the closed form of a torus with a notch over its seams, and `tools/cad-xcheck` does so for distances too. These are the checks that do not rest on TRIM: a distance, a mesh or a section asks TRIM itself, so its agreement with TRIM proves nothing about the side. CC-BY-4.0.

## Build prompt

> In crate `fid-geo-cad` (L0, KNP-1, no I/O), add module `topo::trim` with `TrimIndex::build(&Body, face)` (using `topo::pcurve` trimming curves and charts) and `classify_uv(&TrimIndex, u, v, tol_m) -> Result<TrimClass, TrimError>`. `OnBoundary` iff the surface image of (u, v) is within `tol_m` of the boundary's surface image (compute with conservative uv bounds then exact evaluation); otherwise even-odd crossing number with a half-open rule; periodic u or v reduced into the face chart. Errors `BadTolerance`, `OutsideDomain`. Acceptance: AC-1 10 000 seeded points on a plate with a hole match analytic answers; AC-2 periodic equivalence across the seam; AC-3 vertex and horizontal-segment cases give `OnBoundary`; AC-4 `BadTolerance`; AC-5 identical results on three OSes. Constraints: CONSTITUTION §8 (no panic, no `unsafe`), KNP-1 (no FMA, no HashMap, total-order min/max). Files: `crates/fid-geo-cad/src/topo/trim.rs`, `tests/topo_trim.rs`, `fixtures/geo/cad/topo/`.

## Open questions

- **Build status (2026-12-22).** `built_in` (first set by PR 295) was removed for a while: a review found points of whole balls classified outside, where the seam runs through a pole of the surface. The corrections of the second amendment are in `fid-geo-cad` and an independent review has confirmed them (1.4 million distance queries on turned bodies, none wrong). AC-5 is checked by the CI targets, not yet on this change. A torus whose seam is cut away in part, as Open CASCADE and CadQuery write it, was still on the wrong side until the amendment of 2026-12-23.
- **A face without an end (2026-12-23).** Loops that run the wrong way round on a cylinder or a cone leave the rest of an endless surface as the material. TRIM says so and refuses nothing; the mesher refuses the face (`Cut`) and GEO.CAD.TOPO.VALID reports it, but a distance to it is a distance to a surface without an end.
- None; pcurves are primary (GEO.CAD.TOPO.PCURVE) and pcurve disagreement is reported by GEO.CAD.TOPO.VALID, as the parent's open question proposed.

## Children

_Leaf: none._
